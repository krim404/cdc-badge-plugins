//! \file
//! \brief Canvas rendering for the countdown views (main, list, detail,
//!        menu) and their speech-output descriptions.
//!
//! Every view draws its own 11 px header bar and footer hint on the canvas
//! body (the canvas is pushed without a host title, so the body spans the
//! full panel above the footer: 296x112 px, 100 px below our header). The
//! layout adapts to `canvas::body_size()` and falls back to 296x112 when the
//! host reports no size. All drawn text is sanitised to the CP437-safe ASCII
//! pipeline and truncated to the pixel width of the font that renders it;
//! fonts are chosen with `canvas::pick_font_that_fits` among the built-in
//! families. One `canvas::commit` ends each redraw.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use cdc_badge_plugin::{canvas, describe, i18n, Result};

use crate::app::{clock_snapshot, today_of, App, LastResult, View, LIST_PAGE, MENU_LAST};
use crate::cache;
use crate::date;
use crate::ics::Event;
use crate::remind;
use crate::text;

/// Height of our own header bar (filled bar plus one pixel gap).
const HEADER_H: i16 = 12;
/// Fallback canvas body size when the host reports none (296x128 panel minus
/// the 16 px footer; the canvas is pushed without a host title).
const FALLBACK_W: i16 = 296;
const FALLBACK_H: i16 = 112;
/// Longest title of the detail view, in lines of the header font.
const DETAIL_TITLE_LINES: usize = 2;
/// Separator of combined state markers.
const STATE_SEP: &str = " - ";

/// \brief One of the badge's built-in monospace fonts with its metrics.
///
/// `dy` is the offset from the top of the text cell to the value passed as
/// `y` to `canvas::draw_text*`: the builtin 6x8 font draws from the cell top,
/// the FreeMonoBold faces draw from the baseline (`ascent` below the cell
/// top).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FontM {
    id: u8,
    adv: i16,
    cell: i16,
    dy: i16,
}

const F_SMALL: FontM = FontM {
    id: canvas::FONT_BUILTIN,
    adv: 6,
    cell: 8,
    dy: 0,
};
const F_B9: FontM = FontM {
    id: canvas::FONT_BOLD_9PT,
    adv: 11,
    cell: 19,
    dy: 14,
};
const F_B12: FontM = FontM {
    id: canvas::FONT_BOLD_12PT,
    adv: 14,
    cell: 24,
    dy: 18,
};
const F_B18: FontM = FontM {
    id: canvas::FONT_BOLD_18PT,
    adv: 21,
    cell: 31,
    dy: 23,
};
const F_B24: FontM = FontM {
    id: canvas::FONT_BOLD_24PT,
    adv: 28,
    cell: 42,
    dy: 32,
};

/// \brief `i18n::tr_key` shorthand.
fn tr(key: &str) -> &'static str {
    i18n::tr_key(key)
}

/// \brief Characters of the smallest font that fit `max_w` pixels.
fn chars_w(max_w: i16, font: FontM) -> usize {
    if max_w <= 0 {
        0
    } else {
        (max_w / font.adv) as usize
    }
}

/// \brief Sanitise `s` to the CP437-safe ASCII pipeline and truncate it to
///        `max_chars` characters.
fn fitted_text(s: &str, max_chars: usize) -> String {
    text::truncate(&text::sanitize(s), max_chars)
}

/// \brief Largest candidate font that fits `max_w` and `max_h`, chosen by
///        `canvas::pick_font_that_fits` among the height-fitting candidates.
fn fit_font(text: &str, max_w: i16, max_h: i16, cands: &[FontM]) -> Result<FontM> {
    let height_ok: Vec<FontM> = cands.iter().copied().filter(|f| f.cell <= max_h).collect();
    let usable: &[FontM] = if height_ok.is_empty() {
        &cands[cands.len() - 1..]
    } else {
        &height_ok
    };
    let ids: Vec<u8> = usable.iter().map(|f| f.id).collect();
    let id = canvas::pick_font_that_fits(text, max_w, &ids)?;
    Ok(usable
        .iter()
        .copied()
        .find(|f| f.id == id)
        .unwrap_or(usable[usable.len() - 1]))
}

/// \brief Draw one line of text with its cell top at `top`.
fn draw_line(x: i16, top: i16, w: i16, text: &str, font: FontM, align: u8) -> Result<()> {
    canvas::set_font(font.id)?;
    canvas::set_text_size(1)?;
    canvas::draw_text_aligned(x, top + font.dy, w, text, align)
}

/// \brief Canvas body size in pixels, with the 296x112 fallback.
fn body_size() -> Result<(i16, i16)> {
    let (w, h) = canvas::body_size()?;
    if w == 0 || h == 0 {
        Ok((FALLBACK_W, FALLBACK_H))
    } else {
        Ok((w as i16, h as i16))
    }
}

/// \brief Start a redraw: clear the body, reset text state, set the footer
///        hint and return the body size.
fn begin(hint_key: &str) -> Result<(i16, i16)> {
    canvas::clear()?;
    canvas::set_text_inverted(false)?;
    canvas::set_font(canvas::FONT_BUILTIN)?;
    canvas::set_text_size(1)?;
    canvas::set_footer(i18n::tr_key(hint_key))?;
    body_size()
}

