//! \file
//! \brief Seeker side: the searched target, the fused proximity signal with
//! trend, history and statistics, and the FTM session schedule.

use crate::estimate::{
    ftm_score, rssi_score, Code, FtmFilter, Polarity, RssiFilter, Trend, TrendTracker,
};
use alloc::string::String;
use alloc::vec::Vec;

/// Age in ms after which a signal counts as lost.
pub const LOST_MS: u64 = 10_000;
/// Age in ms up to which a signal counts as live.
pub const LIVE_MS: u64 = 2_000;
/// Samples of the score history, one per second.
pub const HISTORY_LEN: usize = 60;
/// Score change that counts as warmer or colder.
pub const TREND_HYSTERESIS: i32 = 6;
/// Time in ms a warmer or colder trend stays shown.
pub const TREND_HOLD_MS: u64 = 4_000;
/// Window in ms of the sample rate.
pub const RATE_WINDOW_MS: u64 = 10_000;
/// Time in ms the seeker waits for a find-me AP.
pub const WAIT_MS: u64 = 90_000;
/// Milliseconds per second.
const MS_PER_S: u64 = 1_000;
/// Tenths per unit.
const TENTHS: u64 = 10;
/// Percent of a whole.
const PERCENT: u32 = 100;

/// Spacing of FTM session starts in ms; a session that ends later starts the
/// next one at once.
pub const FTM_INTERVAL_MS: u64 = 1_000;
/// Largest random shift of an FTM session in ms, either way.
pub const FTM_JITTER_MS: u64 = 300;
/// Failures in a row that start the backoff and the channel scan for the AP.
pub const FTM_BACKOFF_AFTER: u32 = 3;
/// Doublings of the FTM spacing during the backoff.
pub const FTM_MAX_BACKOFF: u32 = 3;
/// Time in ms after which a pending FTM session counts as failed.
pub const FTM_TIMEOUT_MS: u64 = 3_000;
/// Measurement frames of one FTM session.
pub const FTM_FRAMES: u8 = 16;

/// \brief WiFi FTM responder of a find-me badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ap {
    pub bssid: [u8; 6],
    pub channel: u8,
}

/// \brief BLE address of a badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer {
    pub addr: [u8; 6],
    pub addr_type: u8,
}

/// \brief The searched badge; at least one of `ap`, `peer` or `code` is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub code: Option<Code>,
    pub name: String,
    pub ap: Option<Ap>,
    pub peer: Option<Peer>,
}

/// \brief Where the current score comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// FTM distance.
    Ftm,
    /// RSSI of the find-me AP.
    Wifi,
    /// RSSI of the BLE advertising.
    Ble,
}

/// \brief Age of the newest sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    Live,
    /// Seconds since the newest sample.
    Age(u32),
    Lost,
}

/// \brief Figures of the details panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    /// Samples per second in tenths.
    pub rate_tenths: u32,
    /// Share of successful FTM sessions, `None` before the first one.
    pub ftm_success_pct: Option<u8>,
    /// Newest raw RSSI in dBm.
    pub dbm: Option<i8>,
}

/// \brief Fused proximity signal of one target.
pub struct Signal {
    ftm: FtmFilter,
    ftm_at: Option<u64>,
    rssi: RssiFilter,
    rssi_at: Option<u64>,
    rssi_source: Source,
    dbm: Option<i8>,
    trend: TrendTracker,
    shown: Trend,
    shown_until: u64,
    history: Vec<Option<u8>>,
    window_start: u64,
    window_count: u32,
    last_window: u32,
    ftm_attempts: u32,
    ftm_ok: u32,
}

impl Signal {
    /// \brief Signal without samples.
    pub fn new(now_ms: u64) -> Self {
        Self {
            ftm: FtmFilter::new(),
            ftm_at: None,
            rssi: RssiFilter::new(),
            rssi_at: None,
            rssi_source: Source::Ble,
            dbm: None,
            trend: TrendTracker::new(Polarity::HigherIsCloser, TREND_HYSTERESIS),
            shown: Trend::Steady,
            shown_until: 0,
            history: Vec::with_capacity(HISTORY_LEN),
            window_start: now_ms,
            window_count: 0,
            last_window: 0,
            ftm_attempts: 0,
            ftm_ok: 0,
        }
    }

