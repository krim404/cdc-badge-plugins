//! \file
//! \brief `Painter` over the SDK canvas of the badge.

use super::text::Font;

/// \brief Canvas `y` of text whose cell top is `y`: the builtin font draws from the cell top, the bold fonts from the baseline.
pub fn text_y(y: i16, font: Font) -> i16 {
    match font {
        Font::Small => y,
        _ => y + font.ascent(),
    }
}

#[cfg(target_arch = "wasm32")]
mod host {
    use super::text_y;
    use crate::gfx::paint::Painter;
    use crate::gfx::text::{prepare, Font};
    use cdc_badge_plugin::{canvas, Error, Result};

    /// \brief Painter that queues every call on the pushed canvas; `error` keeps the first failed SDK call.
    #[derive(Default)]
    pub struct CanvasPainter {
        pub error: Option<Error>,
    }

    impl CanvasPainter {
        fn note(&mut self, r: Result<()>) {
            if let (Err(e), None) = (r, self.error) {
                self.error = Some(e);
            }
        }
    }

    impl Painter for CanvasPainter {
        fn text(&mut self, x: i16, y: i16, s: &str, font: Font, inverted: bool) {
            let r = canvas::set_font(font.id())
                .and_then(|()| canvas::set_text_inverted(inverted))
                .and_then(|()| canvas::draw_text(x, text_y(y, font), &prepare(s, font)));
            self.note(r);
        }
        fn rect(&mut self, x: i16, y: i16, w: i16, h: i16, filled: bool) {
            let r = canvas::draw_rect(x, y, w, h, filled);
            self.note(r);
        }
        fn shaded_rect(&mut self, x: i16, y: i16, w: i16, h: i16) {
            let r = canvas::set_shade(canvas::SHADE_MEDIUM)
                .and_then(|()| canvas::draw_rect(x, y, w, h, true))
                .and(canvas::set_shade(canvas::SHADE_SOLID));
            self.note(r);
        }
        fn hline(&mut self, x: i16, y: i16, w: i16) {
            let r = canvas::hline(x, y, w);
            self.note(r);
        }
        fn vline(&mut self, x: i16, y: i16, h: i16) {
            let r = canvas::vline(x, y, h);
            self.note(r);
        }
        fn pixel(&mut self, x: i16, y: i16) {
            let r = canvas::draw_pixel(x, y);
            self.note(r);
        }
        fn bitmap(&mut self, x: i16, y: i16, w: i16, h: i16, bits: &[u8]) {
            let r = canvas::draw_bitmap(x, y, w, h, bits);
            self.note(r);
        }
        fn set_ink_white(&mut self, white: bool) {
            let r = canvas::set_ink_white(white);
            self.note(r);
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use host::CanvasPainter;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_origin_per_font() {
        assert_eq!(text_y(29, Font::Small), 29);
        assert_eq!(text_y(29, Font::Bold9), 29 + 14);
        assert_eq!(text_y(13, Font::Bold18), 13 + 23);
    }
}
