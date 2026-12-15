//! \file
//! \brief Home screen: the Find me tile on the left, the scrolling list of
//! find-me codes and badges nearby on the right, key hints below.

use crate::gfx::{text_right, truncate, width, Font, Painter, SCREEN_W};
use crate::home::{HomeList, HomeRow, Line, Pick, Section, ROW_H, VIEW_H};
use crate::strings::Tr;
use crate::widgets::{
    broadcast_icon, code_str, footer, signal_bars, FOOTER_Y, HEADER_H, MARGIN, SIGNAL_W,
};
use alloc::format;

/// Left edge of the Find me tile.
const TILE_X: i16 = MARGIN;
/// Top of the Find me tile.
const TILE_Y: i16 = HEADER_H + 4;
/// Width of the Find me tile.
const TILE_W: i16 = 88;
/// Height of the Find me tile.
const TILE_H: i16 = FOOTER_Y - 4 - TILE_Y;
/// Inset of the inner frame of an unselected tile.
const TILE_INSET: i16 = 2;
/// Scale of the broadcast icon on the tile.
const TILE_ICON_SCALE: i16 = 3;
/// Top of the broadcast icon, from the tile top.
const TILE_ICON_DY: i16 = 13;
/// Top of the tile title, from the tile top.
const TILE_TITLE_DY: i16 = 45;
/// Top of the tile subtitle, from the tile top.
const TILE_SUB_DY: i16 = 67;
/// Left edge of the list.
const LIST_X: i16 = TILE_X + TILE_W + 5;
/// Width of the scrollbar.
const SCROLL_W: i16 = 3;
/// Left edge of the scrollbar.
const SCROLL_X: i16 = SCREEN_W - 1 - SCROLL_W;
/// Width of the list.
const LIST_W: i16 = SCROLL_X - 2 - LIST_X;
/// Top of the visible list.
const VIEW_TOP: i16 = HEADER_H + 2;
/// Inner padding of a row.
const ROW_PAD: i16 = 3;
/// Bold9 cell top relative to a row top, so the caps sit centered.
const CODE_DY: i16 = -1;
/// Top of the small row text relative to a row top.
const TEXT_DY: i16 = 4;
/// Top of the signal bars relative to a row top.
const BARS_DY: i16 = 3;
/// Gap between the code, the name and the signal bars.
const ROW_GAP: i16 = 6;
/// Characters of a find-me code.
const CODE_CHARS: i16 = 4;
/// Top of the caption text relative to the caption top.
const CAPTION_DY: i16 = 2;
/// Row of the caption rule relative to the caption top.
const CAPTION_RULE_DY: i16 = 5;
/// Gap between the caption text and its rule.
const CAPTION_GAP: i16 = 4;
/// Shortest scrollbar thumb.
const THUMB_MIN_H: i16 = 6;

/// \brief Content of the home screen.
pub struct HomeData<'a> {
    pub title: &'a str,
    pub list: &'a HomeList,
    pub selected: Pick,
    /// List coordinate at the top of the view.
    pub top: i16,
}

/// \brief i18n key of a section caption.
fn section_key(s: Section) -> &'static str {
    match s {
        Section::FindMe => "sec_findme",
        Section::Badges => "sec_badges",
    }
}

/// \brief Find me tile: a double frame, filled while selected.
fn tile<P: Painter + ?Sized>(p: &mut P, selected: bool, tr: &dyn Tr) {
    if selected {
        p.rect(TILE_X, TILE_Y, TILE_W, TILE_H, true);
        p.set_ink_white(true);
    } else {
        p.rect(TILE_X, TILE_Y, TILE_W, TILE_H, false);
        p.rect(
            TILE_X + TILE_INSET,
            TILE_Y + TILE_INSET,
            TILE_W - 2 * TILE_INSET,
            TILE_H - 2 * TILE_INSET,
            false,
        );
    }
    let icon = broadcast_icon(TILE_ICON_SCALE);
    p.bitmap(TILE_X + (TILE_W - icon.w) / 2, TILE_Y + TILE_ICON_DY, &icon);
    if selected {
        p.set_ink_white(false);
    }
    let inner = TILE_W - 2 * ROW_PAD;
    let centered = |p: &mut P, y: i16, s: &str, font: Font| {
        let s = truncate(s, inner, font);
        let x = TILE_X + (TILE_W - width(&s, font)) / 2;
        p.text(x, TILE_Y + y, &s, font, selected);
    };
    centered(p, TILE_TITLE_DY, tr.tr("find_me_title"), Font::Bold9);
    centered(p, TILE_SUB_DY, tr.tr("tile_sub"), Font::Small);
}

/// \brief Section caption: title, a rule and the row count.
fn caption<P: Painter + ?Sized>(p: &mut P, y: i16, title: &str, count: usize) {
    let right = LIST_X + LIST_W;
    let count = format!("{count}");
    let count_x = right - width(&count, Font::Small);
    let title = truncate(title, count_x - 2 * CAPTION_GAP - LIST_X, Font::Small);
    p.text(LIST_X, y + CAPTION_DY, &title, Font::Small, false);
    let rule_x = LIST_X + width(&title, Font::Small) + CAPTION_GAP;
    let rule_w = count_x - CAPTION_GAP - rule_x;
    if rule_w > 0 {
        p.hline(rule_x, y + CAPTION_RULE_DY, rule_w);
    }
    text_right(p, right, y + CAPTION_DY, &count, Font::Small, false);
}

