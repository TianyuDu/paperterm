//! Physical keyboards (the Type Folio, and any other the kernel presents as
//! one), read straight from evdev.
//!
//! AppLoad does forward xochitl's key events (INPUT_BTN_*), but only as Qt
//! key codes after xochitl's own keymap and shortcuts: on the Type Folio the
//! press of Esc and of the two keys right of P never arrives, nor do most
//! combinations with the key xochitl uses for its shortcuts. So the keys are
//! read from the device, and AppLoad's events serve one purpose: they only
//! arrive while our window has the keyboard focus, which makes each one proof
//! that what is being typed is meant for us (see `Gate`).

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use polling::{Event as PollEvent, PollMode, Poller};

use crate::keys::KeyAction;

/// A key press for the terminal: the key, and whether Ctrl and Alt are held.
pub type Press = (KeyAction, bool, bool);

/// The poller key shared by every input device.
pub const POLL_KEY: usize = 3;

// Linux input event codes (linux/input-event-codes.h).
const EV_KEY: u16 = 0x01;
const EV_REL: u16 = 0x02;
const EV_ABS: u16 = 0x03;
const EV_SW: u16 = 0x05;
const EV_LED: u16 = 0x11;
const LED_CAPSL: u16 = 0x01;

const KEY_ESC: u16 = 1;
const KEY_BACKSPACE: u16 = 14;
const KEY_TAB: u16 = 15;
const KEY_Q: u16 = 16;
const KEY_ENTER: u16 = 28;
const KEY_LEFTCTRL: u16 = 29;
const KEY_A: u16 = 30;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_Z: u16 = 44;
const KEY_RIGHTSHIFT: u16 = 54;
const KEY_LEFTALT: u16 = 56;
const KEY_SPACE: u16 = 57;
const KEY_CAPSLOCK: u16 = 58;
const KEY_KPENTER: u16 = 96;
const KEY_RIGHTCTRL: u16 = 97;
const KEY_RIGHTALT: u16 = 100;
const KEY_HOME: u16 = 102;
const KEY_UP: u16 = 103;
const KEY_PAGEUP: u16 = 104;
const KEY_LEFT: u16 = 105;
const KEY_RIGHT: u16 = 106;
const KEY_END: u16 = 107;
const KEY_DOWN: u16 = 108;
const KEY_PAGEDOWN: u16 = 109;
const KEY_DELETE: u16 = 111;

/// How long a key typed before the proof of focus is still worth sending.
const FRESH: Duration = Duration::from_millis(1000);
/// After a touch, AppLoad may still deliver key events from before it.
const SETTLE: Duration = Duration::from_millis(300);
/// Without a key for this long, the focus has to be proven again.
const IDLE: Duration = Duration::from_secs(10);
/// How often to look for keyboards that were attached or paired.
const RESCAN: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Mods {
    shift: bool,
    ctrl: bool,
    alt: bool,
    /// Right Alt (AltGr), which picks the symbols the keys do not have.
    sym: bool,
    caps: bool,
}

/// The US layout, by key code from KEY_1 (2) to KEY_SLASH (53): what each key
/// types alone, and with Shift.
const PLAIN: &[u8; 52] = b"1234567890-=\0\0qwertyuiop[]\0\0asdfghjkl;'`\0\\zxcvbnm,./";
const SHIFTED: &[u8; 52] = b"!@#$%^&*()_+\0\0QWERTYUIOP{}\0\0ASDFGHJKL:\"~\0|ZXCVBNM<>?";

