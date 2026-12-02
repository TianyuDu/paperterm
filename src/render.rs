//! Pixel-level drawing into an upright RGB565 canvas. `QtfbClient::present`
//! copies it to the shared-memory framebuffer, rotating if the window is rotated.

use crate::font::Psf2Font;
use crate::palette::Palette;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::Rgb;

/// The logical screen: what the user sees upright, whatever the rotation.
pub struct Canvas {
    pub px: Vec<u8>,
    pub w: usize,
    pub h: usize,
    /// Colours of everything but terminal text: the blank screen and the
    /// keyboard. Black ink on white paper, or the reverse in dark mode.
    pub paper: u16,
    pub ink: u16,
}

impl Canvas {
    /// A blank canvas.
    pub fn new(w: usize, h: usize, dark: bool) -> Self {
        let (paper, ink) = if dark { (BLACK, WHITE) } else { (WHITE, BLACK) };
        // Both bytes of black and of white are the same, so one fill byte does.
        Self { px: vec![paper as u8; w * h * 2], w, h, paper, ink }
    }
}

#[inline]
pub fn rgb565(c: Rgb) -> u16 {
    (((c.r as u16) >> 3) << 11) | (((c.g as u16) >> 2) << 5) | ((c.b as u16) >> 3)
}

pub const WHITE: u16 = 0xFFFF;
pub const BLACK: u16 = 0x0000;

#[inline]
fn put_px(fb: &mut Canvas, x: usize, y: usize, c: u16) {
    let i = (y * fb.w + x) * 2;
    fb.px[i] = (c & 0xff) as u8;
    fb.px[i + 1] = (c >> 8) as u8;
}

pub fn fill_rect(fb: &mut Canvas, x: usize, y: usize, w: usize, h: usize, c: u16) {
    let lo = (c & 0xff) as u8;
    let hi = (c >> 8) as u8;
    for row in y..(y + h).min(fb.h) {
        let start = (row * fb.w + x) * 2;
        let end = start + w.min(fb.w - x) * 2;
        let slice = &mut fb.px[start..end];
        for px in slice.chunks_exact_mut(2) {
            px[0] = lo;
            px[1] = hi;
        }
    }
}

pub fn invert_rect(fb: &mut Canvas, x: usize, y: usize, w: usize, h: usize) {
    for row in y..(y + h).min(fb.h) {
        let start = (row * fb.w + x) * 2;
        let end = start + w.min(fb.w - x) * 2;
        for b in &mut fb.px[start..end] {
            *b = !*b;
        }
    }
}

/// The parts of its cell a block element fills (U+2580..=U+259F, shades
/// excepted), as up to two rects in eighths of the cell: [x0, y0, x1, y1].
fn block_parts(c: char) -> Option<[[usize; 4]; 2]> {
    const NONE: [usize; 4] = [0; 4];
    let (top, left, right) = ([0, 0, 8, 4], [0, 0, 4, 8], [4, 0, 8, 8]);
    let (ul, ur, ll, lr) = ([0, 0, 4, 4], [4, 0, 8, 4], [0, 4, 4, 8], [4, 4, 8, 8]);
    let n = c as usize;
    Some(match n {
        0x2580 => [top, NONE],
        0x2581..=0x2588 => [[0, 0x2588 - n, 8, 8], NONE], // lower 1/8 .. full
        0x2589..=0x258F => [[0, 0, 0x2590 - n, 8], NONE], // left 7/8 .. 1/8
        0x2590 => [right, NONE],
        0x2594 => [[0, 0, 8, 1], NONE],
        0x2595 => [[7, 0, 8, 8], NONE],
        0x2596 => [ll, NONE],
        0x2597 => [lr, NONE],
        0x2598 => [ul, NONE],
        0x2599 => [left, lr],
        0x259A => [ul, lr],
        0x259B => [top, ll],
        0x259C => [top, lr],
        0x259D => [ur, NONE],
        0x259E => [ur, ll],
        0x259F => [right, ll],
        _ => return None,
    })
}

/// Block elements and braille are drawn as shapes filling exact fractions of
/// the cell, so neighbours join up, rather than from the font (which has few
/// of the former and none of the latter). Returns false for any other char.
fn draw_shape(fb: &mut Canvas, x: usize, y: usize, w: usize, h: usize, c: char, fg: u16, bg: u16) -> bool {
    let n = c as usize;
    if let Some(parts) = block_parts(c) {
        fill_rect(fb, x, y, w, h, bg);
        for [x0, y0, x1, y1] in parts {
            let (px, py) = (x0 * w / 8, y0 * h / 8);
            fill_rect(fb, x + px, y + py, x1 * w / 8 - px, y1 * h / 8 - py, fg);
        }
    } else if (0x2800..=0x28FF).contains(&n) {
        // Braille: bit i is a dot in a 2 x 4 grid (bits 0-2 and 6 down the
        // left column, 3-5 and 7 down the right).
        fill_rect(fb, x, y, w, h, bg);
        let dot = (w / 4).max(2);
        for (bit, (col, row)) in [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)].into_iter().enumerate() {
            if n & (1 << bit) != 0 {
                let (cx, cy) = ((2 * col + 1) * w / 4, (2 * row + 1) * h / 8);
                fill_rect(fb, x + cx - dot / 2, y + cy - dot / 2, dot, dot, fg);
            }
        }
    } else {
        return false;
    }
    true
}

