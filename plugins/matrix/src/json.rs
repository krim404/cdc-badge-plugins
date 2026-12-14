//! \file
//! \brief Matrix Client-Server JSON parsing and small encoding helpers.
//!
//! Responses are read into typed structs: fields the plugin does not use are
//! skipped without being stored. Events and room keys that other users
//! control are parsed one by one ([`Lenient`]), so a malformed one is dropped
//! and never breaks the rest of the response.

use crate::crypto::Rotation;
use crate::model::{EncInfo, Message};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;

/// Escape a string for embedding inside a JSON string literal.
pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str("\\u");
                let code = c as u32;
                for shift in [12, 8, 4, 0] {
                    let nibble = (code >> shift) & 0xf;
                    out.push(char::from_digit(nibble, 16).unwrap_or('0'));
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Percent-encode one URL path segment (room ids contain `!`, `:`, `#`).
pub fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => {
                out.push('%');
                out.push(
                    char::from_digit((b >> 4) as u32, 16)
                        .unwrap()
                        .to_ascii_uppercase(),
                );
                out.push(
                    char::from_digit((b & 0xf) as u32, 16)
                        .unwrap()
                        .to_ascii_uppercase(),
                );
            }
        }
    }
    out
}

/// Reduce `@local:server` to `local`; pass other shapes through unchanged.
pub fn short_sender(mxid: &str) -> String {
    let no_at = mxid.strip_prefix('@').unwrap_or(mxid);
    match no_at.find(':') {
        Some(i) => no_at[..i].to_string(),
        None => no_at.to_string(),
    }
}

/// A value that is `Some` when it parses as `T` and `None` otherwise; the
/// surrounding response still parses. Only valid inside `serde_json::from_str`.
struct Lenient<T>(Option<T>);

impl<'de, T: DeserializeOwned> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = <&'de RawValue>::deserialize(d)?;
        Ok(Lenient(serde_json::from_str(raw.get()).ok()))
    }
}

/// The items of a lenient list that parsed.
fn parsed<T>(items: &[Lenient<T>]) -> impl Iterator<Item = &T> {
    items.iter().filter_map(|i| i.0.as_ref())
}

/// A room or to-device event; `content` is parsed by its type on use.
#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type", default)]
    ty: String,
    #[serde(default)]
    sender: String,
    state_key: Option<String>,
    #[serde(default)]
    origin_server_ts: u64,
    content: Option<Box<RawValue>>,
}

impl Event {
    /// The content as `T`, `None` when absent or of another shape.
    fn content<T: DeserializeOwned>(&self) -> Option<T> {
        serde_json::from_str(self.content.as_ref()?.get()).ok()
    }
}

#[derive(Deserialize, Default)]
struct Events {
    #[serde(default)]
    events: Vec<Lenient<Event>>,
}

#[derive(Deserialize)]
struct MessageContent {
    msgtype: Option<String>,
    #[serde(default)]
    body: String,
}

#[derive(Deserialize)]
struct MegolmContent {
    session_id: String,
    ciphertext: String,
    #[serde(default)]
    sender_key: String,
}

#[derive(Deserialize)]
struct MemberContent {
    #[serde(default)]
    membership: String,
    displayname: Option<String>,
}

#[derive(Deserialize)]
struct EncryptionContent {
    rotation_period_ms: Option<u64>,
    rotation_period_msgs: Option<u32>,
}

impl EncryptionContent {
    /// The rotation this content asks for; absent values take the defaults.
    fn rotation(&self) -> Rotation {
        let default = Rotation::default();
        Rotation {
            period_ms: self.rotation_period_ms.unwrap_or(default.period_ms),
            period_msgs: self.rotation_period_msgs.unwrap_or(default.period_msgs),
        }
    }
}