fn translate(code: u16, mods: Mods) -> Option<Press> {
    use KeyAction::*;
    let action = match code {
        // The Type Folio has no key for ` and ~, so Esc doubles for it, as
        // on other small keyboards.
        KEY_ESC if mods.shift => Char('~'),
        KEY_ESC if mods.sym => Char('`'),
        KEY_ESC => Esc,
        KEY_ENTER | KEY_KPENTER => Enter,
        KEY_TAB if mods.shift => BackTab,
        KEY_TAB => Tab,
        // Nor has it Delete, Home, End or page keys.
        KEY_BACKSPACE if mods.shift => Delete,
        KEY_BACKSPACE => Backspace,
        KEY_DELETE => Delete,
        KEY_UP if mods.sym => PgUp,
        KEY_DOWN if mods.sym => PgDn,
        KEY_LEFT if mods.sym => Home,
        KEY_RIGHT if mods.sym => End,
        KEY_UP => Up,
        KEY_DOWN => Down,
        KEY_LEFT => Left,
        KEY_RIGHT => Right,
        KEY_HOME => Home,
        KEY_END => End,
        KEY_PAGEUP => PgUp,
        KEY_PAGEDOWN => PgDn,
        KEY_SPACE => Char(' '),
        2..=53 => {
            let i = code as usize - 2;
            let letter = PLAIN[i].is_ascii_lowercase();
            let shifted = if letter { mods.shift != mods.caps } else { mods.shift };
            match if shifted { SHIFTED[i] } else { PLAIN[i] } {
                0 => return None,
                c => Char(c as char),
            }
        }
        _ => return None,
    };
    Some((action, mods.ctrl, mods.alt))
}

fn is_modifier(code: u16) -> bool {
    matches!(
        code,
        KEY_LEFTSHIFT | KEY_RIGHTSHIFT | KEY_LEFTCTRL | KEY_RIGHTCTRL | KEY_LEFTALT | KEY_RIGHTALT
    )
}

/// Decides which key presses are ours.
///
/// The keyboard is shared with xochitl, and nothing tells us whether our
/// window is the one being typed into. What we do know: AppLoad forwards a
/// key event only to the focused window, and the focus can only leave it by
/// something other than a key (a touch, the pen, the power button, sleep).
/// So a press is held back until AppLoad forwards some key event, which
/// proves the focus. From then on presses pass at once, and the keyboards
/// are grabbed so that xochitl stops acting on them too, until anything that
/// could have moved the focus happens; then the proof is needed again.
#[derive(Default)]
pub struct Gate {
    /// The keys held down, on all keyboards together.
    down: Vec<u16>,
    /// Caps Lock: ours to keep, switched by every press of the key. The
    /// keyboard's light cannot be trusted for it, because the kernel puts
    /// the light back to its own idea whenever a grab ends.
    caps: bool,
    proven: bool,
    /// Presses waiting for the proof, with when they were made.
    pending: Vec<(Instant, Press)>,
    last_key: Option<Instant>,
    disturbed: Option<Instant>,
}

impl Gate {
    /// A key event from a keyboard: `value` is 0 for release, 1 for press and
    /// 2 for auto-repeat. Returns the presses to send to the terminal now.
    pub fn key(&mut self, code: u16, value: i32, now: Instant) -> Vec<Press> {
        self.last_key = Some(now);
        match value {
            0 => self.down.retain(|&c| c != code),
            1 if !self.down.contains(&code) => self.down.push(code),
            _ => {}
        }
        if code == KEY_CAPSLOCK && value == 1 {
            self.caps = !self.caps;
        }
        if value == 0 || is_modifier(code) {
            return Vec::new();
        }
        let held = |a: u16, b: u16| self.down.contains(&a) || self.down.contains(&b);
        let mods = Mods {
            shift: held(KEY_LEFTSHIFT, KEY_RIGHTSHIFT),
            ctrl: held(KEY_LEFTCTRL, KEY_RIGHTCTRL),
            alt: held(KEY_LEFTALT, KEY_LEFTALT),
            sym: held(KEY_RIGHTALT, KEY_RIGHTALT),
            caps: self.caps,
        };
        let Some(press) = translate(code, mods) else {
            return Vec::new();
        };
        if self.proven {
            return vec![press];
        }
        self.pending.retain(|&(at, _)| now.duration_since(at) <= FRESH);
        self.pending.push((now, press));
        Vec::new()
    }

