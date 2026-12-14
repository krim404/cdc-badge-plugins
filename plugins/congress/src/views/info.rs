//! \file
//! \brief Info screen: weather, congress countdown and the infodesk posts.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::layout::*;
use super::{day_time, hhmm, Cx, InfoState, CLOCK_UNSET, LINES_ALL};
use crate::core::civil::{to_local, SECS_PER_DAY, SECS_PER_HOUR, SECS_PER_MIN};
use crate::core::congress::Congress;
use crate::gfx::icons::{weather_icon, weather_id, WEATHER_ICON_SIZE};
use crate::gfx::paint::Painter;
use crate::gfx::text::{prepare, truncate, width, wrap, Font};
use crate::gfx::widgets::{rule, scrollbar};
use crate::gfx::SCREEN_W;
use crate::i18n::fill;
use crate::info::{countdown, InfoCache, Phase, Weather};
use crate::schedule::query;

const WEATHER_KEY_PREFIX: &str = "wx_";
const NO_VALUE: &str = "--";
const TENTHS: i32 = 10;

/// \brief i18n key of a weather condition.
pub fn weather_key(id: &str) -> String {
    alloc::format!("{WEATHER_KEY_PREFIX}{id}")
}

/// \brief Congress of the schedule, else of the local date.
fn congress(cx: &Cx) -> Option<Congress> {
    match (cx.data.schedule(), cx.now) {
        (Some(s), _) => Some(Congress { year: s.year }),
        (None, Some(now)) => {
            let t = to_local(now, cx.offset_s);
            Some(Congress::from_local_date(t.year, t.month))
        }
        (None, None) => None,
    }
}

/// \brief Congress span and the countdown phase; `None` without clock.
fn phase(cx: &Cx) -> Option<((i64, i64), Phase)> {
    let now = cx.now?;
    let span = cx.data.span(cx.offset_s, congress(cx)?.year);
    Some((span, countdown::phase(now, span, cx.offset_s)))
}

/// \brief Congress label, for example `40C3`; `None` without schedule and clock.
pub(super) fn label(cx: &Cx) -> Option<String> {
    congress(cx).map(|c| {
        fill(
            &cx.tr.tr("congress_label"),
            &[("n", &c.number().to_string())],
        )
    })
}

/// \brief Title context: congress label with the day or the days until the start.
pub(super) fn header(cx: &Cx) -> String {
    let label = label(cx).unwrap_or_default();
    match phase(cx).map(|(_, ph)| ph) {
        Some(Phase::Before { secs }) => fill(
            &cx.tr.tr("title_info_before"),
            &[
                ("label", &label),
                ("d", &((secs + SECS_PER_DAY - 1) / SECS_PER_DAY).to_string()),
            ],
        ),
        Some(Phase::During { day, days, .. }) => fill(
            &cx.tr.tr("title_info_day"),
            &[
                ("label", &label),
                ("day", &day.to_string()),
                ("days", &days.to_string()),
            ],
        ),
        _ => fill(&cx.tr.tr("title_info"), &[("label", &label)]),
    }
}

/// \brief Whole degrees from tenths, rounded half away from zero.
fn degrees(dc: i16) -> String {
    let dc = i32::from(dc);
    ((dc + dc.signum() * TENTHS / 2) / TENTHS).to_string()
}

fn weather(p: &mut dyn Painter, cx: &Cx, w: Option<&Weather>) {
    let id = weather_id(w.map_or("", |w| w.icon.as_str()));
    let bits = weather_icon(id);
    p.bitmap(
        INFO_ICON_X,
        INFO_ICON_Y,
        WEATHER_ICON_SIZE,
        WEATHER_ICON_SIZE,
        bits,
    );
    let temp = w
        .and_then(|w| w.temp_dc)
        .map_or_else(|| String::from(NO_VALUE), degrees);
    p.text(INFO_TEMP_X, INFO_TEMP_Y, &temp, Font::Bold18, false);
    let unit_x = INFO_TEMP_X + width(&temp, Font::Bold18);
    let unit = cx.tr.tr("wx_unit");
    p.text(
        unit_x,
        INFO_TEMP_Y + INFO_UNIT_DY,
        &unit,
        Font::Small,
        false,
    );
    let condition = truncate(&cx.tr.tr(&weather_key(id)), INFO_WX_W, Font::Small);
    p.text(INFO_WX_X, INFO_WX_Y, &condition, Font::Small, false);
    let Some(w) = w else { return };
    let mut parts = Vec::new();
    if let (Some(lo), Some(hi)) = (w.later_min_dc, w.later_max_dc) {
        let range = fill(
            &cx.tr.tr("wx_range"),
            &[("lo", &degrees(lo)), ("hi", &degrees(hi))],
        );
        parts.push(range);
    }
    if let Some(kmh) = w.wind_kmh {
        parts.push(fill(&cx.tr.tr("wx_wind_kmh"), &[("n", &kmh.to_string())]));
    }
    let line = truncate(&parts.join(&cx.tr.tr("sep")), INFO_WX_W, Font::Small);
    p.text(
        INFO_WX_X,
        INFO_WX_Y + INFO_WX_PITCH,
        &line,
        Font::Small,
        false,
    );
}

