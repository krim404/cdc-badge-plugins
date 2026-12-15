//! \file
//! \brief Start menu: My plan, schedule and info entries, one per framed row.

use alloc::string::{String, ToString};

use super::layout::*;
use super::{info, my_plan_day, myday, Cx, StartEntry, StartState};
use crate::gfx::paint::Painter;
use crate::gfx::text::{truncate, Font};
use crate::gfx::widgets::footer;
use crate::i18n::fill;

/// \brief Title row text: congress label and the plugin's purpose, the plugin name without a congress.
pub(super) fn title(cx: &Cx) -> String {
    info::label(cx).map_or_else(
        || cx.tr.tr("title_plugin"),
        |label| fill(&cx.tr.tr("title_start"), &[("label", &label)]),
    )
}

/// \brief Label of an entry; My plan carries the number of items of the day it opens on.
pub(super) fn label(cx: &Cx, e: StartEntry) -> String {
    match e {
        StartEntry::MyPlan => {
            let n = myday::items(cx, my_plan_day(cx)).len();
            fill(
                &cx.tr.tr("start_count"),
                &[("name", &cx.tr.tr("name_my_plan")), ("n", &n.to_string())],
            )
        }
        StartEntry::Schedule => cx.tr.tr("name_schedule"),
        StartEntry::Info => cx.tr.tr("start_info"),
    }
}

/// \brief Entries as framed rows, the selected one filled, and the key footer.
pub fn render(st: &StartState, cx: &Cx, p: &mut dyn Painter) {
    for (n, &e) in StartEntry::ALL.iter().enumerate() {
        let y = START_Y + n as i16 * START_ROW_H;
        let selected = n == st.sel;
        p.rect(MARGIN_X, y, TEXT_W, START_BOX_H, selected);
        let text = truncate(&label(cx, e), START_TEXT_W, Font::Bold9);
        p.text(
            START_TEXT_X,
            y + START_TEXT_DY,
            &text,
            Font::Bold9,
            selected,
        );
    }
    footer(p, &cx.tr.tr("hint_start"), None);
}

#[cfg(test)]
mod tests {
    use super::super::day_state;
    use super::*;
    use crate::mine::alarms::AlarmEntry;
    use crate::views::fixture::{at, Fixture, Opts, DAYS};
    use alloc::format;

    const BEFORE_CONGRESS: u8 = 15;
    const TRAVEL_MIN: u16 = 10;

    fn my_plan(cx: &Cx, n: usize) -> String {
        format!("{} ({n})", cx.tr.tr("name_my_plan"))
    }

    fn count_shown(cx: &Cx) -> usize {
        myday::items(cx, my_plan_day(cx)).len()
    }

    #[test]
    fn my_plan_count_is_what_my_plan_opens_on() {
        let times = [
            Some(at(BEFORE_CONGRESS, 12, 0)),
            Some(at(DAYS[0], 14, 32)),
            Some(at(DAYS[0], 23, 0)),
            None,
        ];
        for now in times {
            let f = Fixture::new(&Opts {
                now,
                ..Default::default()
            });
            let cx = f.cx();
            let n = count_shown(&cx);
            assert!(n > 0, "{now:?}");
            assert_eq!(label(&cx, StartEntry::MyPlan), my_plan(&cx, n), "{now:?}");
        }
    }

    #[test]
    fn my_plan_count_follows_favorites_and_alarms() {
        let mut f = Fixture::new(&Opts {
            now: Some(at(BEFORE_CONGRESS, 12, 0)),
            mine: false,
            ..Default::default()
        });
        assert_eq!(label(&f.cx(), StartEntry::MyPlan), my_plan(&f.cx(), 0));
        let first_day = day_state(&f.cx(), 0).list;
        let key = |i: usize| f.model.schedule().unwrap().events[first_day[i]].key;
        let (fav, alarmed) = (key(0), key(1));
        f.model.favs.toggle(fav);
        assert_eq!(label(&f.cx(), StartEntry::MyPlan), my_plan(&f.cx(), 1));
        f.model.alarms.upsert(AlarmEntry {
            key: alarmed,
            travel_min: TRAVEL_MIN,
            id: 1,
            ring: 0,
        });
        assert_eq!(label(&f.cx(), StartEntry::MyPlan), my_plan(&f.cx(), 2));
        f.model.favs.toggle(fav);
        assert_eq!(label(&f.cx(), StartEntry::MyPlan), my_plan(&f.cx(), 1));
        assert_eq!(count_shown(&f.cx()), 1);
    }
}