    /// AppLoad forwarded a key event, so our window has the focus. Returns
    /// the presses that were waiting for this.
    pub fn proof(&mut self, now: Instant) -> Vec<Press> {
        if self.disturbed.is_some_and(|at| now.duration_since(at) < SETTLE) {
            return Vec::new();
        }
        self.proven = true;
        let fresh = |&(at, _): &(Instant, Press)| now.duration_since(at) <= FRESH;
        let presses = self.pending.iter().filter(|p| fresh(p)).map(|&(_, press)| press).collect();
        self.pending.clear();
        presses
    }

    /// Something happened that may have moved the focus elsewhere.
    pub fn disturb(&mut self, now: Instant) {
        self.proven = false;
        self.disturbed = Some(now);
    }

    /// A keyboard went away: its keys are no longer held.
    pub fn release_all(&mut self) {
        self.down.clear();
    }

    /// Called regularly: the proof lapses when nothing has been typed for a
    /// while, which also lets xochitl see a key now and then (it would
    /// otherwise put a tablet to sleep that is only being typed on).
    pub fn tick(&mut self, now: Instant) {
        if self.last_key.is_some_and(|at| now.duration_since(at) >= IDLE) {
            self.proven = false;
        }
    }

    pub fn proven(&self) -> bool {
        self.proven
    }

    pub fn caps_lock(&self) -> bool {
        self.caps
    }

    /// Taking the keyboard while a key is down would leave xochitl waiting
    /// for a release it never sees.
    pub fn may_grab(&self) -> bool {
        self.proven && self.down.is_empty()
    }
}

const fn ioc(dir: u64, nr: u64, size: u64) -> u64 {
    (dir << 30) | (size << 16) | ((b'E' as u64) << 8) | nr
}
const IOC_WRITE: u64 = 1;
const IOC_READ: u64 = 2;
const EVIOCGRAB: u64 = ioc(IOC_WRITE, 0x90, 4);
const EVIOCGNAME: u64 = ioc(IOC_READ, 0x06, 16);
const EVIOCGLED: u64 = ioc(IOC_READ, 0x19, 16);
const fn eviocgbit(ev: u16, len: u64) -> u64 {
    ioc(IOC_READ, 0x20 + ev as u64, len)
}

/// `struct input_event` on a 64-bit kernel: a 16-byte time, then type and
/// code (u16 each) and value (i32).
const EVENT_SIZE: usize = 24;

struct Device {
    path: PathBuf,
    file: File,
    /// A keyboard to type on, as opposed to the touchscreen, pen and buttons.
    keyboard: bool,
    /// The Type Folio, whose key between Ctrl and Alt reports itself as End.
    folio: bool,
    /// Whether it has a Caps Lock light.
    caps_led: bool,
    grabbed: bool,
}

impl Device {
    fn open(path: PathBuf) -> Option<Self> {
        let open = |write| OpenOptions::new().read(true).write(write).custom_flags(libc::O_NONBLOCK).open(&path);
        let file = open(false).ok()?;
        let mut device = Device {
            path: path.clone(),
            file,
            keyboard: false,
            folio: false,
            caps_led: false,
            grabbed: false,
        };
        device.folio = device.bits(EVIOCGNAME).is_some_and(|name| name.starts_with(b"rM_Keyboard\0"));
        let keys = device.bits(eviocgbit(EV_KEY, 16));
        let has = |code: u16| keys.is_some_and(|k: [u8; 16]| k[code as usize / 8] >> (code % 8) & 1 == 1);
        device.keyboard = [KEY_Q, KEY_A, KEY_Z, KEY_SPACE, KEY_ENTER].into_iter().all(has);
        device.caps_led = device.keyboard
            && device.bits(eviocgbit(EV_LED, 16)).is_some_and(|l| l[0] >> LED_CAPSL & 1 == 1);
        // Only the Caps Lock light is ever written.
        if device.caps_led {
            if let Ok(file) = open(true) {
                device.file = file;
            }
        }
        Some(device)
    }