/// \brief `{d}d {h}h` from a day on, `{h}h {m}m` below.
fn duration(cx: &Cx, secs: i64) -> String {
    let d = secs / SECS_PER_DAY;
    let h = secs % SECS_PER_DAY / SECS_PER_HOUR;
    let m = secs % SECS_PER_HOUR / SECS_PER_MIN;
    if d > 0 {
        fill(
            &cx.tr.tr("cd_dh"),
            &[("d", &d.to_string()), ("h", &h.to_string())],
        )
    } else {
        fill(
            &cx.tr.tr("cd_hm"),
            &[("h", &h.to_string()), ("m", &m.to_string())],
        )
    }
}

fn countdown_block(p: &mut dyn Painter, cx: &Cx) {
    let (label, value, sub) = match phase(cx) {
        None => {
            let hint = wrap(
                &cx.tr.tr("hint_clock_settings"),
                INFO_CD_W,
                Font::Small,
                INFO_CD_HINT_LINES,
            );
            let mut lines = hint.into_iter();
            let first = lines.next().unwrap_or_default();
            let second = lines.next().unwrap_or_default();
            (first, String::from(CLOCK_UNSET), second)
        }
        Some(((start, _), Phase::Before { secs })) => (
            cx.tr.tr("cd_label_before"),
            duration(cx, secs),
            day_time(cx, start),
        ),
        Some((_, Phase::During { secs_left, .. })) => (
            cx.tr.tr("cd_label_during"),
            duration(cx, secs_left),
            cx.tr.tr("cd_sub_during"),
        ),
        Some((_, Phase::After)) => (
            cx.tr.tr("cd_label_after"),
            cx.tr.tr("cd_value_after"),
            cx.tr.tr("cd_sub_after"),
        ),
    };
    let small = |s: &str| truncate(s, INFO_CD_W, Font::Small);
    p.text(
        INFO_CD_X,
        INFO_CD_LABEL_Y,
        &small(&label),
        Font::Small,
        false,
    );
    let value = truncate(&prepare(&value, Font::Bold18), INFO_CD_W, Font::Bold18);
    p.text(INFO_CD_X, INFO_CD_VALUE_Y, &value, Font::Bold18, false);
    p.text(INFO_CD_X, INFO_CD_SUB_Y, &small(&sub), Font::Small, false);
}

/// \brief Local `HH:MM`, with the day label when not today.
fn when(cx: &Cx, t: i64) -> String {
    let today = cx.now.map(|n| query::day_of(n, cx.offset_s));
    if today == Some(query::day_of(t, cx.offset_s)) {
        hhmm(cx, t)
    } else {
        day_time(cx, t)
    }
}

fn post(p: &mut dyn Painter, cx: &Cx, info: &InfoCache, st: &InfoState) {
    let Some(post) = info.posts.get(st.post) else {
        p.text(
            MARGIN_X,
            INFO_META_Y,
            &cx.tr.tr("info_no_posts"),
            Font::Small,
            false,
        );
        return;
    };
    let meta = fill(
        &cx.tr.tr("info_post_meta"),
        &[
            ("account", info.account.trim_start_matches('@')),
            ("when", &when(cx, post.created_at)),
        ],
    );
    let meta = truncate(&meta, TEXT_W, Font::Small);
    p.text(MARGIN_X, INFO_META_Y, &meta, Font::Small, false);
    let text = if post.media_only {
        cx.tr.tr("media")
    } else {
        post.text.clone()
    };
    let lines = wrap(&text, INFO_POST_W, Font::Small, LINES_ALL);
    for (n, line) in lines
        .iter()
        .skip(st.scroll)
        .take(INFO_POST_LINES)
        .enumerate()
    {
        p.text(
            MARGIN_X,
            INFO_POST_Y + n as i16 * SMALL_PITCH,
            line,
            Font::Small,
            false,
        );
    }
    let h = INFO_POST_LINES as i16 * SMALL_PITCH;
    scrollbar(
        p,
        SCROLLBAR_X,
        INFO_POST_Y,
        h,
        st.scroll,
        INFO_POST_LINES,
        lines.len(),
    );
}

fn status_line(p: &mut dyn Painter, cx: &Cx, info: &InfoCache, st: &InfoState) {
    let at = cx.data.info_at.unwrap_or(info.fetched_at);
    let key = if info.posts.is_empty() {
        "info_updated"
    } else {
        "info_status"
    };
    let text = fill(
        &cx.tr.tr(key),
        &[
            ("time", &when(cx, at)),
            ("i", &(st.post + 1).to_string()),
            ("n", &info.posts.len().to_string()),
        ],
    );
    let text = truncate(&text, TEXT_W, Font::Small);
    p.text(MARGIN_X, INFO_STATUS_Y, &text, Font::Small, false);
}

/// \brief Weather block, countdown block, a rule, one post and the status line.
pub fn render(st: &InfoState, cx: &Cx, p: &mut dyn Painter) {
    let Some(info) = cx.data.info.as_ref() else {
        return;
    };
    weather(p, cx, info.weather.as_ref());
    p.vline(INFO_VRULE_X, INFO_VRULE_Y, INFO_VRULE_H);
    countdown_block(p, cx);
    rule(p, 0, INFO_RULE_Y, SCREEN_W);
    post(p, cx, info, st);
    status_line(p, cx, info, st);
}
