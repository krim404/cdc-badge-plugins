//! \file
//! \brief Matrix chat client plugin: plaintext and end-to-end encrypted rooms.
//!
//! UI: a room list with a `[3]` menu (Join room / New room / Leave room, Accept /
//! Reject invite for a pending invitation, System); in the chat `[3]` offers
//! Invite. Selecting a room
//! opens the chat as a plugin-drawn canvas (bottom-anchored, newest at the
//! bottom); `Y` opens the reply T9 and `Y` again sends, `N` returns to the list,
//! `2`/`8` scroll the history. The System screen holds username, password (rmem),
//! server URL and the E2EE recovery key.
//!
//! Key routing: the chat canvas owns its keys via the canvas key callback
//! (`ACT_CHAT_KEY`, `user_data` = ASCII key code), which keeps the chat visible across
//! presses. The room list uses the EventBus subscription
//! (`plugin_on_action(ACT_KEY_EVENT, 0, ascii_char)`) for the `[1]` sync.

// This crate links vodozemac, which needs std; hence no `#![no_std]` here.
// `extern crate alloc` is kept so the `alloc::` paths in the submodules stay
// valid unchanged.
extern crate alloc;

use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use cdc_badge_plugin::{event, i18n, log, plugin_main, time, ui, PluginCell, Result};

mod actions;
mod client;
mod crypto;
mod json;
mod model;
mod store;
mod ui_views;

#[cfg(target_arch = "wasm32")]
mod getrandom_shim;

#[cfg(test)]
mod host_test_stubs;
#[cfg(test)]
mod store_test_stubs;

use actions::*;
use model::{Room, Session, RETAIN};

plugin_main!();

const TAG: &str = "matrix";

// ASCII codes the EventBus reports in `user_data` for the keypad.
const KEY_Y: u32 = b'Y' as u32;
const KEY_N: u32 = b'N' as u32;
const KEY_SYNC: u32 = b'1' as u32;
const KEY_UP: u32 = b'2' as u32;
const KEY_DOWN: u32 = b'8' as u32;
const KEY_MENU: u32 = b'3' as u32;

/// Which plugin screen is currently on top; drives key routing.
#[derive(Clone, Copy, PartialEq)]
enum View {
    RoomList,
    System,
    Chat,
    /// A T9 input is open (reply over the chat, or join/new room over the list);
    /// non-pollable so the auto-poll does not redraw underneath it.
    Composing,
    /// A System-config field editor (T9 / password) is open over the system list.
    EditingField,
}

static SESSION: PluginCell<Option<Session>> = PluginCell::new(None);
static ROOMS: PluginCell<Vec<Room>> = PluginCell::new(Vec::new());
static OPEN_ROOM: PluginCell<Option<String>> = PluginCell::new(None);
static MENU_TARGET: PluginCell<Option<String>> = PluginCell::new(None);
static PENDING_DELETE: PluginCell<Option<String>> = PluginCell::new(None);
static VIEW: PluginCell<View> = PluginCell::new(View::RoomList);
static TXN: PluginCell<u64> = PluginCell::new(0);
static CRYPTO: PluginCell<Option<crypto::Crypto>> = PluginCell::new(None);
static UPLOADED: PluginCell<bool> = PluginCell::new(false);
/// Last server-side unclaimed one-time-key count (from `/sync`), driving
/// count-based replenishment so we never re-upload keys the server still holds.
static OTK_COUNT: PluginCell<u32> = PluginCell::new(0);
/// True when `/sync` reports fallback keys and none of ours is unused, so the
/// next upload carries a new fallback key.
static FALLBACK_NEEDED: PluginCell<bool> = PluginCell::new(false);
/// Hash of the session snapshot last written to NVS, so unchanged state is never
/// rewritten (avoids flash wear from repeated opens/syncs).
static CRYPTO_HASH: PluginCell<u64> = PluginCell::new(0);
/// Uptime (ms) of the last auto-refresh poll; throttles the poll timer.
static LAST_POLL_MS: PluginCell<u64> = PluginCell::new(0);
/// Failed syncs in a row, at most [`POLL_BACKOFF_STEPS`]; each doubles the
/// auto-refresh interval.
static SYNC_FAILS: PluginCell<u32> = PluginCell::new(0);
/// True after the server refused the access token, until a sync succeeds:
/// the auto-refresh stops until the user logs in again.
static SESSION_EXPIRED: PluginCell<bool> = PluginCell::new(false);
/// Chat scroll offset in lines, counted up from the newest message (0 = bottom).
static SCROLL: PluginCell<usize> = PluginCell::new(0);
/// Pending background room-key distributions, processed in chunks across
/// ticks, oldest first.
static PENDING_DIST: PluginCell<VecDeque<PendingDist>> = PluginCell::new(VecDeque::new());
/// Ids of rooms known to be encrypted, oldest first, mirrored in NVS within
/// its size bound. Plaintext never goes into a room listed here. A room leaves
/// the set only to make space, and only once the account is known to have left
/// it.
static ENCRYPTED_ROOMS: PluginCell<Vec<String>> = PluginCell::new(Vec::new());
/// True once a full sync in this run has listed every joined and invited room
/// in [`ROOMS`], so a room missing there has been left.
static ROOMS_COMPLETE: PluginCell<bool> = PluginCell::new(false);

/// Auto-refresh interval of the open chat. Short enough that new messages
/// surface without a manual sync; `/sync` uses `timeout=0`, so each poll is a
/// snapshot that holds the plugin only for one request.
const CHAT_POLL_MS: u64 = 6_000;
/// Auto-refresh interval of the room list.
const LIST_POLL_MS: u64 = 30_000;
/// Longest auto-refresh interval, reached by doubling after failed syncs.
const POLL_MAX_MS: u64 = 120_000;
/// Doublings after which the interval of either view has reached
/// [`POLL_MAX_MS`].
const POLL_BACKOFF_STEPS: u32 = 5;
/// Replenish one-time keys when the server holds fewer than this many; one upload
/// adds up to [`OTK_BATCH`], keeping the server-side pool under the 50-key cap.
const OTK_TARGET: u32 = 20;
/// One-time keys generated per replenishment, fewer once the account holds its
/// cap of private one-time keys.
const OTK_BATCH: usize = 30;
/// Recipient devices processed per tick during room-key distribution. One fresh
/// Olm session (X25519 + ratchet + AES, all in wasm) per device costs tens of
/// millions of instructions; four stay safely under WAMR's per-call limit (500M)
/// and cut the tick count (~10 ticks for 39 devices). Past the limit the call
/// traps and the host unloads the plugin, so staying under it is mandatory.
/// Each tick blocks input/GUI for its duration (plugin_on_tick shares the host
/// call_mutex with key dispatch), so this is a balance, not to be raised freely.
const DIST_CHUNK: usize = 4;
/// Attempts per `sendToDevice` chunk before its recipients are given up.
const DIST_MAX_RETRIES: u8 = 3;
/// Session keys asked of the server-side key backup per decrypt pass. Each
/// costs one HTTP request and one X25519 decryption in wasm; the pass runs in
/// the same host call as the sync, under WAMR's per-call instruction limit.
const BACKUP_FETCH_MAX: usize = 4;

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn set_view(v: View) {
    *VIEW.borrow_mut() = v;
}

/// Add `room_id`, a room the account is in or just created, to the persisted
/// set of encrypted rooms. When the stored set is full, the oldest rooms the
/// account has left make space; a room it is still in is never dropped. A room
/// that still does not fit stays known for this run only.
fn mark_encrypted(room_id: &str) {
    let mut known = ENCRYPTED_ROOMS.borrow_mut();
    if known.iter().any(|id| id == room_id) {
        return;
    }
    known.push(room_id.to_string());
    let left = |id: &str| {
        *ROOMS_COMPLETE.borrow() && id != room_id && !ROOMS.borrow().iter().any(|r| r.id == id)
    };
    loop {
        match store::save_encrypted_rooms(&known) {
            Ok(()) => return,
            Err(cdc_badge_plugin::Error::NoMemory) => match known.iter().position(|id| left(id)) {
                Some(i) => {
                    known.remove(i);
                }
                None => break,
            },
            Err(_) => break,
        }
    }
    log::error(TAG, "encrypted room set: nvs write failed");
}

fn is_encrypted(room_id: &str) -> bool {
    ENCRYPTED_ROOMS.borrow().iter().any(|id| id == room_id)
}