    fn fresh(at: Option<u64>, now_ms: u64) -> bool {
        at.is_some_and(|t| now_ms.saturating_sub(t) < LOST_MS)
    }

    fn count_sample(&mut self, now_ms: u64) {
        self.roll_window(now_ms);
        self.window_count += 1;
    }

    fn roll_window(&mut self, now_ms: u64) {
        if now_ms.saturating_sub(self.window_start) >= RATE_WINDOW_MS {
            self.last_window = self.window_count;
            self.window_count = 0;
            self.window_start = now_ms;
        }
    }

    /// \brief Adds the outcome of one FTM session.
    /// \param result Distance in cm and frame RSSI in dBm, `None` on failure.
    pub fn on_ftm(&mut self, now_ms: u64, result: Option<(i32, i8)>) {
        self.ftm_attempts += 1;
        let Some((cm, dbm)) = result else { return };
        self.ftm_ok += 1;
        if !Self::fresh(self.ftm_at, now_ms) {
            self.ftm = FtmFilter::new();
        }
        self.ftm.push(cm);
        self.ftm_at = Some(now_ms);
        self.on_rssi(now_ms, dbm, Source::Wifi);
    }

    /// \brief Adds one RSSI sample.
    pub fn on_rssi(&mut self, now_ms: u64, dbm: i8, source: Source) {
        if !Self::fresh(self.rssi_at, now_ms) || self.rssi_source != source {
            self.rssi = RssiFilter::new();
        }
        self.rssi.push(dbm);
        self.rssi_at = Some(now_ms);
        self.rssi_source = source;
        self.dbm = Some(dbm);
        self.count_sample(now_ms);
    }

    /// \brief Source of the current score, `None` while lost.
    pub fn source(&self, now_ms: u64) -> Option<Source> {
        if Self::fresh(self.ftm_at, now_ms) {
            Some(Source::Ftm)
        } else if Self::fresh(self.rssi_at, now_ms) {
            Some(self.rssi_source)
        } else {
            None
        }
    }

    /// \brief Proximity score 0..100, `None` while lost.
    pub fn score(&self, now_ms: u64) -> Option<u8> {
        match self.source(now_ms)? {
            Source::Ftm => self.ftm.estimate().map(ftm_score),
            Source::Wifi | Source::Ble => self.rssi.value().map(rssi_score),
        }
    }

    /// \brief Age of the newest sample.
    pub fn freshness(&self, now_ms: u64) -> Freshness {
        let newest = self.ftm_at.max(self.rssi_at);
        match newest.map(|t| now_ms.saturating_sub(t)) {
            Some(age) if age < LIVE_MS => Freshness::Live,
            Some(age) if age < LOST_MS => Freshness::Age((age / MS_PER_S) as u32),
            _ => Freshness::Lost,
        }
    }

    /// \brief Once per second: appends the score to the history and updates
    /// the trend.
    pub fn tick_second(&mut self, now_ms: u64) {
        let score = self.score(now_ms);
        if self.history.len() == HISTORY_LEN {
            self.history.remove(0);
        }
        self.history.push(score);
        if let Some(s) = score {
            let t = self.trend.update(i32::from(s));
            if t != Trend::Steady {
                self.shown = t;
                self.shown_until = now_ms + TREND_HOLD_MS;
            }
        }
        self.roll_window(now_ms);
    }

    /// \brief Trend to show: the last warmer or colder for `TREND_HOLD_MS`.
    pub fn trend(&self, now_ms: u64) -> Trend {
        if now_ms < self.shown_until && self.score(now_ms).is_some() {
            self.shown
        } else {
            Trend::Steady
        }
    }

    /// \brief Score history, oldest first, padded to `HISTORY_LEN` with `None`.
    pub fn history(&self) -> Vec<Option<u8>> {
        let mut out = Vec::with_capacity(HISTORY_LEN);
        out.resize(HISTORY_LEN - self.history.len(), None);
        out.extend_from_slice(&self.history);
        out
    }