    fn bits(&self, request: u64) -> Option<[u8; 16]> {
        let mut bits = [0u8; 16];
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), request as _, bits.as_mut_ptr()) };
        (rc >= 0).then_some(bits)
    }

    /// While the keyboard is grabbed, nobody else sees Caps Lock, so the
    /// light is ours to keep right.
    fn show_caps_lock(&mut self, on: bool) {
        let lit = || self.bits(EVIOCGLED).map(|leds| leds[0] >> LED_CAPSL & 1 == 1);
        if self.grabbed && self.caps_led && lit() != Some(on) {
            let mut events = [0u8; EVENT_SIZE * 2];
            events[16..18].copy_from_slice(&EV_LED.to_ne_bytes());
            events[18..20].copy_from_slice(&LED_CAPSL.to_ne_bytes());
            events[20..24].copy_from_slice(&(on as i32).to_ne_bytes());
            let _ = (&self.file).write(&events); // the second event is a SYN_REPORT
        }
    }

    fn grab(&mut self, grab: bool) {
        if self.grabbed != grab {
            let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), EVIOCGRAB as _, grab as libc::c_int) };
            // If someone else holds it we simply keep sharing.
            self.grabbed = grab && rc == 0;
        }
    }
}

/// How keyboards are used, from PAPERTERM_KEYBOARD.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Grab the keyboards while typing here (the default).
    Grab,
    /// `shared`: never grab; xochitl acts on every key as well.
    Shared,
    /// `off`: leave physical keyboards alone.
    Off,
}

pub struct Keyboards {
    mode: Mode,
    devices: Vec<Device>,
    gate: Gate,
    scanned: Option<Instant>,
    /// How far the clock that runs during sleep is ahead of the one that does not.
    slept: Duration,
}

impl Keyboards {
    pub fn new(setting: Option<&str>) -> Self {
        let mode = match setting {
            Some("off") => Mode::Off,
            Some("shared") => Mode::Shared,
            _ => Mode::Grab,
        };
        Keyboards { mode, devices: Vec::new(), gate: Gate::default(), scanned: None, slept: slept() }
    }

