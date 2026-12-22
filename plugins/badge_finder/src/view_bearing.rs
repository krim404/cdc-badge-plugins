//! \file
//! \brief Bearing screen: a rose of eight directions next to step-by-step
//! instructions, then the found direction in words with its confidence.

use crate::bearing::{direction_key, Confidence, Step, COLLECT_MS};
use crate::estimate::{Code, BEARING_SLOTS};
use crate::gfx::{truncate, wrap, Bitmap, Font, Painter, SCREEN_W};
use crate::strings::{fill, Tr};
use crate::widgets::{code_str, footer, header_with_right, progress, HEADER_H, MARGIN};
use alloc::format;
use alloc::string::String;

/// Side of the rose bitmap.
pub const ROSE: i16 = 92;
/// Top of the rose.
const ROSE_Y: i16 = HEADER_H + 2;
/// Left edge of the instruction panel.
const PANEL_X: i16 = MARGIN + ROSE + 10;
/// Width of the instruction panel.
const PANEL_W: i16 = SCREEN_W - PANEL_X - MARGIN;
/// Top of the panel title.
const PANEL_TITLE_Y: i16 = HEADER_H + 4;
/// Top of the panel body text.
const PANEL_BODY_Y: i16 = HEADER_H + 26;
/// Line pitch of the panel body text.
const BODY_PITCH: i16 = 10;
/// Body lines of the panel.
const BODY_LINES: usize = 5;
/// Lines of the direction words.
const RESULT_LINES: usize = 2;
/// Line pitch of the direction words.
const RESULT_PITCH: i16 = 19;
/// Gap between the direction words and the lines below them.
const RESULT_GAP: i16 = 6;
/// Top of the measuring progress bar.
const PROGRESS_Y: i16 = 82;
/// Height of the measuring progress bar.
const PROGRESS_H: i16 = 10;

/// Scale of the integer direction vectors.
const UNIT: i32 = 1000;
/// Direction of each slot centre, x right and y up, scaled by `UNIT`.
const SLOT_DIRS: [(i32, i32); BEARING_SLOTS] = [
    (0, 1000),
    (707, 707),
    (1000, 0),
    (707, -707),
    (0, -1000),
    (-707, -707),
    (-1000, 0),
    (-707, 707),
];
/// Boundary directions between the slots, x right and y up, scaled by `UNIT`.
const EDGE_DIRS: [(i32, i32); BEARING_SLOTS] = [
    (383, 924),
    (924, 383),
    (924, -383),
    (383, -924),
    (-383, -924),
    (-924, -383),
    (-924, 383),
    (-383, 924),
];
/// tan(22.5°) scaled by `TAN_SCALE`.
const TAN_22_5: i32 = 53;
/// Scale of `TAN_22_5`.
const TAN_SCALE: i32 = 128;
/// Hub radius as a fraction of the rose radius.
const HUB_DIV: i32 = 5;
/// Thickness of the result arrow shaft.
const ARROW_PEN: i32 = 3;
/// Length of the result arrow head along the arrow.
const ARROW_HEAD: i32 = 14;
/// Half width of the result arrow head.
const ARROW_HEAD_HALF: i32 = 8;
/// Half size of the "you" marker in the hub.
const YOU: i32 = 4;
/// Spacing of the dots in a measured sector.
const DOT_STEP: i32 = 3;

/// \brief Content of the bearing screen.
pub struct BearingData<'a> {
    pub code: Option<&'a Code>,
    pub name: &'a str,
    pub step: Step,
    pub measured: usize,
    pub elapsed_ms: u64,
    /// The measurement waits for its first sample.
    pub starved: bool,
    pub result: Option<(usize, Confidence)>,
}

/// \brief Slot of the point `(dx, dy)` relative to the centre, y up.
pub fn sector(dx: i32, dy: i32) -> usize {
    let (ax, ay) = (dx.abs() * TAN_SCALE, dy.abs() * TAN_SCALE);
    if ax <= TAN_22_5 * dy.abs() {
        if dy > 0 {
            0
        } else {
            4
        }
    } else if ay <= TAN_22_5 * dx.abs() {
        if dx > 0 {
            2
        } else {
            6
        }
    } else {
        match (dx > 0, dy > 0) {
            (true, true) => 1,
            (true, false) => 3,
            (false, false) => 5,
            (false, true) => 7,
        }
    }
}