#[derive(Deserialize)]
struct NameContent {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct AliasContent {
    #[serde(default)]
    alias: String,
}

/// `mxid` as shown in the chat: the localpart when the account is on the same
/// server as `own_user_id`, else the full id.
pub fn display_sender(mxid: &str, own_user_id: &str) -> String {
    let server = |id: &str| id.split_once(':').map(|(_, s)| s.to_ascii_lowercase());
    match (server(mxid), server(own_user_id)) {
        (Some(a), Some(b)) if a == b => short_sender(mxid),
        _ => mxid.to_string(),
    }
}

/// `s` with every control character, line breaks included, replaced by a space.
pub fn printable(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Outcome of a successful `/login`.
#[derive(Deserialize)]
pub struct LoginResult {
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(rename = "access_token")]
    pub token: String,
}

pub fn parse_login(body: &str) -> Option<LoginResult> {
    serde_json::from_str(body).ok()
}

/// `room_id` of a `/join` or `/createRoom` response.
pub fn parse_room_id(body: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct RoomId {
        room_id: String,
    }
    serde_json::from_str::<RoomId>(body).ok().map(|r| r.room_id)
}

/// `event_id` of a `PUT /rooms/{id}/send/...` response.
pub fn parse_event_id(body: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct EventId {
        event_id: String,
    }
    serde_json::from_str::<EventId>(body)
        .ok()
        .map(|r| r.event_id)
        .filter(|id| !id.is_empty())
}

/// The current server-side key backup from `GET /room_keys/version`.
pub struct BackupVersion {
    pub version: String,
    /// `auth_data.public_key`: unpadded base64 Curve25519 key the backup
    /// entries are encrypted to.
    pub public_key: String,
}

pub fn parse_backup_version(body: &str) -> Option<BackupVersion> {
    #[derive(Deserialize)]
    struct AuthData {
        public_key: String,
    }
    #[derive(Deserialize)]
    struct Version {
        version: String,
        auth_data: AuthData,
    }
    let v: Version = serde_json::from_str(body).ok()?;
    Some(BackupVersion {
        version: v.version,
        public_key: v.auth_data.public_key,
    })
}

/// Per-room delta extracted from `/sync`.
pub struct RoomUpdate {
    pub id: String,
    /// New display name if this delta carried one.
    pub name: Option<String>,
    pub encrypted: bool,
    /// Outbound session rotation from the latest `m.room.encryption` event in
    /// this delta.
    pub rotation: Option<Rotation>,
    pub messages: Vec<Message>,
    /// Joined member MXIDs seen in this delta.
    pub members: Vec<String>,
    /// MXIDs whose membership changed away from `join` in this delta.
    pub left_members: Vec<String>,
    /// Joined `(mxid, displayname)` pairs seen in this delta; display name is
    /// empty when the member event carried none.
    pub member_names: Vec<(String, String)>,
    /// Latest `origin_server_ts` (ms) seen in this delta, 0 if none.
    pub last_ts: u64,
    /// True when this update is a pending invitation (rooms.invite), not a join.
    pub invited: bool,
    /// MXID that sent the invitation, empty when the invite state names none.
    pub inviter: String,
}

pub struct SyncResult {
    pub next_batch: String,
    pub rooms: Vec<RoomUpdate>,
    pub to_device: Vec<ToDeviceOlm>,
    /// Server-side count of unclaimed signed_curve25519 one-time keys, from
    /// `device_one_time_keys_count`; drives count-based OTK replenishment.
    pub otk_count: Option<u32>,
    /// Whether the server holds an unused signed_curve25519 fallback key, from
    /// `device_unused_fallback_key_types`; `None` when the server does not
    /// report fallback keys.
    pub fallback_key_unused: Option<bool>,
    /// Room ids reported under `rooms.leave` (left/kicked), removed from the cache.
    pub left: Vec<String>,
}

/// One Olm-encrypted to-device payload addressed to a recipient curve25519 key.
pub struct ToDeviceOlm {
    pub sender_key: String,
    pub recipient_curve: String,
    pub msg_type: u8,
    pub body: String,
}

fn name_from_events<'a>(events: impl Iterator<Item = &'a Event>) -> Option<String> {
    let mut found = None;
    for e in events {
        if e.ty == "m.room.name" {
            if let Some(n) = e.content::<NameContent>().filter(|c| !c.name.is_empty()) {
                found = Some(n.name);
            }
        } else if e.ty == "m.room.canonical_alias" && found.is_none() {
            if let Some(a) = e.content::<AliasContent>().filter(|c| !c.alias.is_empty()) {
                found = Some(a.alias);
            }
        }
    }
    found
}

