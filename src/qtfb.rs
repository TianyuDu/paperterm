//! Native qtfb client: SOCK_SEQPACKET protocol + shared-memory framebuffer.
//!
//! Wire format (verified against rm-appload src/qtfb/common.h):
//!   ClientMessage  = 24 bytes, type:u8 @0, payload @4
//!   ServerMessage  = 32 bytes, type:u8 @0, payload @8

use std::io;
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

use crate::render::Canvas;

pub const MESSAGE_INITIALIZE: u8 = 0;
pub const MESSAGE_UPDATE: u8 = 1;
pub const MESSAGE_CUSTOM_INITIALIZE: u8 = 2;
pub const MESSAGE_TERMINATE: u8 = 3;
pub const MESSAGE_USERINPUT: u8 = 4;
pub const MESSAGE_SET_REFRESH_MODE: u8 = 5;
pub const MESSAGE_REQUEST_FULL_REFRESH: u8 = 6;
/// Server -> client: reason i32 @8 (0 = rotation), rotation i32 @12.
/// Only apps whose manifest sets `supportsRotation` ever see a non-zero rotation.
pub const MESSAGE_DEVICE_STATE_CHANGED: u8 = 7;
pub const MESSAGE_DEVICE_STATE_INIT: u8 = 8;

// How the server has turned our framebuffer (FBController::fbRotation).
pub const ROTATION_L90: i32 = 1;
pub const ROTATION_R90: i32 = 2;
pub const ROTATION_180: i32 = 3;

pub const UPDATE_ALL: i32 = 0;
pub const UPDATE_PARTIAL: i32 = 1;

/// FBFMT_RMPP_RGB565: native 1620x2160, 2 bytes/pixel, stride = 3240.
pub const FBFMT_RMPP_RGB565: u8 = 3;

#[allow(dead_code)]
pub const REFRESH_MODE_UFAST: i32 = 0;
pub const REFRESH_MODE_FAST: i32 = 1;

// Input event types (server -> client).
pub const INPUT_TOUCH_PRESS: i32 = 0x10;
pub const INPUT_TOUCH_RELEASE: i32 = 0x11;
pub const INPUT_TOUCH_UPDATE: i32 = 0x12;
pub const INPUT_PEN_PRESS: i32 = 0x20;
pub const INPUT_PEN_RELEASE: i32 = 0x21;
#[allow(dead_code)]
pub const INPUT_PEN_UPDATE: i32 = 0x22;
/// A key of a physical keyboard, as a Qt key code in x. Sent only to the
/// window with the keyboard focus, and not for every key: see hwkbd.rs.
pub const INPUT_BTN_PRESS: i32 = 0x30;
pub const INPUT_BTN_RELEASE: i32 = 0x31;
pub const INPUT_VKB_PRESS: i32 = 0x40;
#[allow(dead_code)]
pub const INPUT_VKB_RELEASE: i32 = 0x41;

const SOCKET_PATH: &str = "/tmp/qtfb.sock";

#[derive(Debug, Clone, Copy)]
pub struct InputEvent {
    pub input_type: i32,
    pub dev_id: i32,
    pub x: i32,
    pub y: i32,
    #[allow(dead_code)]
    pub d: i32,
}

pub struct QtfbClient {
    fd: RawFd,
    shm: *mut u8,
    shm_len: usize,
    pub width: usize,
    pub height: usize,
    /// bytes per pixel
    pub bpp: usize,
    /// Last rotation reported by the server (0 until told otherwise).
    pub rotation: i32,
    /// Whether the server has reported a rotation at all.
    rotation_known: bool,
}

// The raw pointer is to a MAP_SHARED region; we are the only writer thread.
unsafe impl Send for QtfbClient {}