/// Load (or create + persist) the Olm account and attach the backup decryptor
/// if a recovery key is set. A live instance is kept as is (its sessions are
/// newer than the persisted snapshot); only the backup setup is repeated, and
/// stored encrypted messages ask the backup again. A stored account or session
/// snapshot that cannot be read or unsealed is returned as an `Err` with crypto
/// left uninitialised, so nothing overwrites it.
fn init_crypto() -> Result<()> {
    if CRYPTO.borrow().is_some() {
        setup_backup()?;
        retry_backup_keys();
        return Ok(());
    }
    let mut c = match store::load_account()? {
        Some(pickle) => match crypto::Crypto::from_account_pickle(&pickle) {
            Some(c) => c,
            None => {
                // A sealed account exists but does not parse. Creating a fresh
                // one would rotate the device identity and break every existing
                // session and the server's view of our keys. Refuse and leave
                // crypto uninitialised; the user can reset the module.
                log::error(
                    TAG,
                    "account present but unreadable; refusing to rotate identity",
                );
                return Ok(());
            }
        },
        None => {
            let fresh = crypto::Crypto::create();
            if !fresh
                .account_pickle()
                .is_some_and(|p| store::save_account(&p))
            {
                return ui::push_toast(i18n::tr_key("crypto_init_failed"), ui::UI_ICON_ERROR, 2500);
            }
            fresh
        }
    };
    // Restore persisted sessions so a reboot skips the backup fetch and reuses
    // existing inbound room keys.
    if let Some(state) = store::load_crypto_state()? {
        c.import_state(&state);
        // Seed the dedup hash with the on-disk state so an unchanged session
        // snapshot is never rewritten on subsequent opens.
        *CRYPTO_HASH.borrow_mut() = fnv1a(&state);
    }
    *CRYPTO.borrow_mut() = Some(c);
    // Derive the real backup key from the recovery key via SSSS; session keys
    // are fetched from the backup when a message needs them.
    setup_backup()
}

/// Recover the Megolm-backup private key from the stored recovery (SSSS) key:
/// fetch the `m.megolm_backup.v1` account-data secret and decrypt it with the
/// SSSS key, then arm the backup decryptor. No-op without a recovery key.
fn setup_backup() -> Result<()> {
    let reckey = match store::load_recovery_key()? {
        Some(k) if !k.is_empty() => k,
        _ => return Ok(()),
    };
    let ssss = match crypto::parse_recovery_key(&reckey) {
        Some(k) => k,
        None => {
            log::warn(TAG, "recovery key malformed");
            return Ok(());
        }
    };
    let sess = match SESSION.borrow().clone() {
        Some(s) => s,
        None => return Ok(()),
    };
    let body = match client::account_data(&sess, "m.megolm_backup.v1") {
        Some(b) => b,
        None => return Ok(()),
    };
    // The secret may carry several entries (one per SSSS key id, e.g. after a
    // recovery-key rotation); only the matching recovery key MAC-verifies one.
    for (_, ct, iv, mac) in &json::parse_ssss_secret(&body) {
        if let Some(key) = crypto::ssss_decrypt_backup_key(&ssss, ct, iv, mac) {
            if let Some(c) = CRYPTO.borrow_mut().as_mut() {
                c.set_backup_key(&key);
            }
            log::info(TAG, "backup key ready");
            return Ok(());
        }
    }
    log::warn(TAG, "SSSS decrypt failed (wrong recovery key?)");
    Ok(())
}

/// Persist the account (sealed, within [`store::ACCOUNT_PICKLE_MAX`]) and mark
/// it saved. False, with nothing marked, when it does not serialize or the
/// write fails.
fn save_account() -> bool {
    let pickle = CRYPTO.borrow().as_ref().and_then(|c| c.account_pickle());
    if !pickle.is_some_and(|p| store::save_account(&p)) {
        return false;
    }
    if let Some(c) = CRYPTO.borrow_mut().as_mut() {
        c.mark_account_saved();
    }
    true
}

/// Persist the account once a one-time key was used and the session snapshot
/// (sealed, within [`store::CRYPTO_STATE_MAX`]) to NVS, the snapshot only when
/// it changed since the last successful write - keeps repeated opens/syncs from
/// wearing flash. A failed write shows a toast and is retried on the next call.
fn persist_crypto() {
    let (bytes, account_dirty) = match CRYPTO.borrow_mut().as_mut() {
        Some(c) => (c.export_state(store::CRYPTO_STATE_MAX), c.account_dirty()),
        None => return,
    };
    let mut saved = !account_dirty || save_account();
    if let Some(bytes) = bytes {
        let hash = fnv1a(&bytes);
        if hash != *CRYPTO_HASH.borrow() {
            if store::save_crypto_state(&bytes) {
                *CRYPTO_HASH.borrow_mut() = hash;
            } else {
                saved = false;
            }
        }
    } else {
        saved = false;
    }
    if !saved {
        log::if_err(
            TAG,
            ui::push_toast(i18n::tr_key("crypto_init_failed"), ui::UI_ICON_ERROR, 2500),
        );
    }
}

/// Let every stored encrypted message ask the key backup for its session key
/// again on the next decrypt pass.
fn retry_backup_keys() {
    for room in ROOMS.borrow_mut().iter_mut() {
        for enc in room.messages.iter_mut().filter_map(|m| m.enc.as_mut()) {
            enc.backup_tried = false;
        }
    }
}

/// Import the Megolm session `session_id` of `room_id` from the server-side key
/// backup. `version` caches the trusted backup version for one decrypt pass and
/// is looked up on first use.
fn import_backup_key(
    sess: &Session,
    version: &mut Option<Option<String>>,
    room_id: &str,
    session_id: &str,
) -> bool {
    let Some(v) = version.get_or_insert_with(|| backup_version(sess)).clone() else {
        return false;
    };
    let Some(entry) = client::backup_session(sess, &v, room_id, session_id) else {
        return false;
    };
    CRYPTO.borrow_mut().as_mut().is_some_and(|c| {
        c.import_backup_session(
            room_id,
            session_id,
            &entry.ciphertext,
            &entry.mac,
            &entry.ephemeral,
        )
    })
}

/// Decrypt the stored Megolm events of every room, the open room first. The key
/// of a session that is not held is asked of the key backup once per message,
/// for at most [`BACKUP_FETCH_MAX`] sessions per pass; the rest follow on later
/// passes. Imported keys are persisted. Decrypting leaves the persisted session
/// state unchanged; message indices are not tracked, a replayed event shows
/// again.
fn decrypt_pending() {
    let Some(sess) = SESSION.borrow().clone() else {
        return;
    };
    let armed = CRYPTO.borrow().as_ref().is_some_and(|c| c.has_backup());
    let open = OPEN_ROOM.borrow().clone();
    let mut version = None;
    let mut asked: Vec<String> = Vec::new();
    let mut imported = 0u32;
    let mut rooms = ROOMS.borrow_mut();
    let mut order: Vec<usize> = (0..rooms.len()).collect();
    order.sort_by_key(|&i| open.as_deref() != Some(rooms[i].id.as_str()));
    for i in order {
        let room = &mut rooms[i];
        for m in room.messages.iter_mut() {
            let Some(enc) = m.enc.as_mut() else {
                continue;
            };
            let held = CRYPTO
                .borrow()
                .as_ref()
                .is_some_and(|c| c.holds_session(&enc.session_id));
            if armed && !held && !enc.backup_tried {
                if asked.contains(&enc.session_id) {
                    enc.backup_tried = true;
                } else if asked.len() < BACKUP_FETCH_MAX {
                    asked.push(enc.session_id.clone());
                    enc.backup_tried = true;
                    if import_backup_key(&sess, &mut version, &room.id, &enc.session_id) {
                        imported += 1;
                    }
                }
            }
            let body = CRYPTO.borrow_mut().as_mut().and_then(|c| {
                c.decrypt_megolm(&enc.session_id, &enc.ciphertext, &room.id, &enc.sender_key)
            });
            if let Some(body) = body {
                m.body = body;
                m.encrypted = false;
                m.enc = None;
            }
        }
    }
    drop(rooms);
    if imported > 0 {
        let held = CRYPTO.borrow().as_ref().map_or(0, |c| c.session_count());
        log::info(
            TAG,
            &alloc::format!("backup: {} keys imported, {} held", imported, held),
        );
        persist_crypto();
    }
}

/// Version of the server-side key backup when its `auth_data.public_key` is the
/// public half of the armed backup key, `None` otherwise (no backup key, no
/// backup, or a backup this recovery key does not open).
fn backup_version(sess: &Session) -> Option<String> {
    let v = client::backup_version(sess)?;
    let own = CRYPTO.borrow().as_ref().and_then(|c| c.backup_public_key());
    if own.as_deref() != Some(v.public_key.as_str()) {
        log::warn(TAG, "backup version: public key is not the recovery key's");
        return None;
    }
    Some(v.version)
}

/// Upload one freshly created room key to the server-side key backup so a device
/// that was offline at send time (or logs in later) can restore it. No-op when
/// no backup key is armed or the server has no backup version for it.
fn backup_room_key(sess: &Session, room_id: &str, session_id: &str) {
    let version = match backup_version(sess) {
        Some(v) => v,
        None => return,
    };
    let blob = CRYPTO
        .borrow()
        .as_ref()
        .and_then(|c| c.backup_session_blob(session_id));
    let (ciphertext, mac, ephemeral) = match blob {
        Some(b) => b,
        None => return,
    };
    let body = alloc::format!(
        "{{\"rooms\":{{\"{room}\":{{\"sessions\":{{\"{sid}\":{{\"first_message_index\":0,\"forwarded_count\":0,\"is_verified\":false,\"session_data\":{{\"ciphertext\":\"{ct}\",\"mac\":\"{mac}\",\"ephemeral\":\"{eph}\"}}}}}}}}}}}}",
        room = json::json_escape(room_id),
        sid = json::json_escape(session_id),
        ct = json::json_escape(&ciphertext),
        mac = json::json_escape(&mac),
        eph = json::json_escape(&ephemeral),
    );
    let _ = client::put_backup_keys(sess, &version, &body);
}

