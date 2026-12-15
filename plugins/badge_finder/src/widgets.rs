//! \file
//! \brief Screen parts shared by the views: header, footer, tags, the
//! segmented strength bar, the pixel-font code, trend icons, the sparkline,
//! signal bars and icons. Many-pixel graphics are built as one bitmap each so a screen
//! stays far below the display-list limit of the canvas.

use crate::estimate::{Code, Trend, SCORE_MAX};
use crate::gfx::{text_right, truncate, width, Bitmap, Font, Painter, SCREEN_W};
use crate::scan::BARS;

/// Height of the header band; its rule sits on this row.
pub const HEADER_H: i16 = 19;
/// Row of the footer rule.
pub const FOOTER_Y: i16 = 114;
/// Top of the footer text.
const FOOTER_TEXT_Y: i16 = 117;
/// Left and right margin of header, footer and body.
pub const MARGIN: i16 = 4;
/// Top of the small header text, aligned to the Bold9 caps.
pub const HEADER_SMALL_Y: i16 = 6;
/// Gap between the header code and the name after it.
const HEADER_GAP: i16 = 6;
/// Padding of a tag around its text.
const TAG_PAD: i16 = 2;

/// Segments of the strength bar.
pub const SEGMENTS: usize = 12;
/// Width of one strength segment.
const SEG_W: i16 = 20;
/// Gap between strength segments.
const SEG_GAP: i16 = 4;
/// Height of the first strength segment.
const SEG_MIN_H: i16 = 8;
/// Height of the last strength segment.
pub const SEG_MAX_H: i16 = 26;

/// Glyph columns of the pixel font.
const GLYPH_W: i16 = 5;
/// Glyph rows of the pixel font.
const GLYPH_H: i16 = 7;
/// Pixel-font cells per glyph including the gap after it.
const GLYPH_PITCH: i16 = GLYPH_W + 1;
/// Pixel-font glyphs of `estimate::CODE_ALPHABET`, column-major, bit 0 is
/// the top row (the builtin font's shapes).
const GLYPHS: [[u8; GLYPH_W as usize]; 32] = [
    [0x3E, 0x51, 0x49, 0x45, 0x3E], // 0
    [0x00, 0x42, 0x7F, 0x40, 0x00], // 1
    [0x72, 0x49, 0x49, 0x49, 0x46], // 2
    [0x21, 0x41, 0x49, 0x4D, 0x33], // 3
    [0x18, 0x14, 0x12, 0x7F, 0x10], // 4
    [0x27, 0x45, 0x45, 0x45, 0x39], // 5
    [0x3C, 0x4A, 0x49, 0x49, 0x31], // 6
    [0x41, 0x21, 0x11, 0x09, 0x07], // 7
    [0x36, 0x49, 0x49, 0x49, 0x36], // 8
    [0x46, 0x49, 0x49, 0x29, 0x1E], // 9
    [0x7C, 0x12, 0x11, 0x12, 0x7C], // A
    [0x7F, 0x49, 0x49, 0x49, 0x36], // B
    [0x3E, 0x41, 0x41, 0x41, 0x22], // C
    [0x7F, 0x41, 0x41, 0x41, 0x3E], // D
    [0x7F, 0x49, 0x49, 0x49, 0x41], // E
    [0x7F, 0x09, 0x09, 0x09, 0x01], // F
    [0x3E, 0x41, 0x41, 0x51, 0x73], // G
    [0x7F, 0x08, 0x08, 0x08, 0x7F], // H
    [0x20, 0x40, 0x41, 0x3F, 0x01], // J
    [0x7F, 0x08, 0x14, 0x22, 0x41], // K
    [0x7F, 0x02, 0x1C, 0x02, 0x7F], // M
    [0x7F, 0x04, 0x08, 0x10, 0x7F], // N
    [0x7F, 0x09, 0x09, 0x09, 0x06], // P
    [0x3E, 0x41, 0x51, 0x21, 0x5E], // Q
    [0x7F, 0x09, 0x19, 0x29, 0x46], // R
    [0x26, 0x49, 0x49, 0x49, 0x32], // S
    [0x03, 0x01, 0x7F, 0x01, 0x03], // T
    [0x1F, 0x20, 0x40, 0x20, 0x1F], // V
    [0x3F, 0x40, 0x38, 0x40, 0x3F], // W
    [0x63, 0x14, 0x08, 0x14, 0x63], // X
    [0x03, 0x04, 0x78, 0x04, 0x03], // Y
    [0x61, 0x59, 0x49, 0x4D, 0x43], // Z
];

