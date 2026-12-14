//! \file
//! \brief Matrix Client-Server API calls over the host HTTP transport.
//!
//! Login, sync, join/leave/invite, room creation, sending `m.text` and
//! `m.room.encrypted`, key upload/query/claim, to-device messages and the key
//! backup. All calls are synchronous; `/sync` uses `timeout=0` so it returns
//! the current snapshot without waiting for new events. Every response body
//! is read up to a cap per endpoint; a longer body is cut and fails to parse,
//! except `/sync`, which is repeated with a smaller timeline limit.

use crate::json::{self, LoginResult, SyncResult};
use crate::model::Session;
use alloc::format;
use alloc::string::String;
use cdc_badge_plugin::{http, log, Result};

const TAG: &str = "matrix";

/// Timeline events per room asked of `/sync`, tried in this order: a response
/// over [`BODY_MAX`] is repeated with the next, smaller limit.
const SYNC_TIMELINE_LIMITS: [u32; 3] = [10, 3, 1];
/// Cap for response bodies that scale with room, member or backup size.
const BODY_MAX: usize = 256 * 1024;
/// Cap for fixed-size responses (login, join, createRoom, backup version,
/// account data, send, upload) and error bodies.
const SMALL_BODY_MAX: usize = 8 * 1024;
/// HTTP status of a request with a missing, unknown or expired access token.
const HTTP_UNAUTHORIZED: i32 = 401;

/// Why a `/sync` brought no result.
pub enum SyncError {
    /// The server refused the access token: the session has expired.
    Unauthorized,
    /// Transport failure, another HTTP error or an unreadable response.
    Failed,
}

fn auth(req: &http::Request, token: &str) -> Result<()> {
    req.header("Authorization", &format!("Bearer {}", token))
}

/// `POST /login` with `m.login.password`.
pub fn login(
    base_url: &str,
    user: &str,
    password: &str,
    device_id: Option<&str>,
) -> Option<LoginResult> {
    let url = format!("{}/_matrix/client/v3/login", base_url);
    // Reuse a prior device_id so the server does not register a fresh device on
    // every login (which accumulates dead devices and drifts the account's
    // one-time-key bookkeeping from the server's per-device view).
    let dev = device_id
        .filter(|d| !d.is_empty())
        .map(|d| format!("\"device_id\":\"{}\",", json::json_escape(d)))
        .unwrap_or_default();
    let body = format!(
        "{{\"type\":\"m.login.password\",{dev}\"identifier\":{{\"type\":\"m.id.user\",\"user\":\"{user}\"}},\"password\":\"{pass}\",\"initial_device_display_name\":\"CDC Badge\"}}",
        dev = dev,
        user = json::json_escape(user),
        pass = json::json_escape(password),
    );
    let req = http::Request::open(http::POST, &url, 15000).ok()?;
    req.header("Content-Type", "application/json").ok()?;
    req.body(body.as_bytes()).ok()?;
    let status = req.perform().ok()?;
    let text = req.read_to_string_max(SMALL_BODY_MAX).ok()?;
    if status / 100 != 2 {
        log::warn(TAG, &format!("login HTTP {}", status));
        return None;
    }
    json::parse_login(&text)
}

/// Sync filter: the last `limit` timeline events per room, lazily loaded
/// members, no presence or account data. Keeps the buffered response small on
/// the badge; key distribution fetches the full member list with
/// [`room_members`].
fn sync_filter(limit: u32) -> String {
    format!(
        "{{\"room\":{{\"timeline\":{{\"limit\":{}}},\"state\":{{\"lazy_load_members\":true}}}},\"presence\":{{\"types\":[]}},\"account_data\":{{\"types\":[]}}}}",
        limit
    )
}

