//! \file
//! \brief Host wiring: state, NVS cache load/save, staged refresh execution
//!        on the tick task, canvas view/navigation actions and the serial
//!        diagnostic commands `status` and `refresh`.
//!
//! The SDK host calls only exist on the badge (`wasm32`); the host build
//! (`cargo test -p c3_countdown`) compiles the pure modules and gets no-op
//! lifecycle stubs, mirroring the `congress` plugin layout.

#[cfg(target_arch = "wasm32")]
mod host {
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;

    use cdc_badge_plugin::{
        alarm, canvas, cmd, describe, http, lifecycle, log, nvs, time, ui, wifi, Error, PluginCell,
        Result,
    };

    use crate::cache;
    use crate::date;
    use crate::ics::{self, Event};
    use crate::refresh::{self, Machine, Step};
    use crate::remind;
    use crate::select::{self, Selected};
    use crate::text;
    use crate::views;

    const TAG: &str = "c3_countdown";

    /// Fixed public CCC calendar feed (webcal mapped to https).
    pub(crate) const FEED_URL: &str = "https://events.ccc.de/calendar/events.ics";

    /// NVS keys inside the plugin namespace.
    const NVS_EV: &str = "ev";
    const NVS_AT: &str = "at";
    const NVS_IV: &str = "iv";
    const NVS_LD: &str = "ld";

    const WIFI_TIMEOUT_MS: u32 = 10_000;
    const HTTP_TIMEOUT_MS: u32 = 15_000;
    const BODY_MAX: usize = 256 * 1024;

    const NO_WIDGET_ACTION: u32 = 0;
    /// Canvas key action: raw key codes arrive in `user_data`.
    const ACT_KEY: u32 = 1;
    /// View lifecycle callbacks registered with `ui::set_view_lifecycle`.
    const ACT_HIDE: u32 = 2;
    const ACT_SHOW: u32 = 3;
    /// Backlight blink when the badge wakes while an event is running.
    const WINK_COUNT: u8 = 2;
    const WINK_PERIOD_MS: u16 = 150;

    const KEY_UP: u8 = b'2';
    const KEY_DOWN: u8 = b'8';
    const KEY_MENU: u8 = b'3';
    const KEY_YES: u8 = b'Y';
    const KEY_NO: u8 = b'N';

    /// Number of selected events shown on the main canvas before `+M more`.
    pub(crate) const MAIN_CAPACITY: usize = 3;
    /// List rows visible per page (viewport for list scrolling).
    pub(crate) const LIST_PAGE: usize = 4;
    /// Index of the interval entry in the settings menu.
    pub(crate) const MENU_INTERVAL: usize = 0;
    /// Index of the reminder entry in the settings menu.
    pub(crate) const MENU_REMINDER: usize = 1;
    /// Index of "Refresh now" in the settings menu.
    pub(crate) const MENU_REFRESH_NOW: usize = 2;
    /// Index of the last settings menu entry.
    pub(crate) const MENU_LAST: usize = MENU_REFRESH_NOW;

