//! \file
//! \brief App layer: lifecycle exports, key dispatch, menu, dialogs, sync triggers; the only caller of the SDK UI.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::consts::{
    AUTO_SYNC_RETRY_S, DEFAULT_LAT, DEFAULT_LON, DEFAULT_MASTO, MASTO_ACCOUNT_MAX, NVS_LAT,
    NVS_LON, NVS_MASTO, TEXT_INPUT_MAX_CHARS, TRAVEL_CHOICES_MIN, TRAVEL_MAX_MIN,
};
use crate::core::civil::{to_local, SECS_PER_MIN};
use crate::friends::book::{Friend, FriendBook};
use crate::friends::payload::{self, PayloadError};
use crate::i18n::{fill, fmt_day_time, Tr};
use crate::model::Model;
use crate::schedule::model::F_HUB_FAV;
use crate::sync::{SyncError, SyncPlan, SyncReport};
use crate::views::{self, Cx, DetailState, HelpTopic, Key, Screen};

/// MIME type of the favorite exchange message.
pub const MIME: &str = "application/x-cdc-congress-favs";
const BYTES_PER_KIB: usize = 1024;
const LINE_BREAK: &str = "\n";
const MSG_WRONG_CONGRESS: &str = "msg_wrong_congress";
const MSG_FRIENDS_FULL: &str = "msg_friends_full";
const MSG_INVALID: &str = "msg_invalid";

/// \brief i18n keys of the toasts, titles and hints the host code shows.
pub mod key {
    pub const MENU_TITLE: &str = "title_plugin";
    pub const SYNC_DONE: &str = "sync_done";
    pub const SYNC_ALARMS: &str = "sync_alarms_changed";
    pub const ERR_LOAD: &str = "err_load";
    pub const ERR_SAVE: &str = "err_save";
    pub const FAV_FULL: &str = "fav_full";
    pub const ALARM_SET: &str = "alarm_set";
    pub const ALARM_REMOVED: &str = "alarm_removed";
    pub const ALARM_CUSTOM_TITLE: &str = "alarm_custom_title";
    pub const TRAVEL_INVALID: &str = "travel_invalid";
    pub const SHARE_NICK_TITLE: &str = "share_nick_title";
    pub const SHARE_FAILED: &str = "share_failed";
    pub const NO_SCHEDULE: &str = "empty_no_data";
    pub const FRIENDS_EMPTY: &str = "friends_empty";
    pub const FRIEND_REMOVE: &str = "friend_remove";
    pub const FRIENDS_FROM: &str = "friends_from";
    pub const SOURCES_FOOTER: &str = "src_footer";
    pub const STATUS_TITLE: &str = "status_title";
    pub const ALL: &[&str] = &[
        MENU_TITLE,
        SYNC_DONE,
        SYNC_ALARMS,
        ERR_LOAD,
        ERR_SAVE,
        FAV_FULL,
        ALARM_SET,
        ALARM_REMOVED,
        ALARM_CUSTOM_TITLE,
        TRAVEL_INVALID,
        SHARE_NICK_TITLE,
        SHARE_FAILED,
        NO_SCHEDULE,
        FRIENDS_EMPTY,
        FRIEND_REMOVE,
        FRIENDS_FROM,
        SOURCES_FOOTER,
        STATUS_TITLE,
    ];
}

/// \brief Help topics in the order of the help menu.
pub const HELP_TOPICS: [HelpTopic; 5] = [
    HelpTopic::Start,
    HelpTopic::MyDay,
    HelpTopic::Day,
    HelpTopic::Detail,
    HelpTopic::Info,
];

/// \brief Entry of `all` whose list item id is `id`; item ids are positions.
pub fn by_id<T: Copy>(all: &[T], id: u32) -> Option<T> {
    all.get(usize::try_from(id).ok()?).copied()
}

/// \brief View key of a canvas key code (ASCII digit, `Y` or `N`).
pub fn key_of(code: u32) -> Option<Key> {
    let c = u8::try_from(code).ok()?;
    match c {
        b'0'..=b'9' => Some(Key::Digit(c - b'0')),
        b'Y' => Some(Key::Yes),
        b'N' => Some(Key::No),
        _ => None,
    }
}

/// \brief Tells when the clock in the header shows another minute.
#[derive(Debug, Default)]
pub struct MinuteTicker {
    last: Option<i64>,
}

impl MinuteTicker {
    fn minute(now: i64, clock_set: bool) -> Option<i64> {
        clock_set.then(|| now.div_euclid(SECS_PER_MIN))
    }

    /// \brief Whether the shown minute changed since the last call or `reset`; an unset clock counts as one value.
    pub fn due(&mut self, now: i64, clock_set: bool) -> bool {
        let m = Self::minute(now, clock_set);
        let due = m != self.last;
        self.last = m;
        due
    }

    /// \brief Remember the minute that was just drawn.
    pub fn reset(&mut self, now: i64, clock_set: bool) {
        self.last = Self::minute(now, clock_set);
    }
}

/// \brief Whether opening the plugin starts a sync: something is stale and no automatic sync failed within
/// `AUTO_SYNC_RETRY_S`. Without clock a recorded failure blocks it, since its age is unknown.
pub fn auto_sync_due(plan: SyncPlan, now: Option<i64>, fail_at: Option<i64>) -> bool {
    let backoff_over = match (now, fail_at) {
        (_, None) => true,
        (Some(now), Some(at)) => !(0..AUTO_SYNC_RETRY_S as i64).contains(&(now - at)),
        (None, Some(_)) => false,
    };
    (plan.schedule || plan.info) && backoff_over
}

/// \brief What a finished sync changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncSummary {
    /// First failure, schedule before info, then the schedule warning.
    pub error: Option<SyncError>,
    pub schedule_updated: bool,
    pub info_updated: bool,
}

pub fn summarize(r: &SyncReport) -> SyncSummary {
    SyncSummary {
        error: r
            .schedule
            .and_then(Result::err)
            .or(r.info.and_then(Result::err))
            .or(r.schedule_warning),
        schedule_updated: r.schedule == Some(Ok(true)),
        info_updated: r.info == Some(Ok(())),
    }
}

/// \brief Key of the event a detail screen shows.
pub fn detail_key(detail: Option<&DetailState>, m: &Model) -> Option<u64> {
    m.schedule()?.events.get(detail?.event).map(|e| e.key)
}

/// \brief Screen states after the data changed: the top screen clamped, the detail reopened on the event with
/// `detail_key`, or closed when that event is gone.
pub fn rebuild(top: &Screen, detail_key: Option<u64>, cx: &Cx) -> (Screen, Option<DetailState>) {
    let detail = detail_key
        .and_then(|k| cx.data.schedule()?.events.iter().position(|e| e.key == k))
        .map(|event| DetailState { event, scroll: 0 });
    (views::rebuild(top, cx), detail)
}

/// \brief Entry of the main menu; the item id is the position in `ALL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    Help,
    Sync,
    Filter,
    Share,
    Friends,
    Sources,
    InfoSettings,
    Status,
}

impl MenuItem {
    pub const ALL: [Self; 8] = [
        Self::Help,
        Self::Sync,
        Self::Filter,
        Self::Share,
        Self::Friends,
        Self::Sources,
        Self::InfoSettings,
        Self::Status,
    ];

    pub fn id(self) -> u32 {
        self as u32
    }

    pub fn from_id(id: u32) -> Option<Self> {
        by_id(&Self::ALL, id)
    }

    /// \brief i18n key of the label; the filter entry names the current filter.
    pub fn label_key(self, official_only: bool) -> &'static str {
        match self {
            Self::Help => "menu_help",
            Self::Sync => "menu_sync",
            Self::Filter if official_only => "menu_filter_official",
            Self::Filter => "menu_filter_all",
            Self::Share => "menu_share",
            Self::Friends => "menu_friends",
            Self::Sources => "menu_sources",
            Self::InfoSettings => "menu_info",
            Self::Status => "menu_status",
        }
    }
}

/// \brief Schedule source the user can edit; the item id is the position in `ALL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Public,
    HubFav,
    Extra,
}

impl Source {
    pub const ALL: [Self; 3] = [Self::Public, Self::HubFav, Self::Extra];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Public => "src_public",
            Self::HubFav => "src_hubfav",
            Self::Extra => "src_extra",
        }
    }
}

/// \brief Info screen setting; the item id is the position in `ALL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoSetting {
    Lat,
    Lon,
    Account,
}

