//! paperterm — terminal emulator for the reMarkable Paper Pro.
//! alacritty_terminal core + native qtfb client + PSF2 renderer + on-screen keyboard.

mod font;
mod hwkbd;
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
use std::time::{Duration, Instant};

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
/// Height of the bar left when the keyboard is hidden.
const OSK_BAR_H: usize = 96;

const FONT_12X24: &[u8] = include_bytes!("../fonts/spleen-12x24.psfu");
const FONT_16X32: &[u8] = include_bytes!("../fonts/spleen-16x32.psfu");
const FONT_32X64: &[u8] = include_bytes!("../fonts/spleen-32x64.psfu");

/// The font sizes, smallest to largest, as (font, scale as a fraction):
/// JetBrains Mono Medium, rasterized in black and white for each cell size by
/// tools/ttf2psf.py. PAPERTERM_FONT picks the size to start with; the bar's
/// keys step through them.
const FONTS: [(&[u8], (usize, usize)); 5] = [
    (include_bytes!("../fonts/jetbrains-mono-12x24.psfu"), (1, 1)),
    (include_bytes!("../fonts/jetbrains-mono-16x32.psfu"), (1, 1)),
    (include_bytes!("../fonts/jetbrains-mono-20x40.psfu"), (1, 1)),
    (include_bytes!("../fonts/jetbrains-mono-24x48.psfu"), (1, 1)),
    (include_bytes!("../fonts/jetbrains-mono-32x64.psfu"), (1, 1)),
];

/// What PAPERTERM_FONT and the saved settings call the sizes in `FONTS`.
const FONT_NAMES: [&str; 5] = ["12x24", "16x32", "20x40", "24x48", "32x64"];

/// The same sizes in Spleen, for PAPERTERM_TYPEFACE=spleen. Spleen has nothing
/// between 16x32 and 32x64, so 20x40 is its 16x32 stretched by 5/4 and 24x48
/// its 12x24 with every pixel doubled.
const SPLEEN_FONTS: [(&[u8], (usize, usize)); 5] = [
    (FONT_12X24, (1, 1)),
    (FONT_16X32, (1, 1)),
    (FONT_16X32, (5, 4)),
    (FONT_12X24, (2, 1)),
    (FONT_32X64, (1, 1)),
];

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

/// What the keys on the bar (and `kbd`) change while PaperTerm runs.
#[derive(Clone, Copy)]
struct Settings {
    /// Index into `FONTS`.
    font: usize,
    kbd_hidden: bool,
    dark: bool,
}

impl Settings {
    /// The settings to start with: the font size and dark mode last used
    /// (`saved`, as `to_saved` wrote them), else PAPERTERM_FONT's size, else 24x48.
    fn initial(saved: Option<&str>, env_font: Option<&str>) -> Self {
        let mut saved = saved.unwrap_or_default().split_whitespace();
        let size = |name: Option<&str>| FONT_NAMES.iter().position(|n| Some(*n) == name);
        let font = size(saved.next()).or(size(env_font)).unwrap_or(3);
        Settings { font, kbd_hidden: false, dark: saved.next() == Some("dark") }
    }

    fn to_saved(self) -> String {
        format!("{} {}\n", FONT_NAMES[self.font], if self.dark { "dark" } else { "light" })
    }

    /// Remember the font size and dark mode for the next run, if we can.
    fn save(self) {
        if let Some(file) = state_file() {
            let _ = std::fs::create_dir_all(file.with_file_name(""))
                .and_then(|_| std::fs::write(file, self.to_saved()));
        }
    }
}

/// Where the font size and dark mode are kept between runs.
fn state_file() -> Option<std::path::PathBuf> {
    Some(std::path::Path::new(&std::env::var_os("HOME")?).join(".config/paperterm/state"))
}