/// \brief Draw the inverted 11 px header bar: `left` title, optional `right`
///        status or position text.
fn draw_header(w: i16, left: &str, right: &str) -> Result<()> {
    canvas::draw_rect(0, 0, w, HEADER_H - 1, true)?;
    canvas::set_font(canvas::FONT_BUILTIN)?;
    canvas::set_text_size(1)?;
    canvas::set_text_inverted(true)?;
    let left = fitted_text(left, chars_w(w - 8, F_SMALL));
    canvas::draw_text(2, 2, &left)?;
    if !right.is_empty() {
        let room = chars_w(w - 8, F_SMALL).saturating_sub(left.chars().count() + 2);
        if room > 0 {
            let right = fitted_text(right, room);
            canvas::draw_text_aligned(2, 2, w - 4, &right, canvas::ALIGN_RIGHT)?;
        }
    }
    canvas::set_text_inverted(false)?;
    Ok(())
}

/// \brief Word-wrap `s` (sanitised) into lines of at most `width` chars,
///        breaking at spaces when possible and hard-splitting long words.
fn wrap_text(s: &str, width: usize) -> Vec<String> {
    let clean = text::sanitize(s);
    let width = width.max(1);
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut len = 0usize;
    for word in clean.split(' ').filter(|w| !w.is_empty()) {
        let mut rest = word;
        while !rest.is_empty() {
            let space = usize::from(len > 0);
            let word_len = rest.chars().count();
            if space + word_len <= width.saturating_sub(len) {
                if space > 0 {
                    line.push(' ');
                    len += 1;
                }
                line.push_str(rest);
                len += word_len;
                rest = "";
            } else if len > 0 {
                lines.push(core::mem::take(&mut line));
                len = 0;
            } else {
                let cut = rest
                    .char_indices()
                    .nth(width)
                    .map_or(rest.len(), |(at, _)| at);
                line.push_str(&rest[..cut]);
                lines.push(core::mem::take(&mut line));
                len = 0;
                rest = &rest[cut..];
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// \brief `N day`/`N days` with the localised unit.
fn day_count(n: i64) -> String {
    let n = n.max(0);
    let unit = if n == 1 { tr("day") } else { tr("days") };
    format!("{} {}", n, unit)
}

/// \brief `N days to go`.
fn to_go_text(n: i64) -> String {
    format!("{} {}", day_count(n), tr("to_go"))
}

/// \brief `N days left`.
fn left_text(n: i64) -> String {
    format!("{} {}", day_count(n), tr("left"))
}

/// \brief `ends <last day>`.
fn ends_text(end_day: i64) -> String {
    let date = date::format_day(end_day - 1);
    i18n::fill(tr("ends"), &[("date", &date)])
}

/// \brief `+M more`.
fn more_text(n: usize) -> String {
    let count = format!("{}", n);
    i18n::fill(tr("more"), &[("n", &count)])
}

/// \brief Dates of `event` as `20-21 Mar 2027`.
fn event_dates(event: &Event) -> String {
    date::format_range(event.start_day, event.end_day)
}

/// \brief First comma component of the sanitised location, truncated.
fn short_location(location: &str, max_chars: usize) -> String {
    let clean = text::sanitize(location);
    let first = clean.split(',').next().unwrap_or("").trim();
    text::truncate(first, max_chars)
}

/// \brief Running (`2 days left`) or upcoming (`5 days to go`) for `today`.
fn status_phrase(event: &Event, today: i64) -> String {
    if event.start_day <= today && today < event.end_day {
        left_text(event.end_day - today)
    } else {
        to_go_text(event.start_day - today)
    }
}

/// \brief Unit and preposition only (`days left`, `day to go`) for the line
///        under the large day number, which carries the count itself.
fn unit_phrase(event: &Event, today: i64) -> String {
    if event.start_day <= today && today < event.end_day {
        let n = event.end_day - today;
        format!(
            "{} {}",
            if n == 1 { tr("day") } else { tr("days") },
            tr("left")
        )
    } else {
        let n = event.start_day - today;
        format!(
            "{} {}",
            if n == 1 { tr("day") } else { tr("days") },
            tr("to_go")
        )
    }
}

/// \brief Event dates plus its countdown/status for a list row.
fn row_detail(event: &Event, today: Option<i64>) -> String {
    let dates = event_dates(event);
    match today {
        Some(today) => format!("{} - {}", dates, status_phrase(event, today)),
        None => dates,
    }
}

/// \brief Combined stale/syncing/error markers for the header bar.
fn status_line(app: &App, stale: bool, syncing: bool) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    if stale {
        parts.push(tr("stale"));
    }
    if syncing {
        parts.push(tr("syncing"));
    }
    if app.last_result == LastResult::Failed {
        parts.push(tr(app.last_error_key()));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(STATE_SEP))
    }
}

/// \brief Append the stale/syncing/error markers to a spoken description.
fn push_state(words: &mut Vec<String>, app: &App, stale: bool, syncing: bool) {
    if stale {
        words.push(String::from(tr("stale")));
    }
    if syncing {
        words.push(String::from(tr("syncing")));
    }
    if app.last_result == LastResult::Failed {
        words.push(String::from(tr(app.last_error_key())));
    }
}

/// \brief Centred message filling the area `(top, h)`.
fn draw_message(w: i16, top: i16, h: i16, text: &str) -> Result<()> {
    let width = w - 8;
    let msg = fitted_text(text, chars_w(width, F_SMALL));
    let font = fit_font(&msg, width, h.max(F_SMALL.cell), &[F_B12, F_B9, F_SMALL])?;
    let y = top + ((h - font.cell) / 2).max(0);
    draw_line(4, y, width, &msg, font, canvas::ALIGN_CENTER)
}

/// \brief Sanitised event title, truncated to the Bold9 width of `width`.
fn title_text(event: &Event, width: i16) -> String {
    fitted_text(&event.summary, chars_w(width, F_B9))
}

/// \brief Draw the single selected event on the main canvas.
///
/// The title spans the full width on top. When the event has a URL, a QR code
/// of it sits on the left below the title and the countdown lines are
/// right-aligned in the column beside it; otherwise the lines are centred
/// across the width.
fn draw_main_single(w: i16, top: i16, h: i16, event: &Event, today: Option<i64>) -> Result<()> {
    let x = 4;
    let width = w - 8;
    let title = title_text(event, width);
    let title_cap = (h / 3).max(F_SMALL.cell);
    let f_title = fit_font(&title, width, title_cap, &[F_B12, F_B9, F_SMALL])?;
    draw_line(x, top, width, &title, f_title, canvas::ALIGN_CENTER)?;
    let body_top = top + f_title.cell;
    let body_h = h - f_title.cell;

    match qr_bitmap(&event.url, body_h) {
        Some((bitmap, side)) => {
            let qr_x = x;
            let qr_y = body_top + ((body_h - side) / 2).max(0);
            canvas::draw_bitmap(qr_x, qr_y, side, side, &bitmap)?;
            let col_x = x + side + 4;
            let col_w = (w - x) - col_x;
            draw_main_lines(
                col_x,
                col_w,
                body_top,
                body_h,
                event,
                today,
                canvas::ALIGN_CENTER,
                canvas::ALIGN_RIGHT,
            )
        }
        None => draw_main_lines(
            x,
            width,
            body_top,
            body_h,
            event,
            today,
            canvas::ALIGN_CENTER,
            canvas::ALIGN_CENTER,
        ),
    }
}

/// \brief QR code plan for `url`: sanitised text, module scale (1..=4) and
///        rendered pixel side, sized for `max_side`.
///
/// Uses a one-module quiet zone and the largest integer scale that fits. The
/// URL is sanitised first (the badge's display pipeline is ASCII). `None` for
/// an empty URL, a URL the encoder rejects, or when even a scale-1 code does
/// not fit `max_side`.
fn qr_plan(url: &str, max_side: i16) -> Option<(String, u8, i16)> {
    const QUIET: u8 = 1;
    let clean = text::sanitize(url);
    if clean.is_empty() || max_side <= 0 {
        return None;
    }
    let modules = cdc_badge_plugin::qr::measure(&clean, 0, cdc_badge_plugin::qr::Ecc::Low).ok()?;
    let modules = i16::try_from(modules).ok()?;
    let total = modules + 2 * i16::from(QUIET);
    if total <= 0 || total > max_side {
        return None;
    }
    let scale = (max_side / total).clamp(1, 4) as u8;
    Some((clean, scale, total * i16::from(scale)))
}

/// \brief Rendered QR code of `url` with its pixel side, sized for `max_side`.
fn qr_bitmap(url: &str, max_side: i16) -> Option<(alloc::vec::Vec<u8>, i16)> {
    const QUIET: u8 = 1;
    let (clean, scale, side) = qr_plan(url, max_side)?;
    let bmp = cdc_badge_plugin::qr::render_bitmap(
        &clean,
        0,
        cdc_badge_plugin::qr::Ecc::Low,
        scale,
        QUIET,
    )
    .ok()?;
    Some((bmp.data, side))
}

/// \brief Countdown, dates and location in the area `(col_x, col_w, top, h)`.
///
/// `num_align` aligns the day number (and its wording or the clock-not-set
/// line), `tail_align` the date range and short location below it.
#[allow(clippy::too_many_arguments)]
fn draw_main_lines(
    x: i16,
    width: i16,
    top: i16,
    h: i16,
    event: &Event,
    today: Option<i64>,
    num_align: u8,
    tail_align: u8,
) -> Result<()> {
    let dates = fitted_text(&event_dates(event), chars_w(width, F_SMALL));
    let info = if today.is_some_and(|t| event.start_day <= t && t < event.end_day) {
        fitted_text(&ends_text(event.end_day), chars_w(width, F_SMALL))
    } else {
        short_location(&event.location, chars_w(width, F_SMALL))
    };
    let info = fitted_text(&info, chars_w(width, F_SMALL));
    let reserve = F_SMALL.cell + if info.is_empty() { 0 } else { F_SMALL.cell };
    let budget = (h - reserve).max(F_SMALL.cell);
    match today {
        Some(today) => {
            let running = event.start_day <= today && today < event.end_day;
            let days = if running {
                event.end_day - today
            } else {
                event.start_day - today
            };
            let number = format!("{}", days.max(0));
            let wording = fitted_text(&unit_phrase(event, today), chars_w(width, F_SMALL));
            let word_cap = (budget - F_SMALL.cell).clamp(F_SMALL.cell, F_B9.cell);
            let f_word = fit_font(&wording, width, word_cap, &[F_B9, F_SMALL])?;
            let big_cap = (budget - f_word.cell).max(F_SMALL.cell);
            let f_big = fit_font(
                &number,
                width,
                big_cap,
                &[F_B24, F_B18, F_B12, F_B9, F_SMALL],
            )?;
            let used = f_big.cell + f_word.cell;
            let start = top + ((budget - used) / 2).max(0);
            draw_line(x, start, width, &number, f_big, num_align)?;
            draw_line(x, start + f_big.cell, width, &wording, f_word, num_align)?;
        }
        None => {
            let clock = fitted_text(tr("clock_not_set"), chars_w(width, F_SMALL));
            let f_clock = fit_font(&clock, width, budget, &[F_B18, F_B12, F_B9, F_SMALL])?;
            let clock_top = top + ((budget - f_clock.cell) / 2).max(0);
            draw_line(x, clock_top, width, &clock, f_clock, num_align)?;
        }
    }
    let mut y = top + h - reserve;
    draw_line(x, y, width, &dates, F_SMALL, tail_align)?;
    y += F_SMALL.cell;
    if !info.is_empty() {
        draw_line(x, y, width, &info, F_SMALL, tail_align)?;
    }
    Ok(())
}

/// \brief Draw several selected events on the main canvas, one block each.
fn draw_main_multi(
    w: i16,
    top: i16,
    h: i16,
    app: &App,
    shown: &[usize],
    more: usize,
    today: Option<i64>,
) -> Result<()> {
    let x = 4;
    let width = w - 8;
    let more_line = (more > 0).then(|| fitted_text(&more_text(more), chars_w(width, F_SMALL)));
    let more_h = if more_line.is_some() {
        F_SMALL.cell + 1
    } else {
        0
    };
    let clock_line = today
        .is_none()
        .then(|| fitted_text(tr("clock_not_set"), chars_w(width, F_SMALL)));
    let clock_h = if clock_line.is_some() {
        F_SMALL.cell + 2
    } else {
        0
    };
    let mut y = top;
    if let Some(line) = &clock_line {
        draw_line(x, y, width, line, F_SMALL, canvas::ALIGN_LEFT)?;
        y += clock_h;
    }
    let count = shown.len().max(1) as i16;
    let block_h = ((h - clock_h - more_h) / count).max(F_SMALL.cell);
    for (i, &index) in shown.iter().enumerate() {
        let Some(event) = app.events.get(index) else {
            continue;
        };
        let by = y + i as i16 * block_h;
        let sep = i16::from(i > 0);
        if i > 0 {
            canvas::hline(2, by, w - 4)?;
        }
        let dates = fitted_text(&event_dates(event), chars_w(width, F_SMALL));
        let date_top = by + block_h - F_SMALL.cell;
        draw_line(x, date_top, width, &dates, F_SMALL, canvas::ALIGN_CENTER)?;
        let text_top = by + sep;
        let text_h = (date_top - text_top).max(F_SMALL.cell);
        let title = title_text(event, width);
        match today {
            Some(today) => {
                let phrase = fitted_text(&status_phrase(event, today), chars_w(width, F_SMALL));
                let phrase_cap = (text_h - F_SMALL.cell).max(F_SMALL.cell);
                let f_count = fit_font(&phrase, width, phrase_cap, &[F_B18, F_B12, F_B9, F_SMALL])?;
                let title_cap = (text_h - f_count.cell).max(F_SMALL.cell);
                let f_title = fit_font(&title, width, title_cap, &[F_B12, F_B9, F_SMALL])?;
                let used = f_title.cell + f_count.cell;
                let start = text_top + ((text_h - used) / 2).max(0);
                draw_line(x, start, width, &title, f_title, canvas::ALIGN_CENTER)?;
                draw_line(
                    x,
                    start + f_title.cell,
                    width,
                    &phrase,
                    f_count,
                    canvas::ALIGN_CENTER,
                )?;
            }
            None => {
                let f_title = fit_font(&title, width, text_h, &[F_B12, F_B9, F_SMALL])?;
                let start = text_top + ((text_h - f_title.cell) / 2).max(0);
                draw_line(x, start, width, &title, f_title, canvas::ALIGN_CENTER)?;
            }
        }
    }
    if let Some(line) = &more_line {
        draw_line(
            x,
            top + h - F_SMALL.cell,
            width,
            line,
            F_SMALL,
            canvas::ALIGN_RIGHT,
        )?;
    }
    Ok(())
}

/// \brief Draw the main countdown view.
pub(crate) fn draw_main(app: &App) -> Result<()> {
    let (w, body_h) = begin("hint_main")?;
    let (clock_set, now) = clock_snapshot();
    let today = today_of(clock_set, now);
    let stale = app.stale_now();
    let syncing = app.syncing();
    let status = status_line(app, stale, syncing).unwrap_or_default();
    draw_header(w, tr("title"), &status)?;
    let top = HEADER_H;
    let h = body_h - top;
    if h <= 0 {
        return canvas::commit(false);
    }
    let selected = app.selection(today);
    if app.events.is_empty() {
        draw_message(w, top, h, tr("no_events"))?;
    } else if selected.shown.is_empty() {
        draw_message(w, top, h, tr("no_upcoming"))?;
    } else if selected.shown.len() == 1 {
        if let Some(event) = app.events.get(selected.shown[0]) {
            draw_main_single(w, top, h, event, today)?;
        }
    } else {
        draw_main_multi(w, top, h, app, &selected.shown, selected.more, today)?;
    }
    canvas::commit(false)
}

/// \brief Draw the scrollable list of cached running/upcoming events.
pub(crate) fn draw_list(app: &App) -> Result<()> {
    let (w, body_h) = begin("hint_list")?;
    let (clock_set, now) = clock_snapshot();
    let today = today_of(clock_set, now);
    let list = app.list_indices(today);
    let selected = if list.is_empty() {
        0
    } else {
        app.list_selected.min(list.len() - 1)
    };
    let right = if !clock_set {
        String::from(tr("clock_not_set"))
    } else if list.is_empty() {
        String::new()
    } else {
        format!("{}/{}", selected + 1, list.len())
    };
    draw_header(w, tr("list_title"), &right)?;
    let top = HEADER_H;
    let h = body_h - top;
    if list.is_empty() {
        draw_message(w, top, h, tr("no_events"))?;
        return canvas::commit(false);
    }
    let width = w - 8;
    let max_lines = LIST_PAGE.max(1) as i16;
    let row_h = (h / max_lines).max(17);
    for (row_offset, &index) in list
        .iter()
        .skip(app.list_scroll)
        .take(LIST_PAGE.max(1))
        .enumerate()
    {
        let Some(event) = app.events.get(index) else {
            continue;
        };
        let row = app.list_scroll + row_offset;
        let y = top + row_offset as i16 * row_h;
        let is_selected = row == selected;
        if is_selected {
            canvas::draw_rect(0, y, w, row_h - 1, true)?;
            canvas::set_text_inverted(true)?;
        }
        let title = fitted_text(&event.summary, chars_w(width, F_SMALL));
        let detail = fitted_text(&row_detail(event, today), chars_w(width, F_SMALL));
        draw_line(4, y + 2, width, &title, F_SMALL, canvas::ALIGN_LEFT)?;
        draw_line(4, y + 11, width, &detail, F_SMALL, canvas::ALIGN_LEFT)?;
        if is_selected {
            canvas::set_text_inverted(false)?;
        }
    }
    canvas::commit(false)
}

/// \brief Sanitised scrollable content lines of the detail view.
fn detail_lines(event: &Event, today: Option<i64>, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    push_field(&mut lines, tr("detail_dates"), &event_dates(event), width);
    match today {
        Some(today) if event.start_day <= today && today < event.end_day => {
            lines.extend(wrap_text(&left_text(event.end_day - today), width));
            lines.extend(wrap_text(&ends_text(event.end_day), width));
        }
        Some(today) => lines.extend(wrap_text(&to_go_text(event.start_day - today), width)),
        None => lines.extend(wrap_text(tr("clock_not_set"), width)),
    }
    if !text::sanitize(&event.location).is_empty() {
        push_field(&mut lines, tr("detail_location"), &event.location, width);
    }
    let url = text::sanitize(&event.url);
    if !url.is_empty() {
        lines.extend(wrap_text(&url, width));
    }
    lines
}

/// \brief Append `label: value` wrapped to `width` chars.
fn push_field(lines: &mut Vec<String>, label: &str, value: &str, width: usize) {
    let mut combined = text::sanitize(label);
    combined.push_str(": ");
    combined.push_str(&text::sanitize(value));
    if combined.ends_with(": ") {
        return;
    }
    lines.extend(wrap_text(&combined, width));
}

/// \brief Wrapped title lines of the detail view, at most two lines.
fn detail_title_lines(event: &Event, max_chars: usize) -> Vec<String> {
    let mut lines = wrap_text(&event.summary, max_chars);
    if lines.len() > DETAIL_TITLE_LINES {
        lines.truncate(DETAIL_TITLE_LINES);
        if let Some(second) = lines.get_mut(1) {
            let cut: String = second.chars().take(max_chars.saturating_sub(3)).collect();
            *second = format!("{}...", cut.trim_end());
        }
    }
    lines
}

/// \brief Draw the scrollable detail view of one cached event.
///
/// Title lines span the full width on top. When the event has a URL, a QR
/// code of it sits on the left below the title and the scrollable fields run
/// in the column beside it; otherwise the fields use the full width.
pub(crate) fn draw_detail(app: &App) -> Result<()> {
    let (w, body_h) = begin("hint_detail")?;
    let (clock_set, now) = clock_snapshot();
    let today = today_of(clock_set, now);
    let index = match app.view {
        View::Detail(index) => index,
        _ => usize::MAX,
    };
    let Some(event) = app.events.get(index) else {
        draw_header(w, tr("detail_title"), "")?;
        draw_message(w, HEADER_H, body_h - HEADER_H, tr("no_events"))?;
        return canvas::commit(false);
    };
    let width = w - 8;
    let title_lines = detail_title_lines(event, chars_w(width, F_B9));
    let title_h = title_lines.len() as i16 * F_B9.cell;
    let content_top = HEADER_H + title_h + 1;
    let content_h = (body_h - content_top).max(0);
    let plan = qr_plan(&event.url, content_h);
    let (col_x, col_w) = match plan.as_ref() {
        Some((_, _, side)) => {
            let col_x = 4 + *side + 4;
            (col_x, (w - 4 - col_x).max(0))
        }
        None => (4, width),
    };
    let line_chars = chars_w(col_w, F_SMALL);
    let visible = (content_h / F_SMALL.cell) as usize;
    let lines = detail_lines(event, today, line_chars);
    let total = lines.len();
    let scroll = if visible == 0 {
        0
    } else {
        app.detail_scroll.min(total.saturating_sub(visible))
    };
    let right = if total > visible && visible > 0 {
        let last = (scroll + visible).min(total);
        format!("{}-{}/{}", scroll + 1, last, total)
    } else {
        String::new()
    };
    draw_header(w, tr("detail_title"), &right)?;
    let mut y = HEADER_H;
    for line in &title_lines {
        draw_line(4, y, width, line, F_B9, canvas::ALIGN_LEFT)?;
        y += F_B9.cell;
    }
    canvas::hline(4, y, width)?;
    if let (Some((_, _, side)), Some((bitmap, _))) =
        (plan.as_ref(), qr_bitmap(&event.url, content_h))
    {
        let qr_y = content_top + ((content_h - *side) / 2).max(0);
        canvas::draw_bitmap(4, qr_y, *side, *side, &bitmap)?;
    }
    let mut y = content_top;
    for line in lines.iter().skip(scroll).take(visible) {
        draw_line(col_x, y, col_w, line, F_SMALL, canvas::ALIGN_LEFT)?;
        y += F_SMALL.cell;
    }
    canvas::commit(false)
}

/// \brief Highest valid `detail_scroll` for the current detail view.
pub(crate) fn detail_max_scroll(app: &App) -> usize {
    let View::Detail(index) = app.view else {
        return 0;
    };
    let Some(event) = app.events.get(index) else {
        return 0;
    };
    // Pure layout from the panel constants: called from the tick clamp even
    // while the plugin is in the background, where no canvas call is allowed.
    let (w, body_h) = (FALLBACK_W, FALLBACK_H);
    let (clock_set, now) = clock_snapshot();
    let today = today_of(clock_set, now);
    let width = w - 8;
    let title_lines = detail_title_lines(event, chars_w(width, F_B9));
    let title_h = title_lines.len() as i16 * F_B9.cell;
    let content_top = HEADER_H + title_h + 1;
    let content_h = (body_h - content_top).max(0);
    let col_w = match qr_plan(&event.url, content_h) {
        Some((_, _, side)) => (w - 4 - (4 + side + 4)).max(0),
        None => width,
    };
    let visible = (content_h / F_SMALL.cell) as usize;
    let total = detail_lines(event, today, chars_w(col_w, F_SMALL)).len();
    total.saturating_sub(visible)
}

/// \brief i18n key of a refresh interval preset.
fn preset_key(index: usize) -> &'static str {
    match index {
        0 => "iv_12h",
        1 => "iv_24h",
        2 => "iv_7d",
        3 => "iv_30d",
        _ => "iv_never",
    }
}

/// \brief Current lead label (`Off` when unset or unknown).
fn lead_label(secs: u32) -> &'static str {
    tr(remind::LEAD_KEYS[lead_slot(secs)])
}