impl InfoSetting {
    pub const ALL: [Self; 3] = [Self::Lat, Self::Lon, Self::Account];

    /// \brief i18n key of the list label with a `{value}` placeholder.
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Lat => "set_lat",
            Self::Lon => "set_lon",
            Self::Account => "set_account",
        }
    }

    /// \brief i18n key of the input title.
    pub fn title_key(self) -> &'static str {
        match self {
            Self::Lat => "set_lat_title",
            Self::Lon => "set_lon_title",
            Self::Account => "set_account_title",
        }
    }

    /// \brief NVS key and default value.
    pub fn nvs(self) -> (&'static str, &'static str) {
        match self {
            Self::Lat => (NVS_LAT, DEFAULT_LAT),
            Self::Lon => (NVS_LON, DEFAULT_LON),
            Self::Account => (NVS_MASTO, DEFAULT_MASTO),
        }
    }

    /// \brief Longest value the input accepts.
    pub fn max_chars(self) -> u16 {
        match self {
            Self::Account => MASTO_ACCOUNT_MAX as u16,
            Self::Lat | Self::Lon => TEXT_INPUT_MAX_CHARS,
        }
    }
}

/// \brief Entry of the alarm dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlarmChoice {
    /// Travel time in minutes.
    Travel(u16),
    Custom,
    Remove,
}

const CHOICE_CUSTOM: u32 = TRAVEL_MAX_MIN + 1;
const CHOICE_REMOVE: u32 = TRAVEL_MAX_MIN + 2;

impl AlarmChoice {
    /// \brief List item id: the minutes of a travel time, ids above `TRAVEL_MAX_MIN` for the others.
    pub fn id(self) -> u32 {
        match self {
            Self::Travel(n) => u32::from(n),
            Self::Custom => CHOICE_CUSTOM,
            Self::Remove => CHOICE_REMOVE,
        }
    }

    pub fn from_id(id: u32) -> Option<Self> {
        match id {
            CHOICE_CUSTOM => Some(Self::Custom),
            CHOICE_REMOVE => Some(Self::Remove),
            n => u16::try_from(n)
                .ok()
                .filter(|&n| u32::from(n) <= TRAVEL_MAX_MIN)
                .map(Self::Travel),
        }
    }

    pub fn label(self, tr: &dyn Tr) -> String {
        match self {
            Self::Travel(n) => fill(&tr.tr("alarm_travel"), &[("n", &n.to_string())]),
            Self::Custom => tr.tr("alarm_custom"),
            Self::Remove => tr.tr("alarm_remove"),
        }
    }
}

/// \brief Entries of the alarm dialog: the last travel time first (the list opens on it), the other preset
/// times, a custom time, and removal when the event has an alarm.
pub fn alarm_choices(last: u16, has_alarm: bool) -> Vec<AlarmChoice> {
    let mut v = alloc::vec![AlarmChoice::Travel(last)];
    v.extend(
        TRAVEL_CHOICES_MIN
            .iter()
            .filter_map(|&n| u16::try_from(n).ok())
            .filter(|&n| n != last)
            .map(AlarmChoice::Travel),
    );
    v.push(AlarmChoice::Custom);
    if has_alarm {
        v.push(AlarmChoice::Remove);
    }
    v
}

/// \brief Travel time typed by the user, 0 to `TRAVEL_MAX_MIN` minutes.
pub fn parse_travel(s: &str) -> Option<u16> {
    let n: u16 = s.trim().parse().ok()?;
    (u32::from(n) <= TRAVEL_MAX_MIN).then_some(n)
}

/// \brief Keys a badge shares: local favorites and hub favorites, sorted, without duplicates.
pub fn share_keys(m: &Model) -> Vec<u64> {
    let mut keys = m.favs.keys().to_vec();
    if let Some(s) = m.schedule() {
        keys.extend(
            s.events
                .iter()
                .filter(|e| e.flags & F_HUB_FAV != 0)
                .map(|e| e.key),
        );
    }
    keys.sort_unstable();
    keys.dedup();
    keys
}

/// \brief Friend book from its NVS blob: empty without blob, `None` when the blob is unreadable.
pub fn friend_book(blob: &[u8]) -> Option<FriendBook> {
    if blob.is_empty() {
        Some(FriendBook::default())
    } else {
        FriendBook::from_blob(blob)
    }
}

/// \brief Add the favorites of a received payload to `book`; returns the friend's nick or the i18n key of the error.
pub fn receive(
    book: &mut FriendBook,
    data: &[u8],
    year: Option<i32>,
    now: i64,
) -> Result<String, &'static str> {
    let year = year.ok_or(MSG_WRONG_CONGRESS)?;
    let p = payload::decode_for(data, year).map_err(|e| match e {
        PayloadError::WrongYear => MSG_WRONG_CONGRESS,
        _ => MSG_INVALID,
    })?;
    let nick = p.nick.clone();
    book.upsert(Friend {
        nick: p.nick,
        received_at: now,
        keys: p.keys,
    })
    .map_err(|_| MSG_FRIENDS_FULL)?;
    Ok(nick)
}

/// \brief Friends list entry: nick and receive time; the nick alone when no time was known.
pub fn friend_label(tr: &dyn Tr, f: &Friend, offset_s: i32) -> String {
    if f.received_at == 0 {
        return f.nick.clone();
    }
    fill(
        &tr.tr("friend_item"),
        &[
            ("nick", &f.nick),
            (
                "time",
                &fmt_day_time(tr, &to_local(f.received_at, offset_s)),
            ),
        ],
    )
}

/// \brief The present toast texts joined by the list separator; `None` when there are none.
pub fn combine_toasts(tr: &dyn Tr, parts: [Option<String>; 2]) -> Option<String> {
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(&tr.tr("sep")))
}

pub fn sync_error_text(tr: &dyn Tr, e: SyncError) -> String {
    match e {
        SyncError::Http(code) => fill(&tr.tr("err_http"), &[("code", &code.to_string())]),
        SyncError::Network => tr.tr("err_network"),
        SyncError::Incomplete => tr.tr("err_incomplete"),
        SyncError::NoYear => tr.tr("empty_clock"),
        SyncError::Storage => tr.tr("err_storage"),
    }
}

/// \brief Toast text for alarms a schedule update moved or removed; `None` when it touched none.
pub fn sync_alarms_toast(tr: &dyn Tr, moved: u16, removed: u16) -> Option<String> {
    (moved > 0 || removed > 0).then(|| {
        fill(
            &tr.tr(key::SYNC_ALARMS),
            &[
                ("moved", &moved.to_string()),
                ("removed", &removed.to_string()),
            ],
        )
    })
}

/// \brief Status text: last sync, events, cache size, alarms, last error and, after a schedule update, the
/// alarms that update moved or removed.
pub fn status_text(
    tr: &dyn Tr,
    m: &Model,
    offset_s: i32,
    cache_bytes: usize,
    sync_alarms: Option<(u16, u16)>,
) -> String {
    let at = m.status.schedule_at.map_or_else(
        || tr.tr("status_never"),
        |t| fmt_day_time(tr, &to_local(t, offset_s)),
    );
    let (events, dropped) = m.schedule().map_or((0, 0), |s| (s.events.len(), s.dropped));
    let error = m
        .status
        .last_error
        .map_or_else(|| tr.tr("status_none"), |e| sync_error_text(tr, e));
    let mut lines = alloc::vec![
        fill(&tr.tr("status_last_sync"), &[("time", &at)]),
        fill(
            &tr.tr("status_events"),
            &[
                ("n", &events.to_string()),
                ("dropped", &dropped.to_string())
            ],
        ),
        fill(
            &tr.tr("status_cache"),
            &[("kb", &cache_bytes.div_ceil(BYTES_PER_KIB).to_string())],
        ),
        fill(
            &tr.tr("status_alarms"),
            &[("n", &m.alarms.entries.len().to_string())],
        ),
        fill(&tr.tr("status_error"), &[("error", &error)]),
    ];
    if let Some((moved, removed)) = sync_alarms {
        lines.push(fill(
            &tr.tr("status_sync_alarms"),
            &[
                ("moved", &moved.to_string()),
                ("removed", &removed.to_string()),
            ],
        ));
    }
    lines.join(LINE_BREAK)
}

