//! \file
//! \brief Monospace text measuring, folding, truncating and wrapping.

use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::canvas;

const ELLIPSIS: &str = "..";
/// Bold18 glyph that advances one pixel more than the nominal advance.
const BOLD18_WIDE_GLYPH: char = 'q';
/// Extra pixels of `BOLD18_WIDE_GLYPH` over the nominal Bold18 advance.
const BOLD18_WIDE_EXTRA_PX: i16 = 1;

/// \brief Badge fonts; all are monospace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Font {
    Small,
    Bold9,
    Bold12,
    Bold18,
    Bold24,
}

impl Font {
    /// \brief SDK font id.
    pub fn id(self) -> u8 {
        match self {
            Font::Small => canvas::FONT_BUILTIN,
            Font::Bold9 => canvas::FONT_BOLD_9PT,
            Font::Bold12 => canvas::FONT_BOLD_12PT,
            Font::Bold18 => canvas::FONT_BOLD_18PT,
            Font::Bold24 => canvas::FONT_BOLD_24PT,
        }
    }

    /// \brief Pixels per character; Bold18 'q' advances 22 px.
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
    pub fn char_advance(self, c: char) -> i16 {
        if self == Font::Bold18 && c == BOLD18_WIDE_GLYPH {
            self.advance() + BOLD18_WIDE_EXTRA_PX
        } else {
            self.advance()
        }
    }

    /// \brief Characters per `max_px`.
    fn capacity(self, max_px: i16) -> usize {
        (max_px.max(0) / self.advance()) as usize
    }
}

/// \brief Replace umlauts and ss by ASCII digraphs, drop other non-ASCII.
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

/// \brief Rendered width in pixels, saturating at `i16::MAX`.
pub fn width(s: &str, font: Font) -> i16 {
    let px: i32 = s.chars().map(|c| i32::from(font.char_advance(c))).sum();
    i16::try_from(px).unwrap_or(i16::MAX)
}

/// \brief Longest prefix of `s` that is at most `max_px` wide.
fn prefix_fitting(s: &str, max_px: i16, font: Font) -> &str {
    let mut used = 0i32;
    for (i, c) in s.char_indices() {
        used += i32::from(font.char_advance(c));
        if used > i32::from(max_px) {
            return &s[..i];
        }
    }
    s
}

/// \brief Cut `s` so that it plus `..` fits `max_px`, then append `..`; if
/// `..` itself does not fit, only the characters that fit.
fn ellipsize(s: &str, max_px: i16, font: Font) -> String {
    let dots_px = width(ELLIPSIS, font);
    if max_px < dots_px {
        return String::from(prefix_fitting(s, max_px, font));
    }
    let mut out = String::from(prefix_fitting(s, max_px - dots_px, font).trim_end());
    out.push_str(ELLIPSIS);
    out
}

/// \brief `s` unchanged if it fits, else cut and ended with `..`.
pub fn truncate(s: &str, max_px: i16, font: Font) -> String {
    if width(s, font) <= max_px {
        String::from(s)
    } else {
        ellipsize(s, max_px, font)
    }
}

/// \brief Greedy word wrap of one paragraph into `out`.
fn wrap_paragraph(p: &str, cap: usize, out: &mut Vec<String>) {
    let mut cur = String::new();
    let mut cur_len = 0usize;
    let mut any = false;
    for word in p.split(' ').filter(|w| !w.is_empty()) {
        any = true;
        let wl = word.chars().count();
        if wl > cap {
            if cur_len > 0 {
                out.push(core::mem::take(&mut cur));
            }
            let chars: Vec<char> = word.chars().collect();
            let mut chunks = chars.chunks(cap).peekable();
            while let Some(chunk) = chunks.next() {
                let piece: String = chunk.iter().collect();
                if chunks.peek().is_some() {
                    out.push(piece);
                } else {
                    cur_len = chunk.len();
                    cur = piece;
                }
            }
        } else if cur_len == 0 {
            cur = String::from(word);
            cur_len = wl;
        } else if cur_len + 1 + wl <= cap {
            cur.push(' ');
            cur.push_str(word);
            cur_len += 1 + wl;
        } else {
            out.push(core::mem::replace(&mut cur, String::from(word)));
            cur_len = wl;
        }
    }
    if cur_len > 0 || !any {
        out.push(cur);
    }
}