    /// \brief Figures of the details panel.
    pub fn stats(&self) -> Stats {
        let rate_tenths = u64::from(self.last_window) * TENTHS * MS_PER_S / RATE_WINDOW_MS;
        Stats {
            rate_tenths: rate_tenths as u32,
            ftm_success_pct: (self.ftm_attempts > 0)
                .then(|| (self.ftm_ok * PERCENT / self.ftm_attempts) as u8),
            dbm: self.dbm,
        }
    }
}

/// \brief Schedule of FTM sessions: about one per `FTM_INTERVAL_MS` with
/// jitter, spacing doubled per failure in a row up to `FTM_MAX_BACKOFF`.
#[derive(Clone, Copy, Debug)]
pub struct FtmSchedule {
    next_ms: u64,
    failures: u32,
    pending_since: Option<u64>,
}

impl FtmSchedule {
    /// \brief Schedule with the first session due at once.
    pub const fn new(now_ms: u64) -> Self {
        Self {
            next_ms: now_ms,
            failures: 0,
            pending_since: None,
        }
    }

    /// \brief Whether a session should start now.
    pub fn due(&self, now_ms: u64) -> bool {
        self.pending_since.is_none() && now_ms >= self.next_ms
    }

    /// \brief Whether a session runs.
    pub fn pending(&self) -> bool {
        self.pending_since.is_some()
    }

    /// \brief Whether the running session exceeded `FTM_TIMEOUT_MS`.
    pub fn timed_out(&self, now_ms: u64) -> bool {
        self.pending_since
            .is_some_and(|t| now_ms.saturating_sub(t) >= FTM_TIMEOUT_MS)
    }

    /// \brief Failures in a row.
    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// \brief Whether the failures in a row reached `FTM_BACKOFF_AFTER`.
    pub fn backing_off(&self) -> bool {
        self.failures >= FTM_BACKOFF_AFTER
    }

    /// \brief Notes a started session; the next start is due
    /// `FTM_INTERVAL_MS` plus jitter after this one.
    /// \param random Any random value for the jitter.
    pub fn started(&mut self, now_ms: u64, random: u32) {
        self.pending_since = Some(now_ms);
        let jitter = u64::from(random) % (2 * FTM_JITTER_MS + 1);
        self.next_ms = now_ms + FTM_INTERVAL_MS + jitter - FTM_JITTER_MS;
    }