/// \brief Current interval preset label.
fn interval_label(hours: u32) -> &'static str {
    match cache::preset_index(hours) {
        Some(index) => tr(preset_key(index)),
        None => "",
    }
}

/// \brief Row label of a settings menu entry, with the current value where
///        the entry opens a preset submenu.
fn menu_row_label(app: &App, index: usize) -> String {
    match index {
        0 => format!(
            "{}: {}",
            tr("menu_interval"),
            interval_label(app.interval_h)
        ),
        1 => format!("{}: {}", tr("menu_reminder"), lead_label(app.lead_secs)),
        _ => String::from(tr("menu_refresh_now")),
    }
}

/// \brief Draw the settings menu: refresh interval, reminder, "Refresh now".
pub(crate) fn draw_menu(app: &App) -> Result<()> {
    let (w, body_h) = begin("hint_menu")?;
    let selected = app.menu_selected.min(MENU_LAST);
    draw_header(w, tr("menu_title"), "")?;
    let width = w - 8;
    let top = HEADER_H;
    let rows_top = top + 2;
    let row_count = MENU_LAST as i16 + 1;
    let row_h = ((body_h - rows_top) / row_count).max(F_SMALL.cell + 4);
    for index in 0..=MENU_LAST {
        let y = rows_top + index as i16 * row_h;
        let line = fitted_text(&menu_row_label(app, index), chars_w(width, F_SMALL));
        let is_selected = index == selected;
        if is_selected {
            canvas::draw_rect(0, y, w, row_h - 1, true)?;
            canvas::set_text_inverted(true)?;
        }
        draw_line(4, y + 1, width, &line, F_SMALL, canvas::ALIGN_LEFT)?;
        if is_selected {
            canvas::set_text_inverted(false)?;
        }
    }
    canvas::commit(false)
}