fn next_txn() -> u64 {
    let mut t = TXN.borrow_mut();
    *t += 1;
    time::uptime_ms().wrapping_mul(1000).wrapping_add(*t)
}

/// Homeserver URL as typed, always `https://`: the password and access token
/// travel in every request, so a plain `http://` prefix is upgraded.
fn normalize_server(raw: &str) -> String {
    let s = raw.trim().trim_end_matches('/');
    let host = s.strip_prefix("http://").unwrap_or(s);
    if host.is_empty() {
        String::new()
    } else if host.starts_with("https://") {
        host.to_string()
    } else {
        alloc::format!("https://{}", host)
    }
}

/// True when the account is joined to or invited into `room_id` according to
/// `result` or an earlier sync. Room keys are accepted only for these rooms.
fn member_room(result: &json::SyncResult, room_id: &str) -> bool {
    !result.left.iter().any(|id| id == room_id)
        && (result.rooms.iter().any(|r| r.id == room_id)
            || ROOMS.borrow().iter().any(|r| r.id == room_id))
}

fn render_rooms() -> Result<()> {
    set_view(View::RoomList);
    let logged_in = SESSION.borrow().is_some();
    // ROOMS stays in stable storage order; the list is sorted for display only,
    // with each item keyed by its storage index so a tap always maps back to the
    // same room (see render_room_list / open_chat).
    let rooms = ROOMS.borrow();
    ui_views::render_room_list(&rooms, logged_in)
}

/// Pull `/sync` and merge into [`ROOMS`]. `full` does a full state sync (room
/// names + recent timeline, used on enter) and does not mark rooms unread;
/// incremental syncs ([1] / auto-refresh) mark rooms with new messages unread.
fn sync_now(full: bool) {
    let sess = match SESSION.borrow().clone() {
        Some(s) => s,
        None => return,
    };
    let result = match client::sync(&sess, full) {
        Ok(r) => r,
        Err(e) => return sync_failed(e),
    };
    *SYNC_FAILS.borrow_mut() = 0;
    *SESSION_EXPIRED.borrow_mut() = false;
    let mark_unread = !full;
    // Track the server-side one-time-key count so ensure_uploaded only replenishes
    // when the pool runs low (never re-uploading keys the server already holds).
    if let Some(n) = result.otk_count {
        *OTK_COUNT.borrow_mut() = n;
    }
    if let Some(unused) = result.fallback_key_unused {
        *FALLBACK_NEEDED.borrow_mut() = !unused;
    }
    // The sync token lives in RAM only; every run starts with a full sync.
    if !result.next_batch.is_empty() {
        if let Some(s) = SESSION.borrow_mut().as_mut() {
            s.next_batch = result.next_batch.clone();
        }
    }
    // Import room keys for joined and invited rooms delivered as Olm to-device
    // messages before decrypting the timeline, so events from other senders
    // become readable in this same pass.
    let imported_keys = {
        let mut guard = CRYPTO.borrow_mut();
        match guard.as_mut() {
            Some(c) => {
                let my_curve = c.identity_curve25519();
                let total = result.to_device.len();
                let mut matched = 0u32;
                let mut decrypted = 0u32;
                let mut imported = 0u32;
                for td in result
                    .to_device
                    .iter()
                    .filter(|t| t.recipient_curve == my_curve)
                {
                    matched += 1;
                    if let Some(plain) = c.olm_decrypt(&td.sender_key, td.msg_type, &td.body) {
                        decrypted += 1;
                        if let Some(k) = json::parse_room_key(&plain)
                            .filter(|k| member_room(&result, &k.room_id))
                        {
                            if c.import_room_key(
                                &k.session_id,
                                &k.session_key,
                                &k.room_id,
                                &td.sender_key,
                            ) {
                                imported += 1;
                            }
                        }
                    }
                }
                if total > 0 {
                    log::info(
                        TAG,
                        &alloc::format!(
                            "to_device: {} total, {} for us, {} decrypted, {} keys",
                            total,
                            matched,
                            decrypted,
                            imported
                        ),
                    );
                }
                imported > 0 || c.account_dirty()
            }
            None => false,
        }
    };
    if imported_keys {
        // To-device events are one-shot (the sync token advances past them), so
        // persist freshly imported keys now rather than risk losing them, and
        // the account once a one-time key was used so a reboot never brings it
        // back.
        persist_crypto();
    }
    let invite_count = result.rooms.iter().filter(|r| r.invited).count();
    if invite_count > 0 {
        log::info(
            TAG,
            &alloc::format!("sync: {} invite(s) full={}", invite_count, full),
        );
    }
    // Rooms whose live outbound session must reach members who joined after
    // it was distributed: `(room_id, new members)`.
    let mut late_joiners: Vec<(String, Vec<String>)> = Vec::new();
    // Joined rooms this sync shows as encrypted, recorded once ROOMS is updated.
    let mut newly_encrypted: Vec<String> = Vec::new();
    let mut rooms = ROOMS.borrow_mut();
    for up in result.rooms {
        let idx = rooms.iter().position(|r| r.id == up.id);
        let room = match idx {
            Some(i) => &mut rooms[i],
            None => {
                rooms.push(Room::new(up.id.clone()));
                let last = rooms.len() - 1;
                &mut rooms[last]
            }
        };
        if let Some(name) = up.name {
            room.name = name;
            room.is_dm = false;
        }
        // DM fallback: a room with no name/alias/heroes keeps its id as the
        // display name (Room::new seeds name = id), so resolve it to the other
        // participant and flag it a direct chat for the list icon.
        if room.name == room.id {
            if let Some(label) = up
                .member_names
                .iter()
                .find(|(uid, _)| uid != &sess.user_id)
                .map(|(uid, dn)| {
                    if dn.is_empty() {
                        json::short_sender(uid)
                    } else {
                        dn.clone()
                    }
                })
            {
                room.name = label;
                room.is_dm = true;
            }
        }
        // An invitation carries state the inviter chose; only a joined room
        // enters the persisted set.
        let seen_encrypted = up.encrypted && !up.invited;
        if seen_encrypted {
            newly_encrypted.push(room.id.clone());
        }
        room.encrypted = seen_encrypted || is_encrypted(&room.id);
        if let Some(rotation) = up.rotation {
            room.rotation = rotation;
        }
        // A room appears under rooms.invite while pending, then rooms.join once
        // accepted; track that so the list/menu can offer accept/reject.
        room.invited = up.invited;
        room.inviter = up.inviter;
        let mut joined: Vec<String> = Vec::new();
        for member in up.members {
            if !room.members.contains(&member) {
                room.members.push(member.clone());
                joined.push(member);
            }
        }
        room.members.retain(|m| !up.left_members.contains(m));
        // The local list is lazily loaded; a departed member may never have
        // been in it, so the leave event itself decides.
        let someone_left = !up.left_members.is_empty();
        if room.encrypted {
            let mut guard = CRYPTO.borrow_mut();
            if let Some(c) = guard.as_mut() {
                if someone_left {
                    // The departed member holds the current key: rotate.
                    c.drop_outbound(&room.id);
                } else if !joined.is_empty() && c.outbound_key(&room.id).is_some() {
                    late_joiners.push((room.id.clone(), joined));
                }
            }
        }
        room.last_ts = room.last_ts.max(up.last_ts);
        // Mark unread only for incremental deltas (a full sync re-delivers
        // history and must not flag everything unread).
        let is_open = OPEN_ROOM.borrow().as_deref() == Some(room.id.as_str());
        if mark_unread && !up.messages.is_empty() && !is_open {
            room.unread = true;
        }
        // A full sync carries the recent timeline; replace rather than append so
        // re-entering does not duplicate the last messages.
        if full {
            room.messages.clear();
        }
        model::push_messages(&mut room.messages, up.messages, RETAIN);
    }
    // Drop rooms the server reports as left, so a stale copy cannot linger next
    // to a freshly created room of the same name (re-added by a timeout=0 sync
    // before the leave propagated).
    for id in &result.left {
        rooms.retain(|r| &r.id != id);
    }
    drop(rooms);
    decrypt_pending();
    if full || sess.next_batch.is_empty() {
        *ROOMS_COMPLETE.borrow_mut() = true;
    }
    for id in &newly_encrypted {
        mark_encrypted(id);
    }
    if !result.left.is_empty() {
        if let Some(c) = CRYPTO.borrow_mut().as_mut() {
            for id in &result.left {
                c.forget_room(id);
            }
        }
        persist_crypto();
    }
    if let Some(open) = OPEN_ROOM.borrow().clone() {
        if result.left.iter().any(|id| id == &open) {
            *OPEN_ROOM.borrow_mut() = None;
        }
    }
    for (room_id, members) in late_joiners {
        share_outbound_key(&sess, &room_id, &members);
    }
}

