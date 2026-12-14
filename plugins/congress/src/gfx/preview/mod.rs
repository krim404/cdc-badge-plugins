//! \file
//! \brief Host-only bitmap painter that renders screens to PNG for design review.

mod fonts;

use super::paint::Painter;
use super::text::{prepare, Font};
use super::{SCREEN_H, SCREEN_W};
use fonts::Glyph;
use std::fs::File;
use std::io::{self, BufWriter};
use std::path::Path;

const W: usize = SCREEN_W as usize;
const H: usize = SCREEN_H as usize;
const PAPER: u8 = 0xEE;
const INK: u8 = 0x14;
const GLCD_COLS: usize = 5;
const GLCD_CELL_W: i16 = 6;
const GLCD_ROWS: i16 = 8;
const CP437_HIGH_BASE: u32 = 0x80;
const ASCII_LIMIT: u32 = 0x80;
const BITS_PER_BYTE: usize = 8;

/// \brief Painter into a 296x128 1-bit buffer (true = ink).
pub struct BitmapPainter {
    px: Vec<bool>,
    ink_white: bool,
}

impl Default for BitmapPainter {
    fn default() -> Self {
        Self::new()
    }
}

struct BoldFont {
    first: u32,
    bitmap: &'static [u8],
    glyphs: &'static [Glyph],
}

fn bold_font(font: Font) -> BoldFont {
    match font {
        Font::Bold9 => BoldFont {
            first: fonts::BOLD9_FIRST.into(),
            bitmap: &fonts::BOLD9_BITMAP,
            glyphs: &fonts::BOLD9_GLYPHS,
        },
        Font::Bold12 => BoldFont {
            first: fonts::BOLD12_FIRST.into(),
            bitmap: &fonts::BOLD12_BITMAP,
            glyphs: &fonts::BOLD12_GLYPHS,
        },
        Font::Bold18 => BoldFont {
            first: fonts::BOLD18_FIRST.into(),
            bitmap: &fonts::BOLD18_BITMAP,
            glyphs: &fonts::BOLD18_GLYPHS,
        },
        Font::Bold24 | Font::Small => BoldFont {
            first: fonts::BOLD24_FIRST.into(),
            bitmap: &fonts::BOLD24_BITMAP,
            glyphs: &fonts::BOLD24_GLYPHS,
        },
    }
}

/// \brief CP437 byte of a character, `None` if the builtin font has no glyph.
fn cp437_byte(c: char) -> Option<u8> {
    let cp = u32::from(c);
    if cp < ASCII_LIMIT {
        return Some(cp as u8);
    }
    let idx = fonts::CP437_HIGH.iter().position(|&u| u32::from(u) == cp)?;
    Some((CP437_HIGH_BASE as usize + idx) as u8)
}

impl BitmapPainter {
    pub fn new() -> Self {
        Self {
            px: vec![false; W * H],
            ink_white: false,
        }
    }

    /// \brief Number of ink pixels.
    pub fn ink_count(&self) -> usize {
        self.px.iter().filter(|&&p| p).count()
    }

    fn put(&mut self, x: i32, y: i32, ink: bool) {
        if (0..W as i32).contains(&x) && (0..H as i32).contains(&y) {
            self.px[y as usize * W + x as usize] = ink;
        }
    }

    fn shape_px(&mut self, x: i16, y: i16) {
        self.put(x.into(), y.into(), !self.ink_white);
    }

    fn builtin_char(&mut self, x: i16, y: i16, byte: u8, ink: bool) {
        let base = usize::from(byte) * GLCD_COLS;
        for (col, &bits) in fonts::GLCD[base..base + GLCD_COLS].iter().enumerate() {
            for row in 0..GLCD_ROWS {
                if bits >> row & 1 == 1 {
                    self.put(i32::from(x) + col as i32, i32::from(y + row), ink);
                }
            }
        }
    }

