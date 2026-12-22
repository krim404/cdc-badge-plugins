//! \file
//! \brief Reusable screen parts: header, timeline bar, footer, scrollbar, rules, symbols.

use crate::core::civil::{LocalDateTime, SECS_PER_HOUR};
use crate::gfx::icons::BELL_7X7;
use crate::gfx::paint::Painter;
use crate::gfx::text::{truncate, width, Font};
use crate::gfx::{micro, SCREEN_W};
use crate::i18n::fmt_hhmm;
use crate::views::layout::*;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub const CLOCK_UNSET: &str = "--:--";
const HOURS_PER_DAY: i64 = 24;
const STAR: &str = "*";

/// \brief Content of the header bar. `right` replaces the battery block.
pub struct HeaderData<'a> {
    pub left: &'a str,
    pub right: Option<&'a str>,
    pub clock: Option<LocalDateTime>,
    pub battery_pct: Option<u8>,
}

/// \brief Window and "My day" spans (UTC seconds) of the timeline bar.
pub struct TimelineData<'a> {
    pub w0: i64,
    pub w1: i64,
    pub now: Option<i64>,
    pub offset_s: i32,
    pub mine: &'a [(i64, i64)],
}

fn battery(p: &mut dyn Painter, pct: u8) {
    let pct = i64::from(pct.min(PERCENT_MAX));
    let max = i64::from(BATTERY_FILL_MAX_W);
    let full = i64::from(PERCENT_MAX);
    let fill = ((max * pct * 2 + full) / (2 * full)) as i16;
    p.set_ink_white(true);
    p.rect(BATTERY_X, BATTERY_Y, BATTERY_W, BATTERY_H, false);
    p.rect(
        BATTERY_NUB_X,
        BATTERY_NUB_Y,
        BATTERY_NUB_W,
        BATTERY_NUB_H,
        true,
    );
    if fill > 0 {
        p.rect(BATTERY_FILL_X, BATTERY_FILL_Y, fill, BATTERY_FILL_H, true);
    }
    p.set_ink_white(false);
    let digits = pct.to_string();
    let x = BATTERY_DIGITS_X.min(SCREEN_W - width(&digits, Font::Small));
    p.text(x, BATTERY_DIGITS_Y, &digits, Font::Small, true);
}

/// \brief Header bar: left text, then on the right the clock and the battery or `right` text.
pub fn header(p: &mut dyn Painter, d: &HeaderData) {
    p.rect(0, 0, SCREEN_W, HEADER_H, true);
    let right_x = if let Some(right) = d.right {
        let right = truncate(right, HEADER_RIGHT_MAX_W, Font::Small);
        let x = HEADER_RIGHT_X - width(&right, Font::Small);
        p.text(x, HEADER_TEXT_Y, &right, Font::Small, true);
        x
    } else if let Some(pct) = d.battery_pct {
        battery(p, pct);
        BATTERY_X
    } else {
        HEADER_RIGHT_X + HEADER_GAP
    };
    let clock = d
        .clock
        .map_or_else(|| String::from(CLOCK_UNSET), |t| fmt_hhmm(&t));
    let clock_x = right_x - HEADER_GAP - width(&clock, Font::Small);
    p.text(clock_x, HEADER_TEXT_Y, &clock, Font::Small, true);
    let left = truncate(d.left, clock_x - HEADER_GAP - HEADER_LEFT_X, Font::Small);
    p.text(HEADER_LEFT_X, HEADER_TEXT_Y, &left, Font::Small, true);
}