/// Side of the square trend icon.
pub const TREND_ICON: i16 = 30;
/// Ink pixel of the trend icon art.
const ART_INK: u8 = b'#';

/// Flame of the warmer trend.
const FLAME_ART: [&str; TREND_ICON as usize] = [
    ".............#................",
    ".............#................",
    "............###...............",
    "............####..............",
    "...........######.............",
    "...........######..........#..",
    "..........########.........#..",
    ".........##########.......##..",
    "...#.....###########.....###..",
    "...##....###########....#####.",
    "...###..#############..######.",
    "...####.#############.#######.",
    "..###########################.",
    "..###############.###########.",
    "..###############.###########.",
    "..##############..###########.",
    "..#############....##########.",
    "..############.....##########.",
    "..############......#########.",
    "..###########.......#########.",
    "..##########........#########.",
    "..##########........#########.",
    "..##########........########..",
    "...########.........########..",
    "...########.........########..",
    "...########.........#######...",
    "....#######.........######....",
    ".....#######.......##.#.......",
    "........#..##.....##..........",
    "...............#..............",
];

/// Snowflake of the colder trend.
const SNOWFLAKE_ART: [&str; TREND_ICON as usize] = [
    "..............................",
    "..............................",
    "..............##..............",
    "..............##..............",
    "............#.##.#............",
    ".............####.............",
    "..............##..............",
    ".......#......##......#.......",
    "...##..#......##......#..##...",
    "....#####.....##.....#.###....",
    "......###.....##.....###......",
    "......#####...##...######.....",
    "....###...##########....##....",
    "............######............",
    "............#####.............",
    "............######............",
    "..........##########..........",
    "....##...###..##..###..###....",
    ".....#####....##....####......",
    ".....####.....##.....####.....",
    "....###.#.....##.....##.##....",
    "...##..#......##......#...#...",
    ".......#......##......#.......",
    ".............###..............",
    ".............####.............",
    "............#.##.#............",
    "..............##..............",
    "..............##..............",
    "..............##..............",
    "..............................",
];

/// Equals sign of the steady trend.
const EQUALS_ART: [&str; TREND_ICON as usize] = [
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "...########################...",
    "...########################...",
    "...########################...",
    "...########################...",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "...########################...",
    "...########################...",
    "...########################...",
    "...########################...",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
    "..............................",
];

/// Pixels per sparkline sample including the gap.
pub const SPARK_PITCH: i16 = 4;
/// Width of one sparkline column.
const SPARK_COL: i32 = 3;
/// Spacing of the dots that mark a sample without signal.
const SPARK_DOT_STEP: i32 = 2;

/// Width of the broadcast icon.
pub const BROADCAST_W: i16 = 13;
/// Rows of the broadcast icon, the leftmost pixel in bit 12.
const BROADCAST: [u16; 9] = [
    0b0100000000010,
    0b1001000001001,
    0b1010001000101,
    0b1010011100101,
    0b1010001000101,
    0b1001001001001,
    0b0100001000010,
    0b0000001000000,
    0b0000011100000,
];

/// Width of one signal bar.
const SIGNAL_BAR_W: i32 = 3;
/// Gap between signal bars.
const SIGNAL_BAR_GAP: i32 = 1;
/// Height of the lowest signal bar.
const SIGNAL_BAR_MIN_H: i32 = 3;
/// Height added per signal bar.
const SIGNAL_BAR_STEP: i32 = 2;
/// Width of the signal bars.
pub const SIGNAL_W: i16 = (BARS as i32 * (SIGNAL_BAR_W + SIGNAL_BAR_GAP) - SIGNAL_BAR_GAP) as i16;
/// Height of the signal bars.
pub const SIGNAL_H: i16 = (SIGNAL_BAR_MIN_H + (BARS as i32 - 1) * SIGNAL_BAR_STEP) as i16;

