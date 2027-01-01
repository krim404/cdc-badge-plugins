//! \file
//! \brief Pure refresh policy: derived stale state, due decision, failure
//!        backoff and the staged refresh step machine.
//!
//! `is_stale` answers whether the cached feed is older than the configured
//! interval. `auto_due` adds the automatic-attempt gate: the 15 minute failure
//! backoff and the clock-less rules (one fetch per plugin load, then again
//! when the uptime since the last successful fetch reaches the interval).
//!
//! [`Machine`] drives the three staged steps across ticks, one step per tick:
//! join a WiFi hold, fetch over HTTP, then parse/save/redraw. It never merges
//! steps and never touches the clock or storage itself; the caller feeds it
//! the uptime (`now_ms`) of each tick and the outcome of the step just run.

/// \brief Failure backoff in milliseconds (15 minutes), RAM only.
pub const BACKOFF_MS: u64 = 15 * 60 * 1000;

/// \brief Milliseconds in one hour.
const MS_PER_HOUR: u64 = 3_600_000;

/// \brief Returns whether the cache is stale.
///
/// Stale when there is no cache, the clock is unset (`now` is `None`, the age
/// is unknown), `fetched_at` is `0` (written without a set clock), or the age
/// `now - fetched_at` reached the interval (`>= interval_h * 3600` seconds).
/// `now` before `fetched_at` (clock moved backwards) counts as fresh.
/// `interval_h == 0` means never refresh automatically: the age rule is
/// disabled, only the unknown-age cases count as stale.
pub fn is_stale(has_cache: bool, fetched_at: u32, now: Option<i64>, interval_h: u32) -> bool {
    if !has_cache || fetched_at == 0 {
        return true;
    }
    match now {
        None => true,
        Some(now) => {
            if interval_h == 0 {
                return false;
            }
            let age = now.saturating_sub(fetched_at as i64);
            age >= interval_h as i64 * 3600
        }
    }
}

/// \brief Returns whether an automatic refresh is due at a tick.
///
/// Automatic attempts are suppressed while `backoff_until_ms` is in the
/// future (`now_ms < backoff_until_ms`). With a set clock the due decision is
/// [`is_stale`] against `now`. Without a clock the cache age is unknown, so
/// the plugin fetches once per plugin load (no `session_fetch_uptime_ms` yet)
/// and then again once `now_ms` is at least `interval_h` hours past
/// `session_fetch_uptime_ms`.
#[allow(clippy::too_many_arguments)]
pub fn auto_due(
    clock_set: bool,
    now: i64,
    has_cache: bool,
    fetched_at: u32,
    interval_h: u32,
    session_fetch_uptime_ms: Option<u64>,
    now_ms: u64,
    backoff_until_ms: Option<u64>,
) -> bool {
    if interval_h == 0 {
        return false;
    }
    if let Some(until) = backoff_until_ms {
        if now_ms < until {
            return false;
        }
    }
    if clock_set {
        return is_stale(has_cache, fetched_at, Some(now), interval_h);
    }
    match session_fetch_uptime_ms {
        None => true,
        Some(last) => now_ms.saturating_sub(last) >= interval_h as u64 * MS_PER_HOUR,
    }
}

/// \brief Staged refresh step: what the tick task should run next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// \brief No attempt in progress.
    Idle,
    /// \brief Join the WiFi hold (`wifi::Hold::request(10_000)`).
    NeedJoin,
    /// \brief HTTP GET the feed, then drop the WiFi hold.
    NeedHttp,
    /// \brief Parse, filter, save to NVS, redraw if needed.
    NeedSave,
}

/// \brief Error of the step that ended the last attempt, kept until the next
///        attempt starts or a success clears it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshError {
    /// \brief Joining WiFi failed.
    Join,
    /// \brief The HTTP request failed or returned an unusable response.
    Http,
    /// \brief Parsing or saving failed.
    Save,
}

