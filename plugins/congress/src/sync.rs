//! \file
//! \brief Network sync of schedule and info: pure orchestration over a `Source`, plus the host entry point.

use crate::consts::{
    DESC_MAX, EVENTS_MAX, FORECAST_SPAN_S, INFO_MAX_AGE_S, JSON_BODY_MAX, MASTO_ID_MAX, POSTS_MAX,
    SCHEDULE_MAX_AGE_S,
};
use crate::core::civil::{civil_from_days, SECS_PER_DAY, SECS_PER_HOUR, SECS_PER_MIN};
use crate::core::hash::{fnv1a64, FNV_SEED};
use crate::info::posts::{parse_statuses, split_account, Post};
use crate::info::weather::{merge_forecast, parse_current, Weather};
use crate::info::InfoCache;
use crate::net::{Source, ERR_INCOMPLETE};
use crate::schedule::ical::{IcalEvent, IcalParser};
use crate::schedule::model::{event_key, Schedule, ScheduleBuilder, F_PERSONAL};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::Error;

const HTTP_REQUEST_TIMEOUT: u16 = 408;
const HTTP_TOO_MANY_REQUESTS: u16 = 429;
const ICAL_HEADERS: [(&str, &str); 1] = [("Accept", "text/calendar")];
const JSON_HEADERS: [(&str, &str); 1] = [("Accept", "application/json")];
const BRIGHTSKY: &str = "https://api.brightsky.dev";

/// \brief Why a sync step failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncError {
    /// The server answered with a non-2xx status.
    Http(u16),
    /// Connection failure, unusable response or invalid configuration.
    Network,
    /// The body ended before the announced length or before the end of the feed.
    Incomplete,
    /// No clock: the info sync needs it, the schedule sync without a remembered congress year.
    NoYear,
    /// Writing the cache failed.
    Storage,
}

/// \brief What a sync run has to refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncPlan {
    pub schedule: bool,
    pub info: bool,
}

/// \brief Refresh what is missing or older than its maximum age; a manual sync refreshes everything.
pub fn plan(
    now: Option<i64>,
    schedule_at: Option<i64>,
    info_at: Option<i64>,
    manual: bool,
) -> SyncPlan {
    let stale = |at: Option<i64>, max_age: u64| match (now, at) {
        (Some(now), Some(at)) => !(0..=max_age as i64).contains(&(now - at)),
        _ => true,
    };
    SyncPlan {
        schedule: manual || stale(schedule_at, SCHEDULE_MAX_AGE_S),
        info: manual || stale(info_at, INFO_MAX_AGE_S),
    }
}

/// \brief Stream `url` into `on_chunk`; only a 2xx body is delivered.
async fn stream(
    src: &mut impl Source,
    url: &str,
    headers: &[(&str, &str)],
    on_chunk: &mut dyn FnMut(&[u8]),
) -> Result<(), SyncError> {
    let status = src
        .stream(url, headers, &mut |c| {
            on_chunk(c);
            Ok(())
        })
        .await;
    match status {
        Ok(status) if (200..300).contains(&status) => Ok(()),
        Ok(status) => Err(SyncError::Http(status)),
        Err(Error::Other(ERR_INCOMPLETE)) => Err(SyncError::Incomplete),
        Err(_) => Err(SyncError::Network),
    }
}

/// \brief Everything `run_schedule` needs besides the source.
#[derive(Debug, Clone)]
pub struct ScheduleInput {
    pub year: i32,
    pub public_url: String,
    pub hub_fav_url: Option<String>,
    pub extra_url: Option<String>,
    pub prev_hash: u64,
}

/// \brief Result of a schedule sync.
#[derive(Debug)]
pub enum ScheduleOutcome {
    Unchanged,
    Updated(Schedule, Vec<Vec<u8>>),
    Failed(SyncError),
}

/// \brief Parse the feed at `url` into `on_event`; the URL and the raw body bytes go into `hash`.
async fn read_feed(
    src: &mut impl Source,
    url: &str,
    offset_s: i32,
    hash: &mut u64,
    on_event: &mut dyn FnMut(IcalEvent),
) -> Result<(), SyncError> {
    *hash = fnv1a64(*hash, url.as_bytes());
    let mut parser = IcalParser::new(DESC_MAX, offset_s);
    stream(src, url, &ICAL_HEADERS, &mut |c| {
        *hash = fnv1a64(*hash, c);
        parser.feed(c, &mut *on_event);
    })
    .await?;
    parser.finish(on_event);
    if parser.complete() {
        Ok(())
    } else if parser.calendar_seen() {
        Err(SyncError::Incomplete)
    } else {
        Err(SyncError::Network)
    }
}