/// Count a failed sync for the poll backoff. A refused access token stops the
/// auto-refresh and tells the user once to log in again.
fn sync_failed(e: client::SyncError) {
    let fails = (*SYNC_FAILS.borrow() + 1).min(POLL_BACKOFF_STEPS);
    *SYNC_FAILS.borrow_mut() = fails;
    if matches!(e, client::SyncError::Unauthorized) && !*SESSION_EXPIRED.borrow() {
        *SESSION_EXPIRED.borrow_mut() = true;
        log::if_err(
            TAG,
            ui::push_toast(i18n::tr_key("session_expired"), ui::UI_ICON_ERROR, 3000),
        );
    }
}

/// Auto-refresh interval of `view`, doubled per failed sync up to
/// [`POLL_MAX_MS`].
fn poll_interval(view: View) -> u64 {
    let base = if matches!(view, View::Chat) {
        CHAT_POLL_MS
    } else {
        LIST_POLL_MS
    };
    (base << *SYNC_FAILS.borrow()).min(POLL_MAX_MS)
}

/// Queue the live outbound room key (at its current index) for `members`.
fn share_outbound_key(sess: &Session, room_id: &str, members: &[String]) {
    let keys = CRYPTO.borrow().as_ref().and_then(|c| {
        c.outbound_key(room_id)
            .map(|(sid, skey)| (sid, skey, c.identity_curve25519(), c.identity_ed25519()))
    });
    if let Some((session_id, session_key, my_curve, my_ed)) = keys {
        enqueue_distribution(
            sess,
            room_id,
            members,
            &session_id,
            &session_key,
            &my_curve,
            &my_ed,
        );
    }
}

fn open_chat(index: u32) -> Result<()> {
    let (id, invited) = match ROOMS.borrow().get(index as usize) {
        Some(r) => (r.id.clone(), r.invited),
        None => return Ok(()),
    };
    // A pending invitation is not joined yet; opening it as a chat would show an
    // unreadable empty room. Prompt to accept the invitation instead.
    if invited {
        return prompt_accept_invite(&id);
    }
    *OPEN_ROOM.borrow_mut() = Some(id.clone());
    set_view(View::Chat);
    *SCROLL.borrow_mut() = 0;
    {
        let mut rooms = ROOMS.borrow_mut();
        if let Some(r) = rooms.iter_mut().find(|r| r.id == id) {
            r.unread = false;
        }
    }
    // A freshly joined room has an empty /sync timeline (sync only carries
    // post-join events); pull recent history once so the chat is not blank.
    let empty = ROOMS
        .borrow()
        .iter()
        .find(|r| r.id == id)
        .map(|r| r.messages.is_empty())
        .unwrap_or(false);
    if empty {
        backfill_history(&id);
    }
    let own = own_user_id();
    let rooms = ROOMS.borrow();
    if let Some(r) = rooms.iter().find(|r| r.id == id) {
        ui_views::push_chat(r, &own)?;
    }
    Ok(())
}

/// MXID of the logged-in account, empty when logged out.
fn own_user_id() -> String {
    SESSION
        .borrow()
        .as_ref()
        .map(|s| s.user_id.clone())
        .unwrap_or_default()
}

/// One-shot history backfill for a room whose `/sync` timeline is empty (e.g.
/// just after joining): pull recent messages via back-pagination and decrypt
/// them.
fn backfill_history(id: &str) {
    let sess = match SESSION.borrow().clone() {
        Some(s) => s,
        None => return,
    };
    let body = match client::room_messages(&sess, id, 20) {
        Some(b) => b,
        None => return,
    };
    let msgs = json::parse_messages_chunk(&body);
    if msgs.is_empty() {
        return;
    }
    if let Some(r) = ROOMS.borrow_mut().iter_mut().find(|r| r.id == id) {
        if r.messages.is_empty() {
            model::push_messages(&mut r.messages, msgs, RETAIN);
        }
    }
    decrypt_pending();
}

/// Confirm dialog to accept a pending invitation, naming the room and the MXID
/// of the inviter.
fn prompt_accept_invite(id: &str) -> Result<()> {
    let label = ROOMS
        .borrow()
        .iter()
        .find(|r| r.id == id)
        .map(|r| {
            if r.inviter.is_empty() {
                r.name.clone()
            } else {
                alloc::format!("{} ({})", r.name, r.inviter)
            }
        })
        .unwrap_or_else(|| id.to_string());
    *MENU_TARGET.borrow_mut() = Some(id.to_string());
    let msg = json::printable(&alloc::format!(
        "{}: {}",
        label,
        i18n::tr_key("invite_confirm")
    ));
    ui::push_confirm(&msg, ui::UI_ICON_ALERT, ACT_INVITE_CONFIRM)
}

/// Join the room in MENU_TARGET (accept its invitation) and refresh the list.
fn accept_invite() -> Result<()> {
    // Clone out of the cells first so no RefCell borrow is held across sync_now
    // (which re-borrows SESSION/ROOMS/CRYPTO).
    let id = MENU_TARGET.borrow().clone();
    let sess = SESSION.borrow().clone();
    if let (Some(id), Some(sess)) = (id, sess) {
        if client::join(&sess, &id).is_some() {
            if let Some(r) = ROOMS.borrow_mut().iter_mut().find(|r| r.id == id) {
                r.invited = false;
            }
            sync_now(true);
            ui::push_toast(i18n::tr_key("joined"), ui::UI_ICON_SUCCESS, 1000)?;
        } else {
            ui::push_toast(i18n::tr_key("join_failed"), ui::UI_ICON_ERROR, 1500)?;
        }
    }
    render_rooms()
}

/// Invite a user (MXID) to the currently open room.
fn invite_user(mxid: &str) -> Result<()> {
    let room = OPEN_ROOM.borrow().clone();
    let sess = SESSION.borrow().clone();
    if let (Some(room), Some(sess)) = (room, sess) {
        if client::invite(&sess, &room, mxid) {
            ui::push_toast(i18n::tr_key("invited"), ui::UI_ICON_SUCCESS, 1000)?;
        } else {
            ui::push_toast(i18n::tr_key("invite_failed"), ui::UI_ICON_ERROR, 1500)?;
        }
    }
    Ok(())
}

fn ctx_pick(item: u32) -> Result<()> {
    match item {
        CTX_JOIN => {
            ui::push_t9_input(
                i18n::tr_key("new_room_prompt"),
                None,
                200,
                ACT_NEW_ROOM_DONE,
            )?;
            // Suppress the auto-poll / list re-render while the T9 is open.
            set_view(View::Composing);
        }
        CTX_CREATE => {
            ui::push_t9_input(
                i18n::tr_key("create_prompt"),
                None,
                200,
                ACT_CREATE_ROOM_DONE,
            )?;
            set_view(View::Composing);
        }
        CTX_INVITE => {
            ui::push_t9_input(
                i18n::tr_key("invite_user_prompt"),
                None,
                200,
                ACT_INVITE_USER_DONE,
            )?;
            set_view(View::Composing);
        }
        CTX_ACCEPT => accept_invite()?,
        CTX_REJECT => {
            let id = MENU_TARGET.borrow().clone();
            if let Some(id) = id {
                if let Some(sess) = SESSION.borrow().clone() {
                    let _ = client::leave(&sess, &id);
                }
                ROOMS.borrow_mut().retain(|r| r.id != id);
            }
            render_rooms()?;
        }
        CTX_DELETE => {
            if let Some(id) = MENU_TARGET.borrow().clone() {
                let name = ROOMS
                    .borrow()
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.name.clone())
                    .unwrap_or_else(|| id.clone());
                *PENDING_DELETE.borrow_mut() = Some(id);
                let msg = json::printable(&alloc::format!(
                    "{}: {}",
                    name,
                    i18n::tr_key("delete_confirm")
                ));
                ui::push_confirm(&msg, ui::UI_ICON_ALERT, ACT_DEL_CONFIRM)?;
            }
        }
        CTX_SYSTEM => {
            let cfg = store::load_config()?;
            ui_views::render_system(&cfg, false)?;
            set_view(View::System);
        }
        _ => {}
    }
    Ok(())
}

fn sys_select(item: u32) -> Result<()> {
    let cfg = store::load_config()?;
    if ui_views::open_field_editor(item, &cfg)? {
        // The field editor sits on top of the system list; mark the state so a
        // stray N during editing is not mistaken for "leave the system list".
        // The ACT_SYS_*_DONE handler restores View::System on confirm or cancel.
        set_view(View::EditingField);
        return Ok(());
    }
    match item {
        SYS_LOGIN => do_login(),
        SYS_E2EE_INFO => ui::push_info(i18n::tr_key("sys_e2ee_info"), i18n::tr_key("e2ee_limits")),
        SYS_RESET => ui::push_confirm(
            i18n::tr_key("reset_confirm"),
            ui::UI_ICON_ALERT,
            ACT_SYS_RESET_CONFIRM,
        ),
        _ => Ok(()),
    }
}