/// Lay out a `w` x `h` screen: terminal on top, OSK band (or, with the
/// keyboard hidden, just its bar) at the bottom.
fn layout(
    w: usize,
    h: usize,
    s: Settings,
) -> std::io::Result<(font::Psf2Font, TermArea, osk::Osk)> {
    let spleen = std::env::var("PAPERTERM_TYPEFACE").as_deref() == Ok("spleen");
    let (data, scale) = if spleen { SPLEEN_FONTS } else { FONTS }[s.font];
    let font = font::Psf2Font::parse(data, scale).map_err(std::io::Error::other)?;
    let osk_h = if s.kbd_hidden { OSK_BAR_H } else { OSK_H };
    let term_h = h - osk_h;
    let area = TermArea {
        cols: w / font.width,
        rows: term_h / font.height,
        cw: font.width,
        ch: font.height,
        x0: (w % font.width) / 2,
        y0: 0,
    };
    let kbd = if s.kbd_hidden {
        osk::Osk::bar(w, term_h, osk_h, s.font > 0, s.font + 1 < FONTS.len(), s.dark)
    } else {
        osk::Osk::new(w, term_h, osk_h)
    };
    Ok((font, area, kbd))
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

    let saved = state_file().and_then(|file| std::fs::read_to_string(file).ok());
    let env_font = std::env::var("PAPERTERM_FONT").ok();
    let mut settings = Settings::initial(saved.as_deref(), env_font.as_deref());
    // With a keyboard attached, start with the on-screen one out of the way.
    let keyboard_setting = std::env::var("PAPERTERM_KEYBOARD").ok();
    settings.kbd_hidden = hwkbd::Keyboards::attached(keyboard_setting.as_deref());

    // Fixed landscape asks the server for a 2160x1620 framebuffer. Otherwise
    // we take the native portrait one and follow the rotation it reports.
    let landscape = std::env::var("PAPERTERM_ORIENTATION").as_deref() == Ok("landscape");
    let (fb_w, fb_h) = if landscape { (SCREEN_H, SCREEN_W) } else { (SCREEN_W, SCREEN_H) };

    // ---- qtfb ----
    let mut client =
        qtfb::QtfbClient::connect(key, qtfb::FBFMT_RMPP_RGB565, fb_w, fb_h, 2, landscape)?;
    // Start out the way the tablet is turned: with it on its side (as in the
    // Type Folio) the first frame, and the shell's first prompt, are already
    // in landscape.
    client.wait_for_rotation(Duration::from_millis(300))?;
    let (w, h) = client.logical_size();
    let mut canvas = Canvas::new(w, h, settings.dark);
    let (mut font, mut area, mut kbd) = layout(w, h, settings)?;
    eprintln!(
        "paperterm: starting, {}x{} cells, font {}x{}, key {}",
        area.cols, area.rows, font.width, font.height, key
    );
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

    // Physical keyboards: key 3 = every input device (see hwkbd.rs).
    let mut keyboards = hwkbd::Keyboards::new(keyboard_setting.as_deref());

    let sigterm = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&sigterm))?;
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&sigterm))?;

    // PAPERTERM_COLORS=exact draws the colours programs ask for; the default
    // is black and white only, which is all the panel shows well at this speed.
    let exact_colors = std::env::var("PAPERTERM_COLORS").as_deref() == Ok("exact");
    let mut palette = palette::Palette::new(settings.dark, exact_colors);

    // Initial paint: white screen, keyboard, full update.
    kbd.draw_all(&mut canvas, &font);
    client.blit(&canvas, 0, 0, w, h);
    client.update_all()?;

    let mut events = Events::with_capacity(NonZeroUsize::new(32).unwrap());
    let mut buf = [0u8; 65536];
    let mut activity = true; // force first render
    let mut repaint = false; // redraw every terminal line, not just damaged ones
    let mut dirty = DirtyRegion::default();
    // Show the whole first frame once more, along with the terminal's first
    // lines. AppLoad forgets a full update when a partial one reaches it
    // before the next frame is drawn (QQuickPaintedItem::update), and the two
    // wait out the stall above together, so the keyboard would stay blank.
    dirty.add(0, 0, w, h);
    // Touch-drag scrolling state on the terminal area.
    let mut drag: Option<(i32, i32)> = None; // (dev_id, last_y)
    let mut rotation = client.rotation;

    'main: loop {
        if sigterm.load(Ordering::Relaxed) {
            break 'main;
        }

        events.clear();
        poller.wait(&mut events, Some(Duration::from_millis(300)))?;
        let now = Instant::now();
        keyboards.tick(&poller, now);
        let mut typed = Vec::new();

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
                        if matches!(iev.input_type, qtfb::INPUT_BTN_PRESS | qtfb::INPUT_BTN_RELEASE) {
                            typed.extend(keyboards.proof(now));
                            continue;
                        }
                        handle_input(
                            iev, &mut kbd, &mut client, &mut canvas, &mut term, &mut pty, &font,
                            &area, &mut dirty, &mut drag, &mut activity,
                        )?;
                    }
                    // The window was rotated, or a key asked to show/hide the
                    // keyboard, change the font size or switch dark mode:
                    // lay the screen out again if anything but a half turn
                    // changed, and repaint everything.
                    let request = kbd.request.take();
                    if client.rotation != rotation || request.is_some() {
                        rotation = client.rotation;
                        match request {
                            Some(osk::Request::ToggleKbd) => settings.kbd_hidden = !settings.kbd_hidden,
                            Some(osk::Request::FontStep(step)) => {
                                let font = settings.font.saturating_add_signed(step);
                                settings.font = font.min(FONTS.len() - 1);
                            }
                            Some(osk::Request::ToggleDark) => settings.dark = !settings.dark,
                            None => {}
                        }
                        if !matches!(request, None | Some(osk::Request::ToggleKbd)) {
                            settings.save();
                        }
                        let (w, h) = client.logical_size();
                        if (w, h) != (canvas.w, canvas.h) || request.is_some() {
                            canvas = Canvas::new(w, h, settings.dark);
                            palette = palette::Palette::new(settings.dark, exact_colors);
                            (font, area, kbd) = layout(w, h, settings)?;
                            term.resize(GridSize { cols: area.cols, lines: area.rows });
                            pty.on_resize(window_size(&area));
                            kbd.draw_all(&mut canvas, &font);
                            drag = None;
                            activity = true;
                            repaint = true;
                        }
                        dirty.add(0, 0, w, h);
                    }
                }
                hwkbd::POLL_KEY => typed.extend(keyboards.read(&poller, now)),
                _ => {}
            }
        }
        for (action, ctrl, alt) in typed {
            send_key(action, ctrl, alt, &mut term, &mut pty, &mut activity)?;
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
                TermDamage::Partial(it) if !repaint => Some(it.collect()),
                _ => None,
            };
            term.reset_damage();
            repaint = false;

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
                send_key(action, ctrl, alt, term, pty, activity)?;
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
            osk::OskEvent::Send(action, ctrl, alt) => send_key(action, ctrl, alt, term, pty, activity)?,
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