/// Draw one glyph cell. `bold` uses classic double-strike.
pub fn draw_glyph(
    fb: &mut Canvas,
    font: &Psf2Font,
    x: usize,
    y: usize,
    c: char,
    fg: u16,
    bg: u16,
    bold: bool,
) {
    if draw_shape(fb, x, y, font.width, font.height, c, fg, bg) {
        return;
    }
    let glyph = font.glyph(c);
    let bpr = font.bytes_per_row();
    for gy in 0..font.height {
        let row = &glyph[font.rows[gy] * bpr..(font.rows[gy] + 1) * bpr];
        let py = y + gy;
        let on = |bx: usize| row[bx / 8] & (0x80 >> (bx % 8)) != 0;
        for gx in 0..font.width {
            // Bitmap pixel under this screen pixel; bold also inks its right neighbour.
            let bx = font.cols[gx];
            let ink = on(bx) || (bold && bx > 0 && on(bx - 1));
            put_px(fb, x + gx, py, if ink { fg } else { bg });
        }
    }
}

/// Draw a text label (no wrapping) — used by the on-screen keyboard.
pub fn draw_text(fb: &mut Canvas, font: &Psf2Font, x: usize, y: usize, s: &str, fg: u16, bg: u16) {
    let mut cx = x;
    for c in s.chars() {
        if cx + font.width > fb.w {
            break;
        }
        draw_glyph(fb, font, cx, y, c, fg, bg, false);
        cx += font.width;
    }
}

/// Terminal grid geometry on screen.
pub struct TermArea {
    pub x0: usize,
    pub y0: usize,
    pub cols: usize,
    pub rows: usize,
    pub cw: usize,
    pub ch: usize,
}

impl TermArea {
    pub fn cell_rect(&self, col: usize, row: usize) -> (usize, usize, usize, usize) {
        (self.x0 + col * self.cw, self.y0 + row * self.ch, self.cw, self.ch)
    }
}

/// Render one damaged viewport line from the grid into the framebuffer.
pub fn draw_line<T: EventListener>(
    fb: &mut Canvas,
    font: &Psf2Font,
    palette: &Palette,
    term: &Term<T>,
    area: &TermArea,
    row: usize,
    left: usize,
    right: usize,
) {
    let display_offset = term.grid().display_offset();
    let line = Line(row as i32 - display_offset as i32);
    let colors = term.colors();
    let right = right.min(area.cols - 1);

    for col in left..=right {
        let cell = &term.grid()[line][Column(col)];
        let (px, py, _, _) = area.cell_rect(col, row);
        let inverse = cell.flags.contains(Flags::INVERSE);
        let (fg, bg) = palette.cell_colors(cell.fg, cell.bg, inverse, colors);
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            fill_rect(fb, px, py, area.cw, area.ch, rgb565(bg));
            continue;
        }
        let fg565 = rgb565(fg);
        let bg565 = rgb565(bg);
        let glyph_char = if cell.flags.contains(Flags::HIDDEN) { ' ' } else { cell.c };
        let bold = cell.flags.intersects(Flags::BOLD | Flags::DIM_BOLD);
        draw_glyph(fb, font, px, py, glyph_char, fg565, bg565, bold);
        if cell.flags.intersects(Flags::ALL_UNDERLINES) {
            fill_rect(fb, px, py + area.ch - 2, area.cw, 2, fg565);
        }
        if cell.flags.contains(Flags::STRIKEOUT) {
            fill_rect(fb, px, py + area.ch / 2, area.cw, 1, fg565);
        }
    }

    // Cursor: block-invert its cell when it sits on this row.
    if term.mode().contains(TermMode::SHOW_CURSOR) && display_offset == 0 {
        let cursor: Point = term.grid().cursor.point;
        let crow = cursor.line.0 as usize;
        let ccol = cursor.column.0;
        if crow == row && ccol >= left && ccol <= right {
            let (px, py, w, h) = area.cell_rect(ccol, row);
            invert_rect(fb, px, py, w, h);
        }
    }
}
