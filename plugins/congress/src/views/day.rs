//! \file
//! \brief Schedule screen: the events of a congress day as a list; also the event row of My plan.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::layout::*;
use super::{day_at, hhmm, room_of, running, timeline_of, Cx, DayState, Graphics};
use crate::gfx::paint::Painter;
use crate::gfx::text::{truncate, wrap, Font};
use crate::gfx::widgets::{dotted_rule, footer, scrollbar, symbols, symbols_width};
use crate::i18n::fill;

/// \brief Title of event `i` in up to two lines left of its symbols, a cut last line ending in `..`.
fn title_lines(cx: &Cx, i: usize, fav: bool) -> Vec<String> {
    let Some(s) = cx.data.schedule() else {
        return Vec::new();
    };
    let sym = symbols_width(fav && cx.data.mine(i), cx.data.alarm(i), cx.data.friends(i));
    let max = LIST_RIGHT - sym - TEXT_GAP - MAIN_X;
    wrap(&s.events[i].title, max, Font::Small, ROW_TITLE_LINES)
}

/// \brief Event row of height `ROW_H` at `y`: start time over the room on the left, the title in two lines
///        from `MAIN_X`, symbols right. A selected row is filled; the start time of a running event is
///        inverted. The star needs `fav`.
pub(super) fn event_row(p: &mut dyn Painter, cx: &Cx, i: usize, y: i16, selected: bool, fav: bool) {
    let Some(s) = cx.data.schedule() else {
        return;
    };
    let e = &s.events[i];
    if selected {
        p.rect(0, y, SEL_W, ROW_RULE_DY, true);
    }
    let running = running(cx, e);
    if running {
        p.set_ink_white(selected);
        p.rect(0, y + ROW_TIME_BOX_DY, ROW_TIME_BOX_W, ROW_TIME_BOX_H, true);
        p.set_ink_white(false);
    }
    let time = hhmm(cx, e.start);
    p.text(
        COL_X,
        y + ROW_LINE1_DY,
        &time,
        Font::Small,
        selected != running,
    );
    let room = truncate(room_of(s, e), COL_W, Font::Small);
    p.text(COL_X, y + ROW_LINE2_DY, &room, Font::Small, selected);
    symbols(
        p,
        LIST_RIGHT,
        y + ROW_LINE1_DY,
        fav && cx.data.mine(i),
        cx.data.alarm(i),
        cx.data.friends(i),
        selected,
    );
    for (n, line) in title_lines(cx, i, fav).iter().enumerate() {
        let dy = if n == 0 { ROW_LINE1_DY } else { ROW_LINE2_DY };
        p.text(MAIN_X, y + dy, line, Font::Small, selected);
    }
}

/// \brief First list position shown: one row of context above the selection, the list end filling the screen.
fn first_shown(sel: usize, total: usize) -> usize {
    sel.saturating_sub(1).min(total.saturating_sub(DAY_ROWS))
}

/// \brief The day's events around the selection with the timeline of that day, a scrollbar and the key footer
///        with the position of the selection.
pub(super) fn render(st: &DayState, cx: &Cx, p: &mut dyn Painter) -> Graphics {
    let timeline = timeline_of(p, cx, day_at(cx, st.day));
    let total = st.list.len();
    let first = first_shown(st.sel, total);
    let shown = total.saturating_sub(first).min(DAY_ROWS);
    for (n, &i) in st.list.iter().skip(first).take(shown).enumerate() {
        let y = BODY_Y + n as i16 * ROW_H;
        event_row(p, cx, i, y, first + n == st.sel, true);
        if n + 1 < shown {
            dotted_rule(p, 0, y + ROW_RULE_DY, SEL_W);
        }
    }
    let h = DAY_ROWS as i16 * ROW_H - 1;
    scrollbar(p, SCROLLBAR_X, BODY_Y, h, first, shown, total);
    let position = (total > DAY_ROWS).then(|| {
        fill(
            &cx.tr.tr("list_pos"),
            &[("i", &(st.sel + 1).to_string()), ("n", &total.to_string())],
        )
    });
    footer(p, &cx.tr.tr("hint_day"), position.as_deref());
    Graphics {
        event: st.list.get(st.sel).copied(),
        timeline,
    }
}

#[cfg(test)]
mod tests {
    use super::first_shown;
    use crate::views::layout::DAY_ROWS;

    #[test]
    fn selection_stays_visible_below_one_row_of_context() {
        for total in 0..20 {
            for sel in 0..total {
                let first = first_shown(sel, total);
                assert!(first <= sel && sel < first + DAY_ROWS);
            }
        }
        assert_eq!(first_shown(5, 20), 4);
        assert_eq!(first_shown(19, 20), 20 - DAY_ROWS);
    }
}
