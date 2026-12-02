//! paperterm — terminal emulator for the reMarkable Paper Pro.
//! alacritty_terminal core + native qtfb client + PSF2 renderer + on-screen keyboard.

mod font;
mod keys;
mod osk;
mod palette;
mod qtfb;
mod render;

use std::io::{ErrorKind, Read, Write};
use std::num::NonZeroUsize;
use std::os::fd::RawFd;
use std::os::unix::io::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::{Config, LineDamageBounds, Term, TermDamage};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, EventedReadWrite, Options, Shell};
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
use polling::{Event as PollEvent, Events, PollMode, Poller};

use crate::render::{Canvas, TermArea};

/// Native panel size, i.e. the default framebuffer of FBFMT_RMPP_RGB565.
const SCREEN_W: usize = 1620;
const SCREEN_H: usize = 2160;
const OSK_H: usize = 460;
/// Height of the "show keyboard" bar left when the keyboard is hidden.
const OSK_BAR_H: usize = 96;

const FONT_16X32: &[u8] = include_bytes!("../fonts/spleen-16x32.psfu");
const FONT_12X24: &[u8] = include_bytes!("../fonts/spleen-12x24.psfu");
const FONT_32X64: &[u8] = include_bytes!("../fonts/spleen-32x64.psfu");

