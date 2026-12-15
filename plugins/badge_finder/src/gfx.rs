//! \file
//! \brief Drawing base: fonts and text measuring, the painter abstraction, a
//! recorder that replays a frame onto the canvas, and 1-bpp bitmaps.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Panel width in pixels.
pub const SCREEN_W: i16 = 296;
/// Panel height in pixels.
pub const SCREEN_H: i16 = 128;

/// Appended to a cut text.
const ELLIPSIS: &str = "..";
/// Bold18 glyph that advances one pixel more than the nominal advance.
const BOLD18_WIDE_GLYPH: char = 'q';
/// Bits per bitmap byte.
const BITS_PER_BYTE: usize = 8;
/// Most significant bit of a bitmap byte, the leftmost pixel.
const MSB: u8 = 0x80;

/// \brief Badge fonts; all are monospace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Font {
    /// Builtin 6x8, CP437.
    Small,
    /// FreeMonoBold 9pt, Latin-1.
    Bold9,
    /// FreeMonoBold 12pt, Latin-1.
    Bold12,
    /// FreeMonoBold 18pt, ASCII only.
    Bold18,
    /// FreeMonoBold 24pt, ASCII only.
    Bold24,
}

impl Font {
    /// \brief Pixels per character.
    pub const fn advance(self) -> i16 {
        match self {
            Font::Small => 6,
            Font::Bold9 => 11,
            Font::Bold12 => 14,
            Font::Bold18 => 21,
            Font::Bold24 => 28,
        }
    }

    /// \brief Pixels from the top of the text cell to the baseline.
    pub const fn ascent(self) -> i16 {
        match self {
            Font::Small => 8,
            Font::Bold9 => 14,
            Font::Bold12 => 18,
            Font::Bold18 => 23,
            Font::Bold24 => 32,
        }
    }

    /// \brief Pixels from the top of the text cell to the lowest descender.
    pub const fn cell_height(self) -> i16 {
        match self {
            Font::Small => 8,
            Font::Bold9 => 19,
            Font::Bold12 => 24,
            Font::Bold18 => 31,
            Font::Bold24 => 42,
        }
    }

    /// \brief Pixels advanced by one character.
    fn char_advance(self, c: char) -> i16 {
        if self == Font::Bold18 && c == BOLD18_WIDE_GLYPH {
            self.advance() + 1
        } else {
            self.advance()
        }
    }
}

/// \brief Replaces umlauts and ß by ASCII digraphs and drops other non-ASCII.
pub fn fold_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            'ä' => out.push_str("ae"),
            'ö' => out.push_str("oe"),
            'ü' => out.push_str("ue"),
            'Ä' => out.push_str("Ae"),
            'Ö' => out.push_str("Oe"),
            'Ü' => out.push_str("Ue"),
            'ß' => out.push_str("ss"),
            c if c.is_ascii() => out.push(c),
            _ => {}
        }
    }
    out
}

/// \brief Text as the font can render it.
pub fn prepare(s: &str, font: Font) -> String {
    match font {
        Font::Bold18 | Font::Bold24 => fold_ascii(s),
        _ => String::from(s),
    }
}

/// \brief Rendered width in pixels of the prepared text.
pub fn width(s: &str, font: Font) -> i16 {
    let px: i32 = prepare(s, font)
        .chars()
        .map(|c| i32::from(font.char_advance(c)))
        .sum();
    i16::try_from(px).unwrap_or(i16::MAX)
}

/// \brief `s` unchanged if it fits `max_px`, else cut and ended with `..`.
pub fn truncate(s: &str, max_px: i16, font: Font) -> String {
    if width(s, font) <= max_px {
        return String::from(s);
    }
    let budget = i32::from(max_px - width(ELLIPSIS, font));
    let mut used = 0;
    let mut out = String::new();
    for c in prepare(s, font).chars() {
        used += i32::from(font.char_advance(c));
        if used > budget {
            break;
        }
        out.push(c);
    }
    let mut out = String::from(out.trim_end());
    if budget >= 0 {
        out.push_str(ELLIPSIS);
    }
    out
}