/// \brief Lane per span (greedy by start) and the merged spans where two or more overlap.
pub fn lanes(spans: &[(i64, i64)]) -> (Vec<u8>, Vec<(i64, i64)>) {
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by_key(|&i| spans[i].0);
    let mut lane_end: Vec<i64> = Vec::new();
    let mut lane_of = alloc::vec![0u8; spans.len()];
    for i in order {
        let (s, e) = spans[i];
        let lane = lane_end
            .iter()
            .position(|&end| end <= s)
            .unwrap_or(lane_end.len());
        if lane == lane_end.len() {
            lane_end.push(e);
        } else {
            lane_end[lane] = e;
        }
        lane_of[i] = lane as u8;
    }

    let mut edges: Vec<(i64, i32)> = Vec::new();
    for &(s, e) in spans.iter().filter(|(s, e)| e > s) {
        edges.push((s, 1));
        edges.push((e, -1));
    }
    edges.sort();
    let mut conflicts: Vec<(i64, i64)> = Vec::new();
    let mut depth = 0;
    let mut from = 0;
    for (t, delta) in edges {
        let was = depth;
        depth += delta;
        if was < 2 && depth >= 2 {
            from = t;
        } else if was >= 2 && depth < 2 {
            match conflicts.last_mut() {
                Some(last) if last.1 == from => last.1 = t,
                _ => conflicts.push((from, t)),
            }
        }
    }
    (lane_of, conflicts)
}

/// \brief Pixel column of `t` inside the window, clamped to the bar.
fn x_of(t: i64, w0: i64, w1: i64) -> i16 {
    let span = w1 - w0;
    let num = (t.clamp(w0, w1) - w0) * i64::from(TL_MAX_X);
    ((num * 2 + span) / (2 * span)) as i16
}

fn label(p: &mut dyn Painter, x: i16, hour: i64) {
    let text = hour.to_string();
    let w = micro::width(&text);
    micro::draw(p, (x - w / 2).clamp(0, SCREEN_W - w), TL_LABEL_Y, &text);
}

fn block(p: &mut dyn Painter, x0: i16, x1: i16, y: i16, h: i16, solid: bool) {
    let w = (x1 - x0).max(TL_MIN_BLOCK_W);
    let x = x0.min(SCREEN_W - w);
    if solid {
        p.rect(x, y, w, h, true);
    } else {
        p.shaded_rect(x, y, w, h);
    }
}

fn now_marker(p: &mut dyn Painter, x: i16) {
    p.vline(x, TL_NOW_Y, TL_NOW_H);
    for i in 0..TL_NOW_TRIANGLE_H {
        let x0 = (x - TL_NOW_HALF_W + i).max(0);
        let x1 = (x + TL_NOW_HALF_W - i).min(TL_MAX_X);
        p.hline(x0, TL_NOW_Y + i, x1 - x0 + 1);
    }
}

/// \brief Day timeline bar: hour labels, "My day" blocks, conflicts, baseline, ticks, now marker.
/// \return The number of "My day" blocks and of conflicts drawn.
pub fn timeline(p: &mut dyn Painter, d: &TimelineData) -> (usize, usize) {
    let (w0, w1) = (d.w0, d.w1);
    if w1 <= w0 {
        return (0, 0);
    }
    let first_tick = w0 + (-(w0 + i64::from(d.offset_s))).rem_euclid(SECS_PER_HOUR);
    let mut t = first_tick;
    while t <= w1 {
        let x = x_of(t, w0, w1);
        let hour = (t + i64::from(d.offset_s))
            .div_euclid(SECS_PER_HOUR)
            .rem_euclid(HOURS_PER_DAY);
        if hour % TL_LABEL_EVERY_H == 0 {
            label(p, x, hour);
            p.vline(x, TL_TICK_Y, TL_LABEL_TICK_H);
        } else {
            p.vline(x, TL_TICK_Y, TL_TICK_H);
        }
        t += SECS_PER_HOUR;
    }

    let visible: Vec<(i64, i64)> = d
        .mine
        .iter()
        .filter(|&&(s, e)| e > w0 && s < w1)
        .map(|&(s, e)| (s.max(w0), e.min(w1)))
        .collect();
    let (lane_of, conflicts) = lanes(&visible);
    for (&(s, e), &lane) in visible.iter().zip(&lane_of) {
        let overlapped = visible.iter().filter(|&&(s2, e2)| s2 < e && e2 > s).count() > 1;
        let (y, h) = if overlapped {
            (TL_BLOCK_Y + i16::from(lane.min(1)) * TL_LANE_H, TL_LANE_H)
        } else {
            (TL_BLOCK_Y, TL_BLOCK_H)
        };
        block(p, x_of(s, w0, w1), x_of(e, w0, w1), y, h, false);
    }
    for &(s, e) in &conflicts {
        block(
            p,
            x_of(s, w0, w1),
            x_of(e, w0, w1),
            TL_BLOCK_Y,
            TL_BLOCK_H,
            true,
        );
    }

    let split = d.now.map_or(0, |n| x_of(n, w0, w1));
    dotted_rule(p, 0, TL_BASE_Y, split);
    p.hline(split, TL_BASE_Y, SCREEN_W - split);
    if let Some(n) = d.now.filter(|n| (w0..=w1).contains(n)) {
        now_marker(p, x_of(n, w0, w1));
    }
    (visible.len(), conflicts.len())
}