#[derive(Clone)]
struct Listener(mpsc::Sender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

#[derive(Copy, Clone)]
struct GridSize {
    cols: usize,
    lines: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

struct FdSource(RawFd);
impl AsRawFd for FdSource {
    fn as_raw_fd(&self) -> RawFd {
        self.0
    }
}

/// Union of dirty pixel rects for one frame.
#[derive(Default)]
struct DirtyRegion {
    rect: Option<(usize, usize, usize, usize)>,
}

impl DirtyRegion {
    fn add(&mut self, x: usize, y: usize, w: usize, h: usize) {
        self.rect = Some(match self.rect {
            None => (x, y, w, h),
            Some((rx, ry, rw, rh)) => {
                let x0 = rx.min(x);
                let y0 = ry.min(y);
                let x1 = (rx + rw).max(x + w);
                let y1 = (ry + rh).max(y + h);
                (x0, y0, x1 - x0, y1 - y0)
            }
        });
    }

    fn flush(&mut self, client: &mut qtfb::QtfbClient, canvas: &Canvas) {
        if let Some((x, y, w, h)) = self.rect.take() {
            let _ = client.present(canvas, x, y, w, h);
        }
    }
}

/// Lay out a `w` x `h` screen: terminal on top, OSK band (or, with the
/// keyboard hidden, just its "show" bar) at the bottom.
fn layout(w: usize, h: usize, font: &font::Psf2Font, kbd_hidden: bool) -> (TermArea, osk::Osk) {
    let osk_h = if kbd_hidden { OSK_BAR_H } else { OSK_H };
    let term_h = h - osk_h;
    let area = TermArea {
        cols: w / font.width,
        rows: term_h / font.height,
        cw: font.width,
        ch: font.height,
        x0: (w % font.width) / 2,
        y0: 0,
    };
    (area, osk::Osk::new(w, term_h, osk_h, kbd_hidden))
}

fn window_size(area: &TermArea) -> WindowSize {
    WindowSize {
        num_cols: area.cols as u16,
        num_lines: area.rows as u16,
        cell_width: area.cw as u16,
        cell_height: area.ch as u16,
    }
}

fn single_instance_lock() -> bool {
    let path = std::ffi::CString::new("/tmp/paperterm.lock").unwrap();
    unsafe {
        let fd = libc::open(path.as_ptr(), libc::O_CREAT | libc::O_RDWR, 0o644);
        if fd < 0 {
            return true; // can't lock: proceed anyway
        }
        // Leak the fd deliberately: the lock lives as long as the process.
        libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) == 0
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("paperterm: fatal: {e}");
        std::process::exit(1);
    }
}

fn run() -> std::io::Result<()> {
    let key: i32 = std::env::var("QTFB_KEY")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| {
            eprintln!("paperterm: QTFB_KEY not set (must be launched from AppLoad)");
            std::process::exit(2);
        });

    if !single_instance_lock() {
        eprintln!("paperterm: another instance is running, exiting");
        return Ok(());
    }

    let font_data: &[u8] = match std::env::var("PAPERTERM_FONT").as_deref() {
        Ok("12x24") => FONT_12X24,
        Ok("32x64") => FONT_32X64,
        _ => FONT_16X32,
    };
    let font = font::Psf2Font::parse(font_data).map_err(std::io::Error::other)?;

    // Fixed landscape asks the server for a 2160x1620 framebuffer. Otherwise
    // we take the native portrait one and follow the rotation it reports.
    let landscape = std::env::var("PAPERTERM_ORIENTATION").as_deref() == Ok("landscape");
    let (fb_w, fb_h) = if landscape { (SCREEN_H, SCREEN_W) } else { (SCREEN_W, SCREEN_H) };
    let mut canvas = Canvas::new(fb_w, fb_h);
    let mut kbd_hidden = false;
    let (mut area, mut kbd) = layout(fb_w, fb_h, &font, kbd_hidden);
    eprintln!(
        "paperterm: starting, {}x{} cells, font {}x{}, key {}",
        area.cols, area.rows, font.width, font.height, key
    );

    // ---- qtfb ----
    let mut client =
        qtfb::QtfbClient::connect(key, qtfb::FBFMT_RMPP_RGB565, fb_w, fb_h, 2, landscape)?;
    // Low-latency waveform for typing. NOTE: server stalls this connection 1s.
    let _ = client.set_refresh_mode(qtfb::REFRESH_MODE_FAST);

    // ---- terminal + pty ----
    tty::setup_env();
    let size = GridSize { cols: area.cols, lines: area.rows };
    let (event_tx, event_rx) = mpsc::channel();
    let mut term: Term<Listener> = Term::new(
        Config { scrolling_history: 5000, ..Config::default() },
        &size,
        Listener(event_tx),
    );
    let mut parser: Processor<StdSyncHandler> = Processor::new();

    let mut env = std::collections::HashMap::new();
    env.insert("TERM".into(), "xterm-256color".into());
    env.insert("HOME".into(), "/home/root".into());
    env.insert(
        "PATH".into(),
        "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin:/home/root:/home/root/node/bin".into(),
    );
    let shell_path = std::env::var("PAPERTERM_SHELL").unwrap_or_else(|_| "/usr/bin/bash".into());
    let pty_options = Options {
        shell: Some(Shell::new(shell_path, vec!["-l".into()])),
        working_directory: Some("/home/root".into()),
        drain_on_exit: false,
        env,
    };
    let mut pty = tty::new(&pty_options, window_size(&area), 0)?;

    // ---- polling: key 0 = pty, key 1 = SIGCHLD pipe, key 2 = qtfb socket ----
    let poller = Arc::new(Poller::new()?);
    unsafe {
        pty.register(&poller, PollEvent::readable(0), PollMode::Level)?;
        poller.add_with_mode(&FdSource(client.raw_fd()), PollEvent::readable(2), PollMode::Level)?;
    }

    let sigterm = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&sigterm))?;
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&sigterm))?;

    let palette = palette::Palette::new();

    // Initial paint: white screen, keyboard, full update.
    kbd.draw_all(&mut canvas, &font);
    client.blit(&canvas, 0, 0, fb_w, fb_h);
    client.update_all()?;

    let mut events = Events::with_capacity(NonZeroUsize::new(32).unwrap());
    let mut buf = [0u8; 65536];
    let mut activity = true; // force first render
    let mut dirty = DirtyRegion::default();
    // Touch-drag scrolling state on the terminal area.
    let mut drag: Option<(i32, i32)> = None; // (dev_id, last_y)
    let mut rotation = client.rotation;

    'main: loop {
        if sigterm.load(Ordering::Relaxed) {
            break 'main;
        }

        events.clear();
        poller.wait(&mut events, Some(Duration::from_millis(300)))?;

        for ev in events.iter() {
            match ev.key {
                1 => {
                    if let Some(ChildEvent::Exited(_)) = pty.next_child_event() {
                        break 'main;
                    }
                }
                0 if ev.readable => loop {
                    match pty.reader().read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            parser.advance(&mut term, &buf[..n]);
                            activity = true;
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => break, // EIO: child gone; Exited event follows
                    }
                },
                2 => {
                    let input = match client.drain_events() {
                        Ok(v) => v,
                        Err(_) => break 'main, // window closed
                    };
                    for iev in input {
                        handle_input(
                            iev, &mut kbd, &mut client, &mut canvas, &mut term, &mut pty, &font,
                            &area, &mut dirty, &mut drag, &mut activity,
                        )?;
                    }
                    // The window was rotated or the keyboard shown/hidden:
                    // re-lay-out if the terminal changed shape, and repaint
                    // everything (a half turn only needs the repaint).
                    if client.rotation != rotation || kbd.toggle_requested {
                        rotation = client.rotation;
                        let (w, h) = client.logical_size();
                        if (w, h) != (canvas.w, canvas.h) || kbd.toggle_requested {
                            kbd_hidden ^= kbd.toggle_requested;
                            canvas = Canvas::new(w, h);
                            (area, kbd) = layout(w, h, &font, kbd_hidden);
                            term.resize(GridSize { cols: area.cols, lines: area.rows });
                            pty.on_resize(window_size(&area));
                            kbd.draw_all(&mut canvas, &font);
                            drag = None;
                            activity = true;
                        }
                        dirty.add(0, 0, w, h);
                    }
                }
                _ => {}
            }
        }

        // Term-emitted events (query replies etc.).
        while let Ok(event) = event_rx.try_recv() {
            match event {
                Event::PtyWrite(text) => write_pty(&mut pty, text.as_bytes())?,
                Event::Exit | Event::ChildExit(_) => break 'main,
                Event::Wakeup => activity = true,
                _ => {}
            }
        }

        if activity {
            activity = false;
            let damage: Option<Vec<LineDamageBounds>> = match term.damage() {
                TermDamage::Full => None,
                TermDamage::Partial(it) => Some(it.collect()),
            };
            term.reset_damage();

            let fb = &mut canvas;
            match damage {
                None => {
                    for row in 0..area.rows {
                        render::draw_line(fb, &font, &palette, &term, &area, row, 0, area.cols - 1);
                    }
                    dirty.add(0, area.y0, fb.w, area.rows * area.ch);
                }
                Some(lines) => {
                    for b in lines {
                        if b.line >= area.rows || b.left > b.right {
                            continue;
                        }
                        let left = b.left.min(area.cols - 1);
                        let right = b.right.min(area.cols - 1);
                        render::draw_line(fb, &font, &palette, &term, &area, b.line, left, right);
                        let (x, y, _, _) = area.cell_rect(left, b.line);
                        dirty.add(x, y, (right - left + 1) * area.cw, area.ch);
                    }
                }
            }
        }

        dirty.flush(&mut client, &canvas);
    }

    eprintln!("paperterm: exiting");
    client.terminate();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_input(
    ev: qtfb::InputEvent,
    kbd: &mut osk::Osk,
    client: &mut qtfb::QtfbClient,
    canvas: &mut Canvas,
    term: &mut Term<Listener>,
    pty: &mut tty::Pty,
    font: &font::Psf2Font,
    area: &TermArea,
    dirty: &mut DirtyRegion,
    drag: &mut Option<(i32, i32)>,
    activity: &mut bool,
) -> std::io::Result<()> {
    match ev.input_type {
        // AppLoad system virtual keyboard (if the user opens it): press only.
        qtfb::INPUT_VKB_PRESS => {
            if let Some((action, ctrl, alt)) = keys::decode_vkb(ev.x) {
                let bytes = keys::encode(action, ctrl, alt, *term.mode());
                write_pty(pty, &bytes)?;
                if term.grid().display_offset() != 0 {
                    term.scroll_display(Scroll::Bottom);
                    *activity = true;
                }
            }
        }
        qtfb::INPUT_TOUCH_PRESS | qtfb::INPUT_PEN_PRESS => {
            if ev.y as usize >= kbd.y0 {
                let osk_events = kbd.press(ev.dev_id, ev.x, ev.y, canvas, font);
                process_osk_events(osk_events, client, term, pty, dirty, activity)?;
            } else {
                *drag = Some((ev.dev_id, ev.y));
            }
        }
        qtfb::INPUT_TOUCH_UPDATE => {
            if let Some((id, last_y)) = *drag {
                if id == ev.dev_id {
                    let dy = ev.y - last_y;
                    let lines = dy / area.ch as i32;
                    if lines != 0 {
                        // Drag down => view earlier history (positive Delta).
                        term.scroll_display(Scroll::Delta(lines));
                        *drag = Some((id, last_y + lines * area.ch as i32));
                        *activity = true;
                    }
                }
            }
        }
        qtfb::INPUT_TOUCH_RELEASE | qtfb::INPUT_PEN_RELEASE => {
            if drag.map(|(id, _)| id) == Some(ev.dev_id) {
                *drag = None;
            }
            let osk_events = kbd.release(ev.dev_id, canvas, font);
            process_osk_events(osk_events, client, term, pty, dirty, activity)?;
        }
        _ => {}
    }
    Ok(())
}