    /// \brief Notes the end of a session. From `FTM_BACKOFF_AFTER` failures
    /// in a row on, the next start waits a doubling spacing from now.
    pub fn finished(&mut self, now_ms: u64, ok: bool) {
        self.pending_since = None;
        self.failures = if ok { 0 } else { self.failures + 1 };
        if self.backing_off() {
            let doublings = (self.failures - FTM_BACKOFF_AFTER + 1).min(FTM_MAX_BACKOFF);
            self.next_ms = self.next_ms.max(now_ms + (FTM_INTERVAL_MS << doublings));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::estimate::{ftm_score, rssi_score};

    #[test]
    fn ftm_wins_while_fresh_then_rssi_then_lost() {
        let mut s = Signal::new(0);
        assert_eq!(s.score(0), None);
        assert_eq!(s.freshness(0), Freshness::Lost);
        s.on_ftm(1000, Some((200, -60)));
        assert_eq!(s.source(1000), Some(Source::Ftm));
        assert_eq!(s.score(1000), Some(ftm_score(200)));
        s.on_rssi(9000, -50, Source::Wifi);
        assert_eq!(s.source(10_500), Some(Source::Ftm));
        assert_eq!(s.source(11_500), Some(Source::Wifi));
        assert_eq!(s.freshness(10_500), Freshness::Live);
        assert_eq!(s.freshness(12_500), Freshness::Age(3));
        assert_eq!(s.source(19_000), None);
        assert_eq!(s.freshness(19_000), Freshness::Lost);
    }

    #[test]
    fn ftm_failure_counts_attempts_only() {
        let mut s = Signal::new(0);
        s.on_ftm(100, None);
        s.on_ftm(200, Some((500, -70)));
        assert_eq!(s.stats().ftm_success_pct, Some(50));
        assert_eq!(s.score(200), Some(ftm_score(500)));
    }

    #[test]
    fn stale_filters_restart() {
        let mut s = Signal::new(0);
        s.on_ftm(0, Some((60, -45)));
        s.on_ftm(LOST_MS + 1, Some((900, -70)));
        assert_eq!(s.score(LOST_MS + 1), Some(ftm_score(900)));
        let mut b = Signal::new(0);
        b.on_rssi(0, -40, Source::Ble);
        b.on_rssi(LOST_MS, -80, Source::Ble);
        assert_eq!(b.score(LOST_MS), Some(rssi_score(-80)));
    }

    #[test]
    fn trend_shows_and_expires() {
        let mut s = Signal::new(0);
        s.on_rssi(0, -80, Source::Ble);
        s.tick_second(1000);
        for t in 1..20u64 {
            s.on_rssi(t * 100, -50, Source::Ble);
        }
        s.tick_second(2000);
        assert_eq!(s.trend(2000), Trend::Warmer);
        assert_eq!(s.trend(2000 + TREND_HOLD_MS), Trend::Steady);
    }

    #[test]
    fn history_is_padded_and_bounded() {
        let mut s = Signal::new(0);
        s.on_rssi(0, -60, Source::Ble);
        s.tick_second(1000);
        let h = s.history();
        assert_eq!(h.len(), HISTORY_LEN);
        assert_eq!(h[HISTORY_LEN - 1], Some(rssi_score(-60)));
        assert_eq!(h[0], None);
        for t in 0..(HISTORY_LEN as u64 + 5) {
            s.tick_second(2000 + t * 1000);
        }
        assert_eq!(s.history().len(), HISTORY_LEN);
    }

    #[test]
    fn rate_over_window() {
        let mut s = Signal::new(0);
        for i in 0..25u64 {
            s.on_rssi(i * 400, -60, Source::Ble);
        }
        s.tick_second(RATE_WINDOW_MS);
        assert_eq!(s.stats().rate_tenths, 25);
        assert_eq!(s.stats().dbm, Some(-60));
    }

    #[test]
    fn schedule_paces_starts_with_jitter() {
        let mut f = FtmSchedule::new(0);
        assert!(f.due(0));
        f.started(0, 0);
        assert!(!f.due(5000) && f.pending());
        assert!(!f.timed_out(FTM_TIMEOUT_MS - 1) && f.timed_out(FTM_TIMEOUT_MS));
        f.finished(900, true);
        assert!(!f.due(FTM_INTERVAL_MS - FTM_JITTER_MS - 1));
        assert!(f.due(FTM_INTERVAL_MS - FTM_JITTER_MS));
        f.started(0, 2 * FTM_JITTER_MS as u32);
        f.finished(2000, true);
        assert!(
            f.due(2000),
            "a session longer than the interval starts the next at once"
        );
    }

    #[test]
    fn schedule_backs_off_only_after_failures_in_a_row() {
        let mut f = FtmSchedule::new(0);
        for i in 1..FTM_BACKOFF_AFTER {
            f.started(0, FTM_JITTER_MS as u32);
            f.finished(FTM_INTERVAL_MS, false);
            assert_eq!(f.failures(), i);
            assert!(!f.backing_off() && f.due(FTM_INTERVAL_MS));
        }
        for _ in 0..6 {
            f.started(0, FTM_JITTER_MS as u32);
            f.finished(0, false);
        }
        assert!(f.backing_off());
        let max = FTM_INTERVAL_MS << FTM_MAX_BACKOFF;
        assert!(!f.due(max - 1) && f.due(max));
        f.started(max, FTM_JITTER_MS as u32);
        f.finished(max, true);
        assert!(!f.backing_off() && f.due(max + FTM_INTERVAL_MS));
    }
}