/// \brief Footer bar with one line of text and an optional right-aligned `right` text.
pub fn footer(p: &mut dyn Painter, text: &str, right: Option<&str>) {
    p.rect(0, FOOTER_Y, SCREEN_W, FOOTER_H, true);
    let mut max = FOOTER_TEXT_MAX_W;
    if let Some(right) = right {
        let right = truncate(right, FOOTER_TEXT_MAX_W, Font::Small);
        let w = width(&right, Font::Small);
        p.text(FOOTER_RIGHT_X - w, FOOTER_TEXT_Y, &right, Font::Small, true);
        max -= w + TEXT_GAP;
    }
    let text = truncate(text, max, Font::Small);
    p.text(FOOTER_TEXT_X, FOOTER_TEXT_Y, &text, Font::Small, true);
}

/// \brief Scrollbar thumb in a column of height `h`; nothing when everything is visible.
pub fn scrollbar(
    p: &mut dyn Painter,
    x: i16,
    y: i16,
    h: i16,
    first: usize,
    visible: usize,
    total: usize,
) {
    if total <= visible || total == 0 {
        return;
    }
    let thumb = ((h as usize * visible / total) as i16)
        .max(SCROLLBAR_MIN_H)
        .min(h);
    let travel = total - visible;
    let off = ((h - thumb) as usize * first.min(travel) / travel) as i16;
    p.rect(x, y + off, SCROLLBAR_W, thumb, true);
}

/// \brief Dotted horizontal rule, one pixel every second column, drawn as one bitmap row.
pub fn dotted_rule(p: &mut dyn Painter, x: i16, y: i16, w: i16) {
    const DOTS: [u8; SCREEN_W as usize / 8 + 1] = [0xAA; SCREEN_W as usize / 8 + 1];
    let w = w.clamp(0, SCREEN_W);
    if w > 0 {
        p.bitmap(x, y, w, 1, &DOTS[..(w as usize).div_ceil(8)]);
    }
}

/// \brief Solid horizontal rule.
pub fn rule(p: &mut dyn Painter, x: i16, y: i16, w: i16) {
    p.hline(x, y, w);
}

/// \brief Width of the symbols that `symbols` draws, the gaps between them included and no trailing gap; 0 without symbols.
pub fn symbols_width(fav: bool, alarm: bool, friends: u8) -> i16 {
    let w = [
        (fav, SYMBOL_STAR_W),
        (alarm, BELL_SIZE),
        (friends > 0, SYMBOL_BADGE_W),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, w)| w + SYMBOL_GAP)
    .sum::<i16>();
    (w - SYMBOL_GAP).max(0)
}

