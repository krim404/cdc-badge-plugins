//! \file
//! \brief 3x5 pixel digits.

use super::paint::Painter;

const GLYPH_W: i16 = 3;
const GLYPH_H: usize = 5;
const ADVANCE: i16 = GLYPH_W + 1;

/// Rows top to bottom, bit 2 is the leftmost pixel.
const GLYPHS: [[u8; GLYPH_H]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// \brief Width in pixels of `digits`, 1 px gap between glyphs.
pub fn width(digits: &str) -> i16 {
    match digits.chars().count() as i16 {
        0 => 0,
        n => n * ADVANCE - 1,
    }
}

/// \brief Draw `digits` with the top-left corner at (`x`, `y`), one bitmap per glyph; other characters leave a gap.
pub fn draw(p: &mut dyn Painter, x: i16, y: i16, digits: &str) {
    for (i, c) in digits.chars().enumerate() {
        let Some(d) = c.to_digit(10) else { continue };
        let rows = GLYPHS[d as usize].map(|bits| bits << (8 - GLYPH_W));
        p.bitmap(x + i as i16 * ADVANCE, y, GLYPH_W, GLYPH_H as i16, &rows);
    }
}