#[cfg(target_arch = "wasm32")]
mod host {
    use super::*;
    use crate::agent::{self, AgentCmd};
    use crate::cache;
    use crate::consts::{
        AUTO_WIFI_TIMEOUT_MS, DEFAULT_SRC_PUB, DEFAULT_TRAVEL_MIN, NICK_MAX, NVS_ALARMS,
        NVS_AUTO_FAIL_AT, NVS_FAVS, NVS_FILTER, NVS_NICK, NVS_SRC_PUB, NVS_TRAVEL, NVS_YEAR,
        PROGRESS_REDRAW_KB, RMEM_EXTRA, RMEM_HUBFAV, TOAST_MS, TRAVEL_INPUT_DIGITS,
        WIFI_TIMEOUT_MS,
    };
    use crate::core::bytes::truncate_utf8;
    use crate::friends::book;
    use crate::friends::payload::{encode, FavPayload};
    use crate::gfx::canvas::CanvasPainter;
    use crate::i18n::SdkTr;
    use crate::mine::alarms::{self, AlarmBook, AlarmError};
    use crate::mine::alarms_host;
    use crate::mine::favs::{self, FavSet};
    use crate::net;
    use crate::prefs::{self, erase, read_blob, rmem_text, setting};
    use crate::sync;
    use crate::views::Action;
    use alloc::boxed::Box;
    use alloc::format;
    use alloc::rc::Rc;
    use cdc_badge_plugin::{
        canvas, cmd, describe, log, msg, nvs, plugin_main, power, rmem, time, ui, Error, PluginCell,
    };
    use core::cell::Cell;
    use core::future::Future;
    use core::pin::Pin;
    use core::task::Poll;

    plugin_main!();

    const TAG: &str = "congress";
    const ACT_KEY: u32 = 1;
    const ACT_MSG: u32 = 2;
    const ACT_MENU: u32 = 3;
    const ACT_HELP: u32 = 4;
    const ACT_ALARM: u32 = 5;
    const ACT_ALARM_CUSTOM: u32 = 6;
    const ACT_NICK: u32 = 7;
    const ACT_FRIENDS: u32 = 8;
    const ACT_FRIEND_REMOVE: u32 = 9;
    const ACT_SOURCES: u32 = 10;
    const ACT_SOURCE_INPUT: u32 = 11;
    const ACT_SETTINGS: u32 = 12;
    const ACT_SETTING_INPUT: u32 = 13;
    const ACT_HIDE: u32 = 14;
    const ACT_SHOW: u32 = 15;
    /// `user_data` of a confirmed dialog or input.
    const CONFIRMED: u32 = 1;
    /// Canvas widgets are not used.
    const NO_WIDGET_ACTION: u32 = 0;
    const NO_TITLE: &str = "";

    static APP: PluginCell<Option<App>> = PluginCell::new(None);
    /// The canvas is the top view; set by the view lifecycle hooks, which may fire inside other calls.
    static SHOWN: PluginCell<bool> = PluginCell::new(false);