/// \brief Statuses that signal a passing condition instead of a feed that is gone.
fn transient_status(status: u16) -> bool {
    status >= 500 || matches!(status, HTTP_REQUEST_TIMEOUT | HTTP_TOO_MANY_REQUESTS)
}

/// \brief Read an optional feed into `on_event`. A feed without URL, or one gone (4xx) or failing while there is no
/// cache yet, is skipped and hashes as an empty body; any other failure aborts the sync. With `strict` and a cache,
/// a 4xx aborts as well.
/// \return `Ok(true)` when the feed was read, `Ok(false)` when it is skipped: the caller then drops what
///         `on_event` received.
async fn read_optional(
    src: &mut impl Source,
    url: Option<&str>,
    offset_s: i32,
    hash: &mut u64,
    (has_cache, strict): (bool, bool),
    on_event: &mut dyn FnMut(IcalEvent),
) -> Result<bool, SyncError> {
    let Some(url) = url else {
        return Ok(false);
    };
    let start = *hash;
    match read_feed(src, url, offset_s, hash, on_event).await {
        Ok(()) => Ok(true),
        Err(SyncError::Http(status)) if !transient_status(status) && !(strict && has_cache) => {
            *hash = fnv1a64(start, url.as_bytes());
            Ok(false)
        }
        Err(e) if has_cache => Err(e),
        Err(_) => {
            *hash = fnv1a64(start, url.as_bytes());
            Ok(false)
        }
    }
}

/// \brief Fetch the public feed, the hub favorites feed and the extra feed and build the schedule.
///
/// Every feed is parsed while it streams. `Unchanged` when the hash over year, offset and all three
/// feeds (each prefixed by its URL) equals `prev_hash`. At most `EVENTS_MAX` hub favorites are kept. A skipped
/// extra feed whose events already displaced public events fails the sync with `Incomplete`.
pub async fn run_schedule(
    src: &mut impl Source,
    input: &ScheduleInput,
    offset_s: i32,
) -> ScheduleOutcome {
    let mut hash = fnv1a64(FNV_SEED, &input.year.to_le_bytes());
    hash = fnv1a64(hash, &offset_s.to_le_bytes());
    let mut builder = ScheduleBuilder::new(input.year);
    let mut count = 0usize;
    let public = read_feed(src, &input.public_url, offset_s, &mut hash, &mut |e| {
        count += 1;
        builder.add(e, 0);
    })
    .await;
    if let Err(e) = public {
        return ScheduleOutcome::Failed(e);
    }
    if count == 0 {
        return ScheduleOutcome::Failed(SyncError::Network);
    }
    let has_cache = input.prev_hash != 0;
    let mut fav_keys = Vec::new();
    let favs = input.hub_fav_url.as_deref();
    match read_optional(
        src,
        favs,
        offset_s,
        &mut hash,
        (has_cache, false),
        &mut |e| {
            if fav_keys.len() < EVENTS_MAX {
                fav_keys.push(event_key(&e.uid, &e.summary, e.start));
            }
        },
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => fav_keys.clear(),
        Err(e) => return ScheduleOutcome::Failed(e),
    }
    let extra = input.extra_url.as_deref();
    let public_dropped = builder.dropped_public();
    match read_optional(
        src,
        extra,
        offset_s,
        &mut hash,
        (has_cache, true),
        &mut |e| builder.add(e, F_PERSONAL),
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => {
            builder.discard_personal();
            if builder.dropped_public() > public_dropped {
                return ScheduleOutcome::Failed(SyncError::Incomplete);
            }
        }
        Err(e) => return ScheduleOutcome::Failed(e),
    }
    if hash == input.prev_hash {
        return ScheduleOutcome::Unchanged;
    }
    builder.mark_hub_favorites(&fav_keys);
    let (schedule, buckets) = builder.finish(hash);
    ScheduleOutcome::Updated(schedule, buckets)
}

/// \brief Everything `run_info` needs besides the source.
#[derive(Debug, Clone)]
pub struct InfoInput {
    pub lat: String,
    pub lon: String,
    pub account: String,
    pub masto_id: Option<String>,
    pub now: i64,
}

/// \brief `YYYY-MM-DDTHH:MM:SSZ` for a Unix time.
fn iso_utc(t: i64) -> String {
    let (y, m, d) = civil_from_days(t.div_euclid(SECS_PER_DAY));
    let sod = t.rem_euclid(SECS_PER_DAY);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        sod / SECS_PER_HOUR,
        sod % SECS_PER_HOUR / SECS_PER_MIN,
        sod % SECS_PER_MIN
    )
}