/// \brief The rose: measured sectors dotted, the `current` one solid, the
/// `best` one shaded with an arrow pointing into it; the hub marks the start
/// orientation.
pub fn rose(measured: usize, current: Option<usize>, best: Option<usize>) -> Bitmap {
    let mut b = Bitmap::new(ROSE, ROSE);
    let c = i32::from(ROSE) / 2;
    let r = c - 1;
    let hub = r / HUB_DIV;
    for y in 0..i32::from(ROSE) {
        for x in 0..i32::from(ROSE) {
            let (dx, dy) = (x - c, c - y);
            let d2 = dx * dx + dy * dy;
            if d2 > r * r + r || d2 < hub * hub {
                continue;
            }
            let s = sector(dx, dy);
            let rim = d2 > (r - 1) * (r - 1) + (r - 1);
            let ink = if rim || Some(s) == current {
                true
            } else if Some(s) == best {
                (x + y) % 2 == 0
            } else if s < measured {
                x % DOT_STEP == 0 && y % DOT_STEP == 0
            } else {
                false
            };
            if ink {
                b.set(x, y);
            }
        }
    }
    let at = |(ux, uy): (i32, i32), len: i32| (c + ux * len / UNIT, c - uy * len / UNIT);
    for dir in EDGE_DIRS {
        b.line(at(dir, hub), at(dir, r), 1);
    }
    if let Some(s) = best {
        let dir = SLOT_DIRS[s % BEARING_SLOTS];
        let tip = at(dir, r - 2);
        let base = at(dir, r - 2 - ARROW_HEAD);
        b.line(at(dir, hub), base, ARROW_PEN);
        let (px, py) = (
            -dir.1 * ARROW_HEAD_HALF / UNIT,
            dir.0 * ARROW_HEAD_HALF / UNIT,
        );
        b.triangle(tip, (base.0 + px, base.1 - py), (base.0 - px, base.1 + py));
    }
    b.triangle((c, c - YOU - 1), (c - YOU, c + YOU), (c + YOU, c + YOU));
    b
}

fn body<P: Painter + ?Sized>(p: &mut P, text: &str, lines: usize) {
    for (i, line) in wrap(text, PANEL_W, Font::Small, lines).iter().enumerate() {
        p.text(
            PANEL_X,
            PANEL_BODY_Y + i as i16 * BODY_PITCH,
            line,
            Font::Small,
            false,
        );
    }
}