/// Type a key into the terminal, and come back from the scrollback to see it.
fn send_key(
    action: keys::KeyAction,
    ctrl: bool,
    alt: bool,
    term: &mut Term<Listener>,
    pty: &mut tty::Pty,
    activity: &mut bool,
) -> std::io::Result<()> {
    write_pty(pty, &keys::encode(action, ctrl, alt, *term.mode()))?;
    if term.grid().display_offset() != 0 {
        term.scroll_display(Scroll::Bottom);
        *activity = true;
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
    use alacritty_terminal::term::color::Colors;
    use alacritty_terminal::vte::ansi::{Color, NamedColor};

    /// Set PAPERTERM_TEST_DUMP to a directory to save each screen as raw RGB565.
    fn dump(canvas: &Canvas, name: &str) {
        if let Ok(dir) = std::env::var("PAPERTERM_TEST_DUMP") {
            std::fs::write(format!("{dir}/{name}-{}x{}.rgb565", canvas.w, canvas.h), &canvas.px).unwrap();
        }
    }

    /// Units in the keyboard's bottom row, which the bar lines up with.
    const BOTTOM_ROW_UNITS: f32 = 16.2;

    /// A point just inside the bar key that starts `units` from the left.
    fn bar_key_x(w: usize, units: f32) -> i32 {
        (w as f32 * units / BOTTOM_ROW_UNITS) as i32 + 10
    }

    #[test]
    fn kbd_key_hides_and_bar_shows_keyboard() {
        for (w, h) in [(SCREEN_W, SCREEN_H), (SCREEN_H, SCREEN_W)] {
            let (corner_x, corner_y) = (w as i32 - 10, h as i32 - 10);
            let mut s = Settings { font: 4, kbd_hidden: false, dark: false };
            let mut canvas = Canvas::new(w, h, s.dark);
            let (font, shown, mut kbd) = layout(w, h, s).unwrap();
            kbd.draw_all(&mut canvas, &font);
            dump(&canvas, "shown");

            // An ordinary key types and does not toggle.
            assert!(!kbd.press(0, 10, corner_y, &mut canvas, &font).is_empty());
            kbd.release(0, &mut canvas, &font);
            assert_eq!(kbd.request, None);
            // The bottom-right `kbd` key asks to hide and sends nothing.
            assert!(kbd.press(0, corner_x, corner_y, &mut canvas, &font).is_empty());
            assert_eq!(kbd.request, Some(osk::Request::ToggleKbd));

            // Hidden: the terminal gains rows and only the bar is left.
            s.kbd_hidden = true;
            let mut canvas = Canvas::new(w, h, s.dark);
            let (font, hidden, mut bar) = layout(w, h, s).unwrap();
            bar.draw_all(&mut canvas, &font);
            dump(&canvas, "hidden");
            assert!(hidden.rows > shown.rows && hidden.cols == shown.cols);
            assert_eq!((bar.y0, bar.height), (h - OSK_BAR_H, OSK_BAR_H));
            // Lifting the finger that hid the keyboard does nothing...
            assert!(bar.release(0, &mut canvas, &font).is_empty());
            assert_eq!(bar.request, None);
            // ...and a tap in the same place asks to show it again.
            assert!(bar.press(1, corner_x, corner_y, &mut canvas, &font).is_empty());
            assert_eq!(bar.request, Some(osk::Request::ToggleKbd));
            // `rfsh` is where it was, left of the arrow keys.
            bar.request = None;
            let rfsh_x = bar_key_x(w, 10.2);
            let refreshes = |events: Vec<osk::OskEvent>| {
                events.iter().any(|e| matches!(e, osk::OskEvent::FullRefresh))
            };
            kbd.request = None;
            assert!(refreshes(bar.press(2, rfsh_x, corner_y, &mut canvas, &font)));
            assert!(refreshes(kbd.press(2, rfsh_x, corner_y, &mut canvas, &font)));
            // So are `pgup` and `pgdn`.
            let pages = |events: Vec<osk::OskEvent>, key| {
                events.iter().any(|e| matches!(e, osk::OskEvent::Send(k, ..) if *k == key))
            };
            for (units, key) in [(7.8, keys::KeyAction::PgUp), (9.0, keys::KeyAction::PgDn)] {
                assert!(pages(bar.press(2, bar_key_x(w, units), corner_y, &mut canvas, &font), key));
                assert!(pages(kbd.press(2, bar_key_x(w, units), corner_y, &mut canvas, &font), key));
                bar.release(2, &mut canvas, &font);
                kbd.release(2, &mut canvas, &font);
            }
            // On the bar the arrow keys' place is blank.
            assert!(bar.press(3, bar_key_x(w, 12.6), corner_y, &mut canvas, &font).is_empty());
            assert_eq!(bar.request, None);
        }
    }

    #[test]
    fn font_size_and_dark_mode_are_remembered() {
        let start = |saved, env| {
            let s = Settings::initial(saved, env);
            (FONT_NAMES[s.font], s.dark, s.kbd_hidden)
        };
        // Nothing saved: PAPERTERM_FONT's size, or 24x48, in light mode.
        assert_eq!(start(None, None), ("24x48", false, false));
        assert_eq!(start(None, Some("32x64")), ("32x64", false, false));
        assert_eq!(start(Some("nonsense"), Some("9x9")), ("24x48", false, false));
        // What was saved wins over PAPERTERM_FONT.
        let last = Settings { font: 3, kbd_hidden: true, dark: true }.to_saved();
        assert_eq!(start(Some(&last), Some("32x64")), ("24x48", true, false));
        assert_eq!(FONT_NAMES.len(), FONTS.len());
    }

    #[test]
    fn up_arrow_is_right_above_down_arrow() {
        for (w, h) in [(SCREEN_W, SCREEN_H), (SCREEN_H, SCREEN_W)] {
            let s = Settings { font: 1, kbd_hidden: false, dark: false };
            let (font, _, mut kbd) = layout(w, h, s).unwrap();
            let mut canvas = Canvas::new(w, h, s.dark);
            let row_h = (OSK_H / 5) as i32;
            // `v` and `^` cover exactly the same columns: tapping either
            // edge of one, a row apart, gives down and up; a pixel outside, neither.
            let mut arrow_at = |x: i32, y: i32| {
                let sent = kbd.press(0, x, y, &mut canvas, &font);
                kbd.release(0, &mut canvas, &font);
                sent.iter().find_map(|e| match e {
                    osk::OskEvent::Send(keys::KeyAction::Up, ..) => Some("up"),
                    osk::OskEvent::Send(keys::KeyAction::Down, ..) => Some("down"),
                    _ => None,
                })
            };
            let left = (w as f32 * 12.6 / BOTTOM_ROW_UNITS).round() as i32;
            let right = (w as f32 * 13.8 / BOTTOM_ROW_UNITS).round() as i32;
            for (x, on_arrow) in [(left - 1, false), (left, true), (right - 1, true), (right, false)] {
                assert_eq!(arrow_at(x, h as i32 - 10), on_arrow.then_some("down"), "v at {x}");
                assert_eq!(arrow_at(x, h as i32 - 10 - row_h), on_arrow.then_some("up"), "^ at {x}");
            }
        }
    }

    #[test]
    fn bar_keys_step_the_font_size() {
        let (w, h) = (SCREEN_W, SCREEN_H);
        let step = |by| Some(osk::Request::FontStep(by));
        // (font, what a tap on the bar's first and on its second key asks for)
        for (font_idx, first, second) in [
            (0, None, step(1)),
            (1, step(-1), step(1)),
            (2, step(-1), step(1)),
            (3, step(-1), step(1)),
            (4, step(-1), None),
        ] {
            let s = Settings { font: font_idx, kbd_hidden: true, dark: false };
            let mut canvas = Canvas::new(w, h, s.dark);
            let (font, area, mut bar) = layout(w, h, s).unwrap();
            bar.draw_all(&mut canvas, &font);
            dump(&canvas, &format!("bar-font{font_idx}"));
            assert_eq!((area.cw, area.ch), [(12, 24), (16, 32), (20, 40), (24, 48), (32, 64)][font_idx]);
            assert_eq!(area.cols, w / area.cw);
            for (x, want) in [(10, first), (bar_key_x(w, 1.2), second)] {
                bar.request = None;
                assert!(bar.press(0, x, h as i32 - 10, &mut canvas, &font).is_empty());
                assert_eq!(bar.request, want);
                // Nothing on the bar stays pressed, so there is nothing to release.
                assert!(bar.release(0, &mut canvas, &font).is_empty());
            }
        }
    }

    #[test]
    fn symbols_missing_from_the_font_are_drawn() {
        for font_idx in 0..FONTS.len() {
            let s = Settings { font: font_idx, kbd_hidden: true, dark: false };
            let (font, area, _) = layout(SCREEN_W, SCREEN_H, s).unwrap();
            let mut canvas = Canvas::new(SCREEN_W, SCREEN_H, s.dark);
            let lines = [
                " ▐▛███▜▌   Claude Code",
                "▝▜█████▛▘  ⏺ ⎿ ❯ ✻ ✽ ✶ ✳ ✢ ✓ ✔ ✗ ⏵⏵ ⏸ ◯ ↑ ↓ ← → ⚠",
                "  ▘▘ ▝▝    ▁▂▃▄▅▆▇█ ▏▎▍▌▋▊▉ ▖▗▘▙▚▛▜▝▞▟ ⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏ ⣿",
            ];
            for (row, line) in lines.iter().enumerate() {
                for (col, c) in line.chars().enumerate().take(area.cols) {
                    let (x, y, _, _) = area.cell_rect(col, row);
                    render::draw_glyph(&mut canvas, &font, x, y, c, render::BLACK, render::WHITE, false);
                }
            }
            dump(&canvas, &format!("symbols-font{font_idx}"));

            // None of them falls back to `?`...
            let question = font.glyph('?');
            for c in lines.concat().chars().filter(|c| !c.is_ascii() && !('▀'..='▟').contains(c) && !('⠀'..='⣿').contains(c)) {
                assert!(font.glyph(c) != question, "no glyph for {c:?} in font {font_idx}");
            }
            // ...and the quadrant ▛ (row 0, col 2) fills all of its cell but the lower right.
            let (x, y, w, h) = area.cell_rect(2, 0);
            let ink_at = |px: usize, py: usize| canvas.px[(py * SCREEN_W + px) * 2] == 0;
            assert!(ink_at(x + 1, y + 1) && ink_at(x + w - 2, y + 1) && ink_at(x + 1, y + h - 2));
            assert!(!ink_at(x + w - 2, y + h - 2));
        }
    }

    /// The screens shown in the README, drawn the way PaperTerm draws them.
    /// With PAPERTERM_TEST_DUMP set they are saved like the others, and
    /// tools/readme-pictures.sh makes the pictures in docs/ from them.
    #[test]
    fn readme_screens() {
        let (w, h) = (SCREEN_H, SCREEN_W); // on its side, as in the Type Folio
        let prompt = "root@imx8mm-ferrari:~# ";
        let welcome = [
            "╭──────────────────────────────────────────────────────────╮",
            "│                                                          │",
            "│   \x1b[1mPaperTerm\x1b[0m                                              │",
            "│   a real terminal for the reMarkable Paper Pro           │",
            "│                                                          │",
            "│   ✓ Type Folio keyboard         ✓ landscape              │",
            "│   ✓ five font sizes             ✓ dark mode              │",
            "│                                                          │",
            "╰──────────────────────────────────────────────────────────╯",
        ];
        let keys = [
            "\x1b[1mOn the Type Folio\x1b[0m",
            "",
            "  Shift + Esc          ~                   Right Alt + ↑ ↓     page up, page down",
            "  Right Alt + Esc      `                   Right Alt + ← →     home, end",
            "  Shift + Backspace    delete forward      Shift + Tab         back-tab",
            "",
        ];
        for (name, kbd_hidden, dark) in [
            ("readme-landscape", true, false),
            ("readme-dark", true, true),
            ("readme-keyboard", false, false),
        ] {
            let s = Settings { font: 3, kbd_hidden, dark };
            let (font, area, kbd) = layout(w, h, s).unwrap();
            let mut canvas = Canvas::new(w, h, dark);
            kbd.draw_all(&mut canvas, &font);

            // What the shell would print: the size is this screen's own.
            let mut session = format!("{prompt}cat welcome\r\n{}\r\n", welcome.join("\r\n"));
            session += &format!("{prompt}cat keys\r\n{}\r\n", keys.join("\r\n"));
            session += &format!("{prompt}stty size\r\n{} {}\r\n", area.rows, area.cols);
            session += &format!("{prompt}echo $TERM\r\nxterm-256color\r\n{prompt}");

            let (events, _) = mpsc::channel();
            let size = GridSize { cols: area.cols, lines: area.rows };
            let mut term = Term::new(Config::default(), &size, Listener(events));
            let mut parser: Processor<StdSyncHandler> = Processor::new();
            parser.advance(&mut term, session.as_bytes());
            let palette = palette::Palette::new(dark, false);
            for row in 0..area.rows {
                render::draw_line(&mut canvas, &font, &palette, &term, &area, row, 0, area.cols - 1);
            }
            dump(&canvas, name);

            // It all fits, down to the last prompt, and every symbol has a glyph.
            let cursor = term.grid().cursor.point;
            let lines = welcome.len() + keys.len() + 6;
            assert_eq!((cursor.line.0 as usize, cursor.column.0), (lines, prompt.len()));
            assert!(lines < area.rows);
            for c in (welcome.concat() + &keys.concat()).chars().filter(|c| !c.is_ascii()) {
                assert!(font.glyph(c) != font.glyph('?'), "no glyph for {c:?}");
            }
        }

        // The five sizes, one line each, and the README's table of them:
        // columns and rows with the keyboard hidden, on its side and upright.
        let table = [
            ((180, 63), (135, 86)),
            ((135, 47), (101, 64)),
            ((108, 38), (81, 51)),
            ((90, 31), (67, 43)),
            ((67, 23), (50, 32)),
        ];
        let line = |cols: usize, name: &str| {
            format!("{name}  {cols} columns  The quick brown fox jumps over the lazy dog")
        };
        let mut canvas = Canvas::new(w, 24 + 32 + 40 + 48 + 64 + 6 * 28, false);
        let mut y = 28;
        for (index, name) in FONT_NAMES.iter().enumerate() {
            let s = Settings { font: index, kbd_hidden: true, dark: false };
            let (font, area, _) = layout(w, h, s).unwrap();
            let (_, upright, _) = layout(h, w, s).unwrap();
            assert_eq!(((area.cols, area.rows), (upright.cols, upright.rows)), table[index]);
            let text = line(area.cols, name);
            assert!(text.len() <= area.cols);
            render::draw_text(&mut canvas, &font, 28, y, &text, render::BLACK, render::WHITE);
            y += font.height + 28;
        }
        assert_eq!(y, canvas.h);
        dump(&canvas, "readme-sizes");
    }

    #[test]
    fn bar_key_switches_dark_mode() {
        let (w, h) = (SCREEN_W, SCREEN_H);
        let pixel = |c: &Canvas, x: usize, y: usize| {
            u16::from_le_bytes([c.px[(y * w + x) * 2], c.px[(y * w + x) * 2 + 1]])
        };
        for dark in [false, true] {
            let (paper, ink) =
                if dark { (render::BLACK, render::WHITE) } else { (render::WHITE, render::BLACK) };
            let s = Settings { font: 1, kbd_hidden: true, dark };
            let mut canvas = Canvas::new(w, h, s.dark);
            let (font, _, mut bar) = layout(w, h, s).unwrap();
            bar.draw_all(&mut canvas, &font);
            dump(&canvas, if dark { "bar-dark" } else { "bar-light" });
            // The blank screen and the key faces are paper; key borders are ink.
            assert_eq!(pixel(&canvas, 5, 5), paper);
            assert_eq!(pixel(&canvas, w - 20, h - 20), paper);
            assert_eq!(pixel(&canvas, w - 1, h - 20), ink);
            // So is terminal text in the default colours.
            let palette = palette::Palette::new(dark, false);
            let resolve = |c| render::rgb565(palette.resolve(Color::Named(c), &Colors::default()));
            assert_eq!(resolve(NamedColor::Foreground), ink);
            assert_eq!(resolve(NamedColor::Background), paper);

            // The bar's third key asks to switch.
            assert!(bar.press(0, bar_key_x(w, 2.4), h as i32 - 10, &mut canvas, &font).is_empty());
            assert_eq!(bar.request, Some(osk::Request::ToggleDark));
        }
    }
}