/// \brief Draw the refresh interval presets (current marked `*`).
pub(crate) fn draw_interval(app: &App) -> Result<()> {
    let (w, body_h) = begin("hint_menu")?;
    let selected = app.interval_selected.min(cache::INTERVAL_PRESETS.len() - 1);
    let current = cache::preset_index(app.interval_h);
    let right = match current {
        Some(index) => String::from(tr(preset_key(index))),
        None => String::new(),
    };
    draw_header(w, tr("menu_interval"), &right)?;
    let width = w - 8;
    let top = HEADER_H;
    let rows_top = top + 2;
    let row_count = cache::INTERVAL_PRESETS.len() as i16;
    let row_h = ((body_h - rows_top) / row_count).max(F_SMALL.cell + 4);
    for index in 0..cache::INTERVAL_PRESETS.len() {
        let y = rows_top + index as i16 * row_h;
        let label = tr(preset_key(index));
        let marker = if current == Some(index) { "* " } else { "  " };
        let line = fitted_text(&format!("{}{}", marker, label), chars_w(width, F_SMALL));
        let is_selected = index == selected;
        if is_selected {
            canvas::draw_rect(0, y, w, row_h - 1, true)?;
            canvas::set_text_inverted(true)?;
        }
        draw_line(4, y + 1, width, &line, F_SMALL, canvas::ALIGN_LEFT)?;
        if is_selected {
            canvas::set_text_inverted(false)?;
        }
    }
    canvas::commit(false)
}