/// \brief Device row: code, name and signal bars, inverted while selected.
fn row<P: Painter + ?Sized>(p: &mut P, y: i16, r: &HomeRow, selected: bool) {
    if selected {
        p.rect(LIST_X, y, LIST_W, ROW_H, true);
    }
    let bars_x = LIST_X + LIST_W - ROW_PAD - SIGNAL_W;
    let mut x = LIST_X + ROW_PAD;
    if let Some(code) = &r.code {
        p.text(x, y + CODE_DY, code_str(code), Font::Bold9, selected);
        x += CODE_CHARS * Font::Bold9.advance() + ROW_GAP;
    }
    let name = truncate(&r.name, bars_x - ROW_GAP - x, Font::Small);
    p.text(x, y + TEXT_DY, &name, Font::Small, selected);
    if selected {
        p.set_ink_white(true);
    }
    p.bitmap(bars_x, y + BARS_DY, &signal_bars(r.bars));
    if selected {
        p.set_ink_white(false);
    }
}

/// \brief Scrollbar: a thin track and a thumb for the shown part.
fn scrollbar<P: Painter + ?Sized>(p: &mut P, top: i16, content_h: i16) {
    if content_h <= VIEW_H {
        return;
    }
    let track_x = SCROLL_X + SCROLL_W / 2;
    p.rect(track_x, VIEW_TOP, 1, VIEW_H, true);
    let (view, content) = (i32::from(VIEW_H), i32::from(content_h));
    let thumb_h = (view * view / content).max(i32::from(THUMB_MIN_H));
    let travel = view - thumb_h;
    let y = i32::from(top) * travel / (content - view);
    p.rect(
        SCROLL_X,
        VIEW_TOP + y as i16,
        SCROLL_W,
        thumb_h as i16,
        true,
    );
}

/// \brief Draws the home screen.
pub fn render<P: Painter + ?Sized>(d: &HomeData, tr: &dyn Tr, p: &mut P) {
    p.hline(0, HEADER_H, SCREEN_W);
    p.text(MARGIN, 0, d.title, Font::Bold9, false);

    tile(p, d.selected == Pick::FindMe, tr);

    for placed in d.list.layout() {
        let y = placed.y - d.top;
        if y < 0 || y + placed.line.height() > VIEW_H {
            continue;
        }
        let y = VIEW_TOP + y;
        match placed.line {
            Line::Caption(s) => caption(p, y, tr.tr(section_key(s)), d.list.count(s)),
            Line::Searching(_) => p.text(
                LIST_X + ROW_PAD,
                y + TEXT_DY,
                tr.tr("searching"),
                Font::Small,
                false,
            ),
            Line::Row(i) => {
                let r = &d.list.rows[i];
                row(p, y, r, d.selected == r.pick);
            }
        }
    }
    scrollbar(p, d.top, d.list.content_h());

    footer(p, tr.tr("hint_home"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::{Op, Recorder};
    use crate::home::HomeNav;
    use crate::scan::{BadgeSighting, Nearby};
    use crate::seek::Peer;
    use crate::strings::test_support::KeyTr;
    use crate::view_seek::tests::assert_frame_ok;
    use alloc::vec::Vec;

    fn nearby(badges: u8) -> Nearby {
        let mut n = Nearby::default();
        let seen: Vec<BadgeSighting> = (0..badges)
            .map(|i| BadgeSighting {
                peer: Peer {
                    addr: [i; 6],
                    addr_type: 0,
                },
                name: "a rather long badge name here",
                rssi: -50 - i as i8,
            })
            .collect();
        n.merge_badges(&seen);
        n
    }

    fn frame(n: &Nearby, steps: usize) -> Recorder {
        let list = HomeList::new(n, &KeyTr);
        let mut nav = HomeNav::default();
        for _ in 0..steps {
            nav.step(&list, true);
        }
        let mut r = Recorder::default();
        let d = HomeData {
            title: "Badge Finder",
            list: &list,
            selected: nav.selected(),
            top: nav.top(),
        };
        render(&d, &KeyTr, &mut r);
        r
    }

    #[test]
    fn home_frames_fit_the_canvas() {
        for (badges, steps) in [(0, 0), (2, 1), (24, 0), (24, 24)] {
            let r = frame(&nearby(badges), steps);
            assert_frame_ok(&r);
            assert!(r.texts().contains(&"hint_home"));
        }
    }

    #[test]
    fn selected_tile_is_filled_and_rows_stay_in_the_view() {
        let r = frame(&nearby(24), 0);
        assert!(r.ops.contains(&Op::Rect {
            x: TILE_X,
            y: TILE_Y,
            w: TILE_W,
            h: TILE_H,
            filled: true
        }));
        let r = frame(&nearby(24), 24);
        let selected = r
            .ops
            .iter()
            .filter(|o| {
                matches!(
                    o,
                    Op::Rect {
                        x: LIST_X,
                        h: ROW_H,
                        filled: true,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(selected, 1);
        assert!(!r.texts().contains(&"searching"));
        assert!(frame(&Nearby::default(), 0).texts().contains(&"searching"));
        for op in &r.ops {
            if let Op::Bitmap { y, bmp, .. } = op {
                assert!(*y >= VIEW_TOP || bmp.w > SIGNAL_W);
                assert!(*y + bmp.h <= FOOTER_Y);
            }
        }
    }

    #[test]
    fn empty_list_has_no_scrollbar() {
        let r = frame(&Nearby::default(), 0);
        assert!(!r
            .ops
            .iter()
            .any(|o| matches!(o, Op::Rect { x, .. } if *x >= SCROLL_X)));
        let r = frame(&nearby(24), 3);
        assert!(r
            .ops
            .iter()
            .any(|o| matches!(o, Op::Rect { x, .. } if *x >= SCROLL_X)));
    }
}