    /// Open the input devices that have appeared since the last look.
    fn scan(&mut self, poller: &Poller) {
        let Ok(entries) = std::fs::read_dir("/dev/input") else { return };
        for path in entries.flatten().map(|e| e.path()) {
            let is_event = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("event"));
            if !is_event || self.devices.iter().any(|d| d.path == path) {
                continue;
            }
            let Some(device) = Device::open(path) else { continue };
            let added = unsafe { poller.add_with_mode(&device.file, PollEvent::readable(POLL_KEY), PollMode::Level) };
            if added.is_ok() {
                self.devices.push(device);
            }
        }
    }

    /// Read what the input devices have to say. Returns the presses to send
    /// to the terminal.
    pub fn read(&mut self, poller: &Poller, now: Instant) -> Vec<Press> {
        let mut presses = Vec::new();
        let mut gone = Vec::new();
        for (index, device) in self.devices.iter_mut().enumerate() {
            let mut buf = [0u8; EVENT_SIZE * 32];
            loop {
                let n = match (&device.file).read(&mut buf) {
                    Ok(n) if n >= EVENT_SIZE => n,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    // Detached or switched off.
                    _ => {
                        gone.push(index);
                        break;
                    }
                };
                for event in buf[..n].chunks_exact(EVENT_SIZE) {
                    let kind = u16::from_ne_bytes([event[16], event[17]]);
                    let code = u16::from_ne_bytes([event[18], event[19]]);
                    let value = i32::from_ne_bytes([event[20], event[21], event[22], event[23]]);
                    if !device.keyboard {
                        if matches!(kind, EV_KEY | EV_REL | EV_ABS | EV_SW) {
                            self.gate.disturb(now);
                        }
                    } else if kind == EV_KEY {
                        let code = if device.folio && code == KEY_END { KEY_LEFTALT } else { code };
                        presses.extend(self.gate.key(code, value, now));
                    }
                }
            }
        }
        for index in gone.into_iter().rev() {
            let device = self.devices.remove(index);
            let _ = poller.delete(&device.file);
            if device.keyboard {
                self.gate.release_all();
            }
        }
        self.grab();
        presses
    }

    /// AppLoad forwarded a key event (INPUT_BTN_*): see `Gate::proof`.
    pub fn proof(&mut self, now: Instant) -> Vec<Press> {
        let presses = self.gate.proof(now);
        self.grab();
        presses
    }

    /// Called on every turn of the main loop.
    pub fn tick(&mut self, poller: &Poller, now: Instant) {
        if self.mode == Mode::Off {
            return;
        }
        if self.scanned.is_none_or(|at| now.duration_since(at) >= RESCAN) {
            self.scanned = Some(now);
            self.scan(poller);
        }
        // Waking up can put a lock screen in front of us.
        let slept = slept();
        if slept > self.slept + Duration::from_millis(500) {
            self.gate.disturb(now);
        }
        self.slept = slept;
        self.gate.tick(now);
        self.grab();
    }

    /// Hold the keyboards while the focus is proven, and only then.
    fn grab(&mut self) {
        let (proven, may_grab) = (self.gate.proven(), self.gate.may_grab());
        for device in self.devices.iter_mut().filter(|d| d.keyboard) {
            if !proven {
                device.grab(false);
            } else if may_grab && self.mode == Mode::Grab {
                device.grab(true);
            }
            device.show_caps_lock(self.gate.caps_lock());
        }
    }

    /// Whether a keyboard to type on is attached right now.
    pub fn attached(setting: Option<&str>) -> bool {
        let Ok(entries) = std::fs::read_dir("/dev/input") else { return false };
        setting != Some("off")
            && entries.flatten().any(|e| Device::open(e.path()).is_some_and(|device| device.keyboard))
    }
}