/// \brief Refresh attempt state machine.
///
/// `start` begins a requested attempt and moves to `NeedJoin`. Each
/// `on_*_ok` advances one step; each `on_*_fail` ends the attempt with a
/// [`RefreshError`] and a [`BACKOFF_MS`] backoff; `on_save_ok` ends it as a
/// success, records the session fetch uptime and clears backoff and error.
///
/// Every `on_*` call is only valid in its expected step (join from
/// `NeedJoin`, http from `NeedHttp`, save from `NeedSave`); calls from any
/// other step are ignored so out-of-order or duplicate notifications cannot
/// corrupt the state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    step: Step,
    manual: bool,
    backoff_until_ms: Option<u64>,
    last_error: Option<RefreshError>,
    session_fetch_uptime_ms: Option<u64>,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    /// \brief Creates an idle machine with no fetch recorded in this load.
    pub fn new() -> Self {
        Self {
            step: Step::Idle,
            manual: false,
            backoff_until_ms: None,
            last_error: None,
            session_fetch_uptime_ms: None,
        }
    }

    /// \brief Returns the step the tick task should run next.
    pub fn step(&self) -> Step {
        self.step
    }

    /// \brief Returns whether an attempt is in progress.
    pub fn is_syncing(&self) -> bool {
        self.step != Step::Idle
    }

    /// \brief Returns whether the current attempt was requested manually.
    pub fn is_manual(&self) -> bool {
        self.manual
    }

    /// \brief Returns the backoff end while the last failure is still backed
    ///        off (or an expired value not yet overwritten by success/failure).
    pub fn backoff_until_ms(&self) -> Option<u64> {
        self.backoff_until_ms
    }

    /// \brief Returns the error of the last failed attempt, if not yet cleared.
    pub fn last_error(&self) -> Option<RefreshError> {
        self.last_error
    }

    /// \brief Returns the uptime of the last successful fetch in this plugin
    ///        load.
    pub fn session_fetch_uptime_ms(&self) -> Option<u64> {
        self.session_fetch_uptime_ms
    }

    /// \brief Requests and starts an attempt.
    ///
    /// A `manual` request bypasses the backoff; an automatic one is refused
    /// while `now_ms < backoff_until_ms`. Returns `false` when an attempt is
    /// already in progress or the automatic request is refused by backoff.
    /// Starting clears the previous error.
    pub fn start(&mut self, manual: bool, now_ms: u64) -> bool {
        if self.step != Step::Idle {
            return false;
        }
        if !manual {
            if let Some(until) = self.backoff_until_ms {
                if now_ms < until {
                    return false;
                }
            }
        }
        self.step = Step::NeedJoin;
        self.manual = manual;
        self.last_error = None;
        true
    }

    /// \brief Records that the WiFi hold was acquired.
    pub fn on_join_ok(&mut self) {
        if self.step == Step::NeedJoin {
            self.step = Step::NeedHttp;
        }
    }

    /// \brief Records that the HTTP fetch succeeded.
    pub fn on_http_ok(&mut self) {
        if self.step == Step::NeedHttp {
            self.step = Step::NeedSave;
        }
    }

    /// \brief Records a failed WiFi join: ends the attempt with backoff.
    pub fn on_join_fail(&mut self, now_ms: u64) {
        if self.step == Step::NeedJoin {
            self.fail(RefreshError::Join, now_ms);
        }
    }

    /// \brief Records a failed HTTP fetch: ends the attempt with backoff.
    pub fn on_http_fail(&mut self, now_ms: u64) {
        if self.step == Step::NeedHttp {
            self.fail(RefreshError::Http, now_ms);
        }
    }

    /// \brief Records a successful parse/save: ends the attempt, records the
    ///        session fetch uptime and clears backoff and error.
    pub fn on_save_ok(&mut self, now_ms: u64) {
        if self.step == Step::NeedSave {
            self.step = Step::Idle;
            self.manual = false;
            self.session_fetch_uptime_ms = Some(now_ms);
            self.backoff_until_ms = None;
            self.last_error = None;
        }
    }

    /// \brief Records a failed parse/save: ends the attempt with backoff.
    pub fn on_save_fail(&mut self, now_ms: u64) {
        if self.step == Step::NeedSave {
            self.fail(RefreshError::Save, now_ms);
        }
    }

    fn fail(&mut self, err: RefreshError, now_ms: u64) {
        self.step = Step::Idle;
        self.manual = false;
        self.backoff_until_ms = Some(now_ms.saturating_add(BACKOFF_MS));
        self.last_error = Some(err);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: u32 = 12;
    const H_SECS: i64 = 12 * 3600;

    #[test]
    fn stale_without_cache_is_always_stale() {
        assert!(is_stale(false, 1_000, Some(2_000), H));
        assert!(is_stale(false, 1_000, None, H));
        assert!(is_stale(false, 0, None, H));
    }

    #[test]
    fn stale_when_fetched_at_is_zero() {
        assert!(is_stale(true, 0, Some(10), H));
        assert!(is_stale(true, 0, None, H));
    }

    #[test]
    fn stale_when_clock_is_unset() {
        assert!(is_stale(true, 1_700_000_000, None, H));
    }

    #[test]
    fn stale_age_boundaries() {
        let at: u32 = 1_700_000_000;
        let now = at as i64;
        assert!(!is_stale(true, at, Some(now), H));
        assert!(!is_stale(true, at, Some(now + H_SECS - 1), H));
        assert!(is_stale(true, at, Some(now + H_SECS), H));
        assert!(is_stale(true, at, Some(now + H_SECS + 1), H));
        assert!(is_stale(true, at, Some(now + H_SECS * 3), H));
    }

    #[test]
    fn stale_clock_behind_fetched_at_is_fresh() {
        let at: u32 = 1_700_000_000;
        assert!(!is_stale(true, at, Some(at as i64 - 100), H));
    }

    #[test]
    fn auto_due_with_clock_set_follows_stale() {
        let at: u32 = 1_700_000_000;
        let now = at as i64 + H_SECS - 1;
        // fresh
        assert!(!auto_due(true, now, true, at, H, None, 0, None));
        // stale by age
        assert!(auto_due(true, now + 1, true, at, H, None, 0, None));
        // no cache
        assert!(auto_due(true, now, false, at, H, None, 0, None));
        // fetched_at zero
        assert!(auto_due(true, now, true, 0, H, None, 0, None));
    }

    #[test]
    fn auto_due_without_clock_fetches_once_per_load() {
        let interval_ms = H as u64 * MS_PER_HOUR;
        // first time in this load -> due
        assert!(auto_due(false, 0, false, 0, H, None, 500, None));
        assert!(auto_due(false, 0, true, 1_700_000_000, H, None, 500, None));
        // after a session fetch, not due until the interval elapsed
        let last = 10_000;
        assert!(!auto_due(false, 0, true, 0, H, Some(last), last, None));
        assert!(!auto_due(
            false,
            0,
            true,
            0,
            H,
            Some(last),
            last + interval_ms - 1,
            None
        ));
        assert!(auto_due(
            false,
            0,
            true,
            0,
            H,
            Some(last),
            last + interval_ms,
            None
        ));
        assert!(auto_due(
            false,
            0,
            true,
            0,
            H,
            Some(last),
            last + interval_ms + 1,
            None
        ));
    }

    #[test]
    fn auto_due_suppressed_during_backoff_with_clock_set() {
        let at: u32 = 1_700_000_000;
        let now = at as i64 + H_SECS * 2; // stale
        let backoff = 5_000 + BACKOFF_MS;
        assert!(!auto_due(true, now, true, at, H, None, 4_999, Some(5_000)));
        assert!(!auto_due(
            true,
            now,
            true,
            at,
            H,
            None,
            backoff - 1,
            Some(backoff)
        ));
        assert!(auto_due(
            true,
            now,
            true,
            at,
            H,
            None,
            backoff,
            Some(backoff)
        ));
    }

    #[test]
    fn auto_due_suppressed_during_backoff_without_clock() {
        let backoff = 15 * 60 * 1000;
        assert!(!auto_due(
            false,
            0,
            false,
            0,
            H,
            None,
            backoff - 1,
            Some(backoff)
        ));
        assert!(auto_due(
            false,
            0,
            false,
            0,
            H,
            None,
            backoff,
            Some(backoff)
        ));
    }

    #[test]
    fn step_transitions_one_at_a_time() {
        let mut m = Machine::new();
        assert_eq!(m.step(), Step::Idle);
        assert!(!m.is_syncing());
        assert!(!m.is_manual());

        assert!(m.start(false, 100));
        assert_eq!(m.step(), Step::NeedJoin);
        assert!(m.is_syncing());
        assert!(!m.is_manual());

        m.on_join_ok();
        assert_eq!(m.step(), Step::NeedHttp);
        assert!(m.is_syncing());

        m.on_http_ok();
        assert_eq!(m.step(), Step::NeedSave);
        assert!(m.is_syncing());

        m.on_save_ok(200);
        assert_eq!(m.step(), Step::Idle);
        assert!(!m.is_syncing());
        assert!(!m.is_manual());
        assert_eq!(m.session_fetch_uptime_ms(), Some(200));
    }

    #[test]
    fn manual_flag_lives_through_the_attempt() {
        let mut m = Machine::new();
        assert!(m.start(true, 100));
        assert!(m.is_manual());
        m.on_join_ok();
        assert!(m.is_manual());
        m.on_http_ok();
        assert!(m.is_manual());
        m.on_save_ok(200);
        assert!(!m.is_manual());
        assert_eq!(m.step(), Step::Idle);
    }

    #[test]
    fn failure_at_join_sets_backoff_and_error() {
        let mut m = Machine::new();
        assert!(m.start(true, 1_000));
        m.on_join_fail(1_000);
        assert_eq!(m.step(), Step::Idle);
        assert!(!m.is_syncing());
        assert!(!m.is_manual());
        assert_eq!(m.backoff_until_ms(), Some(1_000 + BACKOFF_MS));
        assert_eq!(m.last_error(), Some(RefreshError::Join));
        assert_eq!(m.session_fetch_uptime_ms(), None);
    }

    #[test]
    fn failure_at_http_sets_backoff_and_error() {
        let mut m = Machine::new();
        assert!(m.start(true, 1_000));
        m.on_join_ok();
        m.on_http_fail(1_500);
        assert_eq!(m.step(), Step::Idle);
        assert!(!m.is_manual());
        assert_eq!(m.backoff_until_ms(), Some(1_500 + BACKOFF_MS));
        assert_eq!(m.last_error(), Some(RefreshError::Http));
    }

    #[test]
    fn failure_at_save_sets_backoff_and_error() {
        let mut m = Machine::new();
        assert!(m.start(true, 1_000));
        m.on_join_ok();
        m.on_http_ok();
        m.on_save_fail(2_000);
        assert_eq!(m.step(), Step::Idle);
        assert!(!m.is_manual());
        assert_eq!(m.backoff_until_ms(), Some(2_000 + BACKOFF_MS));
        assert_eq!(m.last_error(), Some(RefreshError::Save));
        // `at` / session fetch uptime untouched by a failure
        assert_eq!(m.session_fetch_uptime_ms(), None);
    }

    #[test]
    fn success_clears_backoff_and_error_and_records_uptime() {
        let mut m = Machine::new();
        assert!(m.start(true, 1_000));
        m.on_join_fail(1_000);
        assert_eq!(m.last_error(), Some(RefreshError::Join));

        // manual bypasses backoff and clears the previous error on start
        assert!(m.start(true, 2_000));
        assert_eq!(m.last_error(), None);
        assert_eq!(m.backoff_until_ms(), Some(1_000 + BACKOFF_MS));
        m.on_join_ok();
        m.on_http_ok();
        m.on_save_ok(3_000);

        assert_eq!(m.step(), Step::Idle);
        assert_eq!(m.last_error(), None);
        assert_eq!(m.backoff_until_ms(), None);
        assert_eq!(m.session_fetch_uptime_ms(), Some(3_000));
    }

    #[test]
    fn automatic_refused_during_backoff_manual_bypasses() {
        let mut m = Machine::new();
        assert!(m.start(false, 1_000));
        m.on_join_ok();
        m.on_http_fail(1_000);
        assert_eq!(m.backoff_until_ms(), Some(1_000 + BACKOFF_MS));

        // automatic refused before the boundary
        assert!(!m.start(false, 1_000 + BACKOFF_MS - 1));
        assert_eq!(m.step(), Step::Idle);
        assert_eq!(m.last_error(), Some(RefreshError::Http));

        // automatic allowed at the boundary
        assert!(m.start(false, 1_000 + BACKOFF_MS));
        assert_eq!(m.step(), Step::NeedJoin);
        assert_eq!(m.last_error(), None);
        m.on_join_fail(1_000 + BACKOFF_MS);

        // manual allowed inside the backoff window
        let during = 1_000 + BACKOFF_MS + 10;
        assert!(m.start(true, during));
        assert_eq!(m.step(), Step::NeedJoin);
        assert!(m.is_manual());
        assert_eq!(m.last_error(), None);
    }

    #[test]
    fn start_while_syncing_returns_false() {
        let mut m = Machine::new();
        assert!(m.start(false, 100));
        assert!(!m.start(false, 100));
        assert!(!m.start(true, 100));
        assert_eq!(m.step(), Step::NeedJoin);
        assert!(!m.is_manual());

        m.on_join_ok();
        assert!(!m.start(true, 101));
        assert_eq!(m.step(), Step::NeedHttp);

        m.on_http_ok();
        assert!(!m.start(true, 102));
        assert_eq!(m.step(), Step::NeedSave);
    }

    #[test]
    fn out_of_order_and_duplicate_notifications_are_noops() {
        let mut m = Machine::new();
        let idle = m.clone();

        // cannot advance or fail from Idle
        m.on_join_ok();
        m.on_http_ok();
        m.on_save_ok(10);
        m.on_join_fail(10);
        m.on_http_fail(10);
        m.on_save_fail(10);
        assert_eq!(m, idle);

        // NeedJoin accepts only join callbacks: invalid ones leave it as is
        let mut m = Machine::new();
        assert!(m.start(false, 100));
        let need_join = m.clone();
        m.on_http_ok();
        m.on_save_ok(10);
        m.on_http_fail(10);
        m.on_save_fail(10);
        assert_eq!(m, need_join);

        // on_join_fail from NeedJoin is valid and ends the attempt
        let mut failed = m.clone();
        failed.on_join_fail(10);
        assert_eq!(failed.step(), Step::Idle);
        assert_eq!(failed.last_error(), Some(RefreshError::Join));

        // NeedHttp accepts only http callbacks
        m.on_join_ok();
        let need_http = m.clone();
        m.on_join_ok();
        m.on_save_ok(10);
        m.on_join_fail(10);
        m.on_save_fail(10);
        assert_eq!(m, need_http);

        // NeedSave accepts only save callbacks
        m.on_http_ok();
        let need_save = m.clone();
        m.on_join_ok();
        m.on_http_ok();
        m.on_join_fail(10);
        m.on_http_fail(20);
        assert_eq!(m, need_save);

        // duplicate success: second on_save_ok from Idle is ignored
        m.on_save_ok(30);
        let after = m.clone();
        m.on_save_ok(99);
        m.on_join_ok();
        m.on_http_ok();
        assert_eq!(m, after);
        assert_eq!(m.session_fetch_uptime_ms(), Some(30));
    }

    #[test]
    fn backoff_saturates_at_u64_max() {
        let mut m = Machine::new();
        assert!(m.start(true, u64::MAX));
        m.on_join_fail(u64::MAX);
        assert_eq!(m.backoff_until_ms(), Some(u64::MAX));
    }

    #[test]
    fn never_interval_disables_age_staleness_and_auto_refresh() {
        let now = 1_800_000_000i64;
        assert!(!is_stale(true, 1_700_000_000, Some(now), 0));
        assert!(is_stale(true, 0, Some(now), 0));
        assert!(is_stale(false, 1_700_000_000, Some(now), 0));
        assert!(is_stale(true, 1_700_000_000, None, 0));
        let args = |clock_set: bool, last: Option<u64>| {
            auto_due(
                clock_set,
                now,
                true,
                1_700_000_000,
                0,
                last,
                999_999_999,
                None,
            )
        };
        assert!(!args(true, None));
        assert!(!args(false, None));
        assert!(!args(false, Some(0)));
    }
}
