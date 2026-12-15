//! \file
//! \brief "Find me" screen of the target badge: the code as large as it
//! fits, the shown name and the remaining findable time.

use crate::estimate::Code;
use crate::gfx::{text_centered, width, Font, Painter, SCREEN_W};
use crate::strings::Tr;
use crate::widgets::{broadcast_icon, code_bitmap, code_scale, footer, tag, HEADER_H, MARGIN};

/// Top of the code.
const CODE_TOP: i16 = HEADER_H + 4;
/// Tallest the code may be.
const CODE_MAX_H: i16 = 52;
/// Top of the name.
const NAME_Y: i16 = 77;
/// Top of the status line.
const STATUS_Y: i16 = 101;
/// Gap between the broadcast icon and the status text.
const ICON_GAP: i16 = 5;
/// Top of the header tag.
const TAG_Y: i16 = 3;
/// Rows the broadcast icon sits above the status text top.
const ICON_RISE: i16 = 1;

/// \brief Content of the find-me screen.
pub struct FindMeData<'a> {
    pub code: &'a Code,
    pub name: &'a str,
}

/// \brief Draws the find-me screen.
pub fn render<P: Painter + ?Sized>(d: &FindMeData, tr: &dyn Tr, p: &mut P) {
    p.hline(0, HEADER_H, SCREEN_W);
    p.text(MARGIN, 0, tr.tr("find_me_title"), Font::Bold9, false);
    tag(p, SCREEN_W - MARGIN, TAG_Y, tr.tr("public_tag"), true);

    let scale = code_scale(d.code.len(), SCREEN_W - 2 * MARGIN, CODE_MAX_H);
    let code = code_bitmap(d.code, scale);
    p.bitmap(
        (SCREEN_W - code.w) / 2,
        CODE_TOP + (CODE_MAX_H - code.h) / 2,
        &code,
    );

    text_centered(
        p,
        MARGIN,
        SCREEN_W - 2 * MARGIN,
        NAME_Y,
        d.name,
        Font::Bold9,
    );

    let status = tr.tr("findable");
    let icon = broadcast_icon(1);
    let total = icon.w + ICON_GAP + width(status, Font::Small);
    let x = (SCREEN_W - total) / 2;
    p.bitmap(x, STATUS_Y - ICON_RISE, &icon);
    p.text(x + icon.w + ICON_GAP, STATUS_Y, status, Font::Small, false);

    footer(p, tr.tr("hint_findme"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Recorder;
    use crate::strings::test_support::KeyTr;
    use crate::view_seek::tests::assert_frame_ok;

    #[test]
    fn findme_frame() {
        let mut r = Recorder::default();
        render(
            &FindMeData {
                code: b"7K2Q",
                name: "krim",
            },
            &KeyTr,
            &mut r,
        );
        assert_frame_ok(&r);
        assert!(r.texts().contains(&"krim"));
    }
}
