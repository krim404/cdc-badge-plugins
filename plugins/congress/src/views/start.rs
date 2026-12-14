//! \file
//! \brief Start menu: My plan, schedule and info entries, one per framed row.

use alloc::string::{String, ToString};

use super::layout::*;
use super::{info, myday, today_day, Cx, StartEntry, StartState};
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

/// \brief Label of an entry; My plan carries the number of today's items still to come.
pub(super) fn label(cx: &Cx, e: StartEntry) -> String {
    match e {
        StartEntry::MyPlan => {
            let n = today_day(cx).map_or(0, |d| myday::items(cx, d).len());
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