/// \brief Preset slot of a stored lead (`0` = off when unknown).
fn lead_slot(secs: u32) -> usize {
    remind::lead_index(secs).unwrap_or(0)
}

/// \brief Draw the reminder lead presets (current marked `*`).
pub(crate) fn draw_lead(app: &App) -> Result<()> {
    let (w, body_h) = begin("hint_menu")?;
    let selected = app.lead_selected.min(remind::LEADS.len() - 1);
    let current = remind::lead_index(app.lead_secs);
    let right = match current {
        Some(index) => String::from(tr(remind::LEAD_KEYS[index])),
        None => String::new(),
    };
    draw_header(w, tr("menu_reminder"), &right)?;
    let width = w - 8;
    let top = HEADER_H;
    let rows_top = top + 2;
    let row_count = remind::LEADS.len() as i16;
    let row_h = ((body_h - rows_top) / row_count).max(F_SMALL.cell + 4);
    for index in 0..remind::LEADS.len() {
        let y = rows_top + index as i16 * row_h;
        let label = tr(remind::LEAD_KEYS[index]);
        let marker = if current == Some(index) { "* " } else { "  " };
        let line = fitted_text(&format!("{}{}", marker, label), chars_w(width, F_SMALL));
        let is_selected = index == selected;
        if is_selected {
            canvas::draw_rect(0, y, w, row_h - 1, true)?;
            canvas::set_text_inverted(true)?;
        }
        draw_line(4, y + 1, width, &line, F_SMALL, canvas::ALIGN_LEFT)?;
        if is_selected {
            canvas::set_text_inverted(false)?;
        }
    }
    canvas::commit(false)
}