    /// Current canvas view state.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum View {
        Main,
        List,
        /// Detail of the cached event at this index in `App::events`.
        Detail(usize),
        /// Settings menu: interval, reminder lead, "Refresh now".
        Menu,
        /// Refresh interval presets (opened from the settings menu).
        Interval,
        /// Reminder lead presets (opened from the settings menu).
        Lead,
    }

    /// Outcome of the last completed refresh attempt.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum LastResult {
        None,
        Ok,
        Failed,
    }

    impl LastResult {
        fn as_str(self) -> &'static str {
            match self {
                LastResult::None => "none",
                LastResult::Ok => "ok",
                LastResult::Failed => "failed",
            }
        }
    }

    /// Cause of the last refresh failure, kept in RAM for diagnostics/UI.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum LastError {
        None,
        Wifi,
        Http,
        Parse,
        Save,
        Unknown,
    }

    impl LastError {
        fn as_str(self) -> &'static str {
            match self {
                LastError::None => "none",
                LastError::Wifi => "wifi",
                LastError::Http => "http",
                LastError::Parse => "parse",
                LastError::Save => "save",
                LastError::Unknown => "unknown",
            }
        }

        /// i18n key of the short error label shown on screen.
        pub(crate) fn i18n_key(self) -> &'static str {
            match self {
                LastError::None => "err_none",
                LastError::Wifi => "err_wifi",
                LastError::Http => "err_http",
                LastError::Parse => "err_parse",
                LastError::Save => "err_save",
                LastError::Unknown => "err_unknown",
            }
        }
    }

    /// Snapshot of everything the canvas rendering depends on; the tick
    /// compares it against the last drawn snapshot and redraws only on change.
    #[derive(PartialEq, Eq)]
    struct RenderedModel {
        view: View,
        clock_set: bool,
        today: Option<i64>,
        shown: Vec<usize>,
        more: usize,
        event_gen: u64,
        stale: bool,
        syncing: bool,
        manual: bool,
        interval_h: u32,
        last_result: LastResult,
        last_error: LastError,
        list_selected: usize,
        list_scroll: usize,
        detail_scroll: usize,
        menu_selected: usize,
        interval_selected: usize,
        lead_selected: usize,
        list_len: usize,
        cache_loaded: bool,
    }

    /// Plugin state guarded in one `PluginCell`.
    pub(crate) struct App {
        /// Cached (active/future, or all when the clock was unset) events.
        pub(crate) events: Vec<Event>,
        /// Unix time of the last successful save, `0` when written clock-less.
        pub(crate) fetched_at: u32,
        /// Refresh interval in hours (clamped preset/default).
        pub(crate) interval_h: u32,
        /// Whether a valid cache blob exists (in NVS or in memory).
        pub(crate) cache_loaded: bool,
        machine: Machine,
        /// True while the canvas is the visible foreground plugin view.
        pub(crate) foreground: bool,
        pub(crate) view: View,
        pub(crate) list_selected: usize,
        pub(crate) list_scroll: usize,
        pub(crate) detail_scroll: usize,
        pub(crate) menu_selected: usize,
        /// Selected entry of the refresh interval presets.
        pub(crate) interval_selected: usize,
        /// Selected entry of the reminder lead presets.
        pub(crate) lead_selected: usize,
        /// Reminder lead in seconds (`0` = off).
        pub(crate) lead_secs: u32,
        /// Last alt text committed to speech output for the current view.
        pub(crate) alt: describe::Committed<Option<String>>,
        rendered: Option<RenderedModel>,
        /// Raw HTTP body held between the HTTP and save steps.
        body: Option<Vec<u8>>,
        /// WiFi hold acquired in the join step, dropped in the HTTP step.
        wifi_hold: Option<wifi::Hold>,
        pub(crate) last_result: LastResult,
        pub(crate) last_error: LastError,
        /// Number of events parsed from the last fetched feed.
        pub(crate) last_parsed: usize,
        event_gen: u64,
    }

    static STATE: PluginCell<Option<App>> = PluginCell::new(None);

    /// \brief Whether the wall clock is set and usable, plus the current Unix
    ///        time (`0` when unset).
    pub(crate) fn clock_snapshot() -> (bool, i64) {
        if !time::is_time_set() {
            return (false, 0);
        }
        let now = time::unix_time();
        if now <= 0 {
            (false, 0)
        } else {
            (true, now)
        }
    }

    /// \brief Calendar day number of the badge's local date when the clock is
    ///        set. Uses the badge's configured timezone and DST setting
    ///        (`time::local_time()`); falls back to the Europe/Berlin feed
    ///        rule when the host reports no local time.
    pub(crate) fn today_of(clock_set: bool, now: i64) -> Option<i64> {
        if !clock_set {
            return None;
        }
        match time::local_time() {
            Ok(tm) => Some(date::days_from_civil(tm.year as i32, tm.month, tm.day)),
            Err(_) => {
                let (y, m, d) = date::berlin_today(now);
                Some(date::days_from_civil(y, m, d))
            }
        }
    }

    /// \brief Whether any cached event is running at the badge's local date.
    fn has_running_event(app: &App) -> bool {
        let (clock_set, now) = clock_snapshot();
        let Some(today) = today_of(clock_set, now) else {
            return false;
        };
        app.events
            .iter()
            .any(|e| e.start_day <= today && today < e.end_day)
    }

    /// \brief `true`/`false` as the wire string used in command replies.
    fn bool_str(value: bool) -> &'static str {
        if value {
            "true"
        } else {
            "false"
        }
    }

    /// \brief Indices of `events` in canonical order (same key as
    ///        `select::canonical_order`).
    fn canonical_indices(events: &[Event]) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..events.len()).collect();
        indices.sort_by(|&a, &b| {
            let (ea, eb) = (&events[a], &events[b]);
            (ea.start_day, ea.end_day, &ea.summary, &ea.location, &ea.url).cmp(&(
                eb.start_day,
                eb.end_day,
                &eb.summary,
                &eb.location,
                &eb.url,
            ))
        });
        indices
    }

    /// \brief Selected events for the main screen. With a set clock this is
    ///        the running set or next-start group; without a clock there is no
    ///        today, so the first `capacity` events in canonical order are
    ///        selected.
    fn selection(events: &[Event], today: Option<i64>, capacity: usize) -> Selected {
        match today {
            Some(today) => select::select(events, today, capacity),
            None => {
                let all = canonical_indices(events);
                let more = all.len().saturating_sub(capacity);
                let shown: Vec<usize> = all.into_iter().take(capacity).collect();
                Selected { shown, more }
            }
        }
    }

    /// \brief Cached event indices for the scrollable list (active/future
    ///        with a set clock, all cached events without one), canonical order.
    fn list_indices(events: &[Event], today: Option<i64>) -> Vec<usize> {
        let all = canonical_indices(events);
        match today {
            Some(today) => all
                .into_iter()
                .filter(|&index| events[index].end_day > today)
                .collect(),
            None => all,
        }
    }

    /// \brief Number of entries [`list_indices`] returns, without allocating.
    fn list_len(events: &[Event], today: Option<i64>) -> usize {
        match today {
            Some(today) => events.iter().filter(|e| e.end_day > today).count(),
            None => events.len(),
        }
    }

    impl App {
        pub(crate) fn selection(&self, today: Option<i64>) -> Selected {
            selection(&self.events, today, MAIN_CAPACITY)
        }

        pub(crate) fn list_indices(&self, today: Option<i64>) -> Vec<usize> {
            list_indices(&self.events, today)
        }

        pub(crate) fn syncing(&self) -> bool {
            self.machine.is_syncing()
        }

        pub(crate) fn stale_now(&self) -> bool {
            let (clock_set, now) = clock_snapshot();
            refresh::is_stale(
                self.cache_loaded,
                self.fetched_at,
                if clock_set { Some(now) } else { None },
                self.interval_h,
            )
        }

        pub(crate) fn last_error_key(&self) -> &'static str {
            self.last_error.i18n_key()
        }
    }

    fn read_u32(key: &str) -> u32 {
        match nvs::get_u32(key) {
            Ok(Some(value)) => value,
            Ok(None) => 0,
            Err(e) => {
                log::warn(TAG, &format!("nvs {key}: {e:?}"));
                0
            }
        }
    }

    fn load_cache() -> (Vec<Event>, bool) {
        match nvs::get_blob(NVS_EV, cache::MAX_BLOB_BYTES) {
            Ok(Some(bytes)) => match cache::decode(&bytes) {
                Some(events) => (events, true),
                None => {
                    log::warn(TAG, "corrupt cache blob");
                    (Vec::new(), false)
                }
            },
            Ok(None) => (Vec::new(), false),
            Err(e) => {
                log::warn(TAG, &format!("read ev: {e:?}"));
                (Vec::new(), false)
            }
        }
    }

    /// \brief Persisted refresh interval in hours; a missing key uses the
    ///        default (12 h), a stored `0` means never.
    fn load_interval() -> u32 {
        match nvs::get_u32(NVS_IV) {
            Ok(Some(value)) => cache::clamp_interval_hours(value),
            Ok(None) => cache::DEFAULT_INTERVAL_HOURS,
            Err(e) => {
                log::warn(TAG, &format!("nvs {NVS_IV}: {e:?}"));
                cache::DEFAULT_INTERVAL_HOURS
            }
        }
    }

    /// \brief Persisted reminder lead in seconds; a missing key means off.
    fn load_lead() -> u32 {
        match nvs::get_u32(NVS_LD) {
            Ok(Some(value)) => remind::clamp_lead(value),
            Ok(None) => 0,
            Err(e) => {
                log::warn(TAG, &format!("nvs {NVS_LD}: {e:?}"));
                0
            }
        }
    }

    fn load_state() -> App {
        let (events, cache_loaded) = load_cache();
        let fetched_at = read_u32(NVS_AT);
        let interval_h = load_interval();
        App {
            events,
            fetched_at,
            interval_h,
            cache_loaded,
            machine: Machine::new(),
            foreground: false,
            view: View::Main,
            list_selected: 0,
            list_scroll: 0,
            detail_scroll: 0,
            menu_selected: 0,
            interval_selected: 0,
            lead_selected: 0,
            lead_secs: load_lead(),
            alt: describe::Committed::new(),
            rendered: None,
            body: None,
            wifi_hold: None,
            last_result: LastResult::None,
            last_error: LastError::None,
            last_parsed: 0,
            event_gen: 0,
        }
    }

    fn ensure_state() {
        let missing = STATE.borrow().is_none();
        if missing {
            let app = load_state();
            *STATE.borrow_mut() = Some(app);
        }
    }

    fn render_model(app: &App, clock_set: bool, now: i64) -> RenderedModel {
        let today = today_of(clock_set, now);
        let selected = app.selection(today);
        let list_len = list_len(&app.events, today);
        let stale = refresh::is_stale(
            app.cache_loaded,
            app.fetched_at,
            if clock_set { Some(now) } else { None },
            app.interval_h,
        );
        RenderedModel {
            view: app.view,
            clock_set,
            today,
            shown: selected.shown,
            more: selected.more,
            event_gen: app.event_gen,
            stale,
            syncing: app.machine.is_syncing(),
            manual: app.machine.is_manual(),
            interval_h: app.interval_h,
            last_result: app.last_result,
            last_error: app.last_error,
            list_selected: app.list_selected,
            list_scroll: app.list_scroll,
            detail_scroll: app.detail_scroll,
            menu_selected: app.menu_selected,
            interval_selected: app.interval_selected,
            lead_selected: app.lead_selected,
            list_len,
            cache_loaded: app.cache_loaded,
        }
    }

    fn draw_current(app: &App) -> Result<()> {
        match app.view {
            View::Main => views::draw_main(app),
            View::List => views::draw_list(app),
            View::Detail(_) => views::draw_detail(app),
            View::Menu => views::draw_menu(app),
            View::Interval => views::draw_interval(app),
            View::Lead => views::draw_lead(app),
        }
    }

    /// \brief Commit the spoken description of the current view when it
    ///        changed. Needs the plugin's view on top; a busy or covered view
    ///        is retried on the next draw or show.
    fn commit_describe(app: &mut App) {
        let alt = views::current_alt(app);
        if let Err(e) = app.alt.set_alt(alt) {
            if !matches!(e, Error::Busy | Error::NotFound) {
                log::warn(TAG, &format!("describe: {e:?}"));
            }
        }
    }

    /// \brief Redraw the current view unconditionally and remember the model.
    fn force_draw(app: &mut App) -> Result<()> {
        let (clock_set, now) = clock_snapshot();
        let model = render_model(app, clock_set, now);
        draw_current(app)?;
        app.rendered = Some(model);
        commit_describe(app);
        Ok(())
    }

    /// \brief Redraw the current view only when the rendered model changed
    ///        and the canvas is foreground. Never calls UI while background.
    fn redraw_if_changed(app: &mut App) {
        if !app.foreground {
            return;
        }
        let (clock_set, now) = clock_snapshot();
        let model = render_model(app, clock_set, now);
        if app.rendered.as_ref() == Some(&model) {
            return;
        }
        match draw_current(app) {
            Ok(()) => {
                app.rendered = Some(model);
                commit_describe(app);
            }
            Err(e) => {
                log::warn(TAG, &format!("draw: {e:?}"));
                if matches!(e, Error::Busy | Error::NotFound) {
                    app.foreground = false;
                }
            }
        }
    }

    /// \brief Keep list selection/scroll, detail index and menu cursor inside
    ///        their current bounds after events or the day changed.
    fn clamp_view(app: &mut App, today: Option<i64>) {
        let len = list_len(&app.events, today);
        if len == 0 {
            app.list_selected = 0;
            app.list_scroll = 0;
        } else {
            if app.list_selected >= len {
                app.list_selected = len - 1;
            }
            let page = LIST_PAGE.max(1);
            let max_scroll = len.saturating_sub(page);
            if app.list_scroll > max_scroll {
                app.list_scroll = max_scroll;
            }
            if app.list_selected < app.list_scroll {
                app.list_scroll = app.list_selected;
            }
            if app.list_selected >= app.list_scroll + page {
                app.list_scroll = app.list_selected + 1 - page;
            }
        }
        if let View::Detail(index) = app.view {
            if index >= app.events.len() {
                app.view = View::List;
                app.detail_scroll = 0;
            } else {
                let max = views::detail_max_scroll(app);
                if app.detail_scroll > max {
                    app.detail_scroll = max;
                }
            }
        }
        if app.menu_selected > MENU_LAST {
            app.menu_selected = MENU_LAST;
        }
        if app.interval_selected >= cache::INTERVAL_PRESETS.len() {
            app.interval_selected = cache::INTERVAL_PRESETS.len() - 1;
        }
        if app.lead_selected >= remind::LEADS.len() {
            app.lead_selected = remind::LEADS.len() - 1;
        }
    }

    fn fetch_feed() -> core::result::Result<Vec<u8>, String> {
        let request = http::Request::open(http::GET, FEED_URL, HTTP_TIMEOUT_MS)
            .map_err(|e| format!("open: {e:?}"))?;
        request
            .header("Accept", "text/calendar")
            .map_err(|e| format!("header: {e:?}"))?;
        let status = request.perform().map_err(|e| format!("perform: {e:?}"))?;
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}"));
        }
        // Read one byte above the cap to detect an oversized body.
        let body = request
            .read_to_vec_max(BODY_MAX + 1)
            .map_err(|e| format!("read: {e:?}"))?;
        if body.len() > BODY_MAX {
            return Err(format!("body too large: {} bytes", body.len()));
        }
        Ok(body)
    }

    /// \brief Step 3: parse the fetched body, filter active/future events,
    ///        write NVS `ev` + `at` (never `iv`) and update state.
    fn save_step(
        app: &mut App,
        body: Option<Vec<u8>>,
        clock_set: bool,
        now: i64,
        today: Option<i64>,
        now_ms: u64,
    ) {
        let Some(bytes) = body else {
            log::warn(TAG, "save step without body");
            app.last_parsed = 0;
            app.last_error = LastError::Unknown;
            app.last_result = LastResult::Failed;
            app.machine.on_save_fail(now_ms);
            return;
        };
        let text = match core::str::from_utf8(&bytes) {
            Ok(text) => text,
            Err(_) => {
                log::warn(TAG, "feed body is not UTF-8");
                app.last_parsed = 0;
                app.last_error = LastError::Parse;
                app.last_result = LastResult::Failed;
                app.machine.on_save_fail(now_ms);
                return;
            }
        };
        let parsed = ics::parse(text);
        app.last_parsed = parsed.len();
        if parsed.is_empty() {
            log::warn(TAG, "feed parsed no events");
            app.last_error = LastError::Parse;
            app.last_result = LastResult::Failed;
            app.machine.on_save_fail(now_ms);
            return;
        }
        // Without a clock no date filtering is possible; keep all parsed valid
        // events in canonical order (the cache blob still caps the count).
        let stored = match today {
            Some(today) => select::active_future(&parsed, today),
            None => select::canonical_order(&parsed),
        };
        let blob = cache::encode(&stored);
        let at = if clock_set {
            u32::try_from(now).unwrap_or(0)
        } else {
            0
        };
        if let Err(e) = nvs::set_blob(NVS_EV, &blob).and_then(|()| nvs::set_u32(NVS_AT, at)) {
            log::warn(TAG, &format!("save: {e:?}"));
            app.last_error = LastError::Save;
            app.last_result = LastResult::Failed;
            app.machine.on_save_fail(now_ms);
            return;
        }
        app.events = stored;
        app.fetched_at = at;
        app.cache_loaded = true;
        app.last_error = LastError::None;
        app.last_result = LastResult::Ok;
        app.event_gen = app.event_gen.wrapping_add(1);
        app.machine.on_save_ok(now_ms);
        sync_alarms(app, clock_set, now);
    }

    fn list_move(app: &mut App, delta: isize, today: Option<i64>) {
        let len = app.list_indices(today).len();
        if len == 0 {
            app.list_selected = 0;
            app.list_scroll = 0;
            return;
        }
        let current = app.list_selected.min(len - 1) as isize;
        let next = (current + delta).rem_euclid(len as isize) as usize;
        app.list_selected = next;
        let page = LIST_PAGE.max(1);
        let max_scroll = len.saturating_sub(page);
        if next < app.list_scroll {
            app.list_scroll = next;
        } else if next >= app.list_scroll + page {
            app.list_scroll = next + 1 - page;
        }
        if app.list_scroll > max_scroll {
            app.list_scroll = max_scroll;
        }
    }

    /// \brief Replace the plugin's reminder alarms with the schedule for the
    ///        cached events and the chosen lead (firmware one-shot alarms).
    fn sync_alarms(app: &App, clock_set: bool, now: i64) {
        log::if_err(TAG, alarm::clear());
        if !clock_set || app.lead_secs == 0 {
            return;
        }
        let offset = time::timezone_offset();
        for (ring, event) in
            remind::plan_alarms(&app.events, now, offset, app.lead_secs, remind::MAX_ALARMS)
        {
            let label = text::truncate(&text::sanitize(&event.summary), alarm::LABEL_MAX);
            if let Err(e) = alarm::add_once(ring, &label) {
                log::warn(TAG, &format!("alarm: {e:?}"));
            }
        }
    }

    fn menu_choose(app: &mut App) {
        match app.menu_selected.min(MENU_LAST) {
            MENU_INTERVAL => {
                app.interval_selected = cache::preset_index(app.interval_h).unwrap_or(0);
                app.view = View::Interval;
            }
            MENU_REMINDER => {
                app.lead_selected = remind::lead_index(app.lead_secs).unwrap_or(0);
                app.view = View::Lead;
            }
            _ => {
                if !app.machine.is_syncing() {
                    let now_ms = time::uptime_ms();
                    if app.machine.start(true, now_ms) {
                        app.last_error = LastError::None;
                    }
                }
                app.view = View::Main;
            }
        }
    }

    fn on_key(app: &mut App, key: u8) {
        let (clock_set, now) = clock_snapshot();
        let today = today_of(clock_set, now);
        match app.view {
            View::Main => match key {
                KEY_YES => {
                    app.view = View::List;
                    app.list_selected = 0;
                    app.list_scroll = 0;
                }
                KEY_MENU => {
                    app.menu_selected = 0;
                    app.view = View::Menu;
                }
                KEY_NO => {
                    log::if_err(TAG, ui::pop());
                    app.foreground = false;
                }
                _ => {}
            },
            View::List => match key {
                KEY_UP => list_move(app, -1, today),
                KEY_DOWN => list_move(app, 1, today),
                KEY_YES => {
                    let list = app.list_indices(today);
                    if let Some(&event_index) = list.get(app.list_selected) {
                        app.view = View::Detail(event_index);
                        app.detail_scroll = 0;
                    }
                }
                KEY_NO => app.view = View::Main,
                _ => {}
            },
            View::Detail(_) => match key {
                KEY_UP => app.detail_scroll = app.detail_scroll.saturating_sub(1),
                KEY_DOWN => {
                    let max = views::detail_max_scroll(app);
                    app.detail_scroll = app.detail_scroll.saturating_add(1).min(max);
                }
                KEY_NO => {
                    app.view = View::List;
                    app.detail_scroll = 0;
                }
                _ => {}
            },
            View::Menu => match key {
                KEY_UP => {
                    app.menu_selected = if app.menu_selected == 0 {
                        MENU_LAST
                    } else {
                        app.menu_selected - 1
                    };
                }
                KEY_DOWN => {
                    app.menu_selected = if app.menu_selected >= MENU_LAST {
                        0
                    } else {
                        app.menu_selected + 1
                    };
                }
                KEY_YES => menu_choose(app),
                KEY_NO => app.view = View::Main,
                _ => {}
            },
            View::Interval => match key {
                KEY_UP => {
                    let last = cache::INTERVAL_PRESETS.len() - 1;
                    app.interval_selected = if app.interval_selected == 0 {
                        last
                    } else {
                        app.interval_selected - 1
                    };
                }
                KEY_DOWN => {
                    let last = cache::INTERVAL_PRESETS.len() - 1;
                    app.interval_selected = (app.interval_selected + 1).min(last);
                }
                KEY_YES => {
                    let hours = cache::INTERVAL_PRESETS
                        [app.interval_selected.min(cache::INTERVAL_PRESETS.len() - 1)];
                    app.interval_h = hours;
                    log::if_err(TAG, nvs::set_u32(NVS_IV, hours));
                    app.view = View::Menu;
                }
                KEY_NO => app.view = View::Menu,
                _ => {}
            },
            View::Lead => match key {
                KEY_UP => {
                    let last = remind::LEADS.len() - 1;
                    app.lead_selected = if app.lead_selected == 0 {
                        last
                    } else {
                        app.lead_selected - 1
                    };
                }
                KEY_DOWN => {
                    let last = remind::LEADS.len() - 1;
                    app.lead_selected = (app.lead_selected + 1).min(last);
                }
                KEY_YES => {
                    let lead = remind::LEADS[app.lead_selected.min(remind::LEADS.len() - 1)];
                    app.lead_secs = lead;
                    log::if_err(TAG, nvs::set_u32(NVS_LD, lead));
                    sync_alarms(app, clock_set, now);
                    app.view = View::Menu;
                }
                KEY_NO => app.view = View::Menu,
                _ => {}
            },
        }
    }

    fn build_status(app: &App) -> Vec<String> {
        let (clock_set, now) = clock_snapshot();
        let today = today_of(clock_set, now);
        let age = if app.cache_loaded && clock_set && app.fetched_at != 0 {
            (now - app.fetched_at as i64).max(0)
        } else {
            -1
        };
        let stale = refresh::is_stale(
            app.cache_loaded,
            app.fetched_at,
            if clock_set { Some(now) } else { None },
            app.interval_h,
        );
        let mut lines = Vec::new();
        lines.push(format!("clock_set={}", bool_str(clock_set)));
        lines.push(format!("cache_events={}", app.events.len()));
        lines.push(format!("cache_at={}", app.fetched_at));
        lines.push(format!("cache_age_s={age}"));
        lines.push(format!("interval_h={}", app.interval_h));
        lines.push(format!("lead_s={}", app.lead_secs));
        let alarms = alarm::list().map(|a| a.len()).unwrap_or(0);
        lines.push(format!("alarm_count={alarms}"));
        lines.push(format!("stale={}", bool_str(stale)));
        lines.push(format!("syncing={}", bool_str(app.machine.is_syncing())));
        lines.push(format!("manual={}", bool_str(app.machine.is_manual())));
        lines.push(format!("last_result={}", app.last_result.as_str()));
        lines.push(format!("last_error={}", app.last_error.as_str()));
        lines.push(format!("last_parsed={}", app.last_parsed));
        let selected = app.selection(today);
        lines.push(format!("selected_count={}", selected.shown.len()));
        lines.push(format!("selected_more={}", selected.more));
        for &index in &selected.shown {
            if let Some(event) = app.events.get(index) {
                let (days, status) = match today {
                    Some(today) => {
                        if event.start_day <= today && today < event.end_day {
                            (event.end_day - today, "running")
                        } else {
                            (event.start_day - today, "upcoming")
                        }
                    }
                    None => (-1, "clock_unset"),
                };
                lines.push(format!(
                    "event={}:{}:{}:{}:{}",
                    event.start_day,
                    event.end_day,
                    days,
                    status,
                    text::sanitize(&event.summary)
                ));
            }
        }
        lines
    }

    fn start_refresh_cmd(app: &mut App) -> &'static str {
        if app.machine.is_syncing() {
            return "busy";
        }
        if !app.foreground {
            log::if_err(TAG, lifecycle::set_resident(true));
        }
        let now_ms = time::uptime_ms();
        if app.machine.start(true, now_ms) {
            app.last_error = LastError::None;
            "started"
        } else {
            "busy"
        }
    }

    /// \brief Lifecycle hook fired once when the plugin is loaded. Reads the
    ///        NVS cache; no network, no UI.
    pub(crate) fn plugin_init() -> i32 {
        let app = load_state();
        let (clock_set, now) = clock_snapshot();
        sync_alarms(&app, clock_set, now);
        *STATE.borrow_mut() = Some(app);
        0
    }

    /// \brief Lifecycle hook fired once when the plugin is unloaded. Dropping
    ///        the state releases any held WiFi guard.
    pub(crate) fn plugin_deinit() -> i32 {
        *STATE.borrow_mut() = None;
        0
    }

    /// \brief Lifecycle hook fired every time the user opens the plugin: show
    ///        cached content immediately, register view lifecycle, stay
    ///        resident. The tick starts a due refresh.
    pub(crate) fn plugin_on_enter() -> i32 {
        ensure_state();
        let mut guard = STATE.borrow_mut();
        let Some(app) = guard.as_mut() else {
            return 0;
        };
        app.foreground = false;
        app.view = View::Main;
        app.list_selected = 0;
        app.list_scroll = 0;
        app.detail_scroll = 0;
        app.menu_selected = 0;
        app.alt = describe::Committed::new();
        app.rendered = None;
        log::if_err(TAG, lifecycle::set_resident(true));
        // No host title: the views draw their own header bar in the body.
        let opened = canvas::push("", ACT_KEY, NO_WIDGET_ACTION)
            .and_then(|()| ui::set_view_lifecycle(ACT_HIDE, ACT_SHOW));
        match opened {
            Ok(()) => {
                app.foreground = true;
                if let Err(e) = force_draw(app) {
                    log::warn(TAG, &format!("draw: {e:?}"));
                }
                if has_running_event(app) {
                    log::if_err(TAG, ui::wink(WINK_COUNT, WINK_PERIOD_MS));
                }
                let (clock_set, now) = clock_snapshot();
                sync_alarms(app, clock_set, now);
            }
            Err(e) => log::warn(TAG, &format!("canvas: {e:?}")),
        }
        0
    }

    /// \brief Lifecycle hook fired when the user leaves the plugin view. No UI
    ///        calls after this; keep resident state and release any WiFi hold.
    pub(crate) fn plugin_on_exit() -> i32 {
        if let Some(app) = STATE.borrow_mut().as_mut() {
            app.foreground = false;
            app.alt = describe::Committed::new();
            app.rendered = None;
            drop(app.wifi_hold.take());
        }
        0
    }

    /// \brief Tick task: run at most one staged refresh step, then redraw the
    ///        current view only if foreground and the rendered model changed.
    pub(crate) fn plugin_on_tick(uptime_ms: u64) -> i32 {
        ensure_state();
        let mut guard = STATE.borrow_mut();
        let Some(app) = guard.as_mut() else {
            return 0;
        };
        let (clock_set, now) = clock_snapshot();
        let today = today_of(clock_set, now);
        let now_ms = uptime_ms;
        if !app.machine.is_syncing()
            && refresh::auto_due(
                clock_set,
                now,
                app.cache_loaded,
                app.fetched_at,
                app.interval_h,
                app.machine.session_fetch_uptime_ms(),
                now_ms,
                app.machine.backoff_until_ms(),
            )
            && app.machine.start(false, now_ms)
        {
            app.last_error = LastError::None;
        }
        match app.machine.step() {
            Step::Idle => {}
            Step::NeedJoin => match wifi::Hold::request(WIFI_TIMEOUT_MS) {
                Ok(hold) => {
                    app.wifi_hold = Some(hold);
                    app.machine.on_join_ok();
                }
                Err(e) => {
                    log::warn(TAG, &format!("wifi: {e:?}"));
                    app.wifi_hold = None;
                    app.last_error = LastError::Wifi;
                    app.last_result = LastResult::Failed;
                    app.machine.on_join_fail(now_ms);
                }
            },
            Step::NeedHttp => {
                let hold = app.wifi_hold.take();
                let result = fetch_feed();
                // Release WiFi immediately after the HTTP exchange.
                drop(hold);
                match result {
                    Ok(body) => {
                        app.body = Some(body);
                        app.machine.on_http_ok();
                    }
                    Err(message) => {
                        log::warn(TAG, &format!("http: {message}"));
                        app.body = None;
                        app.last_error = LastError::Http;
                        app.last_result = LastResult::Failed;
                        app.machine.on_http_fail(now_ms);
                    }
                }
            }
            Step::NeedSave => {
                let body = app.body.take();
                save_step(app, body, clock_set, now, today, now_ms);
            }
        }
        clamp_view(app, today);
        if app.foreground {
            redraw_if_changed(app);
        }
        0
    }

    /// \brief Action dispatch: view lifecycle callbacks and canvas keys.
    pub(crate) fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
        ensure_state();
        let mut guard = STATE.borrow_mut();
        let Some(app) = guard.as_mut() else {
            return 0;
        };
        match action_id {
            ACT_HIDE => app.foreground = false,
            ACT_SHOW => {
                app.foreground = true;
                // The view may have been described by default while covered:
                // commit the alt text again on show, then redraw if needed.
                app.alt = describe::Committed::new();
                commit_describe(app);
                redraw_if_changed(app);
            }
            ACT_KEY if app.foreground => {
                on_key(app, user_data as u8);
                redraw_if_changed(app);
            }
            _ => {}
        }
        0
    }

    /// \brief Serial diagnostic commands: `status` and `refresh`. Both are
    ///        short on the main task (no network, no parse, no NVS writes).
    pub(crate) fn plugin_on_cmd(len: u32) -> i32 {
        cmd::handle(len, |command| {
            let mut words = command.split_whitespace();
            match (words.next(), words.next()) {
                (Some("status"), None) => {
                    ensure_state();
                    let lines = {
                        let guard = STATE.borrow();
                        match guard.as_ref() {
                            Some(app) => build_status(app),
                            None => Vec::new(),
                        }
                    };
                    for line in lines {
                        cmd::reply_line(&line)?;
                    }
                    Ok(())
                }
                (Some("refresh"), None) => {
                    ensure_state();
                    let reply = {
                        let mut guard = STATE.borrow_mut();
                        match guard.as_mut() {
                            Some(app) => start_refresh_cmd(app),
                            None => "busy",
                        }
                    };
                    cmd::reply_line(reply)
                }
                _ => {
                    cmd::reply_line("usage: status | refresh")?;
                    Err(Error::InvalidArg)
                }
            }
        })
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use host::*;

#[cfg(not(target_arch = "wasm32"))]
mod stub {
    //! Host-build stubs: the pure modules are host-testable; the SDK host
    //! imports only exist on the badge.

    pub(crate) fn plugin_init() -> i32 {
        0
    }
    pub(crate) fn plugin_deinit() -> i32 {
        0
    }
    pub(crate) fn plugin_on_enter() -> i32 {
        0
    }
    pub(crate) fn plugin_on_exit() -> i32 {
        0
    }
    pub(crate) fn plugin_on_tick(_uptime_ms: u64) -> i32 {
        0
    }
    pub(crate) fn plugin_on_action(_action_id: u32, _idx: u32, _user_data: u32) -> i32 {
        0
    }
    pub(crate) fn plugin_on_cmd(_len: u32) -> i32 {
        0
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use stub::*;
