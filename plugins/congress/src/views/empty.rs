//! \file
//! \brief Empty states: headline and hint centred in the body.

use super::layout::*;
use super::{Cx, EmptyKind};
use crate::gfx::paint::Painter;
use crate::gfx::text::{truncate, width, wrap, Font};
use crate::gfx::widgets::footer;
use crate::gfx::SCREEN_W;
use crate::i18n::fill;
use alloc::string::ToString;

/// \brief i18n keys of headline and hint.
fn keys(k: EmptyKind) -> (&'static str, &'static str) {
    match k {
        EmptyKind::NoData => ("empty_no_data", "hint_sync"),
        EmptyKind::Syncing => ("empty_syncing", "hint_syncing"),
        EmptyKind::NothingMine => ("empty_nothing_mine", "hint_nothing_mine"),
        EmptyKind::NothingDay => ("empty_nothing_day", "hint_nothing_day"),
        EmptyKind::NoInfo => ("empty_no_info", "hint_sync"),
    }
}

fn centred(p: &mut dyn Painter, y: i16, text: &str, font: Font) {
    let x = (SCREEN_W - width(text, font)) / 2;
    p.text(x, y, text, font, false);
}

/// \brief Headline in Bold9 and the wrapped hint in Small, both centred, and the key footer; the sync hint shows the
///        received kilobytes.
pub fn render(k: EmptyKind, cx: &Cx, p: &mut dyn Painter) {
    let (head, hint) = keys(k);
    let kb = cx.data.status.received_kb.to_string();
    let hint = fill(&cx.tr.tr(hint), &[("kb", &kb)]);
    centred(
        p,
        EMPTY_HEAD_Y,
        &truncate(&cx.tr.tr(head), TEXT_W, Font::Bold9),
        Font::Bold9,
    );
    let lines = wrap(&hint, TEXT_W, Font::Small, EMPTY_HINT_LINES);
    for (n, line) in lines.iter().enumerate() {
        centred(p, EMPTY_HINT_Y + n as i16 * SMALL_PITCH, line, Font::Small);
    }
    footer(p, &cx.tr.tr("hint_empty"), None);
}
