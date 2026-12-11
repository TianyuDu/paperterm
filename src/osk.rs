//! On-screen keyboard drawn inside our framebuffer (bottom band), driven by
//! qtfb touch events. Always visible — unlike the system overlay keyboard it
//! never covers the shell prompt, and key feedback is a tiny partial update.

use crate::font::Psf2Font;
use crate::keys::KeyAction;
use crate::render::{self, Canvas};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModState {
    Off,
    Oneshot,
    Locked,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mod {
    Shift,
    Ctrl,
    Alt,
}

#[derive(Clone, Copy)]
pub enum KeyDef {
    /// normal char, shifted char
    Char(char, char),
    Named(KeyAction, &'static str),
    Modifier(Mod, &'static str),
    FullRefresh,
    /// Show or hide the keyboard (label).
    ToggleKbd(&'static str),
    /// Step the font size down (-1) or up (+1), with its label.
    FontStep(isize, &'static str),
    /// Switch between dark and light mode (label).
    ToggleDark(&'static str),
    /// Not a key: text saying the font size is at its limit.
    Label(&'static str),
}

/// What a key asks the main loop to do; either way the screen is laid out again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    ToggleKbd,
    FontStep(isize),
    ToggleDark,
}

struct Key {
    def: KeyDef,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

pub enum OskEvent {
    Send(KeyAction, bool, bool), // action, ctrl, alt
    FullRefresh,
    Redraw(Vec<(usize, usize, usize, usize)>), // dirty rects (may accompany Send)
}

pub struct Osk {
    keys: Vec<Key>,
    width: usize,
    pub y0: usize,
    pub height: usize,
    shift: ModState,
    ctrl: ModState,
    alt: ModState,
    /// touch dev_id -> pressed key index
    pressed: HashMap<i32, usize>,
    /// Set when a key on the bar or `kbd` is tapped; the main loop takes it.
    pub request: Option<Request>,
}

// Layout rows: (unit width, def). Units are relative per-row.
fn layout() -> Vec<Vec<(f32, KeyDef)>> {
    use KeyAction::*;
    use KeyDef::{Char, Modifier, Named};
    vec![
        vec![
            (1.3, Named(Esc, "esc")),
            (1.0, Char('`', '~')),
            (1.0, Char('1', '!')),
            (1.0, Char('2', '@')),
            (1.0, Char('3', '#')),
            (1.0, Char('4', '$')),
            (1.0, Char('5', '%')),
            (1.0, Char('6', '^')),
            (1.0, Char('7', '&')),
            (1.0, Char('8', '*')),
            (1.0, Char('9', '(')),
            (1.0, Char('0', ')')),
            (1.0, Char('-', '_')),
            (1.0, Char('=', '+')),
            (1.7, Named(Backspace, "bksp")),
        ],
        vec![
            (1.5, Named(Tab, "tab")),
            (1.0, Char('q', 'Q')),
            (1.0, Char('w', 'W')),
            (1.0, Char('e', 'E')),
            (1.0, Char('r', 'R')),
            (1.0, Char('t', 'T')),
            (1.0, Char('y', 'Y')),
            (1.0, Char('u', 'U')),
            (1.0, Char('i', 'I')),
            (1.0, Char('o', 'O')),
            (1.0, Char('p', 'P')),
            (1.0, Char('[', '{')),
            (1.0, Char(']', '}')),
            (1.5, Char('\\', '|')),
        ],
        vec![
            (1.8, Modifier(Mod::Ctrl, "ctrl")),
            (1.0, Char('a', 'A')),
            (1.0, Char('s', 'S')),
            (1.0, Char('d', 'D')),
            (1.0, Char('f', 'F')),
            (1.0, Char('g', 'G')),
            (1.0, Char('h', 'H')),
            (1.0, Char('j', 'J')),
            (1.0, Char('k', 'K')),
            (1.0, Char('l', 'L')),
            (1.0, Char(';', ':')),
            (1.0, Char('\'', '"')),
            (1.9, Named(Enter, "enter")),
        ],
        vec![
            // In the bottom row's units, so that `^` is right above `v`.
            (2.1, Modifier(Mod::Shift, "shift")),
            (1.05, Char('z', 'Z')),
            (1.05, Char('x', 'X')),
            (1.05, Char('c', 'C')),
            (1.05, Char('v', 'V')),
            (1.05, Char('b', 'B')),
            (1.05, Char('n', 'N')),
            (1.05, Char('m', 'M')),
            (1.05, Char(',', '<')),
            (1.05, Char('.', '>')),
            (1.05, Char('/', '?')),
            (1.2, Named(Up, "^")),
            (2.4, Named(Delete, "del")),
        ],
        vec![
            (1.6, Modifier(Mod::Alt, "alt")),
            (1.2, Named(Home, "home")),
            (1.2, Named(End, "end")),
            (3.8, Char(' ', ' ')),
            (1.2, Named(PgUp, "pgup")),
            (1.2, Named(PgDn, "pgdn")),
            (1.2, KeyDef::FullRefresh),
            (1.2, Named(Left, "<")),
            (1.2, Named(Down, "v")),
            (1.2, Named(Right, ">")),
            (1.2, KeyDef::ToggleKbd("kbd")),
        ],
    ]
}

impl Osk {
    /// The full keyboard.
    pub fn new(width: usize, y0: usize, height: usize) -> Self {
        Self::with_rows(layout(), width, y0, height)
    }

    /// The keyboard hidden: a bar with the font-size keys and the dark-mode
    /// switch on the left and, exactly where the keyboard's bottom row has
    /// them, `pgup`, `pgdn`, `rfsh` and `kbd`.
    pub fn bar(
        width: usize,
        y0: usize,
        height: usize,
        can_shrink: bool,
        can_grow: bool,
        dark: bool,
    ) -> Self {
        use KeyAction::{PgDn, PgUp};
        use KeyDef::{FontStep, FullRefresh, Label, Named, ToggleDark, ToggleKbd};
        // The font-size keys are as small as `pgup`, so what they say is kept
        // short enough to fit at the largest font size, upright too.
        let mut row = vec![
            (1.2, if can_shrink { FontStep(-1, "A-") } else { Label("min") }),
            (1.2, if can_grow { FontStep(1, "A+") } else { Label("max") }),
            (2.0, ToggleDark(if dark { "light" } else { "dark" })),
        ];
        // Then the keyboard's bottom row in the same units, so that the keys
        // kept from it keep their x and width, with blanks in place of the rest.
        let mut blank = -row.iter().map(|(units, _)| units).sum::<f32>();
        for (units, key) in layout().pop().unwrap() {
            if matches!(key, Named(PgUp | PgDn, _) | FullRefresh | ToggleKbd(_)) {
                if blank > 0.0 {
                    row.push((blank, Label("")));
                }
                row.push((units, key));
                blank = 0.0;
            } else {
                blank += units;
            }
        }
        Self::with_rows(vec![row], width, y0, height)
    }

    fn with_rows(rows: Vec<Vec<(f32, KeyDef)>>, width: usize, y0: usize, height: usize) -> Self {
        let row_h = height / rows.len();
        let mut keys = Vec::new();
        for (ri, row) in rows.iter().enumerate() {
            let total: f32 = row.iter().map(|(u, _)| u).sum();
            let unit = width as f32 / total;
            let mut x = 0f32;
            for (u, def) in row {
                let w = u * unit;
                keys.push(Key {
                    def: *def,
                    x: x.round() as usize,
                    y: y0 + ri * row_h,
                    w: (w.round() as usize).min(width - x.round() as usize),
                    h: row_h,
                });
                x += w;
            }
        }
        Self {
            keys,
            width,
            y0,
            height,
            shift: ModState::Off,
            ctrl: ModState::Off,
            alt: ModState::Off,
            pressed: HashMap::new(),
            request: None,
        }
    }

    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = (x as usize, y as usize);
        self.keys
            .iter()
            .position(|k| x >= k.x && x < k.x + k.w && y >= k.y && y < k.y + k.h)
            .filter(|&i| !matches!(self.keys[i].def, KeyDef::Label(_)))
    }

    fn mod_state(&self, m: Mod) -> ModState {
        match m {
            Mod::Shift => self.shift,
            Mod::Ctrl => self.ctrl,
            Mod::Alt => self.alt,
        }
    }

    fn set_mod(&mut self, m: Mod, s: ModState) {
        match m {
            Mod::Shift => self.shift = s,
            Mod::Ctrl => self.ctrl = s,
            Mod::Alt => self.alt = s,
        }
    }

    /// Touch press at (x, y): returns events to act on.
    pub fn press(&mut self, dev_id: i32, x: i32, y: i32, fb: &mut Canvas, font: &Psf2Font) -> Vec<OskEvent> {
        let Some(idx) = self.hit(x, y) else { return vec![] };
        // Show/hide, font-size and dark-mode keys have the whole screen laid
        // out again, so there is nothing to press or draw here.
        match self.keys[idx].def {
            KeyDef::ToggleKbd(_) => self.request = Some(Request::ToggleKbd),
            KeyDef::FontStep(step, _) => self.request = Some(Request::FontStep(step)),
            KeyDef::ToggleDark(_) => self.request = Some(Request::ToggleDark),
            _ => {}
        }
        if self.request.is_some() {
            return vec![];
        }
        self.pressed.insert(dev_id, idx);
        let mut dirty = vec![];
        let mut out = vec![];

        match self.keys[idx].def {
            KeyDef::Modifier(m, _) => {
                let next = match self.mod_state(m) {
                    ModState::Off => ModState::Oneshot,
                    ModState::Oneshot => ModState::Locked,
                    ModState::Locked => ModState::Off,
                };
                self.set_mod(m, next);
                if m == Mod::Shift {
                    // Shift changes every key label: redraw the whole band.
                    self.draw_all(fb, font);
                    dirty.push((0, self.y0, self.width, self.height));
                } else {
                    self.draw_key(fb, font, idx, true);
                    dirty.push(self.key_rect(idx));
                }
            }
            KeyDef::FullRefresh => {
                self.draw_key(fb, font, idx, true);
                dirty.push(self.key_rect(idx));
                out.push(OskEvent::FullRefresh);
            }
            // Handled above; `hit` never returns a label.
            KeyDef::ToggleKbd(_)
            | KeyDef::FontStep(..)
            | KeyDef::ToggleDark(_)
            | KeyDef::Label(_) => {}
            KeyDef::Char(c, shifted) => {
                let shift_on = self.shift != ModState::Off;
                let ch = if shift_on { shifted } else { c };
                let ctrl = self.ctrl != ModState::Off;
                let alt = self.alt != ModState::Off;
                out.push(OskEvent::Send(KeyAction::Char(ch), ctrl, alt));
                self.draw_key(fb, font, idx, true);
                dirty.push(self.key_rect(idx));
                dirty.extend(self.consume_oneshots(fb, font));
            }
            KeyDef::Named(action, _) => {
                let ctrl = self.ctrl != ModState::Off;
                let alt = self.alt != ModState::Off;
                out.push(OskEvent::Send(action, ctrl, alt));
                self.draw_key(fb, font, idx, true);
                dirty.push(self.key_rect(idx));
                dirty.extend(self.consume_oneshots(fb, font));
            }
        }
        out.push(OskEvent::Redraw(dirty));
        out
    }

    pub fn release(&mut self, dev_id: i32, fb: &mut Canvas, font: &Psf2Font) -> Vec<OskEvent> {
        let Some(idx) = self.pressed.remove(&dev_id) else { return vec![] };
        self.draw_key(fb, font, idx, false);
        vec![OskEvent::Redraw(vec![self.key_rect(idx)])]
    }

    fn consume_oneshots(&mut self, fb: &mut Canvas, font: &Psf2Font) -> Vec<(usize, usize, usize, usize)> {
        let mut dirty = vec![];
        let mut shift_changed = false;
        for m in [Mod::Shift, Mod::Ctrl, Mod::Alt] {
            if self.mod_state(m) == ModState::Oneshot {
                self.set_mod(m, ModState::Off);
                if m == Mod::Shift {
                    shift_changed = true;
                    continue;
                }
                for (i, k) in self.keys.iter().enumerate() {
                    if let KeyDef::Modifier(km, _) = k.def {
                        if km == m {
                            dirty.push((k.x, k.y, k.w, k.h));
                            let pressed = self.pressed.values().any(|&p| p == i);
                            self.draw_key_i(fb, font, i, pressed);
                        }
                    }
                }
            }
        }
        if shift_changed {
            // Labels revert to unshifted: redraw the whole band.
            self.draw_all(fb, font);
            dirty.push((0, self.y0, self.width, self.height));
        }
        dirty
    }

    fn key_rect(&self, idx: usize) -> (usize, usize, usize, usize) {
        let k = &self.keys[idx];
        (k.x, k.y, k.w, k.h)
    }

    pub fn draw_all(&self, fb: &mut Canvas, font: &Psf2Font) {
        render::fill_rect(fb, 0, self.y0, self.width, self.height, fb.paper);
        for i in 0..self.keys.len() {
            let pressed = self.pressed.values().any(|&p| p == i);
            self.draw_key_i(fb, font, i, pressed);
        }
    }

    fn draw_key(&self, fb: &mut Canvas, font: &Psf2Font, idx: usize, pressed: bool) {
        self.draw_key_i(fb, font, idx, pressed);
    }

    fn draw_key_i(&self, fb: &mut Canvas, font: &Psf2Font, idx: usize, pressed: bool) {
        let k = &self.keys[idx];
        let (mut fg, mut bg) = (fb.ink, fb.paper);
        let latched = match k.def {
            KeyDef::Modifier(m, _) => self.mod_state(m),
            _ => ModState::Off,
        };
        if latched == ModState::Locked || pressed {
            std::mem::swap(&mut fg, &mut bg);
        }
        // Key body + border.
        render::fill_rect(fb, k.x, k.y, k.w, k.h, bg);
        let bw = 2;
        render::fill_rect(fb, k.x, k.y, k.w, bw, fg);
        render::fill_rect(fb, k.x, k.y + k.h - bw, k.w, bw, fg);
        render::fill_rect(fb, k.x, k.y, bw, k.h, fg);
        render::fill_rect(fb, k.x + k.w - bw, k.y, bw, k.h, fg);
        // One-shot latch marker: thick inner top bar.
        if latched == ModState::Oneshot {
            render::fill_rect(fb, k.x + bw, k.y + bw, k.w - 2 * bw, 8, fg);
        }
        // Label: char keys show their shifted glyph while shift is engaged.
        let label: String = match k.def {
            KeyDef::Char(c, shifted) => {
                if self.shift != ModState::Off { shifted.to_string() } else { c.to_string() }
            }
            KeyDef::Named(_, l)
            | KeyDef::Modifier(_, l)
            | KeyDef::ToggleKbd(l)
            | KeyDef::FontStep(_, l)
            | KeyDef::ToggleDark(l)
            | KeyDef::Label(l) => l.to_string(),
            KeyDef::FullRefresh => "rfsh".to_string(),
        };
        let tw = label.chars().count() * font.width;
        let tx = k.x + k.w.saturating_sub(tw) / 2;
        let ty = k.y + k.h.saturating_sub(font.height) / 2;
        render::draw_text(fb, font, tx, ty, &label, fg, bg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bar's font-size keys are as small as `pgup`, and what they say
    /// still fits at the largest font size (32 pixels a character), with the
    /// screen upright or on its side.
    #[test]
    fn font_size_keys_are_as_small_as_the_page_keys() {
        for width in [1620, 2160] {
            for (can_shrink, can_grow) in [(true, true), (false, true), (true, false)] {
                let bar = Osk::bar(width, 0, 96, can_shrink, can_grow, false);
                let is_pgup = |k: &&Key| matches!(k.def, KeyDef::Named(KeyAction::PgUp, _));
                let pgup = bar.keys.iter().find(is_pgup).unwrap();
                for key in &bar.keys[..2] {
                    let (KeyDef::FontStep(_, label) | KeyDef::Label(label)) = key.def else {
                        panic!("the bar starts with the two font-size keys");
                    };
                    assert_eq!(key.w, pgup.w);
                    assert!(label.len() * 32 + 16 <= key.w, "{label:?} in {} pixels", key.w);
                }
            }
        }
    }
}