/// \brief Spoken description of the reminder lead view.
fn lead_alt(app: &App) -> String {
    let selected = app.lead_selected.min(remind::LEADS.len() - 1);
    let mut words: Vec<String> = Vec::from([
        String::from(tr("menu_reminder")),
        String::from(tr(remind::LEAD_KEYS[selected])),
    ]);
    if let Some(current) = remind::lead_index(app.lead_secs) {
        words.push(String::from(tr(remind::LEAD_KEYS[current])));
        words.push(String::from(tr("current")));
    }
    words.push(String::from(tr("hint_menu")));
    describe::words(&words)
}

/// \brief Spoken description of the main canvas.
fn main_alt(app: &App, today: Option<i64>) -> String {
    let selected = app.selection(today);
    let mut words: Vec<String> = Vec::new();
    if app.events.is_empty() {
        words.push(String::from(tr("no_events")));
    } else if selected.shown.is_empty() {
        words.push(String::from(tr("no_upcoming")));
    } else {
        let single = selected.shown.len() == 1;
        match today {
            Some(today) => {
                for &index in &selected.shown {
                    let Some(event) = app.events.get(index) else {
                        continue;
                    };
                    words.push(text::sanitize(&event.summary));
                    words.push(status_phrase(event, today));
                    if event.start_day <= today && today < event.end_day {
                        words.push(ends_text(event.end_day));
                        words.push(event_dates(event));
                    } else {
                        words.push(event_dates(event));
                        let location = short_location(&event.location, 48);
                        if !location.is_empty() {
                            words.push(location);
                        }
                    }
                }
            }
            None => {
                if single {
                    if let Some(event) = app.events.get(selected.shown[0]) {
                        words.push(text::sanitize(&event.summary));
                        words.push(String::from(tr("clock_not_set")));
                        words.push(event_dates(event));
                        let location = short_location(&event.location, 48);
                        if !location.is_empty() {
                            words.push(location);
                        }
                    }
                } else {
                    words.push(String::from(tr("clock_not_set")));
                    for &index in &selected.shown {
                        if let Some(event) = app.events.get(index) {
                            words.push(text::sanitize(&event.summary));
                            words.push(event_dates(event));
                        }
                    }
                }
            }
        }
        if selected.more > 0 {
            words.push(more_text(selected.more));
        }
    }
    push_state(&mut words, app, app.stale_now(), app.syncing());
    words.push(String::from(tr("hint_main")));
    describe::words(&words)
}