fn name_from_heroes(heroes: &[String], member_names: &[(String, String)]) -> Option<String> {
    if heroes.is_empty() {
        return None;
    }
    let names: Vec<String> = heroes
        .iter()
        .map(|mxid| {
            member_names
                .iter()
                .find(|(u, _)| u == mxid)
                .map(|(_, dn)| dn.clone())
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| short_sender(mxid))
        })
        .collect();
    Some(names.join(", "))
}

#[derive(Deserialize, Default)]
struct Summary {
    #[serde(rename = "m.heroes", default)]
    heroes: Vec<String>,
}

#[derive(Deserialize)]
struct JoinedRoom {
    #[serde(default)]
    state: Events,
    #[serde(default)]
    timeline: Events,
    #[serde(default)]
    summary: Summary,
}

#[derive(Deserialize)]
struct InvitedRoom {
    #[serde(default)]
    invite_state: Events,
}

fn parse_room(id: &str, room: &JoinedRoom) -> RoomUpdate {
    let state = || parsed(&room.state.events);
    let timeline = || parsed(&room.timeline.events);

    let mut encrypted = false;
    let mut rotation = None;
    let mut messages = Vec::new();
    let mut members = Vec::new();
    let mut left_members = Vec::new();
    let mut member_names: Vec<(String, String)> = Vec::new();
    for e in state().chain(timeline()) {
        if e.ty == "m.room.encryption" {
            encrypted = true;
            rotation = Some(
                e.content::<EncryptionContent>()
                    .map(|c| c.rotation())
                    .unwrap_or_default(),
            );
        }
        if e.ty == "m.room.member" {
            let (Some(uid), Some(content)) = (e.state_key.as_deref(), e.content::<MemberContent>())
            else {
                continue;
            };
            if uid.is_empty() {
                continue;
            }
            // Events are in order, so the last membership seen wins.
            if content.membership == "join" {
                left_members.retain(|m| m != uid);
                if !members.iter().any(|m| m == uid) {
                    members.push(uid.to_string());
                }
                if !member_names.iter().any(|(u, _)| u == uid) {
                    member_names.push((uid.to_string(), content.displayname.unwrap_or_default()));
                }
            } else if content.membership == "leave" || content.membership == "ban" {
                members.retain(|m| m != uid);
                if !left_members.iter().any(|m| m == uid) {
                    left_members.push(uid.to_string());
                }
            }
        }
    }

    // Name priority: explicit room name/alias, else derived from heroes (DMs).
    let name = name_from_events(timeline())
        .or_else(|| name_from_events(state()))
        .or_else(|| name_from_heroes(&room.summary.heroes, &member_names));
    let mut last_ts = 0u64;
    for e in timeline() {
        if e.ty == "m.room.message" || e.ty == "m.room.encrypted" {
            last_ts = last_ts.max(e.origin_server_ts);
        }
        if e.ty == "m.room.encrypted" {
            encrypted = true;
        }
        if let Some(m) = parse_message_event(e) {
            messages.push(m);
        }
    }

    RoomUpdate {
        id: id.to_string(),
        name,
        encrypted,
        rotation,
        messages,
        members,
        left_members,
        member_names,
        last_ts,
        invited: false,
        inviter: String::new(),
    }
}

/// Map a single timeline event to a display [`Message`], or `None` for events
/// that are not text/encrypted messages. Shared by sync parsing and the
/// `/messages` back-pagination chunk.
fn parse_message_event(e: &Event) -> Option<Message> {
    let sender = e.sender.clone();
    match e.ty.as_str() {
        "m.room.message" => {
            let content = e.content::<MessageContent>()?;
            if content.msgtype.as_deref() != Some("m.text") {
                return None;
            }
            Some(Message {
                sender,
                body: content.body,
                encrypted: false,
                enc: None,
            })
        }
        "m.room.encrypted" => Some(Message {
            sender,
            body: String::new(),
            encrypted: true,
            enc: e.content::<MegolmContent>().map(|c| EncInfo {
                session_id: c.session_id,
                ciphertext: c.ciphertext,
                sender_key: c.sender_key,
                backup_tried: false,
            }),
        }),
        _ => None,
    }
}