/// \brief Draws the bearing screen.
pub fn render<P: Painter + ?Sized>(d: &BearingData, tr: &dyn Tr, p: &mut P) {
    let progress_text = format!("{}/{}", d.measured, BEARING_SLOTS);
    header_with_right(
        p,
        d.code.map(code_str).unwrap_or(""),
        d.name,
        &progress_text,
    );

    let (current, best) = match d.step {
        Step::Done => (None, d.result.map(|(s, _)| s)),
        step => (step.marked_slot(), None),
    };
    p.bitmap(MARGIN, ROSE_Y, &rose(d.measured, current, best));

    let (title, hint) = match d.step {
        Step::Intro => {
            body(p, tr.tr("brg_intro"), BODY_LINES);
            (tr.tr("brg_title"), "hint_brg_start")
        }
        Step::Collecting { .. } => {
            body(
                p,
                tr.tr(if d.starved { "brg_starved" } else { "brg_hold" }),
                3,
            );
            progress(
                p,
                PANEL_X,
                PROGRESS_Y,
                PANEL_W,
                PROGRESS_H,
                d.elapsed_ms as u32,
                COLLECT_MS as u32,
            );
            (tr.tr("brg_measuring"), "hint_brg_abort")
        }
        Step::Turn { .. } => {
            body(p, tr.tr("brg_turn_body"), BODY_LINES);
            (tr.tr("brg_turn"), "hint_brg_next")
        }
        Step::Done => {
            match d.result {
                Some((slot, confidence)) => {
                    let words = wrap(
                        tr.tr(direction_key(slot)),
                        PANEL_W,
                        Font::Bold12,
                        RESULT_LINES,
                    );
                    for (i, line) in words.iter().enumerate() {
                        let y = PANEL_BODY_Y + i as i16 * RESULT_PITCH;
                        p.text(PANEL_X, y, line, Font::Bold12, false);
                    }
                    let key = match confidence {
                        Confidence::Clear => "brg_clear",
                        Confidence::Uncertain => "brg_uncertain",
                    };
                    let y = PANEL_BODY_Y + words.len() as i16 * RESULT_PITCH + RESULT_GAP;
                    let lines = [
                        String::from(tr.tr("brg_relative")),
                        fill(tr.tr("brg_confidence"), tr.tr(key)),
                    ];
                    for (i, l) in lines.iter().enumerate() {
                        let l = truncate(l, PANEL_W, Font::Small);
                        p.text(PANEL_X, y + i as i16 * BODY_PITCH, &l, Font::Small, false);
                    }
                }
                None => body(p, tr.tr("brg_failed"), BODY_LINES),
            }
            (tr.tr("brg_result"), "hint_brg_done")
        }
    };
    p.text(
        PANEL_X,
        PANEL_TITLE_Y,
        &truncate(title, PANEL_W, Font::Bold9),
        Font::Bold9,
        false,
    );
    footer(p, tr.tr(hint));
}

/// \brief Alt text of the bearing screen: the sector the rose marks.
pub fn sector_alt(slot: usize, tr: &dyn Tr) -> String {
    fill(tr.tr("a11y_sector"), tr.tr(direction_key(slot)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Recorder;
    use crate::strings::test_support::KeyTr;
    use crate::view_seek::tests::assert_frame_ok;

    #[test]
    fn sector_alt_names_the_marked_direction() {
        assert_eq!(sector_alt(0, &KeyTr), "dir_ahead");
        assert_eq!(sector_alt(3, &KeyTr), "dir_behind_right");
    }

    #[test]
    fn sectors_clockwise_from_ahead() {
        assert_eq!(sector(0, 10), 0);
        assert_eq!(sector(10, 10), 1);
        assert_eq!(sector(10, 0), 2);
        assert_eq!(sector(10, -10), 3);
        assert_eq!(sector(0, -10), 4);
        assert_eq!(sector(-10, -10), 5);
        assert_eq!(sector(-10, 0), 6);
        assert_eq!(sector(-10, 10), 7);
        assert_eq!(sector(3, 10), 0);
        assert_eq!(sector(5, 10), 1);
    }

    #[test]
    fn rose_marks_current_and_best() {
        let c = i32::from(ROSE) / 2;
        let probe = c * 2 / 3;
        let plain = rose(0, None, None);
        assert!(!plain.get(c, c - probe));
        let current = rose(0, Some(0), None);
        assert!(current.get(c, c - probe));
        let best = rose(BEARING_SLOTS, None, Some(2));
        assert!(best.get(c + probe, c));
        assert!(best.ink_count() > plain.ink_count());
    }

    #[test]
    fn bearing_frames() {
        let steps = [
            (Step::Intro, 0, None),
            (
                Step::Collecting {
                    slot: 2,
                    since_ms: 0,
                },
                2,
                None,
            ),
            (Step::Turn { slot: 2 }, 3, None),
            (Step::Done, BEARING_SLOTS, Some((3, Confidence::Clear))),
            (Step::Done, BEARING_SLOTS, None),
        ];
        for (step, measured, result) in steps {
            let mut r = Recorder::default();
            render(
                &BearingData {
                    code: Some(b"7K2Q"),
                    name: "krim",
                    step,
                    measured,
                    elapsed_ms: 1500,
                    starved: false,
                    result,
                },
                &KeyTr,
                &mut r,
            );
            assert_frame_ok(&r);
        }
    }
}