/// \brief Spoken description of the list view.
fn list_alt(app: &App, today: Option<i64>) -> String {
    let list = app.list_indices(today);
    let mut words: Vec<String> = Vec::from([String::from(tr("list_title"))]);
    if list.is_empty() {
        if today.is_none() {
            words.push(String::from(tr("clock_not_set")));
        }
        words.push(String::from(tr("no_events")));
    } else {
        let selected = app.list_selected.min(list.len() - 1);
        words.push(format!("{}/{}", selected + 1, list.len()));
        if let Some(event) = app.events.get(list[selected]) {
            words.push(text::sanitize(&event.summary));
            words.push(event_dates(event));
            match today {
                Some(today) => words.push(status_phrase(event, today)),
                None => words.push(String::from(tr("clock_not_set"))),
            }
        }
    }
    words.push(String::from(tr("hint_list")));
    describe::words(&words)
}

/// \brief Spoken description of the detail view.
fn detail_alt(app: &App, index: usize, today: Option<i64>) -> String {
    let Some(event) = app.events.get(index) else {
        return String::from(tr("no_events"));
    };
    let mut words: Vec<String> = Vec::new();
    words.push(text::sanitize(&event.summary));
    words.push(format!("{}: {}", tr("detail_dates"), event_dates(event)));
    match today {
        Some(today) if event.start_day <= today && today < event.end_day => {
            words.push(left_text(event.end_day - today));
            words.push(ends_text(event.end_day));
        }
        Some(today) => words.push(to_go_text(event.start_day - today)),
        None => words.push(String::from(tr("clock_not_set"))),
    }
    let location = text::sanitize(&event.location);
    if !location.is_empty() {
        words.push(format!("{}: {}", tr("detail_location"), location));
    }
    let url = text::sanitize(&event.url);
    if !url.is_empty() {
        words.push(format!("{}: {}", tr("detail_url"), url));
    }
    words.push(String::from(tr("hint_detail")));
    describe::words(&words)
}