fn do_login() -> Result<()> {
    let cfg = store::load_config()?;
    let pass = store::load_password()?.unwrap_or_default();
    if cfg.server.is_empty() || cfg.user.is_empty() || pass.is_empty() {
        return ui::push_toast(i18n::tr_key("login_failed"), ui::UI_ICON_ERROR, 1500);
    }
    // The stored device id is reused: the Olm account persists across logins,
    // and one identity key pair must belong to exactly one device. A read
    // error stops the login, so it never registers a new device.
    let device_id = store::load_device_id()?;
    // Drawn synchronously by push_toast before the blocking login HTTP, so the
    // badge shows progress instead of looking frozen.
    log::if_err(
        TAG,
        ui::push_toast(i18n::tr_key("connecting"), ui::UI_ICON_NONE, 0),
    );
    match client::login(&cfg.server, &cfg.user, &pass, device_id.as_deref()) {
        Some(r) => {
            if !store::token_fits(&r.token) {
                return ui::push_toast(i18n::tr_key("token_too_long"), ui::UI_ICON_ERROR, 2500);
            }
            if store::save_login(&r.user_id, &r.device_id, &r.token).is_err() {
                return ui::push_toast(i18n::tr_key("secret_save_failed"), ui::UI_ICON_ERROR, 2500);
            }
            *SESSION.borrow_mut() = store::load_session()?;
            log::if_err(TAG, store::erase_password());
            // Fresh device: must (re)publish device + one-time keys.
            *UPLOADED.borrow_mut() = false;
            ui::pop_to_plugin()?;
            set_view(View::RoomList);
            log::if_err(TAG, init_crypto());
            sync_now(true);
            if let Some(s) = SESSION.borrow().clone() {
                ensure_uploaded(&s);
            }
            render_rooms()?;
            ui::push_toast(i18n::tr_key("logged_in"), ui::UI_ICON_SUCCESS, 1000)
        }
        None => ui::push_toast(i18n::tr_key("login_failed"), ui::UI_ICON_ERROR, 1500),
    }
}

/// List a room the plugin just joined or created, ahead of the sync that shows
/// it. `created_encrypted` marks a room created with `m.room.encryption`.
fn add_room(room_id: String, created_encrypted: bool) {
    if created_encrypted {
        mark_encrypted(&room_id);
    }
    let mut rooms = ROOMS.borrow_mut();
    if !rooms.iter().any(|r| r.id == room_id) {
        let mut room = Room::new(room_id);
        room.encrypted = is_encrypted(&room.id);
        rooms.push(room);
    }
}

fn new_room(alias: &str) -> Result<()> {
    let sess = match SESSION.borrow().clone() {
        Some(s) => s,
        None => return Ok(()),
    };
    // A full MXID (@user:server) starts an encrypted direct chat (create room +
    // invite); anything else is a room id or alias to join.
    let dm = alias.starts_with('@');
    let result = if dm {
        client::create_dm(&sess, alias)
    } else {
        client::join(&sess, alias)
    };
    match result {
        Some(room_id) => {
            // Add the room right away so it shows even before the next sync
            // reflects the join (an immediate timeout=0 sync may not yet).
            add_room(room_id, dm);
            sync_now(true);
            ui::push_toast(i18n::tr_key("joined"), ui::UI_ICON_SUCCESS, 1000)
        }
        None => ui::push_toast(i18n::tr_key("join_failed"), ui::UI_ICON_ERROR, 1500),
    }
}

/// Create a brand-new encrypted room named `name` and show it in the list.
fn create_room(name: &str) -> Result<()> {
    let sess = match SESSION.borrow().clone() {
        Some(s) => s,
        None => return Ok(()),
    };
    match client::create_room(&sess, name) {
        Some(room_id) => {
            add_room(room_id, true);
            sync_now(true);
            ui::push_toast(i18n::tr_key("created"), ui::UI_ICON_SUCCESS, 1000)
        }
        None => ui::push_toast(i18n::tr_key("join_failed"), ui::UI_ICON_ERROR, 1500),
    }
}

fn delete_confirmed() {
    if let Some(id) = PENDING_DELETE.borrow_mut().take() {
        if let Some(sess) = SESSION.borrow().clone() {
            let _ = client::leave(&sess, &id);
        }
        ROOMS.borrow_mut().retain(|r| r.id != id);
    }
}

/// Publish our device keys, one-time keys and fallback key once per run.
fn ensure_uploaded(sess: &Session) {
    if *UPLOADED.borrow() {
        return;
    }
    // Replenish only when the server is low on our one-time keys or has no
    // unused fallback key of ours; a fresh device reports a low count here and
    // uploads, and as keys are claimed the count drops so a later open tops the
    // pool back up. Keys stay unpublished until an upload succeeds, so a failed
    // upload resends the same keys. The account holding the new private keys is
    // saved before the upload; without that save nothing is uploaded. Must run
    // after a sync, which is what populates OTK_COUNT and FALLBACK_NEEDED.
    let low = *OTK_COUNT.borrow() < OTK_TARGET;
    let fallback = *FALLBACK_NEEDED.borrow();
    if !low && !fallback {
        *UPLOADED.borrow_mut() = true;
        return;
    }
    let payload = {
        let mut guard = CRYPTO.borrow_mut();
        guard.as_mut().map(|c| {
            let count = if low { OTK_BATCH } else { 0 };
            (
                c.device_keys_json(&sess.user_id, &sess.device_id),
                c.one_time_keys_json(&sess.user_id, &sess.device_id, count),
                if fallback {
                    c.fallback_key_json(&sess.user_id, &sess.device_id)
                } else {
                    String::from("{}")
                },
            )
        })
    };
    if let Some((dk, otks, fallback_keys)) = payload {
        if !save_account() {
            log::if_err(
                TAG,
                ui::push_toast(i18n::tr_key("crypto_init_failed"), ui::UI_ICON_ERROR, 2500),
            );
            return;
        }
        if client::keys_upload(sess, &dk, &otks, &fallback_keys) / 100 != 2 {
            return;
        }
        if let Some(c) = CRYPTO.borrow_mut().as_mut() {
            c.mark_keys_published();
        }
        // A lost publish mark only resends keys the server already holds.
        let _ = save_account();
        *UPLOADED.borrow_mut() = true;
    }
}

fn build_claim_json(devices: &[json::DeviceKey]) -> String {
    let mut by_user: alloc::collections::BTreeMap<&str, Vec<&str>> =
        alloc::collections::BTreeMap::new();
    for d in devices {
        by_user.entry(&d.user_id).or_default().push(&d.device_id);
    }
    let users: Vec<String> = by_user
        .iter()
        .map(|(u, devs)| {
            let inner: Vec<String> = devs
                .iter()
                .map(|dev| alloc::format!("\"{}\":\"signed_curve25519\"", json::json_escape(dev)))
                .collect();
            alloc::format!("\"{}\":{{{}}}", json::json_escape(u), inner.join(","))
        })
        .collect();
    alloc::format!("{{{}}}", users.join(","))
}

#[allow(clippy::too_many_arguments)]
fn room_key_plaintext(
    sess: &Session,
    recipient_user: &str,
    recipient_ed: &str,
    room_id: &str,
    session_id: &str,
    session_key: &str,
    my_ed: &str,
) -> String {
    alloc::format!(
        "{{\"type\":\"m.room_key\",\"content\":{{\"algorithm\":\"m.megolm.v1.aes-sha2\",\"room_id\":\"{room}\",\"session_id\":\"{sid}\",\"session_key\":\"{skey}\"}},\"sender\":\"{sender}\",\"sender_device\":\"{sdev}\",\"keys\":{{\"ed25519\":\"{myed}\"}},\"recipient\":\"{rcpt}\",\"recipient_keys\":{{\"ed25519\":\"{red}\"}}}}",
        room = json::json_escape(room_id),
        sid = json::json_escape(session_id),
        skey = json::json_escape(session_key),
        sender = json::json_escape(&sess.user_id),
        sdev = json::json_escape(&sess.device_id),
        myed = json::json_escape(my_ed),
        rcpt = json::json_escape(recipient_user),
        red = json::json_escape(recipient_ed),
    )
}

/// One recipient device awaiting an Olm-wrapped room key. `otk` is `Some` when no
/// Olm session exists yet (claim it, then establish); `None` reuses the session.
struct OlmTarget {
    user_id: String,
    device_id: String,
    curve25519: String,
    ed25519: String,
    otk: Option<String>,
}