/// \brief Greedy word wrap into at most `max_lines` lines of `max_px`; `\n`
/// breaks lines, over-long words are cut, a cut last line ends in `..`.
pub fn wrap(s: &str, max_px: i16, font: Font, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut overflow = false;
    for para in s.split('\n') {
        let mut cur = String::new();
        for word in para.split(' ').filter(|w| !w.is_empty()) {
            let joined = if cur.is_empty() {
                String::from(word)
            } else {
                alloc::format!("{cur} {word}")
            };
            if width(&joined, font) <= max_px {
                cur = joined;
                continue;
            }
            if !cur.is_empty() {
                lines.push(core::mem::take(&mut cur));
            }
            cur = truncate(word, max_px, font);
        }
        lines.push(cur);
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        overflow = true;
    }
    if let (true, Some(last)) = (overflow, lines.last_mut()) {
        let cut = width(last, font) + width(ELLIPSIS, font) > max_px;
        let base = if cut {
            truncate(last, max_px - width(ELLIPSIS, font), font)
        } else {
            last.clone()
        };
        *last = alloc::format!("{}{ELLIPSIS}", base.trim_end_matches(ELLIPSIS));
    }
    lines
}

/// \brief First font of `fonts` (largest first) in which `s` fits `max_px`;
/// the last one otherwise.
pub fn fitting_font(s: &str, max_px: i16, fonts: &[Font]) -> Font {
    fonts
        .iter()
        .copied()
        .find(|&f| width(s, f) <= max_px)
        .or(fonts.last().copied())
        .unwrap_or(Font::Small)
}

/// \brief Drawing surface; `y` of text is the top of the text cell.
pub trait Painter {
    fn text(&mut self, x: i16, y: i16, s: &str, font: Font, inverted: bool);
    fn rect(&mut self, x: i16, y: i16, w: i16, h: i16, filled: bool);
    fn hline(&mut self, x: i16, y: i16, w: i16);
    fn bitmap(&mut self, x: i16, y: i16, bmp: &Bitmap);
    /// \brief Draw subsequent shapes and bitmaps in white (true) or black.
    fn set_ink_white(&mut self, white: bool);
}

/// \brief Text horizontally centered in `[x, x + w)`.
pub fn text_centered<P: Painter + ?Sized>(p: &mut P, x: i16, w: i16, y: i16, s: &str, font: Font) {
    let s = truncate(s, w, font);
    p.text(x + (w - width(&s, font)) / 2, y, &s, font, false);
}

/// \brief Text right-aligned to `right`.
pub fn text_right<P: Painter + ?Sized>(
    p: &mut P,
    right: i16,
    y: i16,
    s: &str,
    font: Font,
    inv: bool,
) {
    p.text(right - width(s, font), y, s, font, inv);
}

/// \brief One recorded draw call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Text {
        x: i16,
        y: i16,
        s: String,
        font: Font,
        inverted: bool,
    },
    Rect {
        x: i16,
        y: i16,
        w: i16,
        h: i16,
        filled: bool,
    },
    HLine {
        x: i16,
        y: i16,
        w: i16,
    },
    Bitmap {
        x: i16,
        y: i16,
        bmp: Bitmap,
    },
    InkWhite(bool),
}

impl Op {
    /// \brief Bounding box (x, y, w, h).
    pub fn bounds(&self) -> (i16, i16, i16, i16) {
        match self {
            Op::Text { x, y, s, font, .. } => (*x, *y, width(s, *font), font.cell_height()),
            Op::Rect { x, y, w, h, .. } => (*x, *y, *w, *h),
            Op::HLine { x, y, w } => (*x, *y, *w, 1),
            Op::Bitmap { x, y, bmp } => (*x, *y, bmp.w, bmp.h),
            Op::InkWhite(_) => (0, 0, 0, 0),
        }
    }
}