/// \brief The code as ASCII text.
pub fn code_str(code: &Code) -> &str {
    core::str::from_utf8(code).unwrap_or("????")
}

/// \brief Header band: bold `main` (the code) and small `sub` (a name) after
/// it, leaving `right_w` pixels at the right edge for the caller; inverted as
/// a black band for emphasis.
pub fn header<P: Painter + ?Sized>(p: &mut P, main: &str, sub: &str, right_w: i16, inverted: bool) {
    if inverted {
        p.rect(0, 0, SCREEN_W, HEADER_H, true);
    } else {
        p.hline(0, HEADER_H, SCREEN_W);
    }
    let mut x = MARGIN;
    if !main.is_empty() {
        p.text(x, 0, main, Font::Bold9, inverted);
        x += width(main, Font::Bold9) + HEADER_GAP;
    }
    let sub_w = SCREEN_W - MARGIN - right_w - HEADER_GAP - x;
    p.text(
        x,
        HEADER_SMALL_Y,
        &truncate(sub, sub_w, Font::Small),
        Font::Small,
        inverted,
    );
}

/// \brief Header with a small text at the right edge.
pub fn header_with_right<P: Painter + ?Sized>(p: &mut P, main: &str, sub: &str, right: &str) {
    header(p, main, sub, width(right, Font::Small), false);
    header_right(p, SCREEN_W - MARGIN, right, false);
}

/// \brief Small header text ending at `right`.
/// \return Left edge of the text.
pub fn header_right<P: Painter + ?Sized>(p: &mut P, right: i16, s: &str, inverted: bool) -> i16 {
    text_right(p, right, HEADER_SMALL_Y, s, Font::Small, inverted);
    right - width(s, Font::Small)
}

/// \brief Width of a `tag` with `label`.
pub fn tag_width(label: &str) -> i16 {
    width(label, Font::Small) + 2 * TAG_PAD + 1
}

/// \brief Footer rule and key hints.
pub fn footer<P: Painter + ?Sized>(p: &mut P, hint: &str) {
    p.hline(0, FOOTER_Y, SCREEN_W);
    let hint = truncate(hint, SCREEN_W - 2 * MARGIN, Font::Small);
    p.text(MARGIN, FOOTER_TEXT_Y, &hint, Font::Small, false);
}

/// \brief Small boxed label ending at `right`; `filled` draws it white on black.
/// \return Left edge of the tag.
pub fn tag<P: Painter + ?Sized>(p: &mut P, right: i16, y: i16, label: &str, filled: bool) -> i16 {
    let w = tag_width(label);
    let h = Font::Small.cell_height() + 2 * TAG_PAD;
    let x = right - w;
    p.rect(x, y, w, h, filled);
    p.text(x + TAG_PAD + 1, y + TAG_PAD, label, Font::Small, filled);
    x
}

/// \brief Lit strength segments for a score; any signal lights one.
pub fn lit_segments(score: Option<u8>) -> usize {
    let Some(s) = score else { return 0 };
    let s = usize::from(s.min(SCORE_MAX));
    (s * SEGMENTS).div_ceil(usize::from(SCORE_MAX))
}

/// \brief Total width of the strength bar.
pub const fn strength_bar_width() -> i16 {
    SEGMENTS as i16 * SEG_W + (SEGMENTS as i16 - 1) * SEG_GAP
}

/// \brief Segmented strength bar with rising segment heights, bottom-aligned
/// to `bottom`, starting at `x`.
pub fn strength_bar<P: Painter + ?Sized>(p: &mut P, x: i16, bottom: i16, score: Option<u8>) {
    let lit = lit_segments(score);
    let steps = SEGMENTS as i16 - 1;
    for i in 0..SEGMENTS {
        let k = i as i16;
        let h = SEG_MIN_H + (SEG_MAX_H - SEG_MIN_H) * k / steps;
        p.rect(x + k * (SEG_W + SEG_GAP), bottom - h, SEG_W, h, i < lit);
    }
}

