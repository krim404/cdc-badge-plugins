//! \file
//! \brief Detail screen: one event with meta, conflict and scrollable description.

use alloc::string::String;
use alloc::vec::Vec;

use super::layout::*;
use super::{fit, hhmm, room_of, timeline_of, Cx, DetailState, Graphics, LINES_ALL};
use crate::gfx::paint::Painter;
use crate::gfx::text::{wrap, Font};
use crate::gfx::widgets::{footer, scrollbar, symbols, symbols_width};
use crate::i18n::fill;
use crate::schedule::model::{Schedule, F_NOT_RECORDED, F_OFFICIAL, F_PERSONAL};
use crate::schedule::query;

/// \brief Vertical positions of the blocks below the title.
struct Blocks {
    title: Vec<String>,
    meta_y: i16,
    meta: Vec<String>,
    conflict_y: i16,
    conflict: Option<usize>,
    desc_y: i16,
}

fn blocks(cx: &Cx, s: &Schedule, i: usize) -> Blocks {
    let title = wrap(&s.events[i].title, TEXT_W, Font::Bold9, DETAIL_TITLE_LINES);
    let lines = title.len().max(1) as i16;
    let meta_y = BODY_Y + (lines - 1) * BOLD9_PITCH + BOLD9_H + DETAIL_META_GAP;
    let sym = symbols_width(cx.data.mine(i), cx.data.alarm(i), cx.data.friends(i));
    let meta_w = LIST_RIGHT - sym - TEXT_GAP - MARGIN_X;
    let meta = wrap(&meta(cx, s, i), meta_w, Font::Small, DETAIL_META_LINES);
    let conflict_y = meta_y + meta.len() as i16 * SMALL_PITCH + DETAIL_BLOCK_GAP;
    let conflict = query::conflicts(s, (&cx.data.favs, &cx.data.alarms), i)
        .first()
        .copied();
    let desc_y = match conflict {
        Some(_) => conflict_y + DETAIL_BOX_H + DETAIL_BLOCK_GAP,
        None => conflict_y,
    };
    Blocks {
        title,
        meta_y,
        meta,
        conflict_y,
        conflict,
        desc_y,
    }
}

/// \brief Description lines that fit below the other blocks of event `i`.
pub(super) fn desc_visible(cx: &Cx, i: usize) -> usize {
    let Some(s) = cx.data.schedule().filter(|s| i < s.events.len()) else {
        return 0;
    };
    ((DETAIL_DESC_BOTTOM - blocks(cx, s, i).desc_y) / SMALL_PITCH).max(0) as usize
}

/// \brief Time span, track, recording and origin flags and friends, joined by the separator.
fn meta(cx: &Cx, s: &Schedule, i: usize) -> String {
    let e = &s.events[i];
    let (from, to) = (hhmm(cx, e.start), hhmm(cx, e.end));
    let span = fill(&cx.tr.tr("detail_time"), &[("from", &from), ("to", &to)]);
    let mut parts: Vec<String> = alloc::vec![span];
    if let Some(t) = s.tracks.get(usize::from(e.track)) {
        parts.push(t.clone());
    }
    if e.flags & F_NOT_RECORDED != 0 {
        parts.push(cx.tr.tr("meta_not_recorded"));
    }
    if e.flags & F_PERSONAL != 0 {
        parts.push(cx.tr.tr("meta_personal"));
    } else if e.flags & F_OFFICIAL == 0 {
        parts.push(cx.tr.tr("meta_self_organized"));
    }
    let nicks = cx.data.friends.nicks_for(e.key);
    if !nicks.is_empty() {
        let names = nicks.join(&cx.tr.tr("list_sep"));
        parts.push(fill(&cx.tr.tr("meta_friends"), &[("names", &names)]));
    }
    parts.join(&cx.tr.tr("sep"))
}

fn conflict_box(p: &mut dyn Painter, cx: &Cx, s: &Schedule, y: i16, j: usize) {
    let e = &s.events[j];
    let w = TEXT_W;
    p.rect(MARGIN_X, y, w, DETAIL_BOX_H, false);
    let text = fit(
        &cx.tr.tr("detail_conflict"),
        &[("time", &hhmm(cx, e.start)), ("room", room_of(s, e))],
        ("title", &e.title),
        w - 2 * DETAIL_BOX_TEXT_DX,
        Font::Small,
    );
    let x = MARGIN_X + DETAIL_BOX_TEXT_DX;
    p.text(x, y + DETAIL_BOX_TEXT_DY, &text, Font::Small, false);
}

/// \brief Title, meta line with symbols, conflict box, description and the key footer.
pub(super) fn render(st: &DetailState, cx: &Cx, p: &mut dyn Painter) -> Graphics {
    let Some(s) = cx.data.schedule().filter(|s| st.event < s.events.len()) else {
        return Graphics::default();
    };
    let i = st.event;
    let timeline = timeline_of(p, cx, Some(query::day_of(s.events[i].start, cx.offset_s)));
    let b = blocks(cx, s, i);
    for (n, line) in b.title.iter().enumerate() {
        p.text(
            MARGIN_X,
            BODY_Y + n as i16 * BOLD9_PITCH,
            line,
            Font::Bold9,
            false,
        );
    }
    symbols(
        p,
        LIST_RIGHT,
        b.meta_y,
        cx.data.mine(i),
        cx.data.alarm(i),
        cx.data.friends(i),
        false,
    );
    for (n, line) in b.meta.iter().enumerate() {
        p.text(
            MARGIN_X,
            b.meta_y + n as i16 * SMALL_PITCH,
            line,
            Font::Small,
            false,
        );
    }
    if let Some(j) = b.conflict {
        conflict_box(p, cx, s, b.conflict_y, j);
    }
    let lines = wrap(cx.data.desc(i), DETAIL_DESC_W, Font::Small, LINES_ALL);
    let visible = desc_visible(cx, i);
    for (n, line) in lines.iter().skip(st.scroll).take(visible).enumerate() {
        p.text(
            MARGIN_X,
            b.desc_y + n as i16 * SMALL_PITCH,
            line,
            Font::Small,
            false,
        );
    }
    let h = visible as i16 * SMALL_PITCH;
    scrollbar(p, SCROLLBAR_X, b.desc_y, h, st.scroll, visible, lines.len());
    footer(p, &cx.tr.tr("hint_detail"), None);
    Graphics {
        event: Some(i),
        timeline,
    }
}