    /// \brief Run `f` on the app; `None` when the plugin is not open or the app is in use further up the stack.
    fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
        let mut slot = APP.try_borrow_mut().ok()?;
        slot.as_mut().map(f)
    }

    fn tr(key: &str) -> String {
        SdkTr.tr(key)
    }

    fn now() -> Option<i64> {
        time::is_time_set().then(time::unix_time)
    }

    fn toast(text: &str) {
        log::if_err(TAG, ui::push_toast(text, ui::UI_ICON_INFO, TOAST_MS));
    }

    /// \brief Text of the confirmed input; empty when there is none or it cannot be read.
    fn input_text(max_len: usize) -> String {
        prefs::or_log("input", ui::consume_input_text(max_len)).unwrap_or_default()
    }

    fn warn(what: &str, e: Error) {
        log::warn(TAG, &format!("{what}: {e:?}"));
    }

    /// \brief Store `blob`; a failure is logged and shown.
    fn save_blob(key: &str, blob: &[u8]) -> bool {
        match nvs::set_blob(key, blob) {
            Ok(()) => true,
            Err(e) => {
                warn(key, e);
                toast(&tr(key::ERR_SAVE));
                false
            }
        }
    }

    fn load_friends() -> Option<FriendBook> {
        friend_book(&read_blob(book::NVS_KEY, book::BLOB_MAX).ok()?)
    }

    /// \brief Congress year of `m`'s schedule, else the year the last sync stored.
    fn congress_year(m: Option<&Model>) -> Option<i32> {
        m.and_then(|m| m.schedule().map(|s| s.year))
            .or_else(|| prefs::get_u32(NVS_YEAR).and_then(|y| i32::try_from(y).ok()))
    }

    fn last_travel() -> u16 {
        let n = prefs::get_u32(NVS_TRAVEL)
            .filter(|&n| n <= TRAVEL_MAX_MIN)
            .unwrap_or(DEFAULT_TRAVEL_MIN);
        u16::try_from(n).unwrap_or_default()
    }

    /// \brief Blobs that loaded; an unreadable one is never written back.
    struct Loaded {
        favs: bool,
        alarms: bool,
        friends: bool,
    }

    /// \brief What the open dialog edits.
    #[derive(Clone, Copy)]
    enum Pending {
        None,
        Alarm(usize),
        Friend(usize),
        Source(Source),
        Setting(InfoSetting),
    }

    struct App {
        model: Model,
        top: Screen,
        detail: Option<DetailState>,
        ticker: MinuteTicker,
        loaded: Loaded,
        pending: Pending,
        /// Alarms moved and removed by the last schedule update.
        sync_alarms: Option<(u16, u16)>,
        job: Option<SyncJob>,
        /// Alt text of the screen drawn last.
        alt: Option<String>,
        /// Alt text last committed for the canvas.
        described: describe::Committed<Option<String>>,
    }

    /// \brief A running sync, stepped by `plugin_on_tick`; dropping it cancels the sync.
    struct SyncJob {
        run: Pin<Box<dyn Future<Output = SyncReport>>>,
        plan: SyncPlan,
        manual: bool,
        /// Key of the event the detail showed when the sync started.
        detail_key: Option<u64>,
        /// Response body bytes received so far.
        received: Rc<Cell<usize>>,
    }

    impl App {
        fn load() -> Self {
            let mut app = Self {
                model: Model::default(),
                top: Screen::Start(Default::default()),
                detail: None,
                ticker: MinuteTicker::default(),
                loaded: Loaded {
                    favs: false,
                    alarms: false,
                    friends: false,
                },
                pending: Pending::None,
                sync_alarms: None,
                job: None,
                alt: None,
                described: describe::Committed::new(),
            };
            let m = &mut app.model;
            if let Some(s) = cache::load_schedule() {
                m.set_schedule(s);
            }
            m.info = cache::load_info();
            m.info_at = m.info.as_ref().map(|i| i.fetched_at);
            m.status.schedule_at = cache::schedule_at();
            m.official_only = prefs::get_u32(NVS_FILTER).is_some_and(|v| v != 0);
            let friends = load_friends();
            app.loaded.friends = friends.is_some();
            app.model.friends = friends.unwrap_or_default();
            app.load_mine();
            app
        }

        /// \brief Load favorites and the alarm book, dropping alarms the firmware no longer has.
        fn load_mine(&mut self) {
            let favs = read_blob(NVS_FAVS, favs::BLOB_MAX)
                .ok()
                .and_then(|b| FavSet::from_blob(&b));
            let book = read_blob(NVS_ALARMS, alarms::BLOB_MAX)
                .ok()
                .and_then(|b| AlarmBook::from_blob(&b));
            self.loaded.favs = favs.is_some();
            self.loaded.alarms = book.is_some();
            self.model.favs = favs.unwrap_or_default();
            self.model.alarms = book.unwrap_or_default();
            if self.loaded.alarms {
                alarms_host::prune(&mut self.model.alarms);
            }
        }

        fn cx(&self) -> Cx<'_> {
            Cx {
                data: &self.model,
                now: now(),
                offset_s: time::timezone_offset(),
                battery: Some(power::battery_pct()),
                tr: &SdkTr,
            }
        }

        fn current(&self) -> Screen {
            self.detail
                .clone()
                .map_or_else(|| self.top.clone(), Screen::Detail)
        }

        /// \brief Record the shown screen on the canvas and commit it.
        fn draw(&mut self, full: bool) {
            log::if_err(TAG, canvas::clear());
            let mut p = CanvasPainter::default();
            self.alt = views::render(&self.current(), &self.cx(), &mut p);
            if let Some(e) = p.error {
                warn("canvas", e);
            }
            log::if_err(TAG, canvas::commit(full));
            self.ticker.reset(time::unix_time(), time::is_time_set());
            self.describe();
        }

        /// \brief Give the canvas the alt text of the screen drawn last while it is the top view; a view on top
        ///        of it would take the amendment.
        fn describe(&mut self) {
            if SHOWN.get() {
                log::if_err(TAG, self.described.set_alt(self.alt.clone()));
            }
        }

        /// \brief Keep the description bucket of event `i` loaded.
        fn load_bucket(&mut self, i: usize) {
            let Some((b, hash)) = self.model.schedule().and_then(|s| {
                s.events
                    .get(i)
                    .filter(|e| e.desc.len > 0)
                    .map(|e| (e.desc.bucket, s.src_hash))
            }) else {
                return;
            };
            if self.model.bucket.as_ref().is_some_and(|(n, _)| *n == b) {
                return;
            }
            self.model.bucket = cache::load_bucket(b, hash).map(|bytes| (b, bytes));
        }

        fn auto_sync(&mut self) {
            let plan = sync::plan(
                now(),
                self.model.status.schedule_at,
                self.model.info_at,
                false,
            );
            let fail_at = prefs::get_u32(NVS_AUTO_FAIL_AT).map(i64::from);
            if auto_sync_due(plan, now(), fail_at) {
                self.sync(plan, AUTO_WIFI_TIMEOUT_MS, false);
            }
        }

        /// \brief Start a sync over WiFi that `step_sync` drives; ignored while one runs. A schedule sync runs
        ///        without the loaded schedule and description bucket, which are read back from the cache when it
        ///        ends.
        fn sync(&mut self, plan: SyncPlan, wifi_timeout_ms: u32, manual: bool) {
            if self.job.is_some() {
                return;
            }
            let detail_key = detail_key(self.detail.as_ref(), &self.model);
            if plan.schedule {
                self.model.clear_schedule();
                self.model.bucket = None;
                let (top, detail) = rebuild(&self.top, None, &self.cx());
                self.top = top;
                self.detail = detail;
            }
            let received = Rc::new(Cell::new(0));
            self.job = Some(SyncJob {
                run: Box::pin(sync::sync_now(
                    plan,
                    time::timezone_offset(),
                    wifi_timeout_ms,
                    received.clone(),
                )),
                plan,
                manual,
                detail_key,
                received,
            });
            self.model.status.syncing = true;
            self.model.status.received_kb = 0;
            self.draw(false);
        }

        /// \brief Start a sync of everything that the user asked for.
        fn manual_sync(&mut self) {
            let plan = sync::plan(None, None, None, true);
            self.sync(plan, WIFI_TIMEOUT_MS, true);
        }

        /// \brief Run the next step of the running sync; redraw the progress every `PROGRESS_REDRAW_KB`.
        fn step_sync(&mut self) {
            let Some(job) = self.job.as_mut() else {
                return;
            };
            let polled = net::step(job.run.as_mut());
            let kb = job.received.get() / BYTES_PER_KIB;
            match polled {
                Poll::Pending => {
                    let shown = self.model.status.received_kb;
                    if kb / PROGRESS_REDRAW_KB != shown / PROGRESS_REDRAW_KB {
                        self.model.status.received_kb = kb;
                        self.draw(false);
                    }
                }
                Poll::Ready(report) => {
                    if let Some(job) = self.job.take() {
                        self.finish_sync(&job, report);
                    }
                }
            }
        }

        /// \brief Move the alarms with a synced schedule, reload what changed and redraw; a manual sync reports
        ///        the result in a toast.
        fn finish_sync(&mut self, job: &SyncJob, mut report: SyncReport) {
            let plan = job.plan;
            let m = &mut self.model;
            m.status.syncing = false;
            m.status.schedule_at = cache::schedule_at();
            if plan.schedule {
                if let Some(sched) = cache::load_schedule() {
                    m.set_schedule(sched);
                }
            }
            if matches!(report.schedule, Some(Ok(_))) && time::is_time_set() && self.loaded.alarms {
                let mut book = core::mem::take(&mut m.alarms);
                if let Some(sched) = m.schedule() {
                    let adjusted = sync::adjust_alarms(
                        &mut book,
                        sched,
                        time::unix_time(),
                        (&SdkTr, time::timezone_offset()),
                        &mut report,
                    );
                    report.schedule_warning = report.schedule_warning.or(adjusted.err());
                }
                m.alarms = book;
            }
            let s = summarize(&report);
            m.status.last_error = s.error;
            let stored = match s.error {
                None => erase(NVS_AUTO_FAIL_AT),
                Some(_) if !job.manual => nvs::set_u32(
                    NVS_AUTO_FAIL_AT,
                    u32::try_from(time::unix_time()).unwrap_or(0),
                ),
                Some(_) => Ok(()),
            };
            if let Err(e) = stored {
                warn(NVS_AUTO_FAIL_AT, e);
            }
            if s.schedule_updated {
                self.sync_alarms = Some((report.alarms_moved, report.alarms_removed));
            }
            if s.info_updated {
                m.info = cache::load_info();
                m.info_at = m.info.as_ref().map(|i| i.fetched_at);
            }
            if plan.schedule || s.info_updated {
                let (top, detail) = rebuild(&self.top, job.detail_key, &self.cx());
                self.top = top;
                self.detail = detail;
                if let Some(i) = self.detail.as_ref().map(|d| d.event) {
                    self.load_bucket(i);
                }
            }
            self.draw(false);
            let result = job.manual.then(|| {
                s.error
                    .map_or_else(|| tr(key::SYNC_DONE), |e| sync_error_text(&SdkTr, e))
            });
            let alarms = sync_alarms_toast(&SdkTr, report.alarms_moved, report.alarms_removed);
            if let Some(text) = combine_toasts(&SdkTr, [result, alarms]) {
                toast(&text);
            }
        }

        /// \brief Handle a canvas key; returns whether the plugin is to be left.
        fn on_key(&mut self, code: u32) -> bool {
            let Some(k) = key_of(code) else {
                return false;
            };
            let mut screen = self.current();
            let action = views::key(&mut screen, &self.cx(), k);
            match screen {
                Screen::Detail(d) => self.detail = Some(d),
                s => self.top = s,
            }
            match action {
                Action::None => return false,
                Action::Exit => return true,
                Action::Redraw => {}
                Action::OpenDetail(i) => {
                    self.load_bucket(i);
                    self.detail = Some(DetailState {
                        event: i,
                        scroll: 0,
                    });
                }
                Action::Back => self.detail = None,
                Action::Menu => {
                    self.open_menu();
                    return false;
                }
                Action::ToggleFav(key) => self.toggle_fav(key),
                Action::AlarmDialog(i) => {
                    self.open_alarm_dialog(i);
                    return false;
                }
                Action::Sync => {
                    self.manual_sync();
                    return false;
                }
                Action::Help(t) => {
                    let (title, body) = views::help(&SdkTr, t);
                    log::if_err(TAG, ui::push_info(title, body));
                    return false;
                }
            }
            self.draw(false);
            false
        }

        fn toggle_fav(&mut self, key: u64) {
            if !self.loaded.favs {
                toast(&tr(key::ERR_LOAD));
                return;
            }
            let had = self.model.favs.contains(key);
            if self.model.favs.toggle(key) == had {
                toast(&tr(key::FAV_FULL));
                return;
            }
            if !save_blob(NVS_FAVS, &self.model.favs.to_blob()) {
                self.model.favs.toggle(key);
            }
        }

        /// \brief Add `key` to the loaded favorites and store them; unloaded or full favorites stay unchanged.
        fn add_fav(&mut self, key: u64) {
            if self.loaded.favs
                && self.model.favs.insert(key)
                && !save_blob(NVS_FAVS, &self.model.favs.to_blob())
            {
                self.model.favs.toggle(key);
            }
        }

        fn open_alarm_dialog(&mut self, i: usize) {
            if !self.loaded.alarms {
                toast(&tr(key::ERR_LOAD));
                return;
            }
            let Some(e) = self.model.schedule().and_then(|s| s.events.get(i)) else {
                return;
            };
            let has_alarm = self.model.alarms.get(e.key).is_some();
            let mut list = ui::ListBuilder::new(&e.title).on_select(ACT_ALARM);
            for c in alarm_choices(last_travel(), has_alarm) {
                list = list.item(c.label(&SdkTr), c.id(), ui::UI_ICON_NONE);
            }
            log::if_err(TAG, list.push());
            self.pending = Pending::Alarm(i);
        }

        fn on_alarm_choice(&mut self, id: u32) {
            log::if_err(TAG, ui::pop());
            let Pending::Alarm(i) = self.pending else {
                return;
            };
            match AlarmChoice::from_id(id) {
                Some(AlarmChoice::Travel(n)) => self.set_alarm(i, n),
                Some(AlarmChoice::Custom) => log::if_err(
                    TAG,
                    ui::push_t9_input(
                        &tr(key::ALARM_CUSTOM_TITLE),
                        Some(&last_travel().to_string()),
                        TRAVEL_INPUT_DIGITS,
                        ACT_ALARM_CUSTOM,
                    ),
                ),
                Some(AlarmChoice::Remove) => self.remove_alarm(i),
                None => {}
            }
        }

        fn on_custom_travel(&mut self) {
            let Pending::Alarm(i) = self.pending else {
                return;
            };
            let text = input_text(usize::from(TRAVEL_INPUT_DIGITS));
            match parse_travel(&text) {
                Some(n) => self.set_alarm(i, n),
                None => toast(&fill(
                    &tr(key::TRAVEL_INVALID),
                    &[("max", &TRAVEL_MAX_MIN.to_string())],
                )),
            }
        }

        /// \brief Run `f` on the alarm book and the schedule, then store the book.
        fn edit_alarms(
            &mut self,
            f: impl FnOnce(&mut AlarmBook, &crate::schedule::model::Schedule) -> Result<(), AlarmError>,
        ) -> Option<Result<(), AlarmError>> {
            let mut book = core::mem::take(&mut self.model.alarms);
            let r = self.model.schedule().map(|s| f(&mut book, s));
            self.model.alarms = book;
            r.as_ref()?;
            let stored = match nvs::set_blob(NVS_ALARMS, &self.model.alarms.to_blob()) {
                Ok(()) => Ok(()),
                Err(e) => {
                    warn(NVS_ALARMS, e);
                    Err(AlarmError::Save)
                }
            };
            r.map(|r| r.and(stored))
        }

        fn set_alarm(&mut self, i: usize, travel: u16) {
            let offset = time::timezone_offset();
            let r =
                self.edit_alarms(|book, s| alarms_host::set(book, s, i, travel, &SdkTr, offset));
            match r {
                Some(Ok(())) => {
                    if let Err(e) = nvs::set_u32(NVS_TRAVEL, u32::from(travel)) {
                        warn(NVS_TRAVEL, e);
                    }
                    let alarm = self
                        .model
                        .schedule()
                        .and_then(|s| s.events.get(i))
                        .and_then(|e| self.model.alarms.get(e.key))
                        .copied();
                    if let Some(a) = alarm {
                        self.add_fav(a.key);
                        let at = fmt_day_time(&SdkTr, &to_local(a.ring, offset));
                        toast(&fill(&tr(key::ALARM_SET), &[("time", &at)]));
                    }
                    self.draw(false);
                }
                Some(Err(e)) => toast(&tr(e.text_key())),
                None => {}
            }
        }

        fn remove_alarm(&mut self, i: usize) {
            let r = self.edit_alarms(|book, s| match s.events.get(i) {
                Some(e) => alarms_host::clear(book, e.key),
                None => Ok(()),
            });
            match r {
                Some(Ok(())) => {
                    toast(&tr(key::ALARM_REMOVED));
                    self.draw(false);
                }
                Some(Err(e)) => toast(&tr(e.text_key())),
                None => {}
            }
        }

        fn open_menu(&self) {
            let mut menu = ui::ContextMenuBuilder::new(&tr(key::MENU_TITLE)).on_select(ACT_MENU);
            for item in MenuItem::ALL {
                let label = tr(item.label_key(self.model.official_only));
                menu = menu.item(label, item.id(), ui::UI_ICON_NONE);
            }
            log::if_err(TAG, menu.push());
        }

        fn on_menu(&mut self, id: u32) {
            match MenuItem::from_id(id) {
                Some(MenuItem::Help) => {
                    let mut list = ui::ListBuilder::new(tr(MenuItem::Help.label_key(false)))
                        .on_select(ACT_HELP);
                    for (n, t) in HELP_TOPICS.iter().enumerate() {
                        list = list.item(views::help(&SdkTr, *t).0, n as u32, ui::UI_ICON_INFO);
                    }
                    log::if_err(TAG, list.push());
                }
                Some(MenuItem::Sync) => self.manual_sync(),
                Some(MenuItem::Filter) => self.toggle_filter(),
                Some(MenuItem::Share) => self.share(),
                Some(MenuItem::Friends) => self.friends_list(false),
                Some(MenuItem::Sources) => {
                    let mut list = ui::ListBuilder::new(tr(MenuItem::Sources.label_key(false)))
                        .on_select(ACT_SOURCES);
                    for (n, s) in Source::ALL.iter().enumerate() {
                        list = list.item(tr(s.label_key()), n as u32, ui::UI_ICON_NONE);
                    }
                    log::if_err(
                        TAG,
                        list.push()
                            .and_then(|()| ui::set_footer(tr(key::SOURCES_FOOTER))),
                    );
                }
                Some(MenuItem::InfoSettings) => self.settings_list(false),
                Some(MenuItem::Status) => log::if_err(
                    TAG,
                    ui::push_info(
                        tr(key::STATUS_TITLE),
                        status_text(
                            &SdkTr,
                            &self.model,
                            time::timezone_offset(),
                            cache::bytes(),
                            self.sync_alarms,
                        ),
                    ),
                ),
                None => {}
            }
        }

        fn toggle_filter(&mut self) {
            self.model.official_only = !self.model.official_only;
            if let Err(e) = nvs::set_u32(NVS_FILTER, u32::from(self.model.official_only)) {
                warn(NVS_FILTER, e);
            }
            self.top = views::rebuild(&self.top, &self.cx());
            self.draw(false);
        }

        fn share(&mut self) {
            if self.model.schedule().is_none() {
                toast(&tr(key::NO_SCHEDULE));
                return;
            }
            match prefs::get_str(NVS_NICK).filter(|n| !n.is_empty()) {
                Some(nick) => self.send_favs(&nick),
                None => log::if_err(
                    TAG,
                    ui::push_t9_input(&tr(key::SHARE_NICK_TITLE), None, NICK_MAX as u16, ACT_NICK),
                ),
            }
        }

        fn on_nick(&mut self) {
            let text = input_text(NICK_MAX);
            let nick = truncate_utf8(text.trim(), NICK_MAX);
            if nick.is_empty() {
                return;
            }
            if let Err(e) = nvs::set_str(NVS_NICK, nick) {
                warn(NVS_NICK, e);
            }
            self.send_favs(nick);
        }

        fn send_favs(&self, nick: &str) {
            let Some(year) = congress_year(Some(&self.model)) else {
                toast(&tr(key::NO_SCHEDULE));
                return;
            };
            let payload = encode(&FavPayload {
                year,
                nick: String::from(nick),
                keys: share_keys(&self.model),
            });
            if let Err(e) = msg::send_interactive_with(MIME, &payload, msg::FLAG_PERSIST) {
                warn("share", e);
                toast(&tr(key::SHARE_FAILED));
            }
        }

        fn friends_list(&self, replace: bool) {
            let mut list =
                ui::ListBuilder::new(tr(MenuItem::Friends.label_key(false))).on_select(ACT_FRIENDS);
            let offset = time::timezone_offset();
            for (n, f) in self.model.friends.friends.iter().enumerate() {
                list = list.item(friend_label(&SdkTr, f, offset), n as u32, ui::UI_ICON_NONE);
            }
            let shown = if replace { list.replace() } else { list.push() };
            log::if_err(
                TAG,
                shown.and_then(|()| ui::set_list_empty(tr(key::FRIENDS_EMPTY))),
            );
        }

        fn on_friend(&mut self, id: u32) {
            let i = id as usize;
            let Some(f) = self.model.friends.friends.get(i) else {
                return;
            };
            self.pending = Pending::Friend(i);
            log::if_err(
                TAG,
                ui::push_confirm(
                    fill(&tr(key::FRIEND_REMOVE), &[("nick", &f.nick)]),
                    ui::UI_ICON_ALERT,
                    ACT_FRIEND_REMOVE,
                ),
            );
        }

        fn remove_friend(&mut self) {
            let Pending::Friend(i) = self.pending else {
                return;
            };
            let Some(nick) = self.model.friends.friends.get(i).map(|f| f.nick.clone()) else {
                return;
            };
            let Some(mut friends) = load_friends() else {
                toast(&tr(key::ERR_LOAD));
                return;
            };
            friends.remove(&nick);
            if !save_blob(book::NVS_KEY, &friends.to_blob()) {
                return;
            }
            self.model.friends = friends;
            self.loaded.friends = true;
            self.draw(false);
            self.friends_list(true);
        }

        fn source_value(src: Source) -> Option<String> {
            match src {
                Source::Public => Some(setting(NVS_SRC_PUB, DEFAULT_SRC_PUB)),
                Source::HubFav => rmem_text(RMEM_HUBFAV),
                Source::Extra => rmem_text(RMEM_EXTRA),
            }
        }

        fn on_source(&mut self, id: u32) {
            let Some(src) = by_id(&Source::ALL, id) else {
                return;
            };
            self.pending = Pending::Source(src);
            log::if_err(
                TAG,
                ui::push_t9_input(
                    &tr(src.label_key()),
                    Self::source_value(src).as_deref(),
                    TEXT_INPUT_MAX_CHARS,
                    ACT_SOURCE_INPUT,
                ),
            );
        }

        fn on_source_input(&mut self) {
            let Pending::Source(src) = self.pending else {
                return;
            };
            let text = input_text(usize::from(TEXT_INPUT_MAX_CHARS));
            let text = text.trim();
            let slot = match src {
                Source::Public => None,
                Source::HubFav => Some(RMEM_HUBFAV),
                Source::Extra => Some(RMEM_EXTRA),
            };
            let r = match (slot, text.is_empty()) {
                (None, true) => erase(NVS_SRC_PUB),
                (None, false) => nvs::set_str(NVS_SRC_PUB, text),
                (Some(name), true) => {
                    rmem::is_used(name)
                        .and_then(|used| if used { rmem::erase(name) } else { Ok(()) })
                }
                (Some(name), false) => rmem::write(name, text.as_bytes()),
            };
            if let Err(e) = r {
                warn(src.label_key(), e);
                toast(&tr(key::ERR_SAVE));
            }
        }

        fn settings_list(&self, replace: bool) {
            let mut list = ui::ListBuilder::new(tr(MenuItem::InfoSettings.label_key(false)))
                .on_select(ACT_SETTINGS);
            for (n, s) in InfoSetting::ALL.iter().enumerate() {
                let (key, default) = s.nvs();
                let label = fill(&tr(s.label_key()), &[("value", &setting(key, default))]);
                list = list.item(label, n as u32, ui::UI_ICON_NONE);
            }
            log::if_err(TAG, if replace { list.replace() } else { list.push() });
        }

        fn on_setting(&mut self, id: u32) {
            let Some(s) = by_id(&InfoSetting::ALL, id) else {
                return;
            };
            self.pending = Pending::Setting(s);
            let (key, default) = s.nvs();
            log::if_err(
                TAG,
                ui::push_t9_input(
                    &tr(s.title_key()),
                    Some(&setting(key, default)),
                    s.max_chars(),
                    ACT_SETTING_INPUT,
                ),
            );
        }

        fn on_setting_input(&mut self) {
            let Pending::Setting(s) = self.pending else {
                return;
            };
            let text = input_text(usize::from(s.max_chars()));
            let text = text.trim();
            let (key, _) = s.nvs();
            let r = if text.is_empty() {
                erase(key)
            } else {
                nvs::set_str(key, text)
            };
            if let Err(e) = r {
                warn(key, e);
                toast(&tr(key::ERR_SAVE));
            }
            self.settings_list(true);
        }

        /// \brief Dispatch a UI action; returns whether the plugin is to be left.
        fn on_action(&mut self, action: u32, data: u32) -> bool {
            let confirmed = data == CONFIRMED;
            match action {
                ACT_KEY => return self.on_key(data),
                ACT_MENU => self.on_menu(data),
                ACT_HELP => {
                    if let Some(t) = by_id(&HELP_TOPICS, data) {
                        let (title, body) = views::help(&SdkTr, t);
                        log::if_err(TAG, ui::push_info(title, body));
                    }
                }
                ACT_ALARM => self.on_alarm_choice(data),
                ACT_ALARM_CUSTOM if confirmed => self.on_custom_travel(),
                ACT_NICK if confirmed => self.on_nick(),
                ACT_FRIENDS => self.on_friend(data),
                ACT_FRIEND_REMOVE if confirmed => self.remove_friend(),
                ACT_SOURCES => self.on_source(data),
                ACT_SOURCE_INPUT if confirmed => self.on_source_input(),
                ACT_SETTINGS => self.on_setting(data),
                ACT_SETTING_INPUT if confirmed => self.on_setting_input(),
                _ => {}
            }
            false
        }
    }

    /// \brief Store received favorites in the friend book.
    fn on_message() {
        let r = match msg::consume(msg::PAYLOAD_MAX) {
            Ok(r) if r.mime == MIME => r,
            Ok(_) => {
                toast(&tr(MSG_INVALID));
                return;
            }
            Err(e) => {
                warn("msg", e);
                toast(&tr(MSG_INVALID));
                return;
            }
        };
        let Some(mut friends) = load_friends() else {
            toast(&tr(key::ERR_LOAD));
            return;
        };
        let year =
            with_app(|a| congress_year(Some(&a.model))).unwrap_or_else(|| congress_year(None));
        match receive(&mut friends, &r.data, year, now().unwrap_or(0)) {
            Ok(nick) => {
                if !save_blob(book::NVS_KEY, &friends.to_blob()) {
                    return;
                }
                toast(&fill(&tr(key::FRIENDS_FROM), &[("nick", &nick)]));
                with_app(|a| {
                    a.model.friends = friends;
                    a.loaded.friends = true;
                    a.draw(false);
                });
            }
            Err(k) => toast(&tr(k)),
        }
    }

    /// \brief Lifecycle hook fired once when the plugin is loaded.
    #[no_mangle]
    pub extern "C" fn plugin_init() -> i32 {
        if let Err(e) = msg::register_handler(MIME, ACT_MSG) {
            warn("register_handler", e);
        }
        0
    }

    /// \brief Lifecycle hook fired once when the plugin is unloaded.
    #[no_mangle]
    pub extern "C" fn plugin_deinit() -> i32 {
        0
    }

    /// \brief Open: show the cached data, then start the automatic sync when it is due.
    #[no_mangle]
    pub extern "C" fn plugin_on_enter() -> i32 {
        let mut app = App::load();
        if let Err(e) = canvas::push(NO_TITLE, ACT_KEY, NO_WIDGET_ACTION) {
            warn("canvas", e);
            return e.code();
        }
        log::if_err(TAG, ui::set_view_lifecycle(ACT_HIDE, ACT_SHOW));
        SHOWN.set(true);
        app.draw(true);
        if let Ok(mut slot) = APP.try_borrow_mut() {
            *slot = Some(app);
        }
        with_app(App::auto_sync);
        0
    }

    /// \brief Lifecycle hook fired when the user leaves the plugin view.
    #[no_mangle]
    pub extern "C" fn plugin_on_exit() -> i32 {
        SHOWN.set(false);
        if let Ok(mut slot) = APP.try_borrow_mut() {
            *slot = None;
        }
        0
    }

    /// \brief Run the next step of a running sync; redraw when the clock shows another minute while the canvas is
    ///        on screen.
    #[no_mangle]
    pub extern "C" fn plugin_on_tick(_uptime_ms: u64) -> i32 {
        with_app(App::step_sync);
        if SHOWN.get() {
            with_app(|a| {
                if a.ticker.due(time::unix_time(), time::is_time_set()) {
                    a.draw(false);
                }
            });
        }
        0
    }

    #[no_mangle]
    pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
        match action_id {
            ACT_HIDE => {
                SHOWN.set(false);
                with_app(|a| a.described = describe::Committed::new());
            }
            ACT_SHOW => {
                SHOWN.set(true);
                with_app(App::describe);
            }
            ACT_MSG => on_message(),
            _ => {
                if with_app(|a| a.on_action(action_id, user_data)) == Some(true) {
                    log::if_err(TAG, ui::pop());
                }
            }
        }
        0
    }

    /// \brief Agent command; an open plugin reloads the favorites and alarms the command changed.
    #[no_mangle]
    pub extern "C" fn plugin_on_cmd(len: u32) -> i32 {
        let mut changed = false;
        let rc = cmd::handle(len, |c| {
            changed = !matches!(agent::parse(c), Ok(AgentCmd::List(_)) | Err(_));
            agent::send(agent::run(c, time::timezone_offset()))
        });
        if changed {
            with_app(|a| {
                a.load_mine();
                a.draw(false);
            });
        }
        rc
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::civil::local_to_utc;
    use crate::friends::book::FriendBook;
    use crate::friends::payload::{encode, FavPayload};
    use crate::i18n::{MapTr, Tr};
    use crate::mine::alarms::AlarmError;
    use crate::model::Model;
    use crate::schedule::ical::IcalEvent;
    use crate::schedule::model::{ScheduleBuilder, F_HUB_FAV};
    use crate::sync::{SyncError, SyncPlan, SyncReport};
    use crate::views::fixture::ManifestTr;
    use crate::views::{Cx, DayState, DetailState, Key, Screen, StartState};
    use alloc::string::{String, ToString};
    use alloc::vec;
    use alloc::vec::Vec;
    use core::cell::RefCell;

    const OFF: i32 = 3600;
    const STALE: SyncPlan = SyncPlan {
        schedule: true,
        info: false,
    };
    const FRESH: SyncPlan = SyncPlan {
        schedule: false,
        info: false,
    };

    fn ev(uid: &str, day: u8, hour: u8) -> IcalEvent {
        let start = local_to_utc(2026, 12, day, hour, 0, OFF);
        IcalEvent {
            uid: uid.into(),
            summary: uid.into(),
            start,
            end: start + 1800,
            location: "Fork".into(),
            categories: vec!["official".into()],
            description: String::new(),
        }
    }

    fn model(uids: &[&str]) -> Model {
        let mut b = ScheduleBuilder::new(2026);
        for (n, u) in uids.iter().enumerate() {
            b.add(ev(u, 28, 10 + n as u8), 0);
        }
        let mut m = Model::default();
        m.set_schedule(b.finish(1).0);
        m
    }

    static TR: MapTr = MapTr(&[]);

    fn cx(m: &Model) -> Cx<'_> {
        Cx {
            data: m,
            now: None,
            offset_s: OFF,
            battery: None,
            tr: &TR,
        }
    }

    #[test]
    fn keys_map_to_view_keys() {
        assert_eq!(key_of(u32::from(b'0')), Some(Key::Digit(0)));
        assert_eq!(key_of(u32::from(b'9')), Some(Key::Digit(9)));
        assert_eq!(key_of(u32::from(b'Y')), Some(Key::Yes));
        assert_eq!(key_of(u32::from(b'N')), Some(Key::No));
        assert_eq!(key_of(u32::from(b'*')), None);
        assert_eq!(key_of(0x1_0030), None);
    }

    #[test]
    fn ticker_fires_once_per_minute() {
        let mut t = MinuteTicker::default();
        assert!(t.due(600, true));
        assert!(!t.due(659, true));
        assert!(t.due(660, true));
        assert!(t.due(0, false));
        assert!(!t.due(0, false));
        assert!(t.due(661, true));
        t.reset(720, true);
        assert!(!t.due(779, true));
    }

    #[test]
    fn auto_sync_gating() {
        let now = 100_000;
        let retry = AUTO_SYNC_RETRY_S as i64;
        assert!(auto_sync_due(STALE, Some(now), None));
        assert!(!auto_sync_due(FRESH, Some(now), None));
        assert!(!auto_sync_due(STALE, Some(now), Some(now - retry + 1)));
        assert!(auto_sync_due(STALE, Some(now), Some(now - retry)));
        assert!(auto_sync_due(STALE, Some(now), Some(0)));
        assert!(auto_sync_due(STALE, Some(now), Some(now + 60)));
        assert!(auto_sync_due(STALE, None, None));
        assert!(!auto_sync_due(STALE, None, Some(0)));
    }

    #[test]
    fn sync_summary() {
        let ok = SyncReport {
            schedule: Some(Ok(true)),
            info: Some(Ok(())),
            ..Default::default()
        };
        assert_eq!(
            summarize(&ok),
            SyncSummary {
                error: None,
                schedule_updated: true,
                info_updated: true
            }
        );
        let failed = SyncReport {
            schedule: Some(Err(SyncError::Http(503))),
            info: Some(Err(SyncError::Network)),
            ..Default::default()
        };
        let s = summarize(&failed);
        assert_eq!(s.error, Some(SyncError::Http(503)));
        assert!(!s.schedule_updated && !s.info_updated);
        let unchanged = SyncReport {
            schedule: Some(Ok(false)),
            info: Some(Err(SyncError::Storage)),
            ..Default::default()
        };
        let s = summarize(&unchanged);
        assert_eq!(s.error, Some(SyncError::Storage));
        assert!(!s.schedule_updated);
        assert_eq!(summarize(&SyncReport::default()).error, None);
    }

    #[test]
    fn schedule_warning_is_the_error_unless_another_is_set() {
        let warned = SyncReport {
            schedule: Some(Ok(true)),
            schedule_warning: Some(SyncError::Storage),
            ..Default::default()
        };
        let s = summarize(&warned);
        assert_eq!(s.error, Some(SyncError::Storage));
        assert!(s.schedule_updated);
        let failed = SyncReport {
            info: Some(Err(SyncError::Network)),
            ..warned
        };
        assert_eq!(summarize(&failed).error, Some(SyncError::Network));
    }

    #[test]
    fn detail_follows_its_event_through_a_schedule_swap() {
        let old = model(&["a", "b", "c"]);
        let detail = DetailState {
            event: 2,
            scroll: 3,
        };
        let key = detail_key(Some(&detail), &old);
        assert!(key.is_some());
        let new = model(&["x", "c"]);
        let top = Screen::Start(StartState { sel: 2 });
        let (t, d) = rebuild(&top, key, &cx(&new));
        assert_eq!(t, top);
        assert_eq!(
            d,
            Some(DetailState {
                event: new
                    .schedule()
                    .unwrap()
                    .events
                    .iter()
                    .position(|e| e.title == "c")
                    .unwrap(),
                scroll: 0
            })
        );
        let gone = model(&["x"]);
        let day = Screen::Day(DayState {
            day: 3,
            list: vec![7],
            sel: 2,
        });
        let (t, d) = rebuild(&day, key, &cx(&gone));
        assert_eq!(d, None);
        match t {
            Screen::Day(st) => assert_eq!((st.day, st.list.len(), st.sel), (0, 1, 0)),
            _ => panic!(),
        }
        assert_eq!(detail_key(None, &old), None);
        let far = DetailState {
            event: 99,
            scroll: 0,
        };
        assert_eq!(detail_key(Some(&far), &old), None);
    }

    #[test]
    fn menu_ids_roundtrip_and_labels() {
        for item in MenuItem::ALL {
            assert_eq!(MenuItem::from_id(item.id()), Some(item));
        }
        assert_eq!(MenuItem::from_id(999), None);
        assert_eq!(MenuItem::Sync.label_key(false), "menu_sync");
        assert_ne!(
            MenuItem::Filter.label_key(false),
            MenuItem::Filter.label_key(true)
        );
    }

    #[test]
    fn menu_sync_label_matches_the_sync_hint() {
        for lang in ["en", "de"] {
            let tr = ManifestTr::new(lang);
            let label = tr.tr(MenuItem::Sync.label_key(false));
            assert!(tr.tr("hint_sync").contains(&label), "{lang}: {label}");
        }
    }

    #[test]
    fn alarm_choices_put_the_last_travel_time_first() {
        use AlarmChoice::*;
        assert_eq!(
            alarm_choices(10, false),
            vec![
                Travel(10),
                Travel(0),
                Travel(5),
                Travel(15),
                Travel(20),
                Travel(30),
                Custom
            ]
        );
        let c = alarm_choices(25, true);
        assert_eq!(c[0], Travel(25));
        assert_eq!(c.len(), 9);
        assert_eq!(c[7..], [Custom, Remove]);
        for choice in c {
            assert_eq!(AlarmChoice::from_id(choice.id()), Some(choice));
        }
        assert_eq!(AlarmChoice::from_id(10_000), None);
    }

    #[test]
    fn travel_input() {
        assert_eq!(parse_travel("0"), Some(0));
        assert_eq!(parse_travel(" 45 "), Some(45));
        assert_eq!(parse_travel("120"), Some(120));
        assert_eq!(parse_travel("121"), None);
        assert_eq!(parse_travel("-1"), None);
        assert_eq!(parse_travel("ab"), None);
        assert_eq!(parse_travel(""), None);
    }

    #[test]
    fn shared_keys_are_favorites_and_hub_favorites() {
        let mut b = ScheduleBuilder::new(2026);
        b.add(ev("hub", 28, 10), F_HUB_FAV);
        b.add(ev("plain", 28, 11), 0);
        let mut m = Model::default();
        m.set_schedule(b.finish(1).0);
        let hub = m
            .schedule()
            .unwrap()
            .events
            .iter()
            .find(|e| e.title == "hub")
            .unwrap()
            .key;
        m.favs.toggle(7);
        m.favs.toggle(hub);
        let mut want = vec![7, hub];
        want.sort_unstable();
        assert_eq!(share_keys(&m), want);
    }

    fn payload(year: i32, nick: &str) -> Vec<u8> {
        encode(&FavPayload {
            year,
            nick: nick.into(),
            keys: vec![1, 2],
        })
    }

    #[test]
    fn received_favorites() {
        let mut book = FriendBook::default();
        assert_eq!(
            receive(&mut book, &payload(2026, "anna"), Some(2026), 5),
            Ok(String::from("anna"))
        );
        assert_eq!(book.friends[0].received_at, 5);
        assert_eq!(book.count_for(2), 1);
        assert_eq!(
            receive(&mut book, &payload(2025, "bo"), Some(2026), 5),
            Err("msg_wrong_congress")
        );
        assert_eq!(
            receive(&mut book, &payload(2026, "bo"), None, 5),
            Err("msg_wrong_congress")
        );
        assert_eq!(
            receive(&mut book, b"junk", Some(2026), 5),
            Err("msg_invalid")
        );
        for i in 0..crate::consts::FRIENDS_MAX {
            let _ = receive(&mut book, &payload(2026, &i.to_string()), Some(2026), 5);
        }
        assert_eq!(
            receive(&mut book, &payload(2026, "late"), Some(2026), 5),
            Err("msg_friends_full")
        );
    }

    #[test]
    fn friend_book_blob() {
        assert_eq!(friend_book(&[]), Some(FriendBook::default()));
        assert_eq!(friend_book(b"garbage"), None);
        let mut b = FriendBook::default();
        receive(&mut b, &payload(2026, "anna"), Some(2026), 5).unwrap();
        assert_eq!(friend_book(&b.to_blob()), Some(b));
    }

    #[test]
    fn friend_label_names_nick_and_time() {
        let tr = ManifestTr::new("en");
        let mut b = FriendBook::default();
        let at = local_to_utc(2026, 12, 28, 9, 5, OFF);
        receive(&mut b, &payload(2026, "anna"), Some(2026), at).unwrap();
        let label = friend_label(&tr, &b.friends[0], OFF);
        assert!(label.contains("anna") && label.contains("09:05"), "{label}");
    }

    #[test]
    fn friend_without_receive_time_is_listed_without_date() {
        let tr = ManifestTr::new("en");
        let mut b = FriendBook::default();
        receive(&mut b, &payload(2026, "anna"), Some(2026), 0).unwrap();
        assert_eq!(b.friends[0].received_at, 0);
        assert_eq!(friend_label(&tr, &b.friends[0], OFF), "anna");
    }

    #[test]
    fn sync_toasts_are_combined() {
        let tr = ManifestTr::new("en");
        let done = Some(String::from("Sync done"));
        let moved = sync_alarms_toast(&tr, 1, 2);
        let both = combine_toasts(&tr, [done.clone(), moved.clone()]).unwrap();
        assert!(both.starts_with("Sync done"), "{both}");
        assert!(both.ends_with(moved.as_deref().unwrap()), "{both}");
        assert_eq!(combine_toasts(&tr, [done.clone(), None]), done);
        assert_eq!(combine_toasts(&tr, [None, moved.clone()]), moved);
        assert_eq!(combine_toasts(&tr, [None, None]), None);
    }

    #[test]
    fn error_texts() {
        let tr = ManifestTr::new("en");
        assert_eq!(sync_error_text(&tr, SyncError::Http(503)), "HTTP 503");
        let texts: Vec<String> = [
            SyncError::Network,
            SyncError::Incomplete,
            SyncError::NoYear,
            SyncError::Storage,
        ]
        .into_iter()
        .map(|e| sync_error_text(&tr, e))
        .collect();
        for (i, t) in texts.iter().enumerate() {
            assert!(!t.is_empty() && !t.contains('_'), "{t}");
            assert!(!texts[..i].contains(t), "{t} is not distinct");
        }
    }

    #[test]
    fn sync_alarm_toast_reports_moved_and_removed() {
        let tr = ManifestTr::new("en");
        assert_eq!(sync_alarms_toast(&tr, 0, 0), None);
        let text = sync_alarms_toast(&tr, 2, 3).unwrap();
        assert!(text.contains('2') && text.contains('3'), "{text}");
        assert!(sync_alarms_toast(&tr, 0, 1).is_some());
        assert!(sync_alarms_toast(&tr, 1, 0).is_some());
    }

    #[test]
    fn status_lists_sync_state() {
        let tr = ManifestTr::new("en");
        let mut m = model(&["a", "b"]);
        m.status.schedule_at = Some(local_to_utc(2026, 12, 28, 9, 5, OFF));
        m.status.last_error = Some(SyncError::Network);
        let text = status_text(&tr, &m, OFF, 2049, Some((1, 2)));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 6, "{text}");
        assert!(lines[0].contains("09:05"), "{text}");
        assert!(lines[1].contains('2'), "{text}");
        assert!(lines[2].contains('3'), "{text}");
        assert!(lines[4].contains(&sync_error_text(&tr, SyncError::Network)));
        let empty = status_text(&tr, &Model::default(), OFF, 0, None);
        assert_eq!(empty.lines().count(), 5);
        assert!(empty
            .lines()
            .next()
            .unwrap()
            .contains(&tr.tr("status_never")));
    }

    /// \brief Records every key it is asked for.
    struct RecordingTr(RefCell<Vec<String>>);

    impl Tr for RecordingTr {
        fn tr(&self, key: &str) -> String {
            self.0.borrow_mut().push(key.to_string());
            String::new()
        }
    }

    #[test]
    fn every_app_i18n_key_exists_in_en_and_de() {
        let rec = RecordingTr(RefCell::new(Vec::new()));
        let mut m = model(&["a"]);
        m.status.schedule_at = Some(0);
        m.status.last_error = Some(SyncError::Http(1));
        status_text(&rec, &m, OFF, 0, Some((0, 0)));
        status_text(&rec, &Model::default(), OFF, 0, None);
        for e in [
            SyncError::Network,
            SyncError::Incomplete,
            SyncError::NoYear,
            SyncError::Storage,
        ] {
            sync_error_text(&rec, e);
        }
        sync_alarms_toast(&rec, 1, 1);
        combine_toasts(&rec, [Some(String::new()), Some(String::new())]);
        for c in alarm_choices(5, true) {
            c.label(&rec);
        }
        let mut b = FriendBook::default();
        receive(&mut b, &payload(2026, "anna"), Some(2026), 0).unwrap();
        friend_label(&rec, &b.friends[0], OFF);
        let mut keys = rec.0.into_inner();
        for item in MenuItem::ALL {
            keys.push(item.label_key(false).into());
            keys.push(item.label_key(true).into());
        }
        for s in Source::ALL {
            keys.push(s.label_key().into());
        }
        for s in InfoSetting::ALL {
            keys.push(s.label_key().into());
            keys.push(s.title_key().into());
        }
        for e in [
            AlarmError::ClockUnset,
            AlarmError::Full,
            AlarmError::TooLate,
            AlarmError::Save,
            AlarmError::Host(0),
        ] {
            keys.push(e.text_key().into());
        }
        keys.extend(["msg_wrong_congress", "msg_friends_full", "msg_invalid"].map(String::from));
        keys.extend(key::ALL.iter().map(|k| String::from(*k)));
        for lang in ["en", "de"] {
            let tr = ManifestTr::new(lang);
            for k in &keys {
                assert!(
                    tr.entries().iter().any(|(e, _)| e == k),
                    "missing {lang} key {k}"
                );
            }
        }
    }
}