/// \brief Non-empty text of letters, digits, `.`, `-` and `_`, safe inside a URL component.
fn plain(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn valid_masto_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MASTO_ID_MAX && id.bytes().all(|b| b.is_ascii_digit())
}

/// \brief Body of a 2xx response, cut at `JSON_BODY_MAX`.
async fn fetch_body(src: &mut impl Source, url: &str) -> Result<Vec<u8>, SyncError> {
    let mut body = Vec::new();
    stream(src, url, &JSON_HEADERS, &mut |c| {
        let room = JSON_BODY_MAX.saturating_sub(body.len());
        body.extend_from_slice(&c[..c.len().min(room)]);
    })
    .await?;
    Ok(body)
}

async fn fetch_weather(src: &mut impl Source, i: &InfoInput) -> Result<Weather, SyncError> {
    if !plain(&i.lat) || !plain(&i.lon) {
        return Err(SyncError::Network);
    }
    let pos = format!("lat={}&lon={}", i.lat, i.lon);
    let body = fetch_body(src, &format!("{BRIGHTSKY}/current_weather?{pos}")).await?;
    let mut weather = parse_current(&body).ok_or(SyncError::Network)?;
    let url = format!(
        "{BRIGHTSKY}/weather?{pos}&date={}&last_date={}",
        iso_utc(i.now),
        iso_utc(i.now + FORECAST_SPAN_S)
    );
    if let Ok(body) = fetch_body(src, &url).await {
        merge_forecast(&mut weather, &body);
    }
    Ok(weather)
}

#[derive(serde::Deserialize)]
struct Account {
    id: String,
}

fn parse_account_id(json: &[u8]) -> Option<String> {
    let id = serde_json::from_slice::<Account>(json).ok()?.id;
    valid_masto_id(&id).then_some(id)
}

/// \brief Latest posts; resolves `id` with an account lookup when it is unknown.
async fn fetch_posts(
    src: &mut impl Source,
    i: &InfoInput,
    id: &mut Option<String>,
) -> Result<Vec<Post>, SyncError> {
    let (user, host) = split_account(&i.account)
        .filter(|(u, h)| plain(u) && plain(h))
        .ok_or(SyncError::Network)?;
    if id.is_none() {
        let body = fetch_body(
            src,
            &format!("https://{host}/api/v1/accounts/lookup?acct={user}"),
        )
        .await?;
        *id = Some(parse_account_id(&body).ok_or(SyncError::Network)?);
    }
    let Some(account_id) = id.as_deref() else {
        return Err(SyncError::Network);
    };
    let url = format!(
        "https://{host}/api/v1/accounts/{account_id}/statuses?limit={POSTS_MAX}&exclude_replies=true&exclude_reblogs=true"
    );
    match fetch_body(src, &url).await {
        Ok(body) => Ok(parse_statuses(&body)),
        Err(e) => {
            if e == SyncError::Http(404) {
                *id = None;
            }
            Err(e)
        }
    }
}

/// \brief Fetch weather and posts; fails only when both fail, a failed section stays empty.
pub async fn run_info(src: &mut impl Source, input: &InfoInput) -> Result<InfoCache, SyncError> {
    let mut masto_id = input.masto_id.clone().filter(|id| valid_masto_id(id));
    let weather = fetch_weather(src, input).await;
    let posts = fetch_posts(src, input, &mut masto_id).await;
    if let (Err(e), Err(_)) = (&weather, &posts) {
        return Err(*e);
    }
    Ok(InfoCache {
        fetched_at: input.now,
        weather: weather.ok(),
        posts: posts.unwrap_or_default(),
        masto_id,
        account: input.account.clone(),
    })
}

/// \brief The cached account id, only when it was resolved for `account`.
pub fn usable_masto_id(
    prev: Option<&InfoCache>,
    resolved_for: Option<&str>,
    account: &str,
) -> Option<String> {
    prev.and_then(|p| p.masto_id.clone())
        .filter(|_| resolved_for == Some(account))
}

/// \brief Fill sections that failed to refresh from the previous cache; posts only when it belongs to the same account.
pub fn carry_over(info: &mut InfoCache, prev: &InfoCache, same_account: bool) {
    if info.weather.is_none() {
        info.weather = prev.weather.clone();
    }
    if info.posts.is_empty() && same_account {
        info.posts = prev.posts.clone();
    }
}

