//! \file
//! \brief Holds back a code the scanner reads again and again while it stays
//!        in front of it. Pure, host-testable.

use alloc::string::String;

/// A read of the same account within this time of its last read counts as
/// the same pass in front of the scanner. Must be longer than the interval
/// at which the scanner reads the same code again in continuous mode.
pub const GAP_MS: u64 = 5000;

/// The account of the last handled scan and when the scanner last saw it.
#[derive(Default)]
pub struct RepeatGuard {
    label: String,
    last_ms: u64,
}

impl RepeatGuard {
    pub const fn new() -> Self {
        Self {
            label: String::new(),
            last_ms: 0,
        }
    }

    /// Remembers `label` as handled at `now_ms`.
    pub fn arm(&mut self, label: &str, now_ms: u64) {
        self.label.clear();
        self.label.push_str(label);
        self.last_ms = now_ms;
    }

    /// Restarts the gap at `now_ms`, for the moment a request ends.
    pub fn touch(&mut self, now_ms: u64) {
        self.last_ms = now_ms;
    }

    /// Forgets the last account.
    pub fn clear(&mut self) {
        self.label.clear();
    }

    /// `true` when `label` is the account handled last and was read within
    /// [`GAP_MS`]; the gap then starts again at `now_ms`.
    pub fn is_repeat(&mut self, label: &str, now_ms: u64) -> bool {
        if self.label.is_empty()
            || self.label != label
            || now_ms.saturating_sub(self.last_ms) >= GAP_MS
        {
            return false;
        }
        self.last_ms = now_ms;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_guard_lets_everything_through() {
        let mut g = RepeatGuard::new();
        assert!(!g.is_repeat("", 0));
        assert!(!g.is_repeat("Test: alice", 0));
    }

    #[test]
    fn same_account_held_while_read_again() {
        let mut g = RepeatGuard::new();
        g.arm("Test: alice", 1000);
        assert!(g.is_repeat("Test: alice", 1000 + GAP_MS - 1));
        // Each read restarts the gap, so a code left in front stays held.
        assert!(g.is_repeat("Test: alice", 1000 + 2 * GAP_MS - 2));
    }

    #[test]
    fn same_account_passes_after_gap() {
        let mut g = RepeatGuard::new();
        g.arm("Test: alice", 1000);
        assert!(!g.is_repeat("Test: alice", 1000 + GAP_MS));
    }

    #[test]
    fn other_account_passes() {
        let mut g = RepeatGuard::new();
        g.arm("Test: alice", 1000);
        assert!(!g.is_repeat("Test: bob", 1001));
    }

    #[test]
    fn touch_restarts_gap_and_clear_forgets() {
        let mut g = RepeatGuard::new();
        g.arm("Test: alice", 0);
        g.touch(60_000);
        assert!(g.is_repeat("Test: alice", 60_000 + GAP_MS - 1));
        g.clear();
        assert!(!g.is_repeat("Test: alice", 60_000 + GAP_MS - 1));
    }
}