/// `GET /sync` (`timeout=0`, immediate). `full` (or no token yet) does a full
/// state sync so room names + recent timeline are present; otherwise it resumes
/// incrementally from `next_batch` (deltas only - no room state). A response
/// over [`BODY_MAX`] is requested again with the next limit of
/// [`SYNC_TIMELINE_LIMITS`]; the server then marks the shortened timelines
/// `limited` and the older events are skipped.
pub fn sync(s: &Session, full: bool) -> core::result::Result<SyncResult, SyncError> {
    let since = if full || s.next_batch.is_empty() {
        String::new()
    } else {
        format!("since={}&", json::urlencode(&s.next_batch))
    };
    for limit in SYNC_TIMELINE_LIMITS {
        let url = format!(
            "{}/_matrix/client/v3/sync?{}timeout=0&filter={}",
            s.base_url,
            since,
            json::urlencode(&sync_filter(limit))
        );
        let fail = |_| SyncError::Failed;
        let req = http::Request::open(http::GET, &url, 20000).map_err(fail)?;
        auth(&req, &s.token).map_err(fail)?;
        let status = req.perform().map_err(fail)?;
        let body = req.read_to_vec_max(BODY_MAX + 1).map_err(fail)?;
        if status == HTTP_UNAUTHORIZED {
            log::warn(TAG, "sync HTTP 401: access token refused");
            return Err(SyncError::Unauthorized);
        }
        if status != 200 {
            log::warn(TAG, &format!("sync HTTP {}", status));
            return Err(SyncError::Failed);
        }
        if body.len() > BODY_MAX {
            log::warn(
                TAG,
                &format!("sync over {} bytes at timeline limit {}", BODY_MAX, limit),
            );
            continue;
        }
        return core::str::from_utf8(&body)
            .ok()
            .and_then(json::parse_sync)
            .ok_or(SyncError::Failed);
    }
    Err(SyncError::Failed)
}

/// `GET /rooms/{id}/members?membership=join` -> joined member MXIDs.
pub fn room_members(s: &Session, room_id: &str) -> Option<alloc::vec::Vec<String>> {
    let url = format!(
        "{}/_matrix/client/v3/rooms/{}/members?membership=join",
        s.base_url,
        json::urlencode(room_id)
    );
    let req = http::Request::open(http::GET, &url, 20000).ok()?;
    auth(&req, &s.token).ok()?;
    let status = req.perform().ok()?;
    let text = req.read_to_string_max(BODY_MAX).ok()?;
    if status != 200 {
        log::warn(TAG, &format!("members HTTP {}", status));
        return None;
    }
    Some(json::parse_members(&text))
}

/// `POST /logout`: invalidates the access token server-side.
pub fn logout(s: &Session) -> bool {
    let url = format!("{}/_matrix/client/v3/logout", s.base_url);
    post_empty(s, &url)
}

/// `GET /rooms/{id}/messages?dir=b&limit=N` -> recent history (back-pagination),
/// used to populate a freshly joined room whose `/sync` timeline is empty.
pub fn room_messages(s: &Session, room_id: &str, limit: u32) -> Option<String> {
    let url = format!(
        "{}/_matrix/client/v3/rooms/{}/messages?dir=b&limit={}",
        s.base_url,
        json::urlencode(room_id),
        limit
    );
    let req = http::Request::open(http::GET, &url, 20000).ok()?;
    auth(&req, &s.token).ok()?;
    let status = req.perform().ok()?;
    let text = req.read_to_string_max(BODY_MAX).ok()?;
    if status != 200 {
        log::warn(TAG, &format!("messages HTTP {}", status));
        return None;
    }
    Some(text)
}

/// `POST /rooms/{id}/invite` with `{"user_id": "@user:server"}`.
pub fn invite(s: &Session, room_id: &str, mxid: &str) -> bool {
    let url = format!(
        "{}/_matrix/client/v3/rooms/{}/invite",
        s.base_url,
        json::urlencode(room_id)
    );
    let body = format!("{{\"user_id\":\"{}\"}}", json::json_escape(mxid));
    match request_json(http::POST, s, &url, &body, SMALL_BODY_MAX) {
        Some((status, _)) => status / 100 == 2,
        None => false,
    }
}