/// \brief Largest pixel-font scale at which `chars` glyphs fit the box.
pub fn code_scale(chars: usize, max_w: i16, max_h: i16) -> i16 {
    let cells_w = (chars as i16 * GLYPH_PITCH - 1).max(1);
    (max_w / cells_w).min(max_h / GLYPH_H).max(1)
}

/// \brief The code in the pixel font, each font pixel `scale` x `scale`.
pub fn code_bitmap(code: &Code, scale: i16) -> Bitmap {
    let n = code.len() as i16;
    let s = i32::from(scale);
    let mut b = Bitmap::new((n * GLYPH_PITCH - 1) * scale, GLYPH_H * scale);
    for (i, &c) in code.iter().enumerate() {
        let Some(glyph) = crate::estimate::CODE_ALPHABET.iter().position(|&a| a == c) else {
            continue;
        };
        let x0 = i32::from(i as i16 * GLYPH_PITCH) * s;
        for (col, bits) in GLYPHS[glyph].iter().enumerate() {
            for row in 0..GLYPH_H {
                if bits >> row & 1 == 1 {
                    b.fill(x0 + col as i32 * s, i32::from(row) * s, s, s);
                }
            }
        }
    }
    b
}

/// \brief Trend icon in the hot-and-cold picture: a flame for warmer, a
/// snowflake for colder, an equals sign for steady. None of them points in a
/// direction.
pub fn trend_icon(trend: Trend) -> Bitmap {
    let art = match trend {
        Trend::Warmer => &FLAME_ART,
        Trend::Colder => &SNOWFLAKE_ART,
        Trend::Steady => &EQUALS_ART,
    };
    let mut b = Bitmap::new(TREND_ICON, TREND_ICON);
    for (y, row) in (0i32..).zip(art.iter()) {
        for (x, &px) in (0i32..).zip(row.as_bytes()) {
            if px == ART_INK {
                b.set(x, y);
            }
        }
    }
    b
}

/// \brief Sparkline of scores, oldest left: one column per sample, a dotted
/// baseline where a sample had no signal.
pub fn sparkline(samples: &[Option<u8>], h: i16) -> Bitmap {
    let mut b = Bitmap::new(samples.len() as i16 * SPARK_PITCH, h);
    let h = i32::from(h);
    for (i, sample) in samples.iter().enumerate() {
        let x = i as i32 * i32::from(SPARK_PITCH);
        match sample {
            Some(s) => {
                let bar = (i32::from(*s) * h / i32::from(SCORE_MAX)).max(1);
                b.fill(x, h - bar, SPARK_COL, bar);
            }
            None => {
                for dx in (0..i32::from(SPARK_PITCH)).step_by(SPARK_DOT_STEP as usize) {
                    b.set(x + dx, h - 1);
                }
            }
        }
    }
    b
}

/// \brief Broadcast icon (mast with radio waves), each pixel `scale` x `scale`.
pub fn broadcast_icon(scale: i16) -> Bitmap {
    let s = i32::from(scale);
    let mut b = Bitmap::new(BROADCAST_W * scale, BROADCAST.len() as i16 * scale);
    for (y, row) in (0i32..).zip(BROADCAST.iter()) {
        for x in 0..BROADCAST_W {
            if row >> (BROADCAST_W - 1 - x) & 1 == 1 {
                b.fill(i32::from(x) * s, y * s, s, s);
            }
        }
    }
    b
}

/// \brief `BARS` rising signal bars, `lit` of them filled; an unlit bar
/// shows as its bottom row.
pub fn signal_bars(lit: u8) -> Bitmap {
    let mut b = Bitmap::new(SIGNAL_W, SIGNAL_H);
    let bottom = i32::from(SIGNAL_H);
    for i in 0..i32::from(BARS) {
        let x = i * (SIGNAL_BAR_W + SIGNAL_BAR_GAP);
        let h = if i < i32::from(lit) {
            SIGNAL_BAR_MIN_H + i * SIGNAL_BAR_STEP
        } else {
            1
        };
        b.fill(x, bottom - h, SIGNAL_BAR_W, h);
    }
    b
}