/// Background room-key distribution job, drained `DIST_CHUNK` devices per tick.
/// Each chunk's to-device payloads are collected in `msgs` and sent in one
/// `sendToDevice` request; a failed send is retried on the next tick up to
/// [`DIST_MAX_RETRIES`] times.
struct PendingDist {
    sess: Session,
    room_id: String,
    session_id: String,
    session_key: String,
    my_curve: String,
    my_ed: String,
    targets: Vec<OlmTarget>,
    next: usize,
    msgs: alloc::collections::BTreeMap<String, Vec<String>>,
    retries: u8,
}

/// Prepare a background room-key distribution to `members`: query their
/// devices, claim one-time keys for the ones without an Olm session, and queue
/// the recipients in [`PENDING_DIST`]. The per-device Olm establish/encrypt runs
/// later in [`process_distribution`], chunked across ticks so a single host call
/// never exceeds WAMR's instruction limit.
#[allow(clippy::too_many_arguments)]
fn enqueue_distribution(
    sess: &Session,
    room_id: &str,
    members: &[String],
    session_id: &str,
    session_key: &str,
    my_curve: &str,
    my_ed: &str,
) {
    let mut devices = match client::keys_query(sess, members) {
        Some(b) => json::parse_keys_query(&b),
        None => Vec::new(),
    };
    devices.retain(|d| d.curve25519 != my_curve);

    // Only devices without a cached Olm session need a freshly claimed one-time
    // key; devices with a persisted session reuse it (the cache that keeps repeat
    // distributions fast). Receiving never clobbers these send sessions.
    let need: Vec<json::DeviceKey> = devices
        .iter()
        .filter(|d| {
            !CRYPTO
                .borrow()
                .as_ref()
                .map(|c| c.has_olm_session(&d.curve25519))
                .unwrap_or(false)
        })
        .map(|d| json::DeviceKey {
            user_id: d.user_id.clone(),
            device_id: d.device_id.clone(),
            curve25519: d.curve25519.clone(),
            ed25519: d.ed25519.clone(),
        })
        .collect();
    let mut otk_by_curve: alloc::collections::BTreeMap<String, String> =
        alloc::collections::BTreeMap::new();
    if !need.is_empty() {
        match client::keys_claim(sess, &build_claim_json(&need)) {
            Some(body) => {
                let otks = json::parse_keys_claim(&body);
                log::info(
                    TAG,
                    &alloc::format!("claim: need={} got={}", need.len(), otks.len()),
                );
                for otk in otks {
                    if let Some(d) = devices
                        .iter()
                        .find(|d| d.user_id == otk.user_id && d.device_id == otk.device_id)
                    {
                        otk_by_curve.insert(d.curve25519.clone(), otk.key);
                    }
                }
            }
            None => log::warn(TAG, "keys/claim failed"),
        }
    }

    // Reuse an existing Olm session (otk=None) or attach the freshly claimed
    // one-time key; drop devices we can neither reuse nor claim.
    let targets: Vec<OlmTarget> = devices
        .into_iter()
        .filter_map(|d| {
            let has_session = CRYPTO
                .borrow()
                .as_ref()
                .map(|c| c.has_olm_session(&d.curve25519))
                .unwrap_or(false);
            let otk = if has_session {
                None
            } else {
                Some(otk_by_curve.remove(&d.curve25519)?)
            };
            Some(OlmTarget {
                user_id: d.user_id,
                device_id: d.device_id,
                curve25519: d.curve25519,
                ed25519: d.ed25519,
                otk,
            })
        })
        .collect();

    log::info(
        TAG,
        &alloc::format!(
            "distribute room={} members={} devices={} chunked",
            room_id,
            members.len(),
            targets.len()
        ),
    );
    if targets.is_empty() {
        return;
    }
    PENDING_DIST.borrow_mut().push_back(PendingDist {
        sess: sess.clone(),
        room_id: room_id.to_string(),
        session_id: session_id.to_string(),
        session_key: session_key.to_string(),
        my_curve: my_curve.to_string(),
        my_ed: my_ed.to_string(),
        targets,
        next: 0,
        msgs: alloc::collections::BTreeMap::new(),
        retries: 0,
    });
}

/// Drain up to [`DIST_CHUNK`] queued recipients of the oldest job: establish any
/// missing Olm session, Olm-wrap the room key and send the chunk in one
/// `sendToDevice`. The job is dropped once its last recipient is processed.
/// No-op when nothing is queued.
fn process_distribution() -> Result<()> {
    let mut guard = PENDING_DIST.borrow_mut();
    let pd = match guard.front_mut() {
        Some(p) => p,
        None => return Ok(()),
    };
    let end = (pd.next + DIST_CHUNK).min(pd.targets.len());
    log::info(
        TAG,
        &alloc::format!(
            "dist tick {}->{}/{} t={}ms",
            pd.next,
            end,
            pd.targets.len(),
            time::uptime_ms()
        ),
    );
    // Progress on a second line so it fits the toast box (count over total).
    log::if_err(
        TAG,
        ui::push_toast(
            alloc::format!(
                "{}\n{}/{}",
                i18n::tr_key("distributing"),
                pd.next,
                pd.targets.len()
            ),
            ui::UI_ICON_NONE,
            0,
        ),
    );

    {
        let mut cg = CRYPTO.borrow_mut();
        let c = match cg.as_mut() {
            Some(c) => c,
            None => {
                guard.clear();
                return Ok(());
            }
        };
        for t in &pd.targets[pd.next..end] {
            if !c.has_olm_session(&t.curve25519) {
                match &t.otk {
                    Some(otk) => {
                        c.establish_olm(&t.curve25519, otk);
                    }
                    None => continue,
                }
                if !c.has_olm_session(&t.curve25519) {
                    continue;
                }
            }
            let plaintext = room_key_plaintext(
                &pd.sess,
                &t.user_id,
                &t.ed25519,
                &pd.room_id,
                &pd.session_id,
                &pd.session_key,
                &pd.my_ed,
            );
            if let Some((kind, body)) = c.olm_encrypt(&t.curve25519, &plaintext) {
                let content = alloc::format!(
                    "{{\"algorithm\":\"m.olm.v1.curve25519-aes-sha2\",\"sender_key\":\"{sk}\",\"ciphertext\":{{\"{dc}\":{{\"type\":{t2},\"body\":\"{b}\"}}}}}}",
                    sk = json::json_escape(&pd.my_curve),
                    dc = json::json_escape(&t.curve25519),
                    t2 = kind,
                    b = json::json_escape(&body),
                );
                pd.msgs
                    .entry(t.user_id.clone())
                    .or_default()
                    .push(alloc::format!(
                        "\"{}\":{}",
                        json::json_escape(&t.device_id),
                        content
                    ));
            }
        }
    }
    pd.next = end;

    // Send this chunk's to-device payloads now and drop them, so the accumulator
    // never holds more than one chunk's worth of Olm messages. Keeping the whole
    // room's payloads until the end spikes the guest heap on the final assembly
    // (the trap site); flushing per chunk caps that peak at DIST_CHUNK devices.
    if !pd.msgs.is_empty() {
        let messages = alloc::format!(
            "{{{}}}",
            pd.msgs
                .iter()
                .map(|(u, devs)| alloc::format!(
                    "\"{}\":{{{}}}",
                    json::json_escape(u),
                    devs.join(",")
                ))
                .collect::<Vec<_>>()
                .join(",")
        );
        // The Olm ratchets just advanced; persist before the messages leave so
        // a reload can never re-encrypt with an already used message key.
        persist_crypto();
        if client::send_to_device(&pd.sess, &messages, next_txn()) {
            pd.msgs.clear();
            pd.retries = 0;
        } else if pd.retries < DIST_MAX_RETRIES {
            pd.retries += 1;
            log::warn(TAG, &alloc::format!("sendToDevice retry {}", pd.retries));
            return Ok(());
        } else {
            log::warn(TAG, "sendToDevice gave up on chunk");
            pd.msgs.clear();
        }
    }

    if pd.next >= pd.targets.len() {
        log::info(TAG, "distribute done");
        guard.pop_front();
        if guard.is_empty() {
            // Replaces the persistent progress toast with an auto-dismissing one.
            ui::push_toast(i18n::tr_key("distributed"), ui::UI_ICON_SUCCESS, 1500)?;
        }
    }
    Ok(())
}