/// `PUT /rooms/{id}/send/m.room.message/{txn}` with an `m.text` body. Sent
/// only when the server answers with the new `event_id`.
pub fn send_text(s: &Session, room_id: &str, text: &str, txn: u64) -> bool {
    let url = format!(
        "{}/_matrix/client/v3/rooms/{}/send/m.room.message/{}",
        s.base_url,
        json::urlencode(room_id),
        txn
    );
    let body = format!(
        "{{\"msgtype\":\"m.text\",\"body\":\"{}\"}}",
        json::json_escape(text)
    );
    match request_json(http::PUT, s, &url, &body, SMALL_BODY_MAX) {
        Some((status, b)) => sent_event(status, &b, "rooms/send.text"),
        None => false,
    }
}

/// Whether a send answered 2xx with an `event_id`; anything else is logged.
fn sent_event(status: i32, body: &str, what: &str) -> bool {
    if status / 100 == 2 && json::parse_event_id(body).is_some() {
        return true;
    }
    log::warn(TAG, &format!("{} HTTP {}: {}", what, status, body));
    false
}

/// `POST /join/{idOrAlias}`. Returns the joined room id on success.
pub fn join(s: &Session, id_or_alias: &str) -> Option<String> {
    let url = format!(
        "{}/_matrix/client/v3/join/{}",
        s.base_url,
        json::urlencode(id_or_alias)
    );
    let req = http::Request::open(http::POST, &url, 15000).ok()?;
    auth(&req, &s.token).ok()?;
    req.header("Content-Type", "application/json").ok()?;
    req.body(b"{}").ok()?;
    let status = req.perform().ok()?;
    let text = req.read_to_string_max(SMALL_BODY_MAX).ok()?;
    if status / 100 != 2 {
        log::warn(TAG, &format!("join HTTP {}", status));
        return None;
    }
    json::parse_room_id(&text)
}

/// `POST /createRoom` for a direct chat: invites `mxid`, flags `is_direct`, and
/// enables Megolm encryption. Returns the new room id.
pub fn create_dm(s: &Session, mxid: &str) -> Option<String> {
    let url = format!("{}/_matrix/client/v3/createRoom", s.base_url);
    let body = format!(
        "{{\"is_direct\":true,\"preset\":\"trusted_private_chat\",\"invite\":[\"{}\"],\"initial_state\":[{{\"type\":\"m.room.encryption\",\"state_key\":\"\",\"content\":{{\"algorithm\":\"m.megolm.v1.aes-sha2\"}}}}]}}",
        json::json_escape(mxid)
    );
    let req = http::Request::open(http::POST, &url, 15000).ok()?;
    auth(&req, &s.token).ok()?;
    req.header("Content-Type", "application/json").ok()?;
    req.body(body.as_bytes()).ok()?;
    let status = req.perform().ok()?;
    let text = req.read_to_string_max(SMALL_BODY_MAX).ok()?;
    if status / 100 != 2 {
        log::warn(TAG, &format!("createRoom HTTP {}", status));
        return None;
    }
    json::parse_room_id(&text)
}

/// `POST /createRoom` for a brand-new private, Megolm-encrypted room with the
/// given display name. Returns the new room id.
pub fn create_room(s: &Session, name: &str) -> Option<String> {
    let url = format!("{}/_matrix/client/v3/createRoom", s.base_url);
    let body = format!(
        "{{\"name\":\"{}\",\"preset\":\"private_chat\",\"initial_state\":[{{\"type\":\"m.room.encryption\",\"state_key\":\"\",\"content\":{{\"algorithm\":\"m.megolm.v1.aes-sha2\"}}}}]}}",
        json::json_escape(name)
    );
    let req = http::Request::open(http::POST, &url, 15000).ok()?;
    auth(&req, &s.token).ok()?;
    req.header("Content-Type", "application/json").ok()?;
    req.body(body.as_bytes()).ok()?;
    let status = req.perform().ok()?;
    let text = req.read_to_string_max(SMALL_BODY_MAX).ok()?;
    if status / 100 != 2 {
        log::warn(TAG, &format!("createRoom HTTP {}", status));
        return None;
    }
    json::parse_room_id(&text)
}

/// `POST /rooms/{id}/leave` then `/forget`.
pub fn leave(s: &Session, room_id: &str) -> bool {
    let enc = json::urlencode(room_id);
    let leave_url = format!("{}/_matrix/client/v3/rooms/{}/leave", s.base_url, enc);
    let ok = post_empty(s, &leave_url);
    if ok {
        let forget_url = format!("{}/_matrix/client/v3/rooms/{}/forget", s.base_url, enc);
        let _ = post_empty(s, &forget_url);
    }
    ok
}

