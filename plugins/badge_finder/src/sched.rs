//! \file
//! \brief Periodic timer on the uptime clock.

/// \brief Fires once per period; the first check is due at once.
#[derive(Clone, Copy, Debug)]
pub struct Every {
    period_ms: u64,
    last_ms: Option<u64>,
}

impl Every {
    /// \brief Timer with a period in ms.
    pub const fn new(period_ms: u64) -> Self {
        Self {
            period_ms,
            last_ms: None,
        }
    }

    /// \brief Whether a period passed since the last `mark`.
    pub fn due(&self, now_ms: u64) -> bool {
        self.last_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= self.period_ms)
    }

    /// \brief Starts a new period at `now_ms`.
    pub fn mark(&mut self, now_ms: u64) {
        self.last_ms = Some(now_ms);
    }

    /// \brief Makes the next check due at once.
    pub fn reset(&mut self) {
        self.last_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_period() {
        let mut e = Every::new(100);
        assert!(e.due(5));
        e.mark(5);
        assert!(!e.due(104));
        assert!(e.due(105));
        e.reset();
        assert!(e.due(0));
    }
}