/// The time spent asleep since boot.
fn slept() -> Duration {
    #[cfg(target_os = "linux")]
    {
        let clock = |id| {
            let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            unsafe { libc::clock_gettime(id, &mut ts) };
            Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
        };
        clock(libc::CLOCK_BOOTTIME).saturating_sub(clock(libc::CLOCK_MONOTONIC))
    }
    #[cfg(not(target_os = "linux"))]
    Duration::ZERO
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyAction::*;

    const KEY_C: u16 = 46;
    const KEY_6: u16 = 7;
    const KEY_LEFTBRACE: u16 = 26;

    fn typed(code: u16, mods: Mods) -> Option<KeyAction> {
        translate(code, mods).map(|(action, _, _)| action)
    }

    #[test]
    fn keys_follow_the_us_layout() {
        let plain = Mods::default();
        let shift = Mods { shift: true, ..plain };
        let caps = Mods { caps: true, ..plain };
        assert_eq!(typed(KEY_A, plain), Some(Char('a')));
        assert_eq!(typed(KEY_A, shift), Some(Char('A')));
        assert_eq!(typed(KEY_A, caps), Some(Char('A')));
        assert_eq!(typed(KEY_A, Mods { shift: true, ..caps }), Some(Char('a')));
        // Caps Lock leaves digits and punctuation alone.
        assert_eq!(typed(KEY_6, caps), Some(Char('6')));
        assert_eq!(typed(KEY_6, shift), Some(Char('^')));
        assert_eq!(typed(KEY_LEFTBRACE, plain), Some(Char('[')));
        assert_eq!(typed(KEY_LEFTBRACE, shift), Some(Char('{')));
        assert_eq!(typed(53, shift), Some(Char('?')));
        assert_eq!(typed(43, shift), Some(Char('|')));
        assert_eq!(typed(41, plain), Some(Char('`')));
        assert_eq!(typed(KEY_TAB, shift), Some(BackTab));
        assert_eq!(typed(KEY_BACKSPACE, shift), Some(Delete));
        assert_eq!(typed(KEY_UP, Mods { sym: true, ..plain }), Some(PgUp));
        assert_eq!(typed(KEY_ESC, plain), Some(Esc));
        assert_eq!(typed(KEY_ESC, shift), Some(Char('~')));
        assert_eq!(typed(KEY_ESC, Mods { sym: true, ..plain }), Some(Char('`')));
        assert_eq!(typed(KEY_LEFTSHIFT, plain), None);
        // Ctrl and Alt are passed on, not applied here.
        assert_eq!(translate(KEY_C, Mods { ctrl: true, ..plain }), Some((Char('c'), true, false)));
    }

    #[test]
    fn keys_wait_for_proof_that_we_have_the_focus() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut gate = Gate::default();

        // Typed with no proof yet: held back, and the keyboard is left alone.
        assert!(gate.key(KEY_A, 1, ms(0)).is_empty());
        assert!(!gate.may_grab());
        // AppLoad forwards the key, so it was for us.
        assert_eq!(gate.proof(ms(5)), [(Char('a'), false, false)]);
        // Not grabbed while a key is down...
        assert!(gate.proven() && !gate.may_grab());
        assert!(gate.key(KEY_A, 0, ms(60)).is_empty());
        // ...then it is, and keys pass at once, with their modifiers.
        assert!(gate.may_grab());
        gate.key(KEY_LEFTCTRL, 1, ms(100));
        assert_eq!(gate.key(KEY_C, 1, ms(150)), [(Char('c'), true, false)]);
        assert_eq!(gate.key(KEY_C, 2, ms(550)), [(Char('c'), true, false)]);
        gate.key(KEY_C, 0, ms(600));
        gate.key(KEY_LEFTCTRL, 0, ms(610));

        // A touch may have moved the focus: prove it again.
        gate.disturb(ms(1000));
        assert!(!gate.proven() && !gate.may_grab());
        // A key event AppLoad was still delivering does not count.
        assert!(gate.proof(ms(1100)).is_empty());
        assert!(!gate.proven());
        // Typing into a notebook: no proof ever comes, nothing reaches us.
        assert!(gate.key(KEY_A, 1, ms(3000)).is_empty());
        gate.key(KEY_A, 0, ms(3050));
        // Back in the terminal much later, the old press is not replayed.
        assert!(gate.key(KEY_ESC, 1, ms(9000)).is_empty());
        gate.key(KEY_ESC, 0, ms(9080));
        // (xochitl forwards only the release of Esc.)
        assert_eq!(gate.proof(ms(9085)), [(Esc, false, false)]);
        assert!(gate.may_grab());

        // Caps Lock is switched by its key, whoever else was listening.
        gate.key(KEY_CAPSLOCK, 1, ms(9200));
        gate.key(KEY_CAPSLOCK, 0, ms(9250));
        assert_eq!(gate.key(KEY_A, 1, ms(9300)), [(Char('A'), false, false)]);
        gate.key(KEY_LEFTSHIFT, 1, ms(9400));
        assert_eq!(gate.key(KEY_A, 2, ms(9700)), [(Char('a'), false, false)]);
        gate.key(KEY_LEFTSHIFT, 0, ms(9750));
        gate.key(KEY_A, 0, ms(9760));
        gate.disturb(ms(9800));
        gate.key(KEY_CAPSLOCK, 1, ms(10_000));
        gate.key(KEY_CAPSLOCK, 0, ms(10_050));
        assert!(!gate.caps_lock());
        assert_eq!(gate.proof(ms(10_200)), []);

        // Left alone for a while, the proof lapses.
        gate.tick(ms(15_000));
        assert!(gate.proven());
        gate.tick(ms(10_050 + 10_000));
        assert!(!gate.proven());
    }
}