impl QtfbClient {
    /// Connect and initialize with the default resolution of `format`, or
    /// with exactly `width` x `height` if `custom_size` is set.
    pub fn connect(
        key: i32,
        format: u8,
        width: usize,
        height: usize,
        bpp: usize,
        custom_size: bool,
    ) -> io::Result<Self> {
        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }

        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (i, b) in SOCKET_PATH.bytes().enumerate() {
            addr.sun_path[i] = b as libc::c_char;
        }
        let rc = unsafe {
            libc::connect(
                fd,
                &addr as *const _ as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            let e = io::Error::last_os_error();
            unsafe { libc::close(fd) };
            return Err(e);
        }

        // MESSAGE_INITIALIZE: key i32 @4, format u8 @8.
        let mut msg = [0u8; 24];
        msg[0] = MESSAGE_INITIALIZE;
        msg[4..8].copy_from_slice(&key.to_le_bytes());
        msg[8] = format;
        if custom_size {
            // MESSAGE_CUSTOM_INITIALIZE adds width u16 @10, height u16 @12.
            msg[0] = MESSAGE_CUSTOM_INITIALIZE;
            msg[10..12].copy_from_slice(&(width as u16).to_le_bytes());
            msg[12..14].copy_from_slice(&(height as u16).to_le_bytes());
        }
        send_all(fd, &msg)?;

        // Init reply: shmKey i32 @8, shmSize u64 @16. Server closing without
        // replying (recv == 0) means init was rejected.
        let mut reply = [0u8; 32];
        let n = unsafe { libc::recv(fd, reply.as_mut_ptr() as *mut libc::c_void, 32, 0) };
        if n <= 0 {
            unsafe { libc::close(fd) };
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "qtfb server rejected init (no reply)",
            ));
        }
        let shm_key = i32::from_le_bytes(reply[8..12].try_into().unwrap());
        let shm_size = u64::from_le_bytes(reply[16..24].try_into().unwrap()) as usize;

        let shm_path = format!("/dev/shm/qtfb_{}\0", shm_key);
        let shm_fd = unsafe { libc::open(shm_path.as_ptr() as *const libc::c_char, libc::O_RDWR) };
        if shm_fd < 0 {
            let e = io::Error::last_os_error();
            unsafe { libc::close(fd) };
            return Err(e);
        }
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                shm_size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                shm_fd,
                0,
            )
        };
        unsafe { libc::close(shm_fd) };
        if ptr == libc::MAP_FAILED {
            let e = io::Error::last_os_error();
            unsafe { libc::close(fd) };
            return Err(e);
        }

        if shm_size < width * height * bpp {
            unsafe { libc::close(fd) };
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("shm too small: {} < {}", shm_size, width * height * bpp),
            ));
        }

        // Non-blocking: the event loop drains input events opportunistically.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }

        Ok(Self {
            fd,
            shm: ptr as *mut u8,
            shm_len: shm_size,
            width,
            height,
            bpp,
            rotation: 0,
            rotation_known: false,
        })
    }

    /// Wait until the server has said how the window is turned, so that the
    /// first frame can be laid out for it instead of upright and then again
    /// a moment later. AppLoad says so right after the handshake; a server
    /// that never does costs `timeout`, once. Returns whether it did.
    pub fn wait_for_rotation(&mut self, timeout: Duration) -> io::Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            // Once known, only linger for a correction that is already on its way.
            let left = deadline.saturating_duration_since(Instant::now());
            let wait = if self.rotation_known { left.min(Duration::from_millis(20)) } else { left };
            let mut pfd = libc::pollfd { fd: self.fd, events: libc::POLLIN, revents: 0 };
            let ready = unsafe { libc::poll(&mut pfd, 1, wait.as_millis() as libc::c_int) };
            if ready < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if ready <= 0 {
                return Ok(self.rotation_known);
            }
            // Nothing can be touched before the first frame is up.
            self.drain_events()?;
        }
    }

    /// Size of the upright screen: the framebuffer's, turned if it is rotated.
    pub fn logical_size(&self) -> (usize, usize) {
        match self.rotation {
            ROTATION_L90 | ROTATION_R90 => (self.height, self.width),
            _ => (self.width, self.height),
        }
    }

    /// Upright canvas pixel -> framebuffer pixel. The server draws the
    /// framebuffer turned by `rotation` (FBController::paint); this undoes it.
    fn to_fb(&self, x: usize, y: usize) -> (usize, usize) {
        let (w, h) = (self.width, self.height);
        match self.rotation {
            ROTATION_L90 => (w - 1 - y, x),
            ROTATION_R90 => (y, h - 1 - x),
            ROTATION_180 => (w - 1 - x, h - 1 - y),
            _ => (x, y),
        }
    }

    /// Framebuffer pixel (as touch/pen events arrive) -> upright canvas pixel.
    fn from_fb(&self, x: i32, y: i32) -> (i32, i32) {
        let (w, h) = (self.width as i32, self.height as i32);
        match self.rotation {
            ROTATION_L90 => (y, w - 1 - x),
            ROTATION_R90 => (h - 1 - y, x),
            ROTATION_180 => (w - 1 - x, h - 1 - y),
            _ => (x, y),
        }
    }

    /// Copy a canvas rect into the framebuffer. Returns the rect written.
    pub fn blit(&mut self, canvas: &Canvas, x: usize, y: usize, w: usize, h: usize) -> (i32, i32, i32, i32) {
        let (w, h) = (w.min(canvas.w.saturating_sub(x)), h.min(canvas.h.saturating_sub(y)));
        if w == 0 || h == 0 {
            return (0, 0, 0, 0);
        }
        let (a, b) = (self.to_fb(x, y), self.to_fb(x + w - 1, y + h - 1));
        let (fb_w, bpp, rotated) = (self.width, self.bpp, self.rotation != 0);
        for row in y..y + h {
            let src = &canvas.px[(row * canvas.w + x) * bpp..(row * canvas.w + x + w) * bpp];
            if !rotated {
                let start = (row * fb_w + x) * bpp;
                self.framebuffer()[start..start + w * bpp].copy_from_slice(src);
                continue;
            }
            for (i, px) in src.chunks_exact(bpp).enumerate() {
                let (fx, fy) = self.to_fb(x + i, row);
                let start = (fy * fb_w + fx) * bpp;
                self.framebuffer()[start..start + bpp].copy_from_slice(px);
            }
        }
        (
            a.0.min(b.0) as i32,
            a.1.min(b.1) as i32,
            (a.0.abs_diff(b.0) + 1) as i32,
            (a.1.abs_diff(b.1) + 1) as i32,
        )
    }

    /// Blit a canvas rect and ask the server to refresh just that region.
    pub fn present(&mut self, canvas: &Canvas, x: usize, y: usize, w: usize, h: usize) -> io::Result<()> {
        let (fx, fy, fw, fh) = self.blit(canvas, x, y, w, h);
        self.update_partial(fx, fy, fw, fh)
    }

    pub fn raw_fd(&self) -> RawFd {
        self.fd
    }

    fn framebuffer(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.shm, self.shm_len) }
    }

    fn send_msg(&self, msg: &[u8; 24]) -> io::Result<()> {
        send_all(self.fd, msg)
    }

    pub fn update_all(&self) -> io::Result<()> {
        let mut msg = [0u8; 24];
        msg[0] = MESSAGE_UPDATE;
        msg[4..8].copy_from_slice(&UPDATE_ALL.to_le_bytes());
        self.send_msg(&msg)
    }

    pub fn update_partial(&self, x: i32, y: i32, w: i32, h: i32) -> io::Result<()> {
        let mut msg = [0u8; 24];
        msg[0] = MESSAGE_UPDATE;
        msg[4..8].copy_from_slice(&UPDATE_PARTIAL.to_le_bytes());
        msg[8..12].copy_from_slice(&x.to_le_bytes());
        msg[12..16].copy_from_slice(&y.to_le_bytes());
        msg[16..20].copy_from_slice(&w.to_le_bytes());
        msg[20..24].copy_from_slice(&h.to_le_bytes());
        self.send_msg(&msg)
    }

    /// NOTE: the server sleeps its handler thread for 1s after this — call rarely.
    pub fn set_refresh_mode(&self, mode: i32) -> io::Result<()> {
        let mut msg = [0u8; 24];
        msg[0] = MESSAGE_SET_REFRESH_MODE;
        msg[4..8].copy_from_slice(&mode.to_le_bytes());
        self.send_msg(&msg)
    }

    /// NOTE: 1s server-side stall, use only on explicit user request.
    pub fn request_full_refresh(&self) -> io::Result<()> {
        let mut msg = [0u8; 24];
        msg[0] = MESSAGE_REQUEST_FULL_REFRESH;
        self.send_msg(&msg)
    }

    pub fn terminate(&self) {
        let mut msg = [0u8; 24];
        msg[0] = MESSAGE_TERMINATE;
        let _ = self.send_msg(&msg);
    }

    /// Drain pending server messages. Returns input events (touch and pen
    /// in upright canvas coordinates) and records rotation changes, or Err
    /// on disconnect (window closed -> we must exit).
    pub fn drain_events(&mut self) -> io::Result<Vec<InputEvent>> {
        let mut out = Vec::new();
        loop {
            let mut buf = [0u8; 32];
            let n = unsafe { libc::recv(self.fd, buf.as_mut_ptr() as *mut libc::c_void, 32, 0) };
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "qtfb socket closed",
                ));
            }
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::WouldBlock {
                    return Ok(out);
                }
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            let field = |at: usize| i32::from_le_bytes(buf[at..at + 4].try_into().unwrap());
            if buf[0] == MESSAGE_USERINPUT && n >= 28 {
                let input_type = field(8);
                let (mut x, mut y) = (field(16), field(20));
                // Key events carry a key code in x, not a position.
                if input_type < INPUT_BTN_PRESS {
                    (x, y) = self.from_fb(x, y);
                }
                out.push(InputEvent { input_type, dev_id: field(12), x, y, d: field(24) });
            } else if matches!(buf[0], MESSAGE_DEVICE_STATE_CHANGED | MESSAGE_DEVICE_STATE_INIT)
                && n >= 16
                && field(8) == 0
            {
                self.rotation = field(12);
                self.rotation_known = true;
            }
        }
    }
}