/// \brief Painter that records a frame, so it can be compared with the
/// previous one and replayed onto another painter.
#[derive(Default, Clone, PartialEq, Eq, Debug)]
pub struct Recorder {
    pub ops: Vec<Op>,
}

impl Recorder {
    /// \brief Draws every recorded call onto `p`.
    pub fn replay<P: Painter + ?Sized>(&self, p: &mut P) {
        for op in &self.ops {
            match op {
                Op::Text {
                    x,
                    y,
                    s,
                    font,
                    inverted,
                } => p.text(*x, *y, s, *font, *inverted),
                Op::Rect { x, y, w, h, filled } => p.rect(*x, *y, *w, *h, *filled),
                Op::HLine { x, y, w } => p.hline(*x, *y, *w),
                Op::Bitmap { x, y, bmp } => p.bitmap(*x, *y, bmp),
                Op::InkWhite(white) => p.set_ink_white(*white),
            }
        }
    }

    /// \brief Texts in call order.
    pub fn texts(&self) -> Vec<&str> {
        self.ops
            .iter()
            .filter_map(|o| match o {
                Op::Text { s, .. } => Some(s.as_str()),
                _ => None,
            })
            .collect()
    }
}

impl Painter for Recorder {
    fn text(&mut self, x: i16, y: i16, s: &str, font: Font, inverted: bool) {
        self.ops.push(Op::Text {
            x,
            y,
            s: String::from(s),
            font,
            inverted,
        });
    }
    fn rect(&mut self, x: i16, y: i16, w: i16, h: i16, filled: bool) {
        self.ops.push(Op::Rect { x, y, w, h, filled });
    }
    fn hline(&mut self, x: i16, y: i16, w: i16) {
        self.ops.push(Op::HLine { x, y, w });
    }
    fn bitmap(&mut self, x: i16, y: i16, bmp: &Bitmap) {
        self.ops.push(Op::Bitmap {
            x,
            y,
            bmp: bmp.clone(),
        });
    }
    fn set_ink_white(&mut self, white: bool) {
        self.ops.push(Op::InkWhite(white));
    }
}

/// \brief 1-bpp bitmap as `canvas::draw_bitmap` takes it: rows padded to
/// whole bytes, MSB first, a set bit is black.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bitmap {
    pub w: i16,
    pub h: i16,
    pub data: Vec<u8>,
}

impl Bitmap {
    /// \brief White bitmap of `w` x `h` pixels.
    pub fn new(w: i16, h: i16) -> Self {
        let (w, h) = (w.max(0), h.max(0));
        Self {
            w,
            h,
            data: vec![0; Self::stride_of(w) * h as usize],
        }
    }

    fn stride_of(w: i16) -> usize {
        (w as usize).div_ceil(BITS_PER_BYTE)
    }

    /// \brief Sets one pixel black; outside pixels are ignored.
    pub fn set(&mut self, x: i32, y: i32) {
        if (0..i32::from(self.w)).contains(&x) && (0..i32::from(self.h)).contains(&y) {
            let (x, y) = (x as usize, y as usize);
            self.data[y * Self::stride_of(self.w) + x / BITS_PER_BYTE] |=
                MSB >> (x % BITS_PER_BYTE);
        }
    }

    /// \brief Whether a pixel is black; outside pixels are white.
    pub fn get(&self, x: i32, y: i32) -> bool {
        if !(0..i32::from(self.w)).contains(&x) || !(0..i32::from(self.h)).contains(&y) {
            return false;
        }
        let (x, y) = (x as usize, y as usize);
        self.data[y * Self::stride_of(self.w) + x / BITS_PER_BYTE] & (MSB >> (x % BITS_PER_BYTE))
            != 0
    }