/// \brief Outcome of `sync_now` and `adjust_alarms`; a section is `None` when the plan did not ask for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// `Ok(true)` when the cached schedule was replaced.
    pub schedule: Option<Result<bool, SyncError>>,
    pub info: Option<Result<(), SyncError>>,
    pub alarms_moved: u16,
    pub alarms_removed: u16,
    /// Storage failure after the schedule itself was saved (timestamp or alarm book).
    pub schedule_warning: Option<SyncError>,
}

#[cfg(target_arch = "wasm32")]
mod host {
    use super::*;
    use crate::cache;
    use crate::consts::{
        DEFAULT_LAT, DEFAULT_LON, DEFAULT_MASTO, DEFAULT_SRC_PUB, NVS_ALARMS, NVS_LAT, NVS_LON,
        NVS_MASTO, NVS_MASTO_FOR, NVS_SRC_PUB, NVS_YEAR, RMEM_EXTRA, RMEM_HUBFAV,
    };
    use crate::core::congress::Congress;
    use crate::i18n::Tr;
    use crate::mine::alarms::{after_sync, AlarmBook};
    use crate::mine::alarms_host::apply;
    use crate::net::fetch::HttpSource;
    use crate::net::yield_now;
    use crate::prefs::{self, rmem_text, setting};
    use alloc::rc::Rc;
    use cdc_badge_plugin::{nvs, time, wifi};
    use core::cell::Cell;

    /// \brief Congress year from the clock, else the remembered one.
    fn congress_year() -> Result<i32, SyncError> {
        let Some(t) = time::local_time().ok().filter(|_| time::is_time_set()) else {
            return prefs::get_u32(NVS_YEAR)
                .and_then(|y| i32::try_from(y).ok())
                .ok_or(SyncError::NoYear);
        };
        let year = Congress::from_local_date(i32::from(t.year), t.month).year;
        let stored = u32::try_from(year).map_err(|_| SyncError::NoYear)?;
        nvs::set_u32(NVS_YEAR, stored).map_err(|_| SyncError::Storage)?;
        Ok(year)
    }

    /// \brief Move or remove the alarms of `book` to match `schedule` after a schedule sync and store the book.
    pub fn adjust_alarms(
        book: &mut AlarmBook,
        schedule: &Schedule,
        now: i64,
        (tr, offset_s): (&dyn Tr, i32),
        report: &mut SyncReport,
    ) -> Result<(), SyncError> {
        let before = book.to_blob();
        let changes = after_sync(book, schedule, now);
        let (moved, removed) = apply(book, &changes, schedule, tr, offset_s);
        report.alarms_moved = moved;
        report.alarms_removed = removed;
        let after = book.to_blob();
        if after == before {
            return Ok(());
        }
        nvs::set_blob(NVS_ALARMS, &after).map_err(|_| SyncError::Storage)
    }

    async fn sync_schedule(
        src: &mut HttpSource,
        offset_s: i32,
        report: &mut SyncReport,
    ) -> Result<bool, SyncError> {
        let year = congress_year()?;
        let input = ScheduleInput {
            year,
            public_url: Congress { year }.fill(&setting(NVS_SRC_PUB, DEFAULT_SRC_PUB)),
            hub_fav_url: rmem_text(RMEM_HUBFAV),
            extra_url: rmem_text(RMEM_EXTRA),
            prev_hash: cache::load_index().map_or(0, |s| s.src_hash),
        };
        let replaced = match run_schedule(src, &input, offset_s).await {
            ScheduleOutcome::Failed(e) => return Err(e),
            ScheduleOutcome::Unchanged => false,
            ScheduleOutcome::Updated(s, buckets) => {
                yield_now().await;
                cache::save_schedule(&s, &buckets).map_err(|_| SyncError::Storage)?;
                true
            }
        };
        if time::is_time_set() {
            report.schedule_warning = cache::set_schedule_at(time::unix_time())
                .err()
                .map(|_| SyncError::Storage);
        }
        Ok(replaced)
    }

    async fn sync_info(src: &mut HttpSource) -> Result<(), SyncError> {
        if !time::is_time_set() {
            return Err(SyncError::NoYear);
        }
        let prev = cache::load_info();
        let account = setting(NVS_MASTO, DEFAULT_MASTO);
        let resolved_for = prefs::get_str(NVS_MASTO_FOR);
        let input = InfoInput {
            lat: setting(NVS_LAT, DEFAULT_LAT),
            lon: setting(NVS_LON, DEFAULT_LON),
            masto_id: usable_masto_id(prev.as_ref(), resolved_for.as_deref(), &account),
            account,
            now: time::unix_time(),
        };
        let mut info = run_info(src, &input).await?;
        if let Some(prev) = &prev {
            carry_over(
                &mut info,
                prev,
                resolved_for.as_deref() == Some(&input.account),
            );
        }
        cache::save_info(&info).map_err(|_| SyncError::Storage)?;
        match &info.masto_id {
            Some(_) => nvs::set_str(NVS_MASTO_FOR, &input.account),
            None => prefs::erase(NVS_MASTO_FOR),
        }
        .map_err(|_| SyncError::Storage)
    }