    fn bold_char(&mut self, x: i16, baseline: i16, g: &Glyph, bitmap: &[u8], ink: bool) {
        let mut bit = usize::from(g.offset) * BITS_PER_BYTE;
        for row in 0..i32::from(g.height) {
            for col in 0..i32::from(g.width) {
                if bitmap[bit / BITS_PER_BYTE] >> (BITS_PER_BYTE - 1 - bit % BITS_PER_BYTE) & 1 == 1
                {
                    let px = i32::from(x) + i32::from(g.x_offset) + col;
                    self.put(px, i32::from(baseline) + i32::from(g.y_offset) + row, ink);
                }
                bit += 1;
            }
        }
    }

    /// \brief Write the screen as a grayscale PNG, each pixel `scale` x `scale`.
    pub fn save_png(&self, path: &str, scale: u32) -> io::Result<()> {
        if let Some(dir) = Path::new(path).parent() {
            std::fs::create_dir_all(dir)?;
        }
        let s = scale as usize;
        let mut buf = Vec::with_capacity(W * H * s * s);
        for y in 0..H * s {
            for x in 0..W * s {
                buf.push(if self.px[y / s * W + x / s] {
                    INK
                } else {
                    PAPER
                });
            }
        }
        let mut enc = png::Encoder::new(
            BufWriter::new(File::create(path)?),
            (W * s) as u32,
            (H * s) as u32,
        );
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(io::Error::other)?;
        w.write_image_data(&buf).map_err(io::Error::other)
    }
}

impl Painter for BitmapPainter {
    fn text(&mut self, x: i16, y: i16, s: &str, font: Font, inverted: bool) {
        let ink = !inverted;
        let mut cx = x;
        if font == Font::Small {
            for byte in s.chars().filter_map(cp437_byte) {
                self.builtin_char(cx, y, byte, ink);
                cx += GLCD_CELL_W;
            }
            return;
        }
        let f = bold_font(font);
        let baseline = y + font.ascent();
        for c in prepare(s, font).chars() {
            let idx = u32::from(c).wrapping_sub(f.first) as usize;
            let Some(g) = f.glyphs.get(idx) else { continue };
            self.bold_char(cx, baseline, g, f.bitmap, ink);
            cx += i16::from(g.advance);
        }
    }

    fn rect(&mut self, x: i16, y: i16, w: i16, h: i16, filled: bool) {
        if filled {
            for yy in y..y + h {
                self.hline(x, yy, w);
            }
        } else if w > 0 && h > 0 {
            self.hline(x, y, w);
            self.hline(x, y + h - 1, w);
            self.vline(x, y, h);
            self.vline(x + w - 1, y, h);
        }
    }

    fn shaded_rect(&mut self, x: i16, y: i16, w: i16, h: i16) {
        for yy in y..y + h {
            for xx in x..x + w {
                if (xx + yy) % 2 == 0 {
                    self.shape_px(xx, yy);
                }
            }
        }
    }

    fn hline(&mut self, x: i16, y: i16, w: i16) {
        for xx in x..x + w {
            self.shape_px(xx, y);
        }
    }

    fn vline(&mut self, x: i16, y: i16, h: i16) {
        for yy in y..y + h {
            self.shape_px(x, yy);
        }
    }

    fn pixel(&mut self, x: i16, y: i16) {
        self.shape_px(x, y);
    }

    fn bitmap(&mut self, x: i16, y: i16, w: i16, h: i16, bits: &[u8]) {
        let stride = (w as usize).div_ceil(BITS_PER_BYTE);
        for row in 0..h {
            for col in 0..w {
                let byte = bits[row as usize * stride + col as usize / BITS_PER_BYTE];
                if byte >> (BITS_PER_BYTE - 1 - col as usize % BITS_PER_BYTE) & 1 == 1 {
                    self.shape_px(x + col, y + row);
                }
            }
        }
    }