/// \brief Word wrap into at most `max_lines` lines of `max_px`; `\n` breaks
/// lines, over-long words are hard-broken, a cut last line ends in `..`.
pub fn wrap(s: &str, max_px: i16, font: Font, max_lines: usize) -> Vec<String> {
    let cap = font.capacity(max_px);
    let mut lines = Vec::new();
    if cap == 0 || max_lines == 0 {
        return lines;
    }
    for p in s.split('\n') {
        wrap_paragraph(p, cap, &mut lines);
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        let last = lines.pop().unwrap_or_default();
        lines.push(ellipsize(&last, max_px, font));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::micro;
    use alloc::vec;

    #[test]
    fn truncate_fits() {
        assert_eq!(truncate("Hello world", 42, Font::Small), "Hello..");
    }
    #[test]
    fn wrap_long_word() {
        assert_eq!(
            wrap("abcdefghij", 24, Font::Small, 5),
            vec!["abcd", "efgh", "ij"]
        );
    }
    #[test]
    fn wrap_cut_last() {
        assert_eq!(wrap("aa bb cc dd", 30, Font::Small, 1), vec!["aa.."]);
    }
    #[test]
    fn umlaut_big() {
        assert_eq!(prepare("Grüße", Font::Bold18), "Gruesse");
    }
    #[test]
    fn never_wider() {
        for n in 0..120 {
            for l in wrap(&"Wörter ".repeat(n), 100, Font::Bold9, 4) {
                assert!(width(&l, Font::Bold9) <= 100);
            }
        }
    }
    #[test]
    fn ellipsize_never_wider() {
        for font in [
            Font::Small,
            Font::Bold9,
            Font::Bold12,
            Font::Bold18,
            Font::Bold24,
        ] {
            for max_px in 0..120i16 {
                for text in ["Hello world", "qqqqqqqqqq", "a", ""] {
                    let t = truncate(text, max_px, font);
                    assert!(width(&t, font) <= max_px, "{font:?} {max_px} {t:?}");
                }
            }
        }
    }
    #[test]
    fn ellipsize_tiny_capacity() {
        assert_eq!(truncate("Hello", 11, Font::Small), "H");
        assert_eq!(truncate("Hello", 5, Font::Small), "");
        assert_eq!(truncate("Hello", 0, Font::Small), "");
        assert_eq!(truncate("Hello", 12, Font::Small), "..");
    }
    #[test]
    fn width_saturates() {
        assert_eq!(width(&"x".repeat(40_000), Font::Small), i16::MAX);
    }
    #[test]
    fn bold18_q_is_wider() {
        assert_eq!(width("q", Font::Bold18), 22);
        assert_eq!(width("qa", Font::Bold18), 43);
        assert_eq!(width("q", Font::Bold9), 11);
    }
    #[test]
    fn micro_width() {
        assert_eq!(micro::width("18"), 7);
    }
    #[test]
    fn newline_breaks() {
        assert_eq!(wrap("a\n\nb", 60, Font::Small, 5), vec!["a", "", "b"]);
    }
    #[test]
    fn fold_drops_other() {
        assert_eq!(fold_ascii("Äx€Ü"), "AexUe");
    }

    #[test]
    fn cell_metrics() {
        let m = |f: Font| (f.ascent(), f.cell_height());
        assert_eq!(m(Font::Small), (8, 8));
        assert_eq!(m(Font::Bold9), (14, 19));
        assert_eq!(m(Font::Bold12), (18, 24));
        assert_eq!(m(Font::Bold18), (23, 31));
        assert_eq!(m(Font::Bold24), (32, 42));
    }
}