    /// \brief Fills a rectangle black.
    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.set(xx, yy);
            }
        }
    }

    /// \brief Draws a line `thickness` pixels wide (Bresenham, square pen).
    pub fn line(&mut self, from: (i32, i32), to: (i32, i32), thickness: i32) {
        let (mut x, mut y) = from;
        let (dx, dy) = ((to.0 - x).abs(), -(to.1 - y).abs());
        let (sx, sy) = ((to.0 - x).signum(), (to.1 - y).signum());
        let mut err = dx + dy;
        let lo = -(thickness - 1) / 2;
        loop {
            self.fill(x + lo, y + lo, thickness, thickness);
            if (x, y) == to {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// \brief Fills the triangle through three points.
    pub fn triangle(&mut self, a: (i32, i32), b: (i32, i32), c: (i32, i32)) {
        let edge = |p: (i32, i32), q: (i32, i32), r: (i32, i32)| {
            (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0)
        };
        let area = edge(a, b, c);
        if area == 0 {
            return;
        }
        let (x0, x1) = (a.0.min(b.0).min(c.0), a.0.max(b.0).max(c.0));
        let (y0, y1) = (a.1.min(b.1).min(c.1), a.1.max(b.1).max(c.1));
        for y in y0..=y1 {
            for x in x0..=x1 {
                let w = [edge(b, c, (x, y)), edge(c, a, (x, y)), edge(a, b, (x, y))];
                if w.iter().all(|&e| e * area.signum() >= 0) {
                    self.set(x, y);
                }
            }
        }
    }

    /// \brief Number of black pixels.
    pub fn ink_count(&self) -> u32 {
        self.data.iter().map(|b| b.count_ones()).sum()
    }
}

#[cfg(target_arch = "wasm32")]
pub use canvas_painter::CanvasPainter;

#[cfg(target_arch = "wasm32")]
mod canvas_painter {
    use super::{prepare, Bitmap, Font, Painter};
    use cdc_badge_plugin::{canvas, Error, Result};

    /// \brief Painter that queues every call on the pushed canvas.
    ///
    /// Font, text color and ink are only sent when they change, which keeps
    /// the display list short. Start one per frame, right after
    /// `canvas::clear`; `error` keeps the first failed SDK call.
    #[derive(Default)]
    pub struct CanvasPainter {
        pub error: Option<Error>,
        font: Option<Font>,
        inverted: Option<bool>,
        ink_white: bool,
    }

    impl CanvasPainter {
        fn note(&mut self, r: Result<()>) {
            if let (Err(e), None) = (r, self.error) {
                self.error = Some(e);
            }
        }

        fn font_id(font: Font) -> u8 {
            match font {
                Font::Small => canvas::FONT_BUILTIN,
                Font::Bold9 => canvas::FONT_BOLD_9PT,
                Font::Bold12 => canvas::FONT_BOLD_12PT,
                Font::Bold18 => canvas::FONT_BOLD_18PT,
                Font::Bold24 => canvas::FONT_BOLD_24PT,
            }
        }
    }

    impl Painter for CanvasPainter {
        fn text(&mut self, x: i16, y: i16, s: &str, font: Font, inverted: bool) {
            if self.font != Some(font) {
                let r = canvas::set_font(Self::font_id(font));
                self.note(r);
                self.font = Some(font);
            }
            if self.inverted != Some(inverted) {
                let r = canvas::set_text_inverted(inverted);
                self.note(r);
                self.inverted = Some(inverted);
            }
            // The builtin font draws from the cell top, the bold fonts from the baseline.
            let y = if font == Font::Small {
                y
            } else {
                y + font.ascent()
            };
            let r = canvas::draw_text(x, y, &prepare(s, font));
            self.note(r);
        }
        fn rect(&mut self, x: i16, y: i16, w: i16, h: i16, filled: bool) {
            let r = canvas::draw_rect(x, y, w, h, filled);
            self.note(r);
        }
        fn hline(&mut self, x: i16, y: i16, w: i16) {
            let r = canvas::hline(x, y, w);
            self.note(r);
        }
        fn bitmap(&mut self, x: i16, y: i16, bmp: &Bitmap) {
            let r = canvas::draw_bitmap(x, y, bmp.w, bmp.h, &bmp.data);
            self.note(r);
        }
        fn set_ink_white(&mut self, white: bool) {
            if self.ink_white != white {
                let r = canvas::set_ink_white(white);
                self.note(r);
                self.ink_white = white;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_and_fold() {
        assert_eq!(width("abc", Font::Small), 18);
        assert_eq!(width("Nähe", Font::Bold18), 5 * 21);
        assert_eq!(width("Nähe", Font::Bold9), 4 * 11);
        assert_eq!(width("q", Font::Bold18), 22);
    }

    #[test]
    fn truncate_never_wider() {
        for font in [Font::Small, Font::Bold9, Font::Bold18] {
            for max in 0..120 {
                let t = truncate("Hello wonderful world", max, font);
                assert!(width(&t, font) <= max, "{font:?} {max} {t}");
            }
        }
        assert_eq!(truncate("Hello world", 42, Font::Small), "Hello..");
        assert_eq!(truncate("Hi", 42, Font::Small), "Hi");
    }

    #[test]
    fn wrap_words_lines_and_cut() {
        assert_eq!(wrap("aa bb cc", 30, Font::Small, 3), ["aa bb", "cc"]);
        assert_eq!(wrap("a\n\nb", 60, Font::Small, 5), ["a", "", "b"]);
        assert_eq!(wrap("abcdefghij", 24, Font::Small, 2), ["ab.."]);
        assert_eq!(
            wrap("aa bb cc dd ee", 48, Font::Small, 2),
            ["aa bb cc", "dd ee"]
        );
        assert_eq!(
            wrap("aa bb cc dd ee ff gg", 48, Font::Small, 2),
            ["aa bb cc", "dd e.."]
        );
        for n in 0..40 {
            for l in wrap(&"Wörter ".repeat(n), 100, Font::Bold9, 3) {
                assert!(width(&l, Font::Bold9) <= 100, "{l}");
            }
        }
    }

    #[test]
    fn fitting_font_falls_back() {
        let fonts = [Font::Bold18, Font::Bold12, Font::Small];
        assert_eq!(fitting_font("abc", 100, &fonts), Font::Bold18);
        assert_eq!(fitting_font("abcdefgh", 120, &fonts), Font::Bold12);
        assert_eq!(
            fitting_font("abcdefghijklmnopqrstuvwxyz", 50, &fonts),
            Font::Small
        );
    }

    #[test]
    fn bitmap_pixels_and_stride() {
        let mut b = Bitmap::new(10, 2);
        assert_eq!(b.data.len(), 4);
        b.set(0, 0);
        b.set(9, 1);
        b.set(10, 0);
        b.set(-1, 0);
        assert_eq!(b.data, [0x80, 0, 0, 0x40]);
        assert!(b.get(9, 1) && !b.get(8, 1));
        assert_eq!(b.ink_count(), 2);
    }

    #[test]
    fn bitmap_line_and_triangle() {
        let mut b = Bitmap::new(8, 8);
        b.line((0, 0), (7, 7), 1);
        assert_eq!(b.ink_count(), 8);
        let mut t = Bitmap::new(8, 8);
        t.triangle((0, 0), (7, 0), (0, 7));
        assert!(t.get(0, 0) && t.get(7, 0) && t.get(0, 7) && !t.get(7, 7));
    }

    #[test]
    fn recorder_replays_identically() {
        let mut a = Recorder::default();
        a.text(1, 2, "x", Font::Bold9, true);
        a.rect(0, 0, 5, 5, false);
        a.bitmap(3, 3, &Bitmap::new(4, 4));
        let mut b = Recorder::default();
        a.replay(&mut b);
        assert_eq!(a, b);
    }
}