/// \brief Outlined progress bar filled to `num / den`.
pub fn progress<P: Painter + ?Sized>(
    p: &mut P,
    x: i16,
    y: i16,
    w: i16,
    h: i16,
    num: u32,
    den: u32,
) {
    p.rect(x, y, w, h, false);
    let inner = i32::from(w - 4);
    let fill = if den == 0 {
        0
    } else {
        (inner * num.min(den) as i32 / den as i32) as i16
    };
    if fill > 0 {
        p.rect(x + 2, y + 2, fill, h - 4, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Recorder;

    #[test]
    fn segments_from_score() {
        assert_eq!(lit_segments(None), 0);
        assert_eq!(lit_segments(Some(0)), 0);
        assert_eq!(lit_segments(Some(1)), 1);
        assert_eq!(lit_segments(Some(50)), 6);
        assert_eq!(lit_segments(Some(99)), SEGMENTS);
        assert_eq!(lit_segments(Some(SCORE_MAX)), SEGMENTS);
    }

    #[test]
    fn strength_bar_fits_screen() {
        assert!(strength_bar_width() <= SCREEN_W - 2 * MARGIN);
        let mut r = Recorder::default();
        strength_bar(&mut r, MARGIN, 50, Some(50));
        assert_eq!(r.ops.len(), SEGMENTS);
    }

    #[test]
    fn code_scale_biggest_that_fits() {
        assert_eq!(code_scale(4, 288, 56), 8);
        assert_eq!(code_scale(4, 100, 56), 4);
        assert_eq!(code_scale(4, 1, 1), 1);
    }

    #[test]
    fn code_bitmap_renders_glyphs() {
        let b = code_bitmap(b"7K2Q", 2);
        assert_eq!((b.w, b.h), (46, 14));
        // Top row of '7' is fully set: columns 0 and 4 have bit 0 set.
        assert!(b.get(0, 0) && b.get(9, 0));
        let zero = code_bitmap(b"0000", 1);
        let one = code_bitmap(b"1111", 1);
        assert!(zero.ink_count() > one.ink_count());
    }

    #[test]
    fn trend_icons_differ_and_fill_their_box() {
        let icons = [Trend::Warmer, Trend::Colder, Trend::Steady].map(trend_icon);
        assert_ne!(icons[0], icons[1]);
        assert_ne!(icons[1], icons[2]);
        assert_ne!(icons[0], icons[2]);
        for art in [&FLAME_ART, &SNOWFLAKE_ART, &EQUALS_ART] {
            assert!(art.iter().all(|r| r.len() == TREND_ICON as usize));
            assert!(art.iter().any(|r| r.bytes().any(|b| b == ART_INK)));
        }
    }

    #[test]
    fn broadcast_icon_scales() {
        let one = broadcast_icon(1);
        let three = broadcast_icon(3);
        assert_eq!((three.w, three.h), (one.w * 3, one.h * 3));
        assert_eq!(three.ink_count(), one.ink_count() * 9);
    }

    #[test]
    fn signal_bars_rise() {
        let none = signal_bars(0);
        assert_eq!(none.ink_count(), BARS as u32 * SIGNAL_BAR_W as u32);
        let full = signal_bars(BARS);
        assert!(full.get(i32::from(SIGNAL_W) - 1, 0));
        assert!(!full.get(0, 0) && full.get(0, i32::from(SIGNAL_H) - 1));
        assert!(signal_bars(2).ink_count() < full.ink_count());
    }

    #[test]
    fn sparkline_columns() {
        let b = sparkline(&[Some(100), None, Some(0)], 10);
        assert_eq!(b.w, 3 * SPARK_PITCH);
        assert!(b.get(0, 0));
        assert!(b.get(4, 9) && !b.get(4, 8));
        assert!(b.get(8, 9) && !b.get(8, 8));
    }
}