/// Encrypt and send a text message into an E2EE room. The room key is
/// distributed only when the outbound session is new: first message after
/// start, after a member left, or after the room's rotation period.
fn e2ee_send(room_id: &str, text: &str) -> bool {
    let sess = match SESSION.borrow().clone() {
        Some(s) => s,
        None => return false,
    };
    let (my_curve, my_ed) = match CRYPTO.borrow().as_ref() {
        Some(c) if c.has_backup() => (c.identity_curve25519(), c.identity_ed25519()),
        // No armed backup/recovery key: refuse before the heavy Olm distribution.
        _ => return false,
    };

    let rotation = ROOMS
        .borrow()
        .iter()
        .find(|r| r.id == room_id)
        .map(|r| r.rotation)
        .unwrap_or_default();
    let (session_id, session_key, is_new) = match CRYPTO.borrow_mut().as_mut() {
        Some(c) => c.ensure_outbound(room_id, time::uptime_ms(), rotation),
        None => return false,
    };
    log::info(
        TAG,
        &alloc::format!("e2ee_send room={} new_session={}", room_id, is_new),
    );

    // Encrypt and send the message now (fast); `session_key` was captured at
    // chain index 0 above, so the first message stays decryptable once the key
    // reaches recipients via the background distribution.
    let event = alloc::format!(
        "{{\"type\":\"m.room.message\",\"content\":{{\"msgtype\":\"m.text\",\"body\":\"{}\"}},\"room_id\":\"{}\"}}",
        json::json_escape(text),
        json::json_escape(room_id),
    );
    let ciphertext = match CRYPTO
        .borrow_mut()
        .as_mut()
        .and_then(|c| c.encrypt_megolm(room_id, &event))
    {
        Some(ct) => ct,
        None => return false,
    };
    let content = alloc::format!(
        "{{\"algorithm\":\"m.megolm.v1.aes-sha2\",\"sender_key\":\"{sk}\",\"ciphertext\":\"{ct}\",\"session_id\":\"{sid}\",\"device_id\":\"{dev}\"}}",
        sk = json::json_escape(&my_curve),
        ct = json::json_escape(&ciphertext),
        sid = json::json_escape(&session_id),
        dev = json::json_escape(&sess.device_id),
    );
    let sent = client::send_encrypted(&sess, room_id, &content, next_txn());

    // Queue the room-key distribution for a freshly created outbound session;
    // `process_distribution` drains it in chunks from `plugin_on_tick`.
    if is_new {
        // Persist the freshly created inbound counterpart now so the sender can
        // still decrypt this message after a reboot even if distribution aborts.
        persist_crypto();
        ensure_uploaded(&sess);
        // Upload the room key to the server-side backup so devices that were
        // offline at send time (or log in later) can restore it.
        backup_room_key(&sess, room_id, &session_id);
        // The lazily loaded sync state does not carry every member.
        let members = match client::room_members(&sess, room_id) {
            Some(fetched) => {
                // Remember every recipient so a later message from one of
                // them is not mistaken for a late join.
                if let Some(room) = ROOMS.borrow_mut().iter_mut().find(|r| r.id == room_id) {
                    for m in &fetched {
                        if !room.members.contains(m) {
                            room.members.push(m.clone());
                        }
                    }
                }
                fetched
            }
            None => ROOMS
                .borrow()
                .iter()
                .find(|r| r.id == room_id)
                .map(|r| r.members.clone())
                .unwrap_or_default(),
        };
        enqueue_distribution(
            &sess,
            room_id,
            &members,
            &session_id,
            &session_key,
            &my_curve,
            &my_ed,
        );
    }
    sent
}

fn reply_done() -> Result<()> {
    let text = match ui::consume_input_text(400) {
        Ok(Some(t)) => t,
        other => {
            set_view(View::Chat);
            return other.map(|_| ());
        }
    };
    let text = text.trim().to_string();
    let room_id = match OPEN_ROOM.borrow().clone() {
        Some(id) => id,
        None => {
            set_view(View::Chat);
            return Ok(());
        }
    };
    if !text.is_empty() {
        let encrypted = is_encrypted(&room_id);
        // Sending blocks on HTTP (and, for E2EE rooms, key distribution); show a
        // toast first so the badge does not look frozen.
        log::if_err(
            TAG,
            ui::push_toast(i18n::tr_key("sending"), ui::UI_ICON_NONE, 1500),
        );
        let sent = if encrypted {
            e2ee_send(&room_id, &text)
        } else if let Some(sess) = SESSION.borrow().clone() {
            client::send_text(&sess, &room_id, &text, next_txn())
        } else {
            false
        };
        if sent {
            // Refresh straight away so the just-sent message shows once, fetched
            // from the server (decryptable via our own inbound mirror), instead
            // of a local echo that the next sync would duplicate.
            sync_now(false);
        } else {
            ui::push_toast(i18n::tr_key("send_failed"), ui::UI_ICON_ERROR, 1500)?;
        }
    }
    // The T9 view popped itself, revealing the chat canvas underneath; redraw it
    // in place, anchored to the newest message.
    *SCROLL.borrow_mut() = 0;
    show_open_chat()
}

/// Redraw the chat canvas for the currently open room in place (the canvas view
/// stays on the stack across the reply T9, so this never pushes a new view).
fn show_open_chat() -> Result<()> {
    let id = match OPEN_ROOM.borrow().clone() {
        Some(id) => id,
        None => return Ok(()),
    };
    set_view(View::Chat);
    let scroll = *SCROLL.borrow();
    let own = own_user_id();
    let rooms = ROOMS.borrow();
    if let Some(r) = rooms.iter().find(|r| r.id == id) {
        *SCROLL.borrow_mut() = ui_views::draw_chat(r, scroll, &own)?;
    }
    Ok(())
}

/// EventBus key handler (delivered for every key press). The chat canvas owns
/// its own keys via [`chat_key`], so this only drives the room list sync and the
/// host-popped System back transition. Input-view cancels (reply T9, system
/// field editors) arrive as their `*_DONE` action with `user_data = 0`, not here.
fn key_event(key: u32) -> Result<()> {
    let view = *VIEW.borrow();
    match (key, view) {
        // The host pops the system list on N back to the room list.
        (KEY_N, View::System) => set_view(View::RoomList),
        (KEY_SYNC, View::RoomList) => {
            retry_backup_keys();
            sync_now(false);
            render_rooms()?;
        }
        _ => {}
    }
    Ok(())
}

/// Canvas key callback while the chat is open (`user_data` = ASCII key code). The
/// canvas keeps the chat on screen, so Y/N/scroll are handled here directly.
/// True when the open room is encrypted and no backup/recovery key is armed.
/// In that state replying is blocked: the UI shows a hint instead of the reply
/// input and `e2ee_send` refuses early.
fn e2ee_reply_blocked() -> bool {
    let encrypted = OPEN_ROOM
        .borrow()
        .as_deref()
        .map(is_encrypted)
        .unwrap_or(false);
    if !encrypted {
        return false;
    }
    !CRYPTO
        .borrow()
        .as_ref()
        .map(|c| c.has_backup())
        .unwrap_or(false)
}

fn chat_key(key: u32) -> Result<()> {
    if *VIEW.borrow() != View::Chat {
        return Ok(());
    }
    match key {
        KEY_Y => {
            if e2ee_reply_blocked() {
                return ui::push_toast(i18n::tr_key("e2ee_no_key"), ui::UI_ICON_ERROR, 2500);
            }
            ui::push_t9_input(i18n::tr_key("reply_prompt"), None, 400, ACT_CHAT_REPLY_DONE)?;
            set_view(View::Composing);
        }
        KEY_N => {
            // Pop only the chat canvas to reveal the room list underneath; a full
            // pop_to_plugin would also drop the list and the following render_rooms
            // would push a duplicate, leaving a stale ListView on the stack.
            ui::pop()?;
            *OPEN_ROOM.borrow_mut() = None;
            render_rooms()?;
        }
        KEY_UP | KEY_DOWN => {
            {
                let mut s = SCROLL.borrow_mut();
                *s = if key == KEY_UP {
                    *s + 1
                } else {
                    s.saturating_sub(1)
                };
            }
            show_open_chat()?;
        }
        KEY_MENU => {
            // Target the open room so CTX_INVITE addresses it.
            *MENU_TARGET.borrow_mut() = OPEN_ROOM.borrow().clone();
            ui_views::open_chat_menu()?;
        }
        _ => {}
    }
    Ok(())
}

#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    // std crate: route panics to the host log so a trap is not just "unreachable".
    #[cfg(target_arch = "wasm32")]
    std::panic::set_hook(alloc::boxed::Box::new(|info| {
        log::error(TAG, &alloc::format!("{}", info));
    }));
    log::info(TAG, "init");
    0
}

#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    log::if_err(TAG, event::subscribe(event::KEY_PRESSED, ACT_KEY_EVENT));
    log::if_err(TAG, load_session_state());
    set_view(View::RoomList);
    if SESSION.borrow().is_some() {
        log::if_err(TAG, init_crypto());
        let dev = SESSION
            .borrow()
            .as_ref()
            .map(|s| s.device_id.clone())
            .unwrap_or_default();
        if let Some(c) = CRYPTO.borrow().as_ref() {
            log::info(
                TAG,
                &alloc::format!("identity curve={} device={}", c.identity_curve25519(), dev),
            );
        }
        sync_now(true);
        // Publish our device + one-time keys (only when the server is low on
        // ours) so other devices can claim an OTK and Olm-encrypt their room keys
        // to us. Runs after the sync so OTK_COUNT reflects the server-side pool.
        if let Some(s) = SESSION.borrow().clone() {
            ensure_uploaded(&s);
        }
    }
    *LAST_POLL_MS.borrow_mut() = time::uptime_ms();
    log::if_err(TAG, render_rooms());
    0
}