/// `GET /user/{id}/account_data/{type}` -> the raw account-data content.
pub fn account_data(s: &Session, event_type: &str) -> Option<String> {
    let url = format!(
        "{}/_matrix/client/v3/user/{}/account_data/{}",
        s.base_url,
        json::urlencode(&s.user_id),
        json::urlencode(event_type)
    );
    let req = http::Request::open(http::GET, &url, 10000).ok()?;
    auth(&req, &s.token).ok()?;
    let status = req.perform().ok()?;
    let text = req.read_to_string_max(SMALL_BODY_MAX).ok()?;
    if status != 200 {
        log::warn(TAG, &format!("account_data {} HTTP {}", event_type, status));
        return None;
    }
    Some(text)
}

/// `GET /room_keys/version` -> the current backup version and its public key.
pub fn backup_version(s: &Session) -> Option<json::BackupVersion> {
    let url = format!("{}/_matrix/client/v3/room_keys/version", s.base_url);
    let req = http::Request::open(http::GET, &url, 10000).ok()?;
    auth(&req, &s.token).ok()?;
    let status = req.perform().ok()?;
    let text = req.read_to_string_max(SMALL_BODY_MAX).ok()?;
    if status != 200 {
        log::warn(TAG, &format!("backup version HTTP {}", status));
        return None;
    }
    json::parse_backup_version(&text)
}

/// `GET /room_keys/keys/{roomId}/{sessionId}?version=N` -> the encrypted
/// backup entry of one Megolm session, `None` when the backup does not hold it.
pub fn backup_session(
    s: &Session,
    version: &str,
    room_id: &str,
    session_id: &str,
) -> Option<json::BackupSession> {
    let url = format!(
        "{}/_matrix/client/v3/room_keys/keys/{}/{}?version={}",
        s.base_url,
        json::urlencode(room_id),
        json::urlencode(session_id),
        json::urlencode(version)
    );
    let req = http::Request::open(http::GET, &url, 10000).ok()?;
    auth(&req, &s.token).ok()?;
    let status = req.perform().ok()?;
    let text = req.read_to_string_max(SMALL_BODY_MAX).ok()?;
    if status != 200 {
        log::info(TAG, &format!("backup key {} HTTP {}", session_id, status));
        return None;
    }
    json::parse_backup_session(&text)
}

/// `PUT /room_keys/keys?version=N` with a `{"rooms":...}` backup body. Stores
/// outbound room keys so a device that was offline at send time can restore them.
pub fn put_backup_keys(s: &Session, version: &str, body: &str) -> bool {
    let url = format!(
        "{}/_matrix/client/v3/room_keys/keys?version={}",
        s.base_url,
        json::urlencode(version)
    );
    match request_json(http::PUT, s, &url, body, SMALL_BODY_MAX) {
        Some((status, b)) => {
            log::info(TAG, &format!("room_keys PUT HTTP {}", status));
            if status / 100 != 2 {
                log::warn(TAG, &format!("room_keys PUT body: {}", b));
            }
            status / 100 == 2
        }
        None => {
            log::warn(TAG, "room_keys PUT transport error");
            false
        }
    }
}

/// Send `body` as JSON and read at most `max` bytes of the response.
fn request_json(
    method: u8,
    s: &Session,
    url: &str,
    body: &str,
    max: usize,
) -> Option<(i32, String)> {
    let req = http::Request::open(method, url, 15000).ok()?;
    auth(&req, &s.token).ok()?;
    req.header("Content-Type", "application/json").ok()?;
    req.body(body.as_bytes()).ok()?;
    let status = req.perform().ok()?;
    let text = req.read_to_string_max(max).ok()?;
    Some((status, text))
}