fn process_osk_events(
    events: Vec<osk::OskEvent>,
    client: &mut qtfb::QtfbClient,
    term: &mut Term<Listener>,
    pty: &mut tty::Pty,
    dirty: &mut DirtyRegion,
    activity: &mut bool,
) -> std::io::Result<()> {
    for oev in events {
        match oev {
            osk::OskEvent::Send(action, ctrl, alt) => {
                let bytes = keys::encode(action, ctrl, alt, *term.mode());
                write_pty(pty, &bytes)?;
                if term.grid().display_offset() != 0 {
                    term.scroll_display(Scroll::Bottom);
                    *activity = true;
                }
            }
            osk::OskEvent::FullRefresh => {
                let _ = client.request_full_refresh();
            }
            osk::OskEvent::Redraw(rects) => {
                for (x, y, w, h) in rects {
                    dirty.add(x, y, w, h);
                }
            }
        }
    }
    Ok(())
}

fn write_pty(pty: &mut tty::Pty, bytes: &[u8]) -> std::io::Result<()> {
    let mut written = 0;
    while written < bytes.len() {
        match pty.writer().write(&bytes[written..]) {
            Ok(n) => written += n,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Set PAPERTERM_TEST_DUMP to a directory to save each screen as raw RGB565.
    fn dump(canvas: &Canvas, name: &str) {
        if let Ok(dir) = std::env::var("PAPERTERM_TEST_DUMP") {
            std::fs::write(format!("{dir}/{name}-{}x{}.rgb565", canvas.w, canvas.h), &canvas.px).unwrap();
        }
    }

    #[test]
    fn kbd_key_hides_and_bar_shows_keyboard() {
        let font = font::Psf2Font::parse(FONT_32X64).unwrap();
        for (w, h) in [(SCREEN_W, SCREEN_H), (SCREEN_H, SCREEN_W)] {
            let (corner_x, corner_y) = (w as i32 - 10, h as i32 - 10);
            let mut canvas = Canvas::new(w, h);
            let (shown, mut kbd) = layout(w, h, &font, false);
            kbd.draw_all(&mut canvas, &font);
            dump(&canvas, "shown");

            // An ordinary key types and does not toggle.
            assert!(!kbd.press(0, 10, corner_y, &mut canvas, &font).is_empty());
            kbd.release(0, &mut canvas, &font);
            assert!(!kbd.toggle_requested);
            // The bottom-right `kbd` key asks to hide and sends nothing.
            assert!(kbd.press(0, corner_x, corner_y, &mut canvas, &font).is_empty());
            assert!(kbd.toggle_requested);

            // Hidden: the terminal gains rows and only the bar is left.
            let mut canvas = Canvas::new(w, h);
            let (hidden, mut bar) = layout(w, h, &font, true);
            bar.draw_all(&mut canvas, &font);
            dump(&canvas, "hidden");
            assert!(hidden.rows > shown.rows && hidden.cols == shown.cols);
            assert_eq!((bar.y0, bar.height), (h - OSK_BAR_H, OSK_BAR_H));
            // Lifting the finger that hid the keyboard does nothing...
            assert!(bar.release(0, &mut canvas, &font).is_empty());
            assert!(!bar.toggle_requested);
            // ...and a tap anywhere on the bar asks to show it again.
            assert!(bar.press(1, 10, corner_y, &mut canvas, &font).is_empty());
            assert!(bar.toggle_requested);
        }
    }
}
