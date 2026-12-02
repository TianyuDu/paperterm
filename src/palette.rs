//! Renderer-owned base color palette. alacritty_terminal's Term only stores
//! runtime overrides (OSC 4/10/11...); the embedder supplies the defaults.
//! Tuned for e-ink: default fg black, bg white. Dark mode is the reverse,
//! with ANSI colours light enough to read on black.
//!
//! The Paper Pro's panel is a colour one, but in the fast refresh mode we use
//! it shows no colour: every colour comes out as an unsteady grey, as light as
//! the colour is bright, so cyan or green text all but disappears. So unless
//! told to be exact, cells are drawn in black and white only.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

pub struct Palette {
    base: [Rgb; 269],
    /// Draw the colours programs ask for, whatever the panel makes of them.
    exact: bool,
}

const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };
const WHITE: Rgb = Rgb { r: 255, g: 255, b: 255 };

fn is_dark(c: Rgb) -> bool {
    (c.r as u32 * 299 + c.g as u32 * 587 + c.b as u32 * 114) / 1000 < 128
}

/// Whether `c` has a hue, rather than being a grey.
fn is_coloured(c: Rgb) -> bool {
    c.r.max(c.g).max(c.b) - c.r.min(c.g).min(c.b) >= 64
}

impl Palette {
    pub fn new(dark: bool, exact: bool) -> Self {
        let mut base = [Rgb { r: 0, g: 0, b: 0 }; 269];
        const DARK: [(u8, u8, u8); 16] = [
            (0, 0, 0),
            (255, 85, 85),
            (85, 255, 85),
            (255, 255, 85),
            (110, 110, 255),
            (255, 85, 255),
            (85, 255, 255),
            (200, 200, 200),
            (140, 140, 140),
            (255, 150, 150),
            (170, 255, 170),
            (255, 255, 170),
            (160, 160, 255),
            (255, 170, 255),
            (170, 255, 255),
            (255, 255, 255),
        ];
        const LIGHT: [(u8, u8, u8); 16] = [
            (0, 0, 0),
            (170, 0, 0),
            (0, 130, 0),
            (150, 90, 0),
            (0, 0, 170),
            (150, 0, 150),
            (0, 140, 140),
            (190, 190, 190),
            (85, 85, 85),
            (255, 60, 60),
            (0, 180, 0),
            (200, 130, 0),
            (70, 70, 255),
            (220, 80, 220),
            (0, 190, 190),
            (255, 255, 255),
        ];
        let ansi = if dark { DARK } else { LIGHT };
        for (i, (r, g, b)) in ansi.iter().enumerate() {
            base[i] = Rgb { r: *r, g: *g, b: *b };
        }
        for i in 0..216 {
            let (r, g, b) = (i / 36, (i / 6) % 6, i % 6);
            let c = |v: usize| if v == 0 { 0 } else { (v * 40 + 55) as u8 };
            base[16 + i] = Rgb { r: c(r), g: c(g), b: c(b) };
        }
        for i in 0..24 {
            let v = (i * 10 + 8) as u8;
            base[232 + i] = Rgb { r: v, g: v, b: v };
        }
        let grey = |v: u8| Rgb { r: v, g: v, b: v };
        let (fg, bg, dim_fg) = if dark { (255, 0, 160) } else { (0, 255, 96) };
        base[NamedColor::Foreground as usize] = grey(fg);
        base[NamedColor::Background as usize] = grey(bg);
        base[NamedColor::Cursor as usize] = grey(fg);
        base[NamedColor::BrightForeground as usize] = grey(fg);
        base[NamedColor::DimForeground as usize] = grey(dim_fg);
        for i in 0..8 {
            let n = base[i];
            base[NamedColor::DimBlack as usize + i] = Rgb {
                r: (n.r as u16 * 3 / 4) as u8,
                g: (n.g as u16 * 3 / 4) as u8,
                b: (n.b as u16 * 3 / 4) as u8,
            };
        }
        Self { base, exact }
    }

    /// The (fg, bg) to draw a cell in.
    pub fn cell_colors(&self, fg: Color, bg: Color, inverse: bool, overrides: &Colors) -> (Rgb, Rgb) {
        // Text given its background's own colour is hidden on purpose.
        let hidden = fg == bg;
        let (mut fg, mut bg) = (self.resolve(fg, overrides), self.resolve(bg, overrides));
        if inverse {
            std::mem::swap(&mut fg, &mut bg);
        }
        if self.exact {
            return (fg, bg);
        }
        let page = self.resolve(Color::Named(NamedColor::Background), overrides);
        let (paper, ink) = if is_dark(page) { (BLACK, WHITE) } else { (WHITE, BLACK) };
        // A background stays page-coloured unless it has a hue or is far from
        // the page in brightness; then it becomes a solid block, so highlights
        // and bars still stand out. Text is whatever contrasts with it.
        let bg = if is_coloured(bg) || is_dark(bg) != is_dark(page) { ink } else { paper };
        let contrast = if bg == paper { ink } else { paper };
        (if hidden { bg } else { contrast }, bg)
    }

    pub fn resolve(&self, color: Color, overrides: &Colors) -> Rgb {
        match color {
            Color::Spec(rgb) => rgb,
            Color::Named(named) => overrides[named as usize].unwrap_or(self.base[named as usize]),
            Color::Indexed(idx) => {
                overrides[idx as usize].unwrap_or(self.base[idx as usize])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_black_and_white() {
        let rgb = |r, g, b| Color::Spec(Rgb { r, g, b });
        let cell = |dark, fg, bg| Palette::new(dark, false).cell_colors(fg, bg, false, &Colors::default());
        let (text, page) = (Color::Named(NamedColor::Foreground), Color::Named(NamedColor::Background));
        for dark in [false, true] {
            let (paper, ink) = if dark { (BLACK, WHITE) } else { (WHITE, BLACK) };
            // Text of any colour or grey is full-contrast ink on the page.
            for fg in [text, Color::Indexed(2), Color::Indexed(6), Color::Indexed(15), rgb(0, 255, 255), rgb(153, 153, 153)] {
                assert_eq!(cell(dark, fg, page), (ink, paper));
            }
            // Backgrounds near the page stay the page; coloured ones, and ones
            // of the opposite brightness, become a solid block with page-coloured text.
            let near_page = if dark { rgb(30, 30, 30) } else { rgb(240, 240, 240) };
            assert_eq!(cell(dark, text, near_page), (ink, paper));
            let far_from_page = if dark { rgb(230, 230, 230) } else { rgb(20, 20, 20) };
            for bg in [Color::Indexed(3), Color::Indexed(4), far_from_page] {
                assert_eq!(cell(dark, text, bg), (paper, ink));
            }
            // Text a program hid on purpose stays hidden.
            assert_eq!(cell(dark, rgb(9, 9, 9), rgb(9, 9, 9)).0, cell(dark, rgb(9, 9, 9), rgb(9, 9, 9)).1);
        }
        // `exact` leaves colours alone.
        let exact = Palette::new(false, true).cell_colors(rgb(1, 2, 3), page, false, &Colors::default());
        assert_eq!(exact, (Rgb { r: 1, g: 2, b: 3 }, WHITE));
    }
}