/// `POST /keys/upload` with our device keys, signed one-time keys and signed
/// fallback keys. Returns the HTTP status (or -1 on a transport error).
pub fn keys_upload(
    s: &Session,
    device_keys_json: &str,
    one_time_keys_json: &str,
    fallback_keys_json: &str,
) -> i32 {
    let url = format!("{}/_matrix/client/v3/keys/upload", s.base_url);
    let body = format!(
        "{{\"device_keys\":{},\"one_time_keys\":{},\"fallback_keys\":{}}}",
        device_keys_json, one_time_keys_json, fallback_keys_json
    );
    match request_json(http::POST, s, &url, &body, SMALL_BODY_MAX) {
        Some((status, body)) => {
            log::info(TAG, &format!("keys/upload HTTP {}", status));
            if status / 100 != 2 {
                log::warn(TAG, &format!("keys/upload body: {}", body));
            }
            status
        }
        None => {
            log::warn(TAG, "keys/upload transport error");
            -1
        }
    }
}

/// `POST /keys/query` for a set of users; returns the raw response body.
pub fn keys_query(s: &Session, user_ids: &[String]) -> Option<String> {
    let entries: alloc::vec::Vec<String> = user_ids
        .iter()
        .map(|u| format!("\"{}\":[]", json::json_escape(u)))
        .collect();
    let url = format!("{}/_matrix/client/v3/keys/query", s.base_url);
    let body = format!("{{\"device_keys\":{{{}}}}}", entries.join(","));
    match request_json(http::POST, s, &url, &body, BODY_MAX)? {
        (200, text) => Some(text),
        (status, _) => {
            log::warn(TAG, &format!("keys/query HTTP {}", status));
            None
        }
    }
}

/// `POST /keys/claim`; `claims` is the `one_time_keys` request object body.
pub fn keys_claim(s: &Session, claims_json: &str) -> Option<String> {
    let url = format!("{}/_matrix/client/v3/keys/claim", s.base_url);
    let body = format!("{{\"one_time_keys\":{}}}", claims_json);
    match request_json(http::POST, s, &url, &body, BODY_MAX)? {
        (200, text) => Some(text),
        (status, _) => {
            log::warn(TAG, &format!("keys/claim HTTP {}", status));
            None
        }
    }
}

/// `PUT /sendToDevice/m.room.encrypted/{txn}`; `messages_json` is the
/// `{user:{device:content}}` map.
pub fn send_to_device(s: &Session, messages_json: &str, txn: u64) -> bool {
    let url = format!(
        "{}/_matrix/client/v3/sendToDevice/m.room.encrypted/{}",
        s.base_url, txn
    );
    let body = format!("{{\"messages\":{}}}", messages_json);
    match request_json(http::PUT, s, &url, &body, SMALL_BODY_MAX) {
        Some((status, b)) => {
            log::info(TAG, &format!("sendToDevice HTTP {}", status));
            if status / 100 != 2 {
                log::warn(TAG, &format!("sendToDevice body: {}", b));
            }
            status / 100 == 2
        }
        None => {
            log::warn(TAG, "sendToDevice transport error");
            false
        }
    }
}

/// `PUT /rooms/{id}/send/m.room.encrypted/{txn}` with a Megolm event content.
/// Sent only when the server answers with the new `event_id`.
pub fn send_encrypted(s: &Session, room_id: &str, content_json: &str, txn: u64) -> bool {
    let url = format!(
        "{}/_matrix/client/v3/rooms/{}/send/m.room.encrypted/{}",
        s.base_url,
        json::urlencode(room_id),
        txn
    );
    match request_json(http::PUT, s, &url, content_json, SMALL_BODY_MAX) {
        Some((status, b)) => sent_event(status, &b, "rooms/send.encrypted"),
        None => {
            log::warn(TAG, "rooms/send.encrypted transport error");
            false
        }
    }
}

fn post_empty(s: &Session, url: &str) -> bool {
    let req = match http::Request::open(http::POST, url, 10000) {
        Ok(r) => r,
        Err(_) => return false,
    };
    if auth(&req, &s.token).is_err()
        || req.header("Content-Type", "application/json").is_err()
        || req.body(b"{}").is_err()
    {
        return false;
    }
    match req.perform() {
        Ok(status) => status / 100 == 2,
        Err(_) => false,
    }
}