    fn set_ink_white(&mut self, white: bool) {
        self.ink_white = white;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::civil::{local_to_utc, LocalDateTime};
    use crate::gfx::icons::{BELL_7X7, WEATHER_16X16, WEATHER_ICON_SIZE};
    use crate::gfx::widgets::{header, timeline, HeaderData, TimelineData};
    use crate::views::layout::BELL_SIZE;

    const OUT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/preview");
    const PNG_SCALE: u32 = 4;
    const OFFSET: i32 = 3600;

    /// \brief (advance, ascent, descent) over all glyphs of the table.
    fn table_metrics(f: Font) -> (i16, i16, i16) {
        let b = bold_font(f);
        let ascent = b
            .glyphs
            .iter()
            .map(|g| -i16::from(g.y_offset))
            .max()
            .unwrap();
        let descent = b
            .glyphs
            .iter()
            .map(|g| i16::from(g.y_offset) + i16::from(g.height))
            .max()
            .unwrap();
        (i16::from(b.glyphs[0].advance), ascent, descent)
    }

    #[test]
    fn metrics_match_tables() {
        const BOLD18_WIDE: (Font, usize) = (Font::Bold18, (b'q' - b' ') as usize);
        const BOLD18_WIDE_ADVANCE: u8 = 22;
        for f in [Font::Bold9, Font::Bold12, Font::Bold18, Font::Bold24] {
            let (advance, ascent, descent) = table_metrics(f);
            assert_eq!(f.advance(), advance, "{f:?} advance");
            assert_eq!(f.ascent(), ascent, "{f:?} ascent");
            assert_eq!(f.cell_height(), ascent + descent, "{f:?} cell height");
            for (i, g) in bold_font(f).glyphs.iter().enumerate() {
                let want = if (f, i) == BOLD18_WIDE {
                    BOLD18_WIDE_ADVANCE
                } else {
                    advance as u8
                };
                assert_eq!(g.advance, want, "{f:?} glyph {i} advance");
            }
        }
    }

    fn h(n: u8) -> i64 {
        local_to_utc(2026, 12, 28, n, 0, OFFSET)
    }

    fn save(b: &BitmapPainter, name: &str) {
        let path = format!("{OUT_DIR}/{name}.png");
        b.save_png(&path, PNG_SCALE).unwrap();
        println!("{path}");
    }

    #[test]
    #[ignore = "previews"]
    fn timeline_png() {
        let mut b = BitmapPainter::new();
        let mine = [(h(11), h(12) + 1800), (h(15), h(16))];
        timeline(
            &mut b,
            &TimelineData {
                w0: h(10),
                w1: h(22),
                now: Some(h(14)),
                offset_s: OFFSET,
                mine: &mine,
            },
        );
        assert!(b.ink_count() > 0);
        save(&b, "timeline");
    }

    #[test]
    #[ignore = "previews"]
    fn header_png() {
        let mut b = BitmapPainter::new();
        header(
            &mut b,
            &HeaderData {
                left: "Mo 28.12.",
                right: None,
                clock: Some(LocalDateTime {
                    year: 2026,
                    month: 12,
                    day: 28,
                    hour: 14,
                    minute: 32,
                    weekday: 1,
                }),
                battery_pct: Some(76),
            },
        );
        assert!(b.ink_count() > 0);
        save(&b, "header");
    }

    #[test]
    #[ignore = "previews"]
    fn icons_png() {
        const CELL_W: i16 = 40;
        const CELL_H: i16 = 28;
        const PER_ROW: usize = 7;
        let mut b = BitmapPainter::new();
        for (i, (id, bits)) in WEATHER_16X16.iter().enumerate() {
            let x = (i % PER_ROW) as i16 * CELL_W + 4;
            let y = (i / PER_ROW) as i16 * CELL_H + 2;
            b.bitmap(x, y, WEATHER_ICON_SIZE, WEATHER_ICON_SIZE, bits);
            b.text(
                x,
                y + WEATHER_ICON_SIZE + 1,
                &id[..id.len().min(6)],
                Font::Small,
                false,
            );
        }
        b.bitmap(4, 2 * CELL_H + 4, BELL_SIZE, BELL_SIZE, &BELL_7X7);
        assert!(b.ink_count() > 0);
        save(&b, "icons");
    }
}
