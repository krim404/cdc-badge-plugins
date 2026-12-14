//! \file
//! \brief Drawing abstraction and a recording implementation for tests and previews.

use super::text::Font;

/// \brief Drawing surface; `y` of text is the top of the text cell.
pub trait Painter {
    fn text(&mut self, x: i16, y: i16, s: &str, font: Font, inverted: bool);
    fn rect(&mut self, x: i16, y: i16, w: i16, h: i16, filled: bool);
    /// \brief 50 % dither fill.
    fn shaded_rect(&mut self, x: i16, y: i16, w: i16, h: i16);
    fn hline(&mut self, x: i16, y: i16, w: i16);
    fn vline(&mut self, x: i16, y: i16, h: i16);
    fn pixel(&mut self, x: i16, y: i16);
    fn bitmap(&mut self, x: i16, y: i16, w: i16, h: i16, bits: &[u8]);
    /// \brief Draw subsequent shapes and bitmaps in white (true) or black (false); text is unaffected.
    fn set_ink_white(&mut self, white: bool);
}

#[cfg(any(test, feature = "preview"))]
pub use recorder::{Op, Recorder};

#[cfg(any(test, feature = "preview"))]
mod recorder {
    use super::{Font, Painter};
    use crate::gfx::{text, SCREEN_H, SCREEN_W};
    use alloc::string::{String, ToString};
    use alloc::vec::Vec;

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
        Shaded {
            x: i16,
            y: i16,
            w: i16,
            h: i16,
        },
        HLine {
            x: i16,
            y: i16,
            w: i16,
        },
        VLine {
            x: i16,
            y: i16,
            h: i16,
        },
        Pixel {
            x: i16,
            y: i16,
        },
        Bitmap {
            x: i16,
            y: i16,
            w: i16,
            h: i16,
        },
        InkWhite(bool),
    }

    impl Op {
        /// \brief Bounding box (x, y, w, h).
        fn bounds(&self) -> (i16, i16, i16, i16) {
            match self {
                Op::Text { x, y, s, font, .. } => {
                    (*x, *y, text::width(s, *font), font.cell_height())
                }
                Op::Rect { x, y, w, h, .. }
                | Op::Shaded { x, y, w, h }
                | Op::Bitmap { x, y, w, h } => (*x, *y, *w, *h),
                Op::HLine { x, y, w } => (*x, *y, *w, 1),
                Op::VLine { x, y, h } => (*x, *y, 1, *h),
                Op::Pixel { x, y } => (*x, *y, 1, 1),
                Op::InkWhite(_) => (0, 0, 0, 0),
            }
        }
    }

    /// \brief Painter that records every call.
    #[derive(Default)]
    pub struct Recorder {
        pub ops: Vec<Op>,
    }

    impl Recorder {
        /// \brief Texts in call order.
        pub fn texts(&self) -> Vec<String> {
            self.ops
                .iter()
                .filter_map(|o| match o {
                    Op::Text { s, .. } => Some(s.to_string()),
                    _ => None,
                })
                .collect()
        }

        /// \brief Panics if any call reaches outside the screen.
        pub fn assert_in_bounds(&self) {
            for op in &self.ops {
                let (x, y, w, h) = op.bounds();
                assert!(
                    x >= 0 && y >= 0 && w >= 0 && h >= 0 && x + w <= SCREEN_W && y + h <= SCREEN_H,
                    "out of bounds: {op:?}"
                );
            }
        }

        pub fn count_shaded(&self) -> usize {
            self.ops
                .iter()
                .filter(|o| matches!(o, Op::Shaded { .. }))
                .count()
        }

        pub fn filled_rects(&self) -> Vec<(i16, i16, i16, i16)> {
            self.ops
                .iter()
                .filter_map(|o| match o {
                    Op::Rect {
                        x,
                        y,
                        w,
                        h,
                        filled: true,
                    } => Some((*x, *y, *w, *h)),
                    _ => None,
                })
                .collect()
        }

        pub fn pixels(&self) -> usize {
            self.ops
                .iter()
                .filter(|o| matches!(o, Op::Pixel { .. }))
                .count()
        }
    }

    impl Painter for Recorder {
        fn text(&mut self, x: i16, y: i16, s: &str, font: Font, inverted: bool) {
            self.ops.push(Op::Text {
                x,
                y,
                s: s.to_string(),
                font,
                inverted,
            });
        }
        fn rect(&mut self, x: i16, y: i16, w: i16, h: i16, filled: bool) {
            self.ops.push(Op::Rect { x, y, w, h, filled });
        }
        fn shaded_rect(&mut self, x: i16, y: i16, w: i16, h: i16) {
            self.ops.push(Op::Shaded { x, y, w, h });
        }
        fn hline(&mut self, x: i16, y: i16, w: i16) {
            self.ops.push(Op::HLine { x, y, w });
        }
        fn vline(&mut self, x: i16, y: i16, h: i16) {
            self.ops.push(Op::VLine { x, y, h });
        }
        fn pixel(&mut self, x: i16, y: i16) {
            self.ops.push(Op::Pixel { x, y });
        }
        fn bitmap(&mut self, x: i16, y: i16, w: i16, h: i16, _bits: &[u8]) {
            self.ops.push(Op::Bitmap { x, y, w, h });
        }
        fn set_ink_white(&mut self, white: bool) {
            self.ops.push(Op::InkWhite(white));
        }
    }
}