/// \brief Row symbols right-aligned at `right_x`: star, bell, friend badge from the right.
///        With `inverted` they are drawn white for a filled row. Returns the left edge of the leftmost
///        symbol, `right_x` without symbols; the gap to the text is not included.
pub fn symbols(
    p: &mut dyn Painter,
    right_x: i16,
    y: i16,
    fav: bool,
    alarm: bool,
    friends: u8,
    inverted: bool,
) -> i16 {
    let mut x = right_x;
    if fav {
        x -= SYMBOL_STAR_W;
        p.text(x, y, STAR, Font::Small, inverted);
        x -= SYMBOL_GAP;
    }
    if alarm {
        x -= BELL_SIZE;
        p.set_ink_white(inverted);
        p.bitmap(x, y + SYMBOL_BELL_Y, BELL_SIZE, BELL_SIZE, &BELL_7X7);
        p.set_ink_white(false);
        x -= SYMBOL_GAP;
    }
    if friends > 0 {
        x -= SYMBOL_BADGE_W;
        p.set_ink_white(inverted);
        p.rect(x, y, SYMBOL_BADGE_W, SYMBOL_BADGE_H, true);
        p.set_ink_white(false);
        let digit = friends.min(SYMBOL_BADGE_MAX_DIGIT).to_string();
        let (tx, ty) = (x + SYMBOL_BADGE_TEXT_DX, y + SYMBOL_BADGE_TEXT_DY);
        p.text(tx, ty, &digit, Font::Small, !inverted);
        x -= SYMBOL_GAP;
    }
    if x == right_x {
        right_x
    } else {
        x + SYMBOL_GAP
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::civil::{local_to_utc, LocalDateTime};
    use crate::gfx::paint::{Op, Recorder};

    const OFFSET: i32 = 3600;

    fn lt(hour: u8, minute: u8) -> LocalDateTime {
        LocalDateTime {
            year: 2026,
            month: 12,
            day: 28,
            hour,
            minute,
            weekday: 1,
        }
    }
    fn hd(clock: Option<LocalDateTime>) -> HeaderData<'static> {
        HeaderData {
            left: "Mo 28.12.",
            right: None,
            clock,
            battery_pct: Some(76),
        }
    }
    fn h(n: u8) -> i64 {
        local_to_utc(2026, 12, 28, n, 0, OFFSET)
    }
    fn td(mine: &[(i64, i64)]) -> TimelineData<'_> {
        TimelineData {
            w0: h(10),
            w1: h(22),
            now: Some(h(14)),
            offset_s: OFFSET,
            mine,
        }
    }

    #[test]
    fn header_clock_and_unset() {
        let mut r = Recorder::default();
        header(&mut r, &hd(Some(lt(14, 32))));
        assert!(r.texts().contains(&"14:32".into()));
        let mut r = Recorder::default();
        header(&mut r, &hd(None));
        assert!(r.texts().contains(&"--:--".into()));
    }
    #[test]
    fn header_long_left_in_bounds() {
        let mut r = Recorder::default();
        header(
            &mut r,
            &HeaderData {
                left: &"x".repeat(200),
                right: None,
                clock: None,
                battery_pct: Some(100),
            },
        );
        r.assert_in_bounds();
    }
    #[test]
    fn header_right_replaces_battery() {
        let mut r = Recorder::default();
        header(
            &mut r,
            &HeaderData {
                left: "a",
                right: Some("2/3"),
                clock: None,
                battery_pct: Some(50),
            },
        );
        r.assert_in_bounds();
        assert!(r.texts().contains(&"2/3".into()));
        assert!(!r.texts().contains(&"50".into()));
    }
    #[test]
    fn lanes_and_conflicts() {
        let (l, c) = lanes(&[(0, 60), (30, 90), (100, 120)]);
        assert_eq!(l, vec![0, 1, 0]);
        assert_eq!(c, vec![(30, 60)]);
    }
    #[test]
    fn conflict_drawn_solid() {
        let mut r = Recorder::default();
        timeline(&mut r, &td(&[(h(14), h(15)), (h(14) + 1800, h(16))]));
        assert!(r
            .filled_rects()
            .iter()
            .any(|&(_, y, _, hh)| y == 18 && hh == 6));
        r.assert_in_bounds();
    }
    #[test]
    fn outside_window_not_drawn() {
        let mut r = Recorder::default();
        timeline(&mut r, &td(&[(h(23), h(25))]));
        assert_eq!(r.count_shaded(), 0);
    }
    fn marker_ops(r: &Recorder) -> Vec<Op> {
        r.ops
            .iter()
            .filter(|o| match o {
                Op::VLine { y, .. } | Op::HLine { y, .. } => (17..=20).contains(y),
                _ => false,
            })
            .cloned()
            .collect()
    }
    #[test]
    fn now_hidden_without_clock() {
        let mut r = Recorder::default();
        timeline(
            &mut r,
            &TimelineData {
                now: None,
                ..td(&[])
            },
        );
        assert!(marker_ops(&r).is_empty());
    }
    #[test]
    fn now_marker_inside_window() {
        let mut r = Recorder::default();
        timeline(&mut r, &td(&[]));
        assert!(marker_ops(&r).contains(&Op::VLine {
            x: 98,
            y: 17,
            h: 11
        }));
        assert!(marker_ops(&r).contains(&Op::HLine { x: 95, y: 17, w: 7 }));
    }
    #[test]
    fn now_marker_hidden_outside_window() {
        for now in [h(9), h(23)] {
            let mut r = Recorder::default();
            timeline(
                &mut r,
                &TimelineData {
                    now: Some(now),
                    ..td(&[])
                },
            );
            assert!(marker_ops(&r).is_empty());
        }
    }
    #[test]
    fn labels_on_six_hour_marks() {
        let mut r = Recorder::default();
        timeline(&mut r, &td(&[]));
        r.assert_in_bounds();
        let long: Vec<i16> = r
            .ops
            .iter()
            .filter_map(|o| match o {
                Op::VLine { x, y: 25, h: 3 } => Some(*x),
                _ => None,
            })
            .collect();
        assert_eq!(long, vec![49, 197]);
        let short = r
            .ops
            .iter()
            .filter(|o| matches!(o, Op::VLine { y: 25, h: 1, .. }))
            .count();
        assert_eq!(short, 13 - 2);
        // "12" at x 46..52, "18" at x 194..200: one 3x5 bitmap per glyph, no other label
        let glyphs: Vec<i16> = r
            .ops
            .iter()
            .filter_map(|o| match o {
                Op::Bitmap {
                    x,
                    y: 12,
                    w: 3,
                    h: 5,
                } => Some(*x),
                _ => None,
            })
            .collect();
        assert_eq!(glyphs, vec![46, 50, 194, 198]);
    }
    #[test]
    fn lanes_three_overlapping() {
        let (l, c) = lanes(&[(0, 60), (30, 90), (50, 120)]);
        assert_eq!(l, vec![0, 1, 2]);
        assert_eq!(c, vec![(30, 90)]);
    }
    #[test]
    fn span_clipped_to_window_start() {
        let mut r = Recorder::default();
        timeline(&mut r, &td(&[(h(9), h(11))]));
        assert!(r.ops.contains(&Op::Shaded {
            x: 0,
            y: 18,
            w: 25,
            h: 6
        }));
    }
    #[test]
    fn symbols_width_matches_drawing() {
        for fav in [false, true] {
            for alarm in [false, true] {
                for friends in [0, 3] {
                    let mut r = Recorder::default();
                    let left = symbols(&mut r, 294, 30, fav, alarm, friends, false);
                    assert_eq!(294 - left, symbols_width(fav, alarm, friends));
                    r.assert_in_bounds();
                }
            }
        }
    }
    #[test]
    fn scrollbar_only_when_overflowing() {
        let mut r = Recorder::default();
        scrollbar(&mut r, 294, 29, 98, 0, 10, 10);
        assert!(r.ops.is_empty());
        scrollbar(&mut r, 294, 29, 98, 95, 5, 100);
        let &(_, y, _, hh) = r.filled_rects().last().unwrap();
        assert!(hh >= 6 && y + hh <= 29 + 98);
    }
}