/// \brief Spoken description of the menu view.
fn menu_alt(app: &App) -> String {
    let selected = app.menu_selected.min(MENU_LAST);
    let words: Vec<String> = Vec::from([
        String::from(tr("menu_title")),
        menu_row_label(app, selected),
        String::from(tr("hint_menu")),
    ]);
    describe::words(&words)
}

/// \brief Spoken description of the refresh interval presets.
fn interval_alt(app: &App) -> String {
    let selected = app.interval_selected.min(cache::INTERVAL_PRESETS.len() - 1);
    let mut words: Vec<String> = Vec::from([
        String::from(tr("menu_interval")),
        String::from(tr(preset_key(selected))),
    ]);
    match cache::preset_index(app.interval_h) {
        Some(index) if index == selected => words.push(String::from(tr("current"))),
        Some(index) => {
            words.push(String::from(tr(preset_key(index))));
            words.push(String::from(tr("current")));
        }
        None => {}
    }
    words.push(String::from(tr("hint_menu")));
    describe::words(&words)
}

/// \brief Alt text describing the current view for speech output; `None`
///        leaves the default description untouched.
pub(crate) fn current_alt(app: &App) -> Option<String> {
    let (clock_set, now) = clock_snapshot();
    let today = today_of(clock_set, now);
    match app.view {
        View::Main => Some(main_alt(app, today)),
        View::List => Some(list_alt(app, today)),
        View::Detail(index) => Some(detail_alt(app, index, today)),
        View::Menu => Some(menu_alt(app)),
        View::Interval => Some(interval_alt(app)),
        View::Lead => Some(lead_alt(app)),
    }
}
