//! \file
//! \brief Guided direction finding by body shadowing: the user holds the
//! badge at the chest and turns right in `BEARING_SLOTS` steps of
//! `DEGREES_PER_SLOT`; the body blocks the signal from behind, so the RSSI
//! peaks while facing the target.

use crate::estimate::{Bearing, Polarity, BEARING_SLOTS};

/// Time in ms one direction is measured.
pub const COLLECT_MS: u64 = 3_000;
/// RSSI lead in dB of the best direction over the opposite one that counts
/// as a clear result.
pub const CLEAR_MIN_DB: i32 = 4;

/// \brief Stage of the walkthrough.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Explains the technique; Y starts.
    Intro,
    /// Measures direction `slot` since `since_ms`.
    Collecting { slot: usize, since_ms: u64 },
    /// Direction `slot` is measured; the user turns and presses Y.
    Turn { slot: usize },
    /// Every direction is measured.
    Done,
}

impl Step {
    /// \brief The direction the user faces or turns to next, marked on the
    ///        rose: the one being measured, else the next after a measured one.
    pub fn marked_slot(self) -> Option<usize> {
        match self {
            Step::Collecting { slot, .. } => Some(slot),
            Step::Turn { slot } => Some(slot + 1),
            Step::Intro | Step::Done => None,
        }
    }
}

/// \brief How reliable the found direction is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confidence {
    Clear,
    Uncertain,
}

/// \brief One direction-finding walkthrough.
pub struct BearingRun {
    step: Step,
    bearing: Bearing,
    samples: u32,
}

impl Default for BearingRun {
    fn default() -> Self {
        Self::new()
    }
}

impl BearingRun {
    /// \brief Walkthrough at the intro.
    pub const fn new() -> Self {
        Self {
            step: Step::Intro,
            bearing: Bearing::new(Polarity::HigherIsCloser),
            samples: 0,
        }
    }

    /// \brief Current stage.
    pub fn step(&self) -> Step {
        self.step
    }

    /// \brief Y: starts measuring the first or the next direction.
    /// \return Whether the stage changed.
    pub fn on_yes(&mut self, now_ms: u64) -> bool {
        let slot = match self.step {
            Step::Intro => 0,
            Step::Turn { slot } => slot + 1,
            Step::Collecting { .. } | Step::Done => return false,
        };
        self.step = Step::Collecting {
            slot,
            since_ms: now_ms,
        };
        self.samples = 0;
        true
    }

    /// \brief Adds an RSSI sample to the direction being measured.
    pub fn on_sample(&mut self, dbm: i8) {
        if let Step::Collecting { slot, .. } = self.step {
            self.bearing.add(slot, i32::from(dbm));
            self.samples += 1;
        }
    }

    /// \brief Ends a measurement after `COLLECT_MS` once it has a sample.
    /// \return Whether the stage changed.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        let Step::Collecting { slot, since_ms } = self.step else {
            return false;
        };
        if now_ms.saturating_sub(since_ms) < COLLECT_MS || self.samples == 0 {
            return false;
        }
        self.step = if slot + 1 == BEARING_SLOTS {
            Step::Done
        } else {
            Step::Turn { slot }
        };
        true
    }

    /// \brief Whether the measurement waits for its first sample past `COLLECT_MS`.
    pub fn starved(&self, now_ms: u64) -> bool {
        matches!(self.step, Step::Collecting { since_ms, .. }
            if now_ms.saturating_sub(since_ms) >= COLLECT_MS && self.samples == 0)
    }

    /// \brief Elapsed measuring time of the current direction, capped at `COLLECT_MS`.
    pub fn elapsed_ms(&self, now_ms: u64) -> u64 {
        match self.step {
            Step::Collecting { since_ms, .. } => now_ms.saturating_sub(since_ms).min(COLLECT_MS),
            _ => 0,
        }
    }

    /// \brief Directions measured completely.
    pub fn measured(&self) -> usize {
        match self.step {
            Step::Intro => 0,
            Step::Collecting { slot, .. } => slot,
            Step::Turn { slot } => slot + 1,
            Step::Done => BEARING_SLOTS,
        }
    }

    /// \brief Best direction relative to the start and its confidence, once done.
    pub fn result(&self) -> Option<(usize, Confidence)> {
        if self.step != Step::Done {
            return None;
        }
        let (slot, lead) = self.bearing.best()?;
        let confidence = if lead >= CLEAR_MIN_DB {
            Confidence::Clear
        } else {
            Confidence::Uncertain
        };
        Some((slot, confidence))
    }
}

/// \brief i18n key of a direction relative to the start orientation; slot
/// `k` is `k` right turns of `DEGREES_PER_SLOT`.
pub fn direction_key(slot: usize) -> &'static str {
    const KEYS: [&str; BEARING_SLOTS] = [
        "dir_ahead",
        "dir_ahead_right",
        "dir_right",
        "dir_behind_right",
        "dir_behind",
        "dir_behind_left",
        "dir_left",
        "dir_ahead_left",
    ];
    KEYS[slot % BEARING_SLOTS]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with(values: [i8; BEARING_SLOTS]) -> BearingRun {
        let mut r = BearingRun::new();
        let mut now = 0;
        for v in values {
            assert!(r.on_yes(now));
            r.on_sample(v);
            assert!(!r.tick(now + COLLECT_MS - 1));
            now += COLLECT_MS;
            assert!(r.tick(now));
        }
        r
    }

    #[test]
    fn walkthrough_finds_strongest_direction() {
        let r = run_with([-70, -65, -55, -62, -68, -75, -80, -72]);
        assert_eq!(r.step(), Step::Done);
        assert_eq!(r.measured(), BEARING_SLOTS);
        assert_eq!(r.result(), Some((2, Confidence::Clear)));
    }

    #[test]
    fn flat_signal_is_uncertain() {
        let r = run_with([-60, -61, -60, -59, -61, -60, -62, -60]);
        assert_eq!(r.result(), Some((3, Confidence::Uncertain)));
    }

    #[test]
    fn measurement_waits_for_a_sample() {
        let mut r = BearingRun::new();
        assert_eq!(r.result(), None);
        r.on_yes(0);
        assert!(!r.tick(COLLECT_MS * 2));
        assert!(r.starved(COLLECT_MS));
        r.on_sample(-60);
        assert!(r.tick(COLLECT_MS * 2));
        assert_eq!(r.step(), Step::Turn { slot: 0 });
        assert_eq!(r.measured(), 1);
        assert!(r.on_yes(7));
        assert_eq!(
            r.step(),
            Step::Collecting {
                slot: 1,
                since_ms: 7
            }
        );
    }

    #[test]
    fn samples_outside_collecting_are_ignored() {
        let mut r = BearingRun::new();
        r.on_sample(-30);
        assert_eq!(r.elapsed_ms(5), 0);
        r.on_yes(0);
        assert_eq!(r.elapsed_ms(COLLECT_MS * 3), COLLECT_MS);
    }

    #[test]
    fn direction_words() {
        assert_eq!(direction_key(0), "dir_ahead");
        assert_eq!(direction_key(3), "dir_behind_right");
        assert_eq!(direction_key(7), "dir_ahead_left");
    }

    #[test]
    fn the_rose_marks_the_measured_then_the_next_direction() {
        assert_eq!(Step::Intro.marked_slot(), None);
        assert_eq!(
            Step::Collecting {
                slot: 2,
                since_ms: 0
            }
            .marked_slot(),
            Some(2)
        );
        assert_eq!(Step::Turn { slot: 2 }.marked_slot(), Some(3));
        assert_eq!(Step::Done.marked_slot(), None);
    }
}