impl Drop for QtfbClient {
    fn drop(&mut self) {
        self.terminate();
        unsafe {
            libc::munmap(self.shm as *mut libc::c_void, self.shm_len);
            libc::close(self.fd);
        }
    }
}

fn send_all(fd: RawFd, buf: &[u8]) -> io::Result<()> {
    loop {
        let n = unsafe { libc::send(fd, buf.as_ptr() as *const libc::c_void, buf.len(), 0) };
        if n == buf.len() as isize {
            return Ok(());
        }
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            // Non-blocking socket: retry sends briefly rather than dropping a
            // protocol message (updates are small and the server drains fast).
            if e.kind() == io::ErrorKind::WouldBlock {
                std::thread::sleep(std::time::Duration::from_millis(2));
                continue;
            }
            return Err(e);
        }
        return Err(io::Error::new(io::ErrorKind::WriteZero, "short send"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Corner mapping must match FBController::convertPointToQTFBPixels.
    #[test]
    fn rotation_matches_server() {
        let (w, h) = (1620usize, 2160usize);
        let len = w * h * 2;
        let shm = unsafe {
            libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0)
        };
        let mut c = QtfbClient {
            fd: -1,
            shm: shm as *mut u8,
            shm_len: len,
            width: w,
            height: h,
            bpp: 2,
            rotation: 0,
            rotation_known: false,
        };
        // (rotation, framebuffer pixel under the upright screen's top-left and top-right)
        for (rot, top_left, top_right) in [
            (0, (0, 0), (w - 1, 0)),
            (ROTATION_L90, (w - 1, 0), (w - 1, h - 1)),
            (ROTATION_R90, (0, h - 1), (0, 0)),
            (ROTATION_180, (w - 1, h - 1), (0, h - 1)),
        ] {
            c.rotation = rot;
            let (lw, lh) = c.logical_size();
            assert_eq!(c.to_fb(0, 0), top_left);
            assert_eq!(c.to_fb(lw - 1, 0), top_right);
            assert_eq!(c.from_fb(top_right.0 as i32, top_right.1 as i32), (lw as i32 - 1, 0));
            // A full-screen blit covers the whole framebuffer and lands each pixel.
            let mut canvas = Canvas::new(lw, lh, false);
            canvas.px[(lw - 1) * 2] = 0x12;
            assert_eq!(c.blit(&canvas, 0, 0, lw, lh), (0, 0, w as i32, h as i32));
            assert_eq!(c.framebuffer()[(top_right.1 * w + top_right.0) * 2], 0x12);
            let (_, _, bw, bh) = c.blit(&canvas, 10, 20, 30, 40);
            assert_eq!(bw * bh, 30 * 40);
        }
    }

    /// The first frame waits for the rotation the server reports at start.
    #[test]
    fn first_layout_waits_for_the_reported_rotation() {
        let (w, h) = (1620usize, 2160usize);
        let client = |fd| {
            let shm = unsafe {
                libc::mmap(std::ptr::null_mut(), 4096, libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0)
            };
            QtfbClient {
                fd,
                shm: shm as *mut u8,
                shm_len: 4096,
                width: w,
                height: h,
                bpp: 2,
                rotation: 0,
                rotation_known: false,
            }
        };
        let pair = || {
            let mut fds = [0; 2];
            assert_eq!(unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_DGRAM, 0, fds.as_mut_ptr()) }, 0);
            unsafe { libc::fcntl(fds[0], libc::F_SETFL, libc::O_NONBLOCK) };
            (fds[0], fds[1])
        };
        let state = |kind: u8, rotation: i32| {
            let mut msg = [0u8; 32];
            msg[0] = kind;
            msg[12..16].copy_from_slice(&rotation.to_le_bytes());
            msg
        };

        // AppLoad reports the window on its side: no upright frame first.
        let (ours, server) = pair();
        let mut c = client(ours);
        send_all(server, &state(MESSAGE_DEVICE_STATE_INIT, ROTATION_L90)).unwrap();
        let started = Instant::now();
        assert!(c.wait_for_rotation(Duration::from_secs(5)).unwrap());
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(c.logical_size(), (h, w));

        // A server that says nothing: upright, after the timeout and no longer.
        let (ours, _server) = pair();
        let mut c = client(ours);
        assert!(!c.wait_for_rotation(Duration::from_millis(50)).unwrap());
        assert_eq!(c.logical_size(), (w, h));
    }
}