    /// \brief Run the planned syncs over one WiFi session and save what they fetched; `received` counts the
    ///        response body bytes. The alarms are left to `adjust_alarms`. Every request runs in steps of its own:
    ///        drive the future with `net::step` and drop it to cancel the sync.
    pub async fn sync_now(
        plan: SyncPlan,
        offset_s: i32,
        wifi_timeout_ms: u32,
        received: Rc<Cell<usize>>,
    ) -> SyncReport {
        let mut report = SyncReport::default();
        if !plan.schedule && !plan.info {
            return report;
        }
        let Ok(_wifi) = wifi::Hold::request(wifi_timeout_ms) else {
            report.schedule = plan.schedule.then_some(Err(SyncError::Network));
            report.info = plan.info.then_some(Err(SyncError::Network));
            return report;
        };
        let mut src = HttpSource { received };
        if plan.schedule {
            report.schedule = Some(sync_schedule(&mut src, offset_s, &mut report).await);
        }
        if plan.info {
            report.info = Some(sync_info(&mut src).await);
        }
        report
    }
}

#[cfg(target_arch = "wasm32")]
pub use host::{adjust_alarms, sync_now};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::{INFO_MAX_AGE_S, SCHEDULE_MAX_AGE_S};
    use crate::net::{step, yield_now, Source};
    use crate::schedule::model::{F_HUB_FAV, F_PERSONAL};
    use alloc::string::{String, ToString};
    use alloc::vec::Vec;
    use cdc_badge_plugin::{Error, Result};

    const CHUNK: usize = 700;
    const NOW: i64 = 1_798_466_280;

    fn feed(n: usize, uid_prefix: &str) -> String {
        let mut s = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n");
        for i in 0..n {
            s += &format!(
                "BEGIN:VEVENT\r\nUID:{uid_prefix}{i}\r\nSUMMARY:Talk {i}\r\nDTSTART:20261227T{:02}0000Z\r\nDTEND:20261227T{:02}3000Z\r\nLOCATION:Saal 1\r\nCATEGORIES:official\r\nDESCRIPTION:Some description of talk {i}\r\nEND:VEVENT\r\n",
                10 + i % 10,
                10 + i % 10
            );
        }
        s + "END:VCALENDAR\r\n"
    }

    enum Reply {
        Body(String),
        Status(u16),
        Fail,
        DropAfter(String, usize),
        Truncated(String, usize),
        Incomplete,
    }

    struct Fake {
        routes: Vec<(String, Reply)>,
        requested: Vec<String>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                routes: Vec::new(),
                requested: Vec::new(),
            }
        }
        fn with(mut self, part: &str, r: Reply) -> Self {
            self.routes.insert(0, (part.to_string(), r));
            self
        }
        fn ok(body: String) -> Self {
            Self::new().with("pub", Reply::Body(body))
        }
        fn status(code: u16) -> Self {
            Self::new().with("pub", Reply::Status(code))
        }
        fn drop_after(body: String, n: usize) -> Self {
            Self::new().with("pub", Reply::DropAfter(body, n))
        }
        fn info() -> Self {
            Self::new()
                .with("current_weather", Reply::Body(CURRENT.into()))
                .with("brightsky.dev/weather", Reply::Body(HOURLY.into()))
                .with(
                    "accounts/lookup",
                    Reply::Body(r#"{"id":"111932","username":"c3infodesk"}"#.into()),
                )
                .with("/statuses", Reply::Body(STATUSES.into()))
        }
        fn requested(&self, part: &str) -> bool {
            self.requested.iter().any(|u| u.contains(part))
        }
    }

    /// \brief Deliver `body` up to `limit` in `CHUNK` pieces, one step each.
    async fn pieces(
        body: &str,
        limit: usize,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        for c in body.as_bytes()[..limit.min(body.len())].chunks(CHUNK) {
            yield_now().await;
            on_chunk(c)?;
        }
        Ok(())
    }

    /// \brief Step `job` to its end.
    fn block_on<F: core::future::Future>(job: F) -> F::Output {
        let mut job = core::pin::pin!(job);
        loop {
            if let core::task::Poll::Ready(out) = step(job.as_mut()) {
                return out;
            }
        }
    }

    fn run_schedule(src: &mut Fake, input: &ScheduleInput, offset_s: i32) -> ScheduleOutcome {
        block_on(super::run_schedule(src, input, offset_s))
    }

    fn run_info(src: &mut Fake, input: &InfoInput) -> core::result::Result<InfoCache, SyncError> {
        block_on(super::run_info(src, input))
    }

    impl Source for Fake {
        async fn stream(
            &mut self,
            url: &str,
            _headers: &[(&str, &str)],
            on_chunk: &mut dyn FnMut(&[u8]) -> Result<()>,
        ) -> Result<u16> {
            self.requested.push(url.to_string());
            let Some((_, r)) = self.routes.iter().find(|(p, _)| url.contains(p.as_str())) else {
                return Ok(404);
            };
            match r {
                Reply::Body(b) => pieces(b, usize::MAX, on_chunk).await.map(|()| 200),
                Reply::Status(s) => Ok(*s),
                Reply::Fail => Err(Error::Generic),
                Reply::Incomplete => Err(Error::Other(crate::net::ERR_INCOMPLETE)),
                Reply::Truncated(b, n) => pieces(b, *n, on_chunk).await.map(|()| 200),
                Reply::DropAfter(b, n) => {
                    pieces(b, *n, on_chunk).await?;
                    Err(Error::Timeout)
                }
            }
        }
    }

    const CURRENT: &str = r#"{"weather":{"temperature":3.1,"icon":"rain","wind_speed_10":22.3}}"#;
    const HOURLY: &str = r#"{"weather":[{"temperature":2.4},{"temperature":4.96}]}"#;
    const STATUSES: &str = r#"[{"id":"1","created_at":"2026-12-28T13:58:00.000Z","content":"<p>Hi</p>","media_attachments":[]}]"#;

    fn input(prev_hash: u64) -> ScheduleInput {
        ScheduleInput {
            year: 2026,
            public_url: "https://x/pub".into(),
            hub_fav_url: None,
            extra_url: None,
            prev_hash,
        }
    }

    fn input_fav(prev_hash: u64) -> ScheduleInput {
        ScheduleInput {
            hub_fav_url: Some("https://x/fav".into()),
            ..input(prev_hash)
        }
    }

    fn info_input(id: Option<String>) -> InfoInput {
        InfoInput {
            lat: "53.5634".into(),
            lon: "9.9846".into(),
            account: "c3infodesk@chaos.social".into(),
            masto_id: id,
            now: NOW,
        }
    }

    #[test]
    fn updated_then_unchanged() {
        let mut f = Fake::ok(feed(40, "a"));
        let h = match run_schedule(&mut f, &input(0), 3600) {
            ScheduleOutcome::Updated(s, _) => {
                assert_eq!(s.events.len(), 40);
                s.src_hash
            }
            _ => panic!(),
        };
        assert!(matches!(
            run_schedule(&mut f, &input(h), 3600),
            ScheduleOutcome::Unchanged
        ));
    }

    #[test]
    fn failed_sync_keeps_cache() {
        assert!(matches!(
            run_schedule(&mut Fake::status(500), &input(0), 3600),
            ScheduleOutcome::Failed(SyncError::Http(500))
        ));
        assert!(matches!(
            run_schedule(&mut Fake::drop_after(feed(40, "a"), 3000), &input(0), 3600),
            ScheduleOutcome::Failed(SyncError::Network)
        ));
        assert!(matches!(
            run_schedule(
                &mut Fake::new().with("pub", Reply::Truncated(feed(40, "a"), 3000)),
                &input(0),
                3600
            ),
            ScheduleOutcome::Failed(SyncError::Incomplete)
        ));
        assert!(matches!(
            run_schedule(
                &mut Fake::new().with("pub", Reply::Incomplete),
                &input(0),
                3600
            ),
            ScheduleOutcome::Failed(SyncError::Incomplete)
        ));
        assert!(matches!(
            run_schedule(&mut Fake::new().with("pub", Reply::Fail), &input(0), 3600),
            ScheduleOutcome::Failed(SyncError::Network)
        ));
        assert!(matches!(
            run_schedule(
                &mut Fake::ok("<html>not a feed</html>".into()),
                &input(0),
                3600
            ),
            ScheduleOutcome::Failed(SyncError::Network)
        ));
        assert!(matches!(
            run_schedule(
                &mut Fake::ok("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n".into()),
                &input(0),
                3600
            ),
            ScheduleOutcome::Failed(SyncError::Incomplete)
        ));
    }

    #[test]
    fn optional_feed_failure_tolerated() {
        let hash = |f: Fake| match run_schedule(&mut { f }, &input_fav(0), 3600) {
            ScheduleOutcome::Updated(s, _) => s.src_hash,
            _ => panic!(),
        };
        let a = hash(Fake::ok(feed(5, "a")).with("fav", Reply::Fail));
        let b = hash(Fake::ok(feed(5, "a")).with("fav", Reply::DropAfter(feed(3, "a"), 100)));
        assert_eq!(a, b);
    }

    #[test]
    fn hub_favs_flagged() {
        let f = Fake::ok(feed(5, "a")).with("fav", Reply::Body(feed(2, "a")));
        match run_schedule(&mut { f }, &input_fav(0), 3600) {
            ScheduleOutcome::Updated(s, _) => {
                let n = s.events.iter().filter(|e| e.flags & F_HUB_FAV != 0).count();
                assert_eq!(n, 2);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn extra_feed_is_personal_and_changes_hash() {
        let with = ScheduleInput {
            extra_url: Some("https://x/extra".into()),
            ..input(0)
        };
        let mut f = Fake::ok(feed(5, "a")).with("extra", Reply::Body(feed(2, "e")));
        let ScheduleOutcome::Updated(s, _) = run_schedule(&mut f, &with, 3600) else {
            panic!()
        };
        assert_eq!(
            s.events
                .iter()
                .filter(|e| e.flags & F_PERSONAL != 0)
                .count(),
            2
        );
        let ScheduleOutcome::Updated(plain, _) =
            run_schedule(&mut Fake::ok(feed(5, "a")), &input(0), 3600)
        else {
            panic!()
        };
        assert_ne!(s.src_hash, plain.src_hash);
    }

    #[test]
    fn skipped_extra_feed_leaves_no_personal_events() {
        let with = ScheduleInput {
            extra_url: Some("https://x/extra".into()),
            ..input(0)
        };
        let cut = Reply::DropAfter(feed(20, "e"), 2000);
        let mut f = Fake::ok(feed(5, "a")).with("extra", cut);
        let ScheduleOutcome::Updated(s, _) = run_schedule(&mut f, &with, 3600) else {
            panic!()
        };
        assert_eq!(s.events.len(), 5);
        assert!(s.events.iter().all(|e| e.flags & F_PERSONAL == 0));
        let crowded = Fake::ok(feed(EVENTS_MAX, "a"))
            .with("extra", Reply::DropAfter(feed(EVENTS_MAX, "e"), 200_000));
        assert!(matches!(
            run_schedule(&mut { crowded }, &with, 3600),
            ScheduleOutcome::Failed(SyncError::Incomplete)
        ));
    }

    #[test]
    fn transient_optional_failure_keeps_cache() {
        let failed = |reply: Reply, extra: bool| {
            let mut i = input_fav(1);
            if extra {
                i.hub_fav_url = None;
                i.extra_url = Some("https://x/extra".into());
            }
            let part = if extra { "extra" } else { "fav" };
            run_schedule(&mut Fake::ok(feed(5, "a")).with(part, reply), &i, 3600)
        };
        for extra in [false, true] {
            assert!(matches!(
                failed(Reply::Fail, extra),
                ScheduleOutcome::Failed(SyncError::Network)
            ));
            assert!(matches!(
                failed(Reply::Status(503), extra),
                ScheduleOutcome::Failed(SyncError::Http(503))
            ));
            assert!(matches!(
                failed(Reply::Truncated(feed(3, "a"), 100), extra),
                ScheduleOutcome::Failed(SyncError::Incomplete)
            ));
            assert!(matches!(
                failed(Reply::Incomplete, extra),
                ScheduleOutcome::Failed(SyncError::Incomplete)
            ));
            for code in [408, 429] {
                assert!(matches!(
                    failed(Reply::Status(code), extra),
                    ScheduleOutcome::Failed(SyncError::Http(c)) if c == code
                ));
            }
        }
        assert!(matches!(
            failed(Reply::Status(404), false),
            ScheduleOutcome::Updated(..)
        ));
        assert!(matches!(
            failed(Reply::Status(404), true),
            ScheduleOutcome::Failed(SyncError::Http(404))
        ));
    }

    #[test]
    fn permanent_optional_failure_without_cache_is_skipped() {
        let mut i = input_fav(0);
        i.extra_url = Some("https://x/extra".into());
        let mut f = Fake::ok(feed(5, "a"))
            .with("fav", Reply::Status(404))
            .with("extra", Reply::Status(404));
        assert!(matches!(
            run_schedule(&mut f, &i, 3600),
            ScheduleOutcome::Updated(..)
        ));
    }

    #[test]
    fn plan_staleness() {
        let p = plan(
            Some(10_000),
            Some(10_000 - SCHEDULE_MAX_AGE_S as i64 + 1),
            Some(0),
            false,
        );
        assert!(!p.schedule && p.info);
        assert!(plan(None, Some(1), Some(1), true).schedule);
        assert!(
            plan(
                Some(10_000),
                None,
                Some(10_000 - INFO_MAX_AGE_S as i64),
                false
            )
            .schedule
        );
        let fresh = plan(Some(10_000), Some(10_000), Some(10_000), false);
        assert!(!fresh.schedule && !fresh.info);
    }

    #[test]
    fn info_lookup_once() {
        let mut f = Fake::info();
        let c = run_info(&mut f, &info_input(Some("111932".into()))).unwrap();
        assert!(!f.requested("accounts/lookup"));
        assert!(f.requested(
            "accounts/111932/statuses?limit=5&exclude_replies=true&exclude_reblogs=true"
        ));
        assert_eq!(c.masto_id.as_deref(), Some("111932"));
        assert_eq!(c.account, "c3infodesk@chaos.social");
        assert_eq!(c.posts.len(), 1);
        let w = c.weather.unwrap();
        assert_eq!((w.temp_dc, w.later_max_dc), (Some(31), Some(50)));

        let mut f = Fake::info();
        let c = run_info(&mut f, &info_input(None)).unwrap();
        assert!(f.requested("accounts/lookup?acct=c3infodesk"));
        assert_eq!(c.masto_id.as_deref(), Some("111932"));
    }

    #[test]
    fn info_urls() {
        let mut f = Fake::info();
        run_info(&mut f, &info_input(None)).unwrap();
        assert!(f.requested("https://api.brightsky.dev/current_weather?lat=53.5634&lon=9.9846"));
        assert!(f.requested("https://api.brightsky.dev/weather?lat=53.5634&lon=9.9846&date=2026-12-28T13:58:00Z&last_date=2026-12-29T01:58:00Z"));
        assert!(f.requested("https://chaos.social/api/v1/accounts/lookup"));
    }

    #[test]
    fn info_partial_and_total_failure() {
        let weather_down = Fake::info().with("current_weather", Reply::Fail);
        let c = run_info(&mut { weather_down }, &info_input(None)).unwrap();
        assert!(c.weather.is_none() && c.posts.len() == 1);
        let all_down = Fake::new();
        assert_eq!(
            run_info(&mut { all_down }, &info_input(None)),
            Err(SyncError::Http(404))
        );
    }

    #[test]
    fn info_rejects_unsafe_config() {
        let mut f = Fake::info();
        let bad = InfoInput {
            account: "a/../b@evil.example/x".into(),
            masto_id: Some("1/../x".into()),
            ..info_input(None)
        };
        let c = run_info(&mut f, &bad).unwrap();
        assert!(c.posts.is_empty() && c.masto_id.is_none());
        assert!(!f.requested("evil"));
    }

    #[test]
    fn stale_statuses_id_is_dropped() {
        let mut f = Fake::info().with("/statuses", Reply::Status(404));
        let c = run_info(&mut f, &info_input(Some("1".into()))).unwrap();
        assert!(c.masto_id.is_none());
    }

    #[test]
    fn cached_id_bound_to_account() {
        let prev = InfoCache {
            masto_id: Some("5".into()),
            ..InfoCache::default()
        };
        assert_eq!(
            usable_masto_id(Some(&prev), Some("a@b.c"), "a@b.c").as_deref(),
            Some("5")
        );
        assert_eq!(usable_masto_id(Some(&prev), Some("a@b.c"), "x@b.c"), None);
        assert_eq!(usable_masto_id(Some(&prev), None, "a@b.c"), None);
        assert_eq!(usable_masto_id(None, Some("a@b.c"), "a@b.c"), None);
    }

    #[test]
    fn carry_over_fills_failed_sections() {
        let old = run_info(&mut Fake::info(), &info_input(None)).unwrap();
        let mut fresh = InfoCache::default();
        carry_over(&mut fresh, &old, true);
        assert_eq!(fresh.weather, old.weather);
        assert_eq!(fresh.posts, old.posts);
        let mut other = InfoCache::default();
        carry_over(&mut other, &old, false);
        assert!(other.posts.is_empty() && other.weather.is_some());
    }

    #[test]
    fn iso_format() {
        assert_eq!(iso_utc(NOW), "2026-12-28T13:58:00Z");
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
    }
}
