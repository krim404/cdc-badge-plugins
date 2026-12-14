//! \file
//! \brief Compile-time limits and defaults of the congress plugin.

pub const EVENTS_MAX: usize = 1200;
/// Events the schedule builder holds beyond `EVENTS_MAX` before it drops the latest ones.
pub const BUILDER_SLACK: usize = EVENTS_MAX / 8;
/// Longest event kept; a longer or negative span ends this long after the start.
pub const EVENT_DURATION_MAX_S: i64 = 7 * 24 * 3600;
pub const TITLE_MAX: usize = 120;
/// Draw commands one canvas holds (firmware `CanvasView::MAX_CMDS`); the host drops every draw beyond it.
pub const CANVAS_DRAW_COMMANDS_MAX: usize = 128;
pub const DESC_MAX: usize = 280;
/// Bytes of the plugin's data folder and of one file in it, counted in whole clusters (`docs/capabilities.md`).
pub const FILES_QUOTA: usize = 512 * 1024;
pub const FILE_MAX: usize = 128 * 1024;
pub const FILE_CLUSTER: usize = 4096;
/// Schedule hash in front of the descriptions of a bucket file.
pub const BUCKET_TAG_LEN: usize = 8;
/// Description bytes of one bucket file: the buckets share what the quota leaves after the largest index, UID
/// and info files, so a full cache always fits.
pub const BUCKET_MAX: usize = (FILES_QUOTA
    - quota_bytes(INDEX_MAX_BYTES)
    - quota_bytes(UIDS_MAX_BYTES)
    - quota_bytes(INFO_MAX_BYTES))
    / BUCKETS_MAX
    / FILE_CLUSTER
    * FILE_CLUSTER
    - BUCKET_TAG_LEN;
pub const BUCKETS_MAX: usize = 3;
pub const STAGE_MIN_EVENTS: usize = 10;
pub const DAY_CUTOFF_H: u32 = 6;
pub const FAV_MAX: usize = 512;
pub const FRIENDS_MAX: usize = 8;
pub const NICK_MAX: usize = 16;
/// Longest UID stored with its event; a longer UID is not stored, its event key still hashes the whole UID.
pub const UID_MAX: usize = 64;
/// Longest stored room or track name in bytes.
pub const NAME_MAX: usize = 64;
pub const SCHEDULE_MAX_AGE_S: u64 = 6 * 3600;
pub const INFO_MAX_AGE_S: u64 = 1800;
pub const WIFI_TIMEOUT_MS: u32 = 15_000;
pub const HTTP_TIMEOUT_MS: u32 = 60_000;
pub const TRAVEL_CHOICES_MIN: [u32; 6] = [0, 5, 10, 15, 20, 30];
pub const TRAVEL_MAX_MIN: u32 = 120;
pub const POSTS_MAX: usize = 5;
pub const POST_TEXT_MAX: usize = 600;

pub const DEFAULT_SRC_PUB: &str = "https://api.events.ccc.de/congress/{year}/ical/events/";
pub const DEFAULT_LAT: &str = "53.5634";
pub const DEFAULT_LON: &str = "9.9846";
pub const DEFAULT_MASTO: &str = "c3infodesk@chaos.social";
pub const DEFAULT_TRAVEL_MIN: u32 = 10;

pub const ICAL_LINE_MAX: usize = 8192;
pub const ICAL_DEFAULT_DURATION_S: i64 = 30 * 60;
pub const ICAL_HEADING_MAX_CHARS: usize = 20;
/// Category markers that are never dropped by the category cap (case-insensitive).
pub const CAT_OFFICIAL: &str = "official";
pub const CAT_NOT_RECORDED: &str = "not recorded";
/// Other categories kept per event.
pub const ICAL_CATEGORIES_MAX: usize = 16;

pub const INDEX_MAX_BYTES: usize = 128 * 1024;
pub const IDX_NONE: u8 = 0xFF;

pub const ICON_MAX: usize = 32;
pub const MASTO_ID_MAX: usize = 32;
pub const MASTO_ACCOUNT_MAX: usize = 64;
pub const FORECAST_HOURS: usize = 12;

pub const NVS_SCHED_AT: &str = "sched_at";
pub const NVS_YEAR: &str = "year";
pub const NVS_ALARMS: &str = "alarms";
pub const NVS_FAVS: &str = "favs";
pub const NVS_SRC_PUB: &str = "src_pub";
pub const NVS_LAT: &str = "lat";
pub const NVS_LON: &str = "lon";
pub const NVS_MASTO: &str = "masto";
pub const NVS_MASTO_FOR: &str = "masto_for";
pub const NVS_FILTER: &str = "filter";
pub const NVS_NICK: &str = "nick";
pub const NVS_TRAVEL: &str = "travel";
pub const NVS_AUTO_FAIL_AT: &str = "auto_fail_at";
pub const RMEM_HUBFAV: &str = "cg_hubfav";
pub const RMEM_EXTRA: &str = "cg_extra";

pub const FILE_INDEX: &str = "s.bin";
pub const FILE_UIDS: &str = "u.bin";
pub const UIDS_MAX_BYTES: usize = EVENTS_MAX * (UID_MAX + 2) + 8;
pub const INFO_MAX_BYTES: usize = 8 * 1024;
pub const SETTING_MAX_BYTES: usize = 256;
/// Longest text the URL and coordinate inputs accept; fits a setting read with its NUL.
pub const TEXT_INPUT_MAX_CHARS: u16 = (SETTING_MAX_BYTES - 1) as u16;
/// Digits of `TRAVEL_MAX_MIN`.
pub const TRAVEL_INPUT_DIGITS: u16 = 3;
pub const TOAST_MS: u16 = 2000;
pub const JSON_BODY_MAX: usize = 64 * 1024;
pub const FORECAST_SPAN_S: i64 = FORECAST_HOURS as i64 * 3600;
pub const STREAM_CHUNK: usize = 1024;
/// Response body bytes one sync step parses.
pub const STEP_BYTES: usize = 4 * STREAM_CHUNK;
/// Received kilobytes between two redraws of the sync progress.
pub const PROGRESS_REDRAW_KB: usize = 64;
pub const AUTO_WIFI_TIMEOUT_MS: u32 = 5_000;
pub const AUTO_SYNC_RETRY_S: u64 = 2 * 3600;

/// Longest i18n value the SDK lookup returns whole (4096-byte buffer including the NUL).
pub const I18N_VALUE_MAX_BYTES: usize = 4095;

/// \brief Quota bytes a file of `n` bytes holds: whole clusters, at least one.
pub const fn quota_bytes(n: usize) -> usize {
    if n == 0 {
        FILE_CLUSTER
    } else {
        n.div_ceil(FILE_CLUSTER) * FILE_CLUSTER
    }
}

const _: () = assert!(INDEX_MAX_BYTES <= FILE_MAX && BUCKET_MAX + BUCKET_TAG_LEN <= FILE_MAX);