/// Parse a `GET /rooms/{id}/messages` response. Its `chunk` is newest-first
/// (dir=b); the returned messages are ordered oldest-first for display.
pub fn parse_messages_chunk(body: &str) -> Vec<Message> {
    #[derive(Deserialize)]
    struct Chunk {
        #[serde(default)]
        chunk: Vec<Lenient<Event>>,
    }
    let Ok(c) = serde_json::from_str::<Chunk>(body) else {
        return Vec::new();
    };
    let mut out: Vec<Message> = parsed(&c.chunk).filter_map(parse_message_event).collect();
    out.reverse();
    out
}

/// Parse a `rooms.invite` entry from its stripped `invite_state` events: room
/// name (if any) and member identities, flagged as a pending invitation.
fn parse_invite(id: &str, room: &InvitedRoom) -> RoomUpdate {
    let events = || parsed(&room.invite_state.events);
    let mut members = Vec::new();
    let mut member_names: Vec<(String, String)> = Vec::new();
    let mut encrypted = false;
    let mut inviter = String::new();
    for e in events() {
        if e.ty == "m.room.encryption" {
            encrypted = true;
        }
        if e.ty != "m.room.member" {
            continue;
        }
        let Some(uid) = e.state_key.as_deref().filter(|u| !u.is_empty()) else {
            continue;
        };
        let content = e.content::<MemberContent>();
        if content.as_ref().is_some_and(|c| c.membership == "invite") {
            inviter = e.sender.clone();
        }
        let dn = content.and_then(|c| c.displayname).unwrap_or_default();
        if !members.iter().any(|m| m == uid) {
            members.push(uid.to_string());
        }
        if !member_names.iter().any(|(u, _)| u == uid) {
            member_names.push((uid.to_string(), dn));
        }
    }
    RoomUpdate {
        id: id.to_string(),
        name: name_from_events(events()),
        encrypted,
        rotation: None,
        messages: Vec::new(),
        members,
        left_members: Vec::new(),
        member_names,
        last_ts: 0,
        invited: true,
        inviter,
    }
}