/// Load the session and the set of encrypted rooms from storage. On a read
/// error neither is set, so the plugin stays logged out for this run.
fn load_session_state() -> Result<()> {
    let session = store::load_session()?;
    *ENCRYPTED_ROOMS.borrow_mut() = store::load_encrypted_rooms()?;
    *SESSION.borrow_mut() = session;
    Ok(())
}

/// Messages held for the open room and how many of them are still encrypted
/// (`(0, 0)` if none open).
fn open_room_state() -> (usize, usize) {
    let id = match OPEN_ROOM.borrow().clone() {
        Some(i) => i,
        None => return (0, 0),
    };
    ROOMS
        .borrow()
        .iter()
        .find(|r| r.id == id)
        .map(|r| {
            let encrypted = r.messages.iter().filter(|m| m.encrypted).count();
            (r.messages.len(), encrypted)
        })
        .unwrap_or((0, 0))
}

/// Signature of the visible room-list state (count, names, timestamps, unread /
/// invited / dm flags); the poll re-renders only when this changes, sparing the
/// e-paper a needless refresh every interval.
fn rooms_sig() -> u64 {
    let rooms = ROOMS.borrow();
    let mut h = fnv1a(&(rooms.len() as u64).to_le_bytes());
    for r in rooms.iter() {
        h ^= fnv1a(r.name.as_bytes());
        h = h.wrapping_mul(0x100_0000_01b3);
        h ^= r.last_ts;
        h = h.wrapping_mul(0x100_0000_01b3);
        h ^= (r.unread as u64) | ((r.invited as u64) << 1) | ((r.is_dm as u64) << 2);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// Periodic host tick (every ~50 ms). Auto-refreshes the room list or the open
/// chat every [`poll_interval`] while the session is valid; serialized with `plugin_on_action` by the
/// host. The chat canvas is redrawn only when messages arrived or were
/// decrypted, so an idle chat does not trigger a panel refresh every interval.
#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    // A queued room-key distribution gets this whole tick (chunked Olm work);
    // skip the sync poll so one host call stays under the instruction limit.
    if !PENDING_DIST.borrow().is_empty() {
        log::if_err(TAG, process_distribution());
        return 0;
    }
    let now = uptime_ms;
    let view = *VIEW.borrow();
    let pollable = matches!(view, View::RoomList | View::Chat)
        && SESSION.borrow().is_some()
        && !*SESSION_EXPIRED.borrow();
    if pollable && now.wrapping_sub(*LAST_POLL_MS.borrow()) >= poll_interval(view) {
        *LAST_POLL_MS.borrow_mut() = now;
        let before = open_room_state();
        let before_sig = rooms_sig();
        sync_now(false);
        match view {
            View::Chat => {
                if open_room_state() != before {
                    log::if_err(TAG, show_open_chat());
                }
            }
            // Room list: only redraw when the visible list actually changed.
            _ => {
                if rooms_sig() != before_sig {
                    log::if_err(TAG, render_rooms());
                }
            }
        }
    }
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    // Olm sessions may have ratcheted since the last snapshot (an aborted
    // distribution); a stale snapshot would reuse message keys.
    persist_crypto();
    ROOMS.borrow_mut().clear();
    ENCRYPTED_ROOMS.borrow_mut().clear();
    *ROOMS_COMPLETE.borrow_mut() = false;
    *OPEN_ROOM.borrow_mut() = None;
    *MENU_TARGET.borrow_mut() = None;
    *PENDING_DELETE.borrow_mut() = None;
    PENDING_DIST.borrow_mut().clear();
    *CRYPTO.borrow_mut() = None;
    *SESSION.borrow_mut() = None;
    set_view(View::RoomList);
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _position: u32, user_data: u32) -> i32 {
    log::if_err(TAG, on_action(action_id, user_data));
    0
}

fn on_action(action_id: u32, user_data: u32) -> Result<()> {
    match action_id {
        // user_data is the selected item's id (its stable storage index in ROOMS,
        // set by render_room_list); idx is only the on-screen position, which
        // differs from storage order because the list is displayed sorted. Bind
        // the command to the item id so it always targets the selected room.
        ACT_ROOM_SELECT => open_chat(user_data)?,
        ACT_ROOM_MENU => {
            let invited = {
                let rooms = ROOMS.borrow();
                let target = rooms.get(user_data as usize);
                *MENU_TARGET.borrow_mut() = target.map(|r| r.id.clone());
                target.map(|r| r.invited).unwrap_or(false)
            };
            ui_views::open_room_menu(invited)?;
        }
        ACT_ROOM_CTX_PICK => ctx_pick(user_data)?,

        ACT_NEW_ROOM_DONE => {
            set_view(View::RoomList);
            if user_data == 1 {
                if let Some(t) = ui::consume_input_text(200)? {
                    let t = t.trim();
                    if !t.is_empty() {
                        new_room(t)?;
                    }
                }
            }
            render_rooms()?;
        }
        ACT_CREATE_ROOM_DONE => {
            set_view(View::RoomList);
            if user_data == 1 {
                if let Some(t) = ui::consume_input_text(200)? {
                    let t = t.trim();
                    if !t.is_empty() {
                        create_room(t)?;
                    }
                }
            }
            render_rooms()?;
        }
        ACT_DEL_CONFIRM => {
            if user_data == 1 {
                delete_confirmed();
            } else {
                PENDING_DELETE.borrow_mut().take();
            }
            render_rooms()?;
        }
        ACT_INVITE_CONFIRM => {
            if user_data == 1 {
                accept_invite()?;
            } else {
                render_rooms()?;
            }
        }
        ACT_INVITE_USER_DONE => {
            set_view(View::Chat);
            if user_data == 1 {
                if let Some(t) = ui::consume_input_text(200)? {
                    let t = t.trim();
                    if !t.is_empty() {
                        invite_user(t)?;
                    }
                }
            }
            show_open_chat()?;
        }

        ACT_SYS_SELECT => sys_select(user_data)?,
        ACT_SYS_USER_DONE => {
            set_view(View::System);
            if user_data == 1 {
                if let Some(t) = ui::consume_input_text(128)? {
                    store::save_user(t.trim())?;
                }
            }
            let cfg = store::load_config()?;
            ui_views::render_system(&cfg, true)?;
        }
        ACT_SYS_PASS_DONE => {
            set_view(View::System);
            if user_data == 1 {
                if let Some(t) = ui::consume_input_text(128)? {
                    if store::save_password(&t).is_err() {
                        ui::push_toast(
                            i18n::tr_key("secret_save_failed"),
                            ui::UI_ICON_ERROR,
                            2500,
                        )?;
                    }
                }
            }
            let cfg = store::load_config()?;
            ui_views::render_system(&cfg, true)?;
        }
        ACT_SYS_SRV_DONE => {
            set_view(View::System);
            if user_data == 1 {
                if let Some(t) = ui::consume_input_text(200)? {
                    store::save_server(&normalize_server(&t))?;
                }
            }
            let cfg = store::load_config()?;
            ui_views::render_system(&cfg, true)?;
        }
        ACT_SYS_KEY_DONE => {
            set_view(View::System);
            if user_data == 1 {
                if let Some(t) = ui::consume_input_text(120)? {
                    if store::save_recovery_key(t.trim()).is_ok() {
                        init_crypto()?;
                    } else {
                        ui::push_toast(
                            i18n::tr_key("secret_save_failed"),
                            ui::UI_ICON_ERROR,
                            2500,
                        )?;
                    }
                }
            }
            let cfg = store::load_config()?;
            ui_views::render_system(&cfg, true)?;
        }
        ACT_SYS_RESET_CONFIRM if user_data == 1 => {
            if let Some(s) = SESSION.borrow().clone() {
                let _ = client::logout(&s);
            }
            let reset = store::reset_all();
            *SESSION.borrow_mut() = None;
            *CRYPTO.borrow_mut() = None;
            *UPLOADED.borrow_mut() = false;
            *CRYPTO_HASH.borrow_mut() = 0;
            ROOMS.borrow_mut().clear();
            ENCRYPTED_ROOMS.borrow_mut().clear();
            *ROOMS_COMPLETE.borrow_mut() = false;
            ui::pop_to_plugin()?;
            set_view(View::RoomList);
            render_rooms()?;
            match reset {
                Ok(()) => ui::push_toast(i18n::tr_key("reset_done"), ui::UI_ICON_SUCCESS, 1000)?,
                Err(e) => {
                    log::error(TAG, &alloc::format!("reset: erase failed: {:?}", e));
                    ui::push_toast(i18n::tr_key("reset_failed"), ui::UI_ICON_ERROR, 2500)?;
                }
            }
        }

        ACT_CHAT_KEY => chat_key(user_data)?,
        ACT_CHAT_REPLY_DONE => {
            if user_data == 1 {
                reply_done()?;
            } else {
                show_open_chat()?;
            }
        }

        ACT_KEY_EVENT => key_event(user_data)?,
        _ => {}
    }
    Ok(())
}
