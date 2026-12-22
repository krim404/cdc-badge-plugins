//! \file
//! \brief My plan screen: the next own item large, the following ones as rows.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::day::event_row;
use super::layout::*;
use super::{day_at, hhmm, my_day_list, room_of, timeline_of, Cx, Graphics, MyDayState};
use crate::core::civil::{SECS_PER_DAY, SECS_PER_HOUR, SECS_PER_MIN};
use crate::gfx::paint::Painter;
use crate::gfx::text::{truncate, Font};
use crate::gfx::widgets::{dotted_rule, rule, symbols};
use crate::gfx::SCREEN_W;
use crate::i18n::fill;
use crate::schedule::model::{Schedule, F_PERSONAL};
use crate::schedule::query;

/// \brief "My day" items of `day`; on today only those that have not ended yet.
pub(super) fn items(cx: &Cx, day: usize) -> Vec<usize> {
    let Some(s) = cx.data.schedule() else {
        return Vec::new();
    };
    let unfinished_only = cx
        .now
        .filter(|&now| day_at(cx, day) == Some(query::day_of(now, cx.offset_s)));
    my_day_list(cx, day)
        .into_iter()
        .filter(|&i| unfinished_only.is_none_or(|now| s.events[i].end > now))
        .collect()
}

/// \brief Label and countdown of the next item: running, starting within a day, or later.
fn status(cx: &Cx, s: &Schedule, i: usize) -> (String, String) {
    let e = &s.events[i];
    let Some(now) = cx.now else {
        return (cx.tr.tr("my_next"), String::new());
    };
    if e.end <= now {
        return (String::new(), String::new());
    }
    if e.start <= now {
        let until = fill(&cx.tr.tr("my_until"), &[("time", &hhmm(cx, e.end))]);
        return (cx.tr.tr("my_now"), until);
    }
    let secs = e.start - now;
    let mins = secs.div_euclid(SECS_PER_MIN);
    let when = if secs < SECS_PER_HOUR {
        fill(&cx.tr.tr("my_in_min"), &[("n", &mins.to_string())])
    } else if secs < SECS_PER_DAY {
        let h = (secs / SECS_PER_HOUR).to_string();
        let m = (mins % (SECS_PER_HOUR / SECS_PER_MIN)).to_string();
        fill(&cx.tr.tr("my_in_hm"), &[("h", &h), ("m", &m)])
    } else {
        String::new()
    };
    (cx.tr.tr("my_next"), when)
}

fn next_block(p: &mut dyn Painter, cx: &Cx, s: &Schedule, i: usize) {
    let e = &s.events[i];
    p.text(MARGIN_X, MY_TIME_Y, &hhmm(cx, e.start), Font::Bold18, false);
    let (label, when) = status(cx, s, i);
    let right = symbols(
        p,
        LIST_RIGHT,
        MY_SIDE_Y,
        false,
        cx.data.alarm(i),
        cx.data.friends(i),
        false,
    );
    let side_w = |r: i16| r - TEXT_GAP - MY_SIDE_X;
    let lines = [
        truncate(&label, side_w(right), Font::Small),
        truncate(&when, side_w(LIST_RIGHT), Font::Small),
        truncate(room_of(s, e), side_w(LIST_RIGHT), Font::Small),
    ];
    for (n, line) in lines.iter().filter(|l| !l.is_empty()).enumerate() {
        p.text(
            MY_SIDE_X,
            MY_SIDE_Y + n as i16 * SMALL_PITCH,
            line,
            Font::Small,
            false,
        );
    }
    let title = truncate(&e.title, TEXT_W, Font::Bold9);
    p.text(MARGIN_X, MY_TITLE_Y, &title, Font::Bold9, false);
}

/// \brief Next item block, a rule, the following items and a count of the hidden ones.
pub(super) fn render(st: &MyDayState, cx: &Cx, p: &mut dyn Painter) -> Graphics {
    let Some(s) = cx.data.schedule() else {
        return Graphics::default();
    };
    let timeline = timeline_of(p, cx, day_at(cx, st.day));
    let items = items(cx, st.day);
    let Some((&first, rest)) = items.split_first() else {
        return Graphics {
            event: None,
            timeline,
        };
    };
    next_block(p, cx, s, first);
    rule(p, 0, MY_RULE_Y, SCREEN_W);
    let shown = rest.len().min(MY_ROWS);
    for (n, &i) in rest.iter().take(shown).enumerate() {
        let y = MY_ROWS_Y + n as i16 * ROW_H;
        if s.events[i].flags & F_PERSONAL != 0 {
            p.rect(MY_FRAME_X, y, SEL_W - MY_FRAME_X, ROW_RULE_DY, false);
        } else if n + 1 < shown {
            dotted_rule(p, 0, y + ROW_RULE_DY, SEL_W);
        }
        event_row(p, cx, i, y, false, false);
    }
    let hidden = rest.len() - shown;
    if hidden > 0 {
        let more = fill(&cx.tr.tr("my_more"), &[("n", &hidden.to_string())]);
        p.text(MAIN_X, MY_MORE_Y, &more, Font::Small, false);
    }
    Graphics {
        event: Some(first),
        timeline,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::fixture::{at, Fixture, Opts};

    const PAST_FAV: &str = "Hacking the Medical-Industrial Complex";

    fn fixture_at(day: u8, h: u8) -> Fixture {
        Fixture::new(&Opts {
            now: Some(at(day, h, 0)),
            ..Default::default()
        })
    }

    #[test]
    fn past_day_still_lists_its_items() {
        let f = fixture_at(29, 23);
        let cx = f.cx();
        assert!(items(&cx, 0).contains(&f.event(PAST_FAV)));
    }

    #[test]
    fn today_hides_finished_items() {
        let f = fixture_at(28, 23);
        let cx = f.cx();
        assert!(!items(&cx, 0).contains(&f.event(PAST_FAV)));
    }

    #[test]
    fn finished_item_has_no_status() {
        let f = fixture_at(29, 23);
        let cx = f.cx();
        let s = cx.data.schedule().unwrap();
        assert_eq!(
            status(&cx, s, f.event(PAST_FAV)),
            (String::new(), String::new())
        );
    }
}