/// Joined member MXIDs from a `GET /rooms/{id}/members?membership=join` body.
pub fn parse_members(body: &str) -> Vec<String> {
    #[derive(Deserialize)]
    struct Members {
        #[serde(default)]
        chunk: Vec<Lenient<Event>>,
    }
    serde_json::from_str::<Members>(body)
        .map(|m| {
            parsed(&m.chunk)
                .filter_map(|e| e.state_key.clone())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Extract every `(key_id, ciphertext, iv, mac)` entry from an
/// `m.secret_storage.v1.aes-hmac-sha2` account-data secret. A secret can hold
/// more than one entry (e.g. after a recovery-key rotation, keyed by SSSS key
/// id), so callers try each until one MAC-verifies. Empty when none are usable.
pub fn parse_ssss_secret(body: &str) -> Vec<(String, String, String, String)> {
    #[derive(Deserialize)]
    struct Entry {
        ciphertext: String,
        iv: String,
        mac: String,
    }
    #[derive(Deserialize)]
    struct Secret {
        #[serde(default)]
        encrypted: BTreeMap<String, Lenient<Entry>>,
    }
    let Ok(secret) = serde_json::from_str::<Secret>(body) else {
        return Vec::new();
    };
    secret
        .encrypted
        .into_iter()
        .filter_map(|(id, e)| e.0.map(|e| (id, e.ciphertext, e.iv, e.mac)))
        .collect()
}

/// A recipient device's identity keys from `/keys/query`.
pub struct DeviceKey {
    pub user_id: String,
    pub device_id: String,
    pub curve25519: String,
    pub ed25519: String,
}

pub fn parse_keys_query(body: &str) -> Vec<DeviceKey> {
    #[derive(Deserialize)]
    struct Device {
        #[serde(default)]
        keys: BTreeMap<String, String>,
    }
    #[derive(Deserialize)]
    struct Query {
        #[serde(default)]
        device_keys: BTreeMap<String, BTreeMap<String, Lenient<Device>>>,
    }
    let Ok(q) = serde_json::from_str::<Query>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (user_id, devices) in q.device_keys {
        for (device_id, dk) in devices {
            let Some(dk) = dk.0 else { continue };
            let curve = dk.keys.get(&alloc::format!("curve25519:{}", device_id));
            let ed = dk.keys.get(&alloc::format!("ed25519:{}", device_id));
            if let (Some(curve), Some(ed)) = (curve, ed) {
                out.push(DeviceKey {
                    user_id: user_id.clone(),
                    curve25519: curve.clone(),
                    ed25519: ed.clone(),
                    device_id,
                });
            }
        }
    }
    out
}

/// A claimed one-time key from `/keys/claim`, addressed by user+device.
pub struct ClaimedOtk {
    pub user_id: String,
    pub device_id: String,
    pub key: String,
}

pub fn parse_keys_claim(body: &str) -> Vec<ClaimedOtk> {
    #[derive(Deserialize)]
    struct Key {
        key: String,
    }
    #[derive(Deserialize)]
    struct Claim {
        #[serde(default)]
        one_time_keys: BTreeMap<String, BTreeMap<String, BTreeMap<String, Lenient<Key>>>>,
    }
    let Ok(c) = serde_json::from_str::<Claim>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (user_id, devices) in c.one_time_keys {
        for (device_id, keys) in devices {
            // One entry, keyed "signed_curve25519:<id>".
            if let Some(k) = keys.into_values().find_map(|k| k.0) {
                out.push(ClaimedOtk {
                    user_id: user_id.clone(),
                    device_id,
                    key: k.key,
                });
            }
        }
    }
    out
}

/// `session_data` of one Megolm session from
/// `GET /room_keys/keys/{roomId}/{sessionId}`.
#[derive(Deserialize)]
pub struct BackupSession {
    pub ciphertext: String,
    pub mac: String,
    pub ephemeral: String,
}

/// Parse a `KeyBackupData` body, `None` without a complete `session_data`.
pub fn parse_backup_session(body: &str) -> Option<BackupSession> {
    #[derive(Deserialize)]
    struct KeyBackupData {
        session_data: BackupSession,
    }
    serde_json::from_str::<KeyBackupData>(body)
        .ok()
        .map(|d| d.session_data)
}

pub fn parse_sync(body: &str) -> Option<SyncResult> {
    #[derive(Deserialize, Default)]
    struct Rooms {
        #[serde(default)]
        join: BTreeMap<String, JoinedRoom>,
        #[serde(default)]
        invite: BTreeMap<String, InvitedRoom>,
        #[serde(default)]
        leave: BTreeMap<String, IgnoredAny>,
    }
    #[derive(Deserialize, Default)]
    struct OtkCounts {
        signed_curve25519: Option<u32>,
    }
    #[derive(Deserialize)]
    struct Sync {
        #[serde(default)]
        next_batch: String,
        #[serde(default)]
        rooms: Rooms,
        #[serde(default)]
        to_device: Events,
        #[serde(default)]
        device_one_time_keys_count: OtkCounts,
        device_unused_fallback_key_types: Option<Vec<String>>,
    }
    let v: Sync = serde_json::from_str(body).ok()?;
    let mut rooms: Vec<RoomUpdate> = v
        .rooms
        .join
        .iter()
        .map(|(id, r)| parse_room(id, r))
        .collect();
    rooms.extend(v.rooms.invite.iter().map(|(id, r)| parse_invite(id, r)));
    Some(SyncResult {
        next_batch: v.next_batch,
        rooms,
        to_device: parse_to_device(&v.to_device),
        otk_count: v.device_one_time_keys_count.signed_curve25519,
        fallback_key_unused: v
            .device_unused_fallback_key_types
            .map(|t| t.iter().any(|a| a == "signed_curve25519")),
        left: v.rooms.leave.into_keys().collect(),
    })
}

/// Extract Olm-encrypted to-device payloads (`m.room.encrypted` /
/// `m.olm.v1.curve25519-aes-sha2`) from a `/sync` response, one entry per
/// recipient ciphertext slot.
fn parse_to_device(events: &Events) -> Vec<ToDeviceOlm> {
    #[derive(Deserialize)]
    struct OlmCiphertext {
        #[serde(rename = "type", default)]
        msg_type: u8,
        body: String,
    }
    #[derive(Deserialize)]
    struct OlmContent {
        algorithm: String,
        sender_key: String,
        #[serde(default)]
        ciphertext: BTreeMap<String, Lenient<OlmCiphertext>>,
    }
    let mut out = Vec::new();
    for e in parsed(&events.events).filter(|e| e.ty == "m.room.encrypted") {
        let Some(content) = e
            .content::<OlmContent>()
            .filter(|c| c.algorithm == "m.olm.v1.curve25519-aes-sha2")
        else {
            continue;
        };
        for (recipient_curve, entry) in content.ciphertext {
            if let Some(ct) = entry.0 {
                out.push(ToDeviceOlm {
                    sender_key: content.sender_key.clone(),
                    recipient_curve,
                    msg_type: ct.msg_type,
                    body: ct.body,
                });
            }
        }
    }
    out
}

/// A Megolm room key from a decrypted `m.room_key` to-device event.
pub struct RoomKey {
    pub room_id: String,
    pub session_id: String,
    pub session_key: String,
}

/// Extract the room key from a decrypted `m.room_key` to-device event, or
/// `None` if it is not a Megolm room key.
pub fn parse_room_key(plain: &str) -> Option<RoomKey> {
    #[derive(Deserialize)]
    struct Content {
        algorithm: String,
        room_id: String,
        session_id: String,
        session_key: String,
    }
    #[derive(Deserialize)]
    struct ToDevice {
        #[serde(rename = "type")]
        ty: String,
        content: Content,
    }
    let v: ToDevice = serde_json::from_str(plain).ok()?;
    if v.ty != "m.room_key" || v.content.algorithm != "m.megolm.v1.aes-sha2" {
        return None;
    }
    Some(RoomKey {
        room_id: v.content.room_id,
        session_id: v.content.session_id,
        session_key: v.content.session_key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_handles_quotes_and_controls() {
        assert_eq!(json_escape("a\"b\\c"), "a\\\"b\\\\c");
        assert_eq!(json_escape("x\ny"), "x\\ny");
        assert_eq!(json_escape("\u{1}"), "\\u0001");
    }

    #[test]
    fn urlencode_encodes_room_id() {
        assert_eq!(urlencode("!abc:srv.org"), "%21abc%3Asrv.org");
        assert_eq!(urlencode("plain-9_.~"), "plain-9_.~");
    }

    #[test]
    fn short_sender_strips() {
        assert_eq!(short_sender("@alice:example.org"), "alice");
        assert_eq!(short_sender("bob"), "bob");
    }

    #[test]
    fn display_sender_shows_foreign_servers_in_full() {
        assert_eq!(
            display_sender("@alice:hs.example", "@me:HS.example"),
            "alice"
        );
        assert_eq!(
            display_sender("@alice:evil.org", "@me:hs.example"),
            "@alice:evil.org"
        );
        assert_eq!(
            display_sender("@alice:hs.example:8448", "@me:hs.example"),
            "@alice:hs.example:8448"
        );
        assert_eq!(printable("a\nb\u{1b}[2Jc\u{85}"), "a b [2Jc ");
    }

    #[test]
    fn parse_invite_names_the_inviter() {
        let body = r#"{"next_batch":"s","rooms":{"invite":{"!i:s":{"invite_state":{"events":[
            {"type":"m.room.name","sender":"@eve:evil.org","state_key":"","content":{"name":"Alice"}},
            {"type":"m.room.member","sender":"@eve:evil.org","state_key":"@me:s","content":{"membership":"invite"}}
        ]}}}}}"#;
        let room = &parse_sync(body).unwrap().rooms[0];
        assert!(room.invited);
        assert_eq!(room.name.as_deref(), Some("Alice"));
        assert_eq!(room.inviter, "@eve:evil.org");
    }

    #[test]
    fn parse_login_reads_fields() {
        let body = r#"{"user_id":"@a:s","device_id":"D1","access_token":"tok"}"#;
        let r = parse_login(body).unwrap();
        assert_eq!(r.user_id, "@a:s");
        assert_eq!(r.device_id, "D1");
        assert_eq!(r.token, "tok");
        assert!(parse_login(r#"{"device_id":"D1"}"#).is_none());
    }

    #[test]
    fn parse_sync_extracts_rooms_and_text() {
        let body = r#"{
          "next_batch":"s2",
          "rooms":{"join":{
            "!r:srv":{
              "state":{"events":[{"type":"m.room.name","content":{"name":"Lobby"}}]},
              "timeline":{"events":[
                {"type":"m.room.message","sender":"@bob:srv","content":{"msgtype":"m.text","body":"hi"}},
                {"type":"m.room.message","sender":"@bob:srv","content":{"msgtype":"m.image","body":"pic"}}
              ]}
            }
          }}
        }"#;
        let r = parse_sync(body).unwrap();
        assert_eq!(r.next_batch, "s2");
        assert_eq!(r.fallback_key_unused, None);
        assert_eq!(r.rooms.len(), 1);
        let room = &r.rooms[0];
        assert_eq!(room.id, "!r:srv");
        assert_eq!(room.name.as_deref(), Some("Lobby"));
        assert!(!room.encrypted);
        assert_eq!(room.messages.len(), 1); // only the m.text, not the image
        assert_eq!(room.messages[0].sender, "@bob:srv");
        assert_eq!(room.messages[0].body, "hi");
    }

    #[test]
    fn parse_sync_marks_encrypted_and_captures_payload() {
        let body = r#"{"next_batch":"s","device_unused_fallback_key_types":["signed_curve25519"],"rooms":{"join":{"!e:s":{
            "state":{"events":[{"type":"m.room.encryption","content":{}}]},
            "timeline":{"events":[{"type":"m.room.encrypted","sender":"@c:s","content":{"session_id":"SID","ciphertext":"CT"}}]}
        }}}}"#;
        let r = parse_sync(body).unwrap();
        assert_eq!(r.fallback_key_unused, Some(true));
        let room = &r.rooms[0];
        assert!(room.encrypted);
        assert_eq!(room.rotation, Some(Rotation::default()));
        assert_eq!(room.messages.len(), 1);
        let m = &room.messages[0];
        assert!(m.encrypted);
        let enc = m.enc.as_ref().unwrap();
        assert_eq!(enc.session_id, "SID");
        assert_eq!(enc.ciphertext, "CT");
    }

    #[test]
    fn parse_sync_names_dm_from_heroes() {
        // No m.room.name -> derive from hero's display name.
        let body = r#"{"next_batch":"s","rooms":{"join":{"!dm:s":{
            "summary":{"m.heroes":["@krim:matrix.krim.dev"]},
            "state":{"events":[{"type":"m.room.member","state_key":"@krim:matrix.krim.dev","content":{"membership":"join","displayname":"Krim"}}]},
            "timeline":{"events":[]}
        }}}}"#;
        assert_eq!(
            parse_sync(body).unwrap().rooms[0].name.as_deref(),
            Some("Krim")
        );

        // No display name -> fall back to the localpart.
        let body2 = r#"{"next_batch":"s","rooms":{"join":{"!dm:s":{
            "summary":{"m.heroes":["@krim:matrix.krim.dev"]},
            "timeline":{"events":[]}
        }}}}"#;
        assert_eq!(
            parse_sync(body2).unwrap().rooms[0].name.as_deref(),
            Some("krim")
        );
    }

    #[test]
    fn parse_sync_tracks_members_leaving() {
        let body = r#"{"next_batch":"s","rooms":{"join":{"!r:s":{
            "state":{"events":[
                {"type":"m.room.member","state_key":"@a:s","content":{"membership":"join"}},
                {"type":"m.room.member","state_key":"@b:s","content":{"membership":"join"}}
            ]},
            "timeline":{"events":[
                {"type":"m.room.member","state_key":"@b:s","content":{"membership":"leave"}}
            ]}
        }}}}"#;
        let room = &parse_sync(body).unwrap().rooms[0];
        assert_eq!(room.members, alloc::vec!["@a:s".to_string()]);
        assert_eq!(room.left_members, alloc::vec!["@b:s".to_string()]);
    }

    #[test]
    fn parse_sync_drops_only_malformed_events_and_skips_unknown_fields() {
        let body = r#"{"next_batch":"s","x":[0,0,0],"rooms":{"join":{"!r:s":{
            "timeline":{"events":[
                {"type":"m.room.message","sender":"@a:s","content":{"msgtype":"m.text","body":5}},
                {"type":"m.room.message","sender":"@b:s","content":{"msgtype":"m.text","body":"ok","pad":[0,0]}},
                7,
                {"type":"m.room.member","state_key":"@c:s","content":{"membership":"join","displayname":null}}
            ]}
        }}},"to_device":{"events":[{"type":"m.room.encrypted","content":"junk"}]}}"#;
        let r = parse_sync(body).unwrap();
        let room = &r.rooms[0];
        assert_eq!(room.messages.len(), 1);
        assert_eq!(room.messages[0].body, "ok");
        assert_eq!(room.members, alloc::vec!["@c:s".to_string()]);
        assert!(r.to_device.is_empty());
    }

    #[test]
    fn parse_members_reads_state_keys() {
        let body =
            r#"{"chunk":[{"type":"m.room.member","state_key":"@a:s"},{"state_key":"@b:s"}]}"#;
        assert_eq!(
            parse_members(body),
            alloc::vec!["@a:s".to_string(), "@b:s".to_string()]
        );
    }

    #[test]
    fn parse_room_key_requires_room_id() {
        let plain = r#"{"type":"m.room_key","content":{"algorithm":"m.megolm.v1.aes-sha2","room_id":"!r:s","session_id":"S","session_key":"K"}}"#;
        let k = parse_room_key(plain).unwrap();
        assert_eq!(
            (
                k.room_id.as_str(),
                k.session_id.as_str(),
                k.session_key.as_str()
            ),
            ("!r:s", "S", "K")
        );
        let no_room = r#"{"type":"m.room_key","content":{"algorithm":"m.megolm.v1.aes-sha2","session_id":"S","session_key":"K"}}"#;
        assert!(parse_room_key(no_room).is_none());
    }

    #[test]
    fn parse_backup_version_reads_the_public_key() {
        let v = parse_backup_version(
            r#"{"algorithm":"m.megolm_backup.v1.curve25519-aes-sha2","auth_data":{"public_key":"PK","signatures":{}},"count":1,"etag":"e","version":"3"}"#,
        )
        .unwrap();
        assert_eq!((v.version.as_str(), v.public_key.as_str()), ("3", "PK"));
        assert!(parse_backup_version(r#"{"version":"3"}"#).is_none());
    }

    #[test]
    fn parse_backup_session_reads_session_data() {
        let body = r#"{"first_message_index":0,"forwarded_count":0,"is_verified":false,
            "session_data":{"ciphertext":"C","mac":"M","ephemeral":"E"}}"#;
        let s = parse_backup_session(body).unwrap();
        assert_eq!(
            (s.ciphertext.as_str(), s.mac.as_str(), s.ephemeral.as_str()),
            ("C", "M", "E")
        );
        assert!(parse_backup_session(r#"{"session_data":{"ciphertext":"C","mac":"M"}}"#).is_none());
        assert!(parse_backup_session(r#"{"errcode":"M_NOT_FOUND"}"#).is_none());
    }
}
