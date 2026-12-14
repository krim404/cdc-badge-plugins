//! \file
//! \brief E2EE via vodozemac.
//!
//! Receive: import Megolm room keys from Olm to-device messages and from the
//! server-side key backup (`m.megolm_backup.v1.curve25519-aes-sha2`, unlocked
//! with the Matrix recovery key), then decrypt room timeline events.
//!
//! Send: a persisted Olm [`Account`] provides the device identity and one-time
//! keys; per-room Megolm [`GroupSession`]s encrypt outgoing messages, and
//! per-device Olm [`Session`]s wrap the `m.room_key` for to-device delivery.
//!
//! Devices are not verified: no signature check of device or one-time keys, no
//! cross-signing, no record of known devices. Room keys go to every device the
//! homeserver lists, the sender of an event is not checked against the device
//! that holds its session, the Olm payload fields `sender`, `recipient` and
//! their keys are not compared, and a Megolm message index is not tracked
//! against replays. The homeserver has to be trusted.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cmp::Reverse;
use serde::{Deserialize, Serialize};
use vodozemac::megolm::{
    ExportedSessionKey, GroupSession, InboundGroupSession, InboundGroupSessionPickle,
    MegolmMessage, SessionConfig, SessionKey, SessionOrdering,
};
use vodozemac::olm::{
    Account, AccountPickle, OlmMessage, Session, SessionConfig as OlmSessionConfig, SessionPickle,
};
use vodozemac::pk_encryption::{Message, PkDecryption, PkEncryption};
use vodozemac::{Curve25519PublicKey, Curve25519SecretKey, KeyId};

use crate::json::json_escape;

/// Sealed-NVS snapshot. Persists the inbound (received) room keys plus the
/// outbound Megolm inbound-counterparts (so the sender can decrypt its own
/// messages after a reboot) and the per-device Olm sessions (so a reboot does
/// not re-run an X25519 handshake per device). Outbound Megolm sessions stay in
/// RAM and rotate on reboot.
#[derive(Serialize, Deserialize)]
struct CryptoState {
    inbound: BTreeMap<String, InboundEntryPickle>,
    olm: BTreeMap<String, Vec<SessionPickle>>,
}

/// Persisted form of [`InboundEntry`].
#[derive(Serialize, Deserialize)]
struct InboundEntryPickle {
    #[serde(flatten)]
    session: InboundGroupSessionPickle,
    room_id: String,
    sender_key: String,
    from_backup: bool,
}

/// An inbound Megolm session bound to the room and sender device it was
/// delivered for.
struct InboundEntry {
    session: InboundGroupSession,
    room_id: String,
    sender_key: String,
    /// Taken from the server-side key backup, whose entries anyone who knows
    /// the backup public key can write; `false` for a key delivered over Olm
    /// or created here.
    from_backup: bool,
    /// Admission order in this run; a larger value is younger.
    seq: u64,
}

impl InboundEntry {
    fn pickle(&self) -> InboundEntryPickle {
        InboundEntryPickle {
            session: self.session.pickle(),
            room_id: self.room_id.clone(),
            sender_key: self.sender_key.clone(),
            from_backup: self.from_backup,
        }
    }
}

/// An outbound Megolm session and the uptime (ms) it was created at.
struct Outbound {
    session: GroupSession,
    created_ms: u64,
}

/// When the outbound session of a room is replaced (`m.room.encryption`
/// content `rotation_period_ms` and `rotation_period_msgs`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rotation {
    pub period_ms: u64,
    pub period_msgs: u32,
}

impl Default for Rotation {
    /// The defaults the Matrix specification recommends: one week, 100 messages.
    fn default() -> Self {
        Self {
            period_ms: 7 * 24 * 60 * 60 * 1000,
            period_msgs: 100,
        }
    }
}

/// Serialized length of a persisted session, 0 when it does not serialize.
fn json_len<T: Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).map(|v| v.len()).unwrap_or(0)
}

/// Bitcoin base58 alphabet, used by the Matrix recovery/security key encoding.
const B58: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// Decode a base58 string (no checksum) into bytes.
pub fn base58_decode(s: &str) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new(); // little-endian during accumulation
    for c in s.bytes() {
        let val = B58.iter().position(|&a| a == c)? as u32;
        let mut carry = val;
        for b in out.iter_mut() {
            carry += (*b as u32) * 58;
            *b = (carry & 0xff) as u8;
            carry >>= 8;
        }
        while carry > 0 {
            out.push((carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    for c in s.bytes() {
        if c == b'1' {
            out.push(0);
        } else {
            break;
        }
    }
    out.reverse();
    Some(out)
}

/// Decode a Matrix recovery key (base58, `0x8B 0x01` prefix + 32-byte key +
/// XOR parity byte) into the raw 32-byte Curve25519 backup secret.
pub fn parse_recovery_key(s: &str) -> Option<[u8; 32]> {
    let cleaned: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base58_decode(&cleaned)?;
    if bytes.len() != 35 || bytes[0] != 0x8b || bytes[1] != 0x01 {
        return None;
    }
    if bytes.iter().fold(0u8, |acc, &b| acc ^ b) != 0 {
        return None;
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes[2..34]);
    Some(key)
}

/// HKDF-SHA256 producing 64 bytes (AES key || MAC key), built from the host
/// HMAC primitive. Used by the SSSS secret-storage scheme.
fn hkdf_sha256_64(ikm: &[u8], salt: &[u8; 32], info: &[u8]) -> Option<[u8; 64]> {
    use cdc_badge_plugin::crypto::hmac_sha256;
    let prk = hmac_sha256(salt, ikm).ok()?; // extract
    let mut t1_in = Vec::with_capacity(info.len() + 1);
    t1_in.extend_from_slice(info);
    t1_in.push(0x01);
    let t1 = hmac_sha256(&prk, &t1_in).ok()?;
    let mut t2_in = Vec::with_capacity(32 + info.len() + 1);
    t2_in.extend_from_slice(&t1);
    t2_in.extend_from_slice(info);
    t2_in.push(0x02);
    let t2 = hmac_sha256(&prk, &t2_in).ok()?;
    let mut okm = [0u8; 64];
    okm[..32].copy_from_slice(&t1);
    okm[32..].copy_from_slice(&t2);
    Some(okm)
}

/// Decrypt the `m.megolm_backup.v1` SSSS secret to recover the 32-byte backup
/// curve25519 private key.
///
/// `ssss_key` is the raw 32 bytes from the Element recovery/security key. The
/// secret uses `m.secret_storage.v1.aes-hmac-sha2`: HKDF-SHA256 (info = secret
/// name) -> AES-256-CTR key + HMAC-SHA256 key; the MAC covers the ciphertext.
pub fn ssss_decrypt_backup_key(
    ssss_key: &[u8; 32],
    ciphertext_b64: &str,
    iv_b64: &str,
    mac_b64: &str,
) -> Option<[u8; 32]> {
    use aes::Aes256;
    use cdc_badge_plugin::crypto::{base64_decode, hmac_sha256};
    use ctr::cipher::{KeyIvInit, StreamCipher};

    let okm = hkdf_sha256_64(ssss_key, &[0u8; 32], b"m.megolm_backup.v1")?;
    let aes_key: &[u8; 32] = okm[..32].try_into().ok()?;
    let mac_key = &okm[32..];

    let mut ct = base64_decode(ciphertext_b64).ok()?;
    let iv = base64_decode(iv_b64).ok()?;
    let expected_mac = base64_decode(mac_b64).ok()?;
    let iv: &[u8; 16] = iv.as_slice().try_into().ok()?;

    // Encrypt-then-MAC: the MAC covers the ciphertext bytes. The compare does
    // not stop at the first differing byte.
    let mac = hmac_sha256(mac_key, &ct).ok()?;
    let diff = mac
        .iter()
        .zip(&expected_mac)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b));
    if mac.len() != expected_mac.len() || diff != 0 {
        return None;
    }

    let mut cipher = ctr::Ctr128BE::<Aes256>::new(aes_key.into(), iv.into());
    cipher.apply_keystream(&mut ct);

    // Plaintext is the base64 of the 32-byte backup private key.
    let key_b64 = String::from_utf8(ct).ok()?;
    let key_bytes = base64_decode(key_b64.trim()).ok()?;
    if key_bytes.len() != 32 {
        return None;
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&key_bytes);
    Some(out)
}

/// Cap on retained Olm sessions per peer device: enough to decrypt recent
/// messages and keep the send session valid, while bounding the persisted state.
const MAX_OLM_SESSIONS_PER_PEER: usize = 3;

/// Cap on held inbound Megolm sessions of one room from one sender device.
const MAX_INBOUND_PER_SENDER: usize = 4;

/// Cap on held inbound Megolm sessions in total.
const MAX_INBOUND_SESSIONS: usize = 32;

/// Cap on private one-time keys held by the account, published or not. With
/// the current and previous fallback key the account pickle stays within
/// [`crate::store::ACCOUNT_PICKLE_MAX`]. Claimed keys that are never used stay
/// held, so once the cap is reached no new one-time keys are generated and new
/// Olm sessions use the fallback key.
const MAX_STORED_ONE_TIME_KEYS: usize = 60;

/// Olm/Megolm state: device account, backup decryptor, and live sessions.
pub struct Crypto {
    account: Account,
    backup: Option<PkDecryption>,
    inbound: BTreeMap<String, InboundEntry>, // session_id -> inbound megolm
    outbound: BTreeMap<String, Outbound>,    // room_id -> outbound megolm
    olm: BTreeMap<String, Vec<Session>>,     // device curve25519 -> olm sessions
    last_seq: u64,                           // seq of the youngest inbound entry
    account_dirty: bool,                     // a one-time key was used since the last save
}

impl Crypto {
    /// Create a brand-new device account.
    pub fn create() -> Self {
        Self::new(Account::new())
    }

    pub fn new(account: Account) -> Self {
        Self {
            account,
            backup: None,
            inbound: BTreeMap::new(),
            outbound: BTreeMap::new(),
            olm: BTreeMap::new(),
            last_seq: 0,
            account_dirty: false,
        }
    }

    /// Restore a persisted account, or `None` if the pickle is unreadable.
    pub fn from_account_pickle(bytes: &[u8]) -> Option<Self> {
        let pickle: AccountPickle = serde_json::from_slice(bytes).ok()?;
        Some(Self::new(Account::from_pickle(pickle)))
    }

    /// Serialize the account for sealed persistence, `None` when it does not
    /// serialize.
    pub fn account_pickle(&self) -> Option<Vec<u8>> {
        serde_json::to_vec(&self.account.pickle()).ok()
    }

    /// True when an inbound Olm session used up a one-time key that the saved
    /// account still holds.
    pub fn account_dirty(&self) -> bool {
        self.account_dirty
    }

    /// Record that the current account pickle is saved.
    pub fn mark_account_saved(&mut self) {
        self.account_dirty = false;
    }

    /// Serialize the inbound room keys and Olm sessions for sealed persistence,
    /// so a reboot does not have to re-fetch the whole key backup. A snapshot
    /// longer than `max_len` bytes first sheds the largest sessions, Olm or
    /// Megolm, until it fits. `None` when the state does not serialize.
    pub fn export_state(&mut self, max_len: usize) -> Option<Vec<u8>> {
        loop {
            let bytes = self.snapshot()?;
            match bytes.len().checked_sub(max_len) {
                Some(excess) if excess > 0 && self.shed(excess) => {}
                _ => return Some(bytes),
            }
        }
    }

    fn snapshot(&self) -> Option<Vec<u8>> {
        let state = CryptoState {
            inbound: self
                .inbound
                .iter()
                .map(|(k, v)| (k.clone(), v.pickle()))
                .collect(),
            olm: self
                .olm
                .iter()
                .map(|(k, v)| (k.clone(), v.iter().map(|s| s.pickle()).collect()))
                .collect(),
        };
        serde_json::to_vec(&state).ok()
    }

    /// Drop the largest persisted sessions until their serialized lengths add
    /// up to at least `excess` bytes. False when nothing was dropped.
    fn shed(&mut self, excess: usize) -> bool {
        // (serialized length, session id or peer key, index in the peer's Olm list)
        let mut items: Vec<(usize, String, Option<usize>)> = Vec::new();
        for (id, e) in &self.inbound {
            items.push((json_len(&e.pickle()), id.clone(), None));
        }
        for (peer, sessions) in &self.olm {
            for (i, s) in sessions.iter().enumerate() {
                items.push((json_len(&s.pickle()), peer.clone(), Some(i)));
            }
        }
        items.sort_unstable_by_key(|item| Reverse(item.0));
        let mut freed = 0;
        let mut olm_drops: Vec<(String, usize)> = Vec::new();
        for (len, key, olm_index) in items {
            if freed >= excess {
                break;
            }
            freed += len;
            match olm_index {
                Some(i) => olm_drops.push((key, i)),
                None => {
                    self.inbound.remove(&key);
                }
            }
        }
        // Highest index first, so the remaining indices of a peer stay valid.
        olm_drops.sort_unstable_by_key(|drop| Reverse(drop.1));
        for (peer, i) in olm_drops {
            if let Some(sessions) = self.olm.get_mut(&peer) {
                sessions.remove(i);
                if sessions.is_empty() {
                    self.olm.remove(&peer);
                }
            }
        }
        freed > 0
    }

    /// Restore inbound room keys and Olm sessions from a previously
    /// [`export_state`]ed snapshot. The inbound caps apply as on admission.
    pub fn import_state(&mut self, bytes: &[u8]) {
        if let Ok(state) = serde_json::from_slice::<CryptoState>(bytes) {
            for (id, pickle) in state.inbound {
                self.hold(
                    id,
                    InboundEntry {
                        session: InboundGroupSession::from_pickle(pickle.session),
                        room_id: pickle.room_id,
                        sender_key: pickle.sender_key,
                        from_backup: pickle.from_backup,
                        seq: 0,
                    },
                );
            }
            for (curve, pickles) in state.olm {
                self.olm.insert(
                    curve,
                    pickles.into_iter().map(Session::from_pickle).collect(),
                );
            }
        }
    }

    /// Enable the backup receive path from the raw 32-byte Megolm backup
    /// curve25519 private key (obtained via [`ssss_decrypt_backup_key`]).
    pub fn set_backup_key(&mut self, key: &[u8; 32]) {
        self.backup = Some(PkDecryption::from_key(Curve25519SecretKey::from_slice(key)));
    }

    pub fn has_backup(&self) -> bool {
        self.backup.is_some()
    }

    /// Unpadded base64 of the backup public key, `None` without a backup key.
    /// A backup version whose `auth_data.public_key` differs is not used.
    pub fn backup_public_key(&self) -> Option<String> {
        self.backup.as_ref().map(|b| b.public_key().to_base64())
    }

    /// Encrypt one inbound session for the server-side key backup
    /// (`m.megolm_backup.v1.curve25519-aes-sha2`). Returns the
    /// `(ciphertext, mac, ephemeral)` triplet (unpadded base64) for the backup
    /// `session_data`, or `None` when the session is unknown or no backup key is
    /// armed. Lets a device that was offline at send time restore the room key.
    pub fn backup_session_blob(&self, session_id: &str) -> Option<(String, String, String)> {
        let backup = self.backup.as_ref()?;
        let inbound = &self.inbound.get(session_id)?.session;
        let exported = inbound.export_at_first_known_index().to_base64();
        let session_data = format!(
            "{{\"algorithm\":\"m.megolm.v1.aes-sha2\",\"forwarding_curve25519_key_chain\":[],\"sender_claimed_keys\":{{\"ed25519\":\"{ed}\"}},\"sender_key\":\"{ck}\",\"session_key\":\"{sk}\"}}",
            ed = json_escape(&self.identity_ed25519()),
            ck = json_escape(&self.identity_curve25519()),
            sk = json_escape(&exported),
        );
        let message = PkEncryption::from(backup)
            .encrypt(session_data.as_bytes())
            .ok()?;
        Some((
            cdc_badge_plugin::crypto::base64_encode(&message.ciphertext).ok()?,
            cdc_badge_plugin::crypto::base64_encode(&message.mac).ok()?,
            message.ephemeral_key.to_base64(),
        ))
    }

    pub fn session_count(&self) -> usize {
        self.inbound.len()
    }

    /// True when an inbound session with `session_id` is held.
    pub fn holds_session(&self, session_id: &str) -> bool {
        self.inbound.contains_key(session_id)
    }

    pub fn identity_curve25519(&self) -> String {
        self.account.curve25519_key().to_base64()
    }

    pub fn identity_ed25519(&self) -> String {
        self.account.ed25519_key().to_base64()
    }

    // --- Receive (backup) -------------------------------------------------

    /// Id of the oldest inbound session that satisfies `pred`.
    fn oldest(&self, pred: impl Fn(&InboundEntry) -> bool) -> Option<String> {
        self.inbound
            .iter()
            .filter(|(_, e)| pred(e))
            .min_by_key(|(_, e)| e.seq)
            .map(|(id, _)| id.clone())
    }

    /// Id of the session that has to go before a new session of `room_id` from
    /// `sender_key` fits the caps: the oldest of that room and sender when they
    /// hold [`MAX_INBOUND_PER_SENDER`], else the oldest overall when
    /// [`MAX_INBOUND_SESSIONS`] are held. `None` when the new session fits.
    fn eviction_candidate(&self, room_id: &str, sender_key: &str) -> Option<String> {
        let same = |e: &InboundEntry| e.room_id == room_id && e.sender_key == sender_key;
        if self.inbound.values().filter(|e| same(e)).count() >= MAX_INBOUND_PER_SENDER {
            self.oldest(same)
        } else if self.inbound.len() >= MAX_INBOUND_SESSIONS {
            self.oldest(|_| true)
        } else {
            None
        }
    }

    /// Hold a new inbound session as the youngest, evicting the
    /// [`Self::eviction_candidate`].
    fn hold(&mut self, session_id: String, mut entry: InboundEntry) {
        if let Some(old) = self.eviction_candidate(&entry.room_id, &entry.sender_key) {
            self.inbound.remove(&old);
        }
        self.last_seq += 1;
        entry.seq = self.last_seq;
        self.inbound.insert(session_id, entry);
    }

    /// Add or upgrade an inbound session. Rejected when the key does not
    /// produce `session_id`, or when a session of that id is already bound to
    /// another room or sender. A key delivered over Olm always replaces a
    /// backup session of the same id; otherwise an existing session is replaced
    /// only by a connected one with a lower first known index. A new session
    /// beyond a cap evicts the [`Self::eviction_candidate`] unless it comes from
    /// the backup, which is then rejected.
    fn insert_inbound(
        &mut self,
        session_id: &str,
        mut session: InboundGroupSession,
        room_id: &str,
        sender_key: &str,
        from_backup: bool,
    ) -> bool {
        if session.session_id() != session_id {
            return false;
        }
        if !from_backup && self.inbound.get(session_id).is_some_and(|h| h.from_backup) {
            self.inbound.remove(session_id);
        }
        let Some(held) = self.inbound.get_mut(session_id) else {
            if from_backup && self.eviction_candidate(room_id, sender_key).is_some() {
                return false;
            }
            self.hold(
                session_id.to_string(),
                InboundEntry {
                    session,
                    room_id: room_id.to_string(),
                    sender_key: sender_key.to_string(),
                    from_backup,
                    seq: 0,
                },
            );
            return true;
        };
        if held.room_id != room_id || held.sender_key != sender_key {
            return false;
        }
        // Only a session connected to the held one (same key chain) with a
        // lower first known index replaces it.
        match held.session.compare(&mut session) {
            SessionOrdering::Worse => {
                held.session = session;
                true
            }
            SessionOrdering::Unconnected | SessionOrdering::Equal | SessionOrdering::Better => {
                false
            }
        }
    }

    /// Decrypt one backed-up session blob and import its Megolm session, bound
    /// to `room_id` and the entry's `sender_key`. An entry without
    /// `sender_key` is rejected, and a backup session never evicts a held one.
    pub fn import_backup_session(
        &mut self,
        room_id: &str,
        session_id: &str,
        ciphertext: &str,
        mac: &str,
        ephemeral: &str,
    ) -> bool {
        let backup = match self.backup.as_ref() {
            Some(b) => b,
            None => return false,
        };
        let message = match Message::from_base64(ciphertext, mac, ephemeral) {
            Ok(m) => m,
            Err(_) => return false,
        };
        let plain = match backup.decrypt(&message) {
            Ok(p) => p,
            Err(_) => return false,
        };
        let (key_b64, sender_key) = match session_key_from_backup(&plain) {
            Some(k) => k,
            None => return false,
        };
        let exported = match ExportedSessionKey::from_base64(&key_b64) {
            Ok(e) => e,
            Err(_) => return false,
        };
        let session = InboundGroupSession::import(&exported, SessionConfig::version_1());
        self.insert_inbound(session_id, session, room_id, &sender_key, true)
    }

    /// Decrypt a Megolm timeline event of `room_id` sent by `sender_key`;
    /// returns the plaintext message body. `None` when the session is bound to
    /// a different room or sender, or the plaintext names another room.
    pub fn decrypt_megolm(
        &mut self,
        session_id: &str,
        ciphertext_b64: &str,
        room_id: &str,
        sender_key: &str,
    ) -> Option<String> {
        let entry = self.inbound.get_mut(session_id)?;
        if entry.room_id != room_id || entry.sender_key != sender_key {
            return None;
        }
        let message = MegolmMessage::from_base64(ciphertext_b64).ok()?;
        let decrypted = entry.session.decrypt(&message).ok()?;
        let event: MegolmPlaintext = serde_json::from_slice(&decrypted.plaintext).ok()?;
        (event.room_id == room_id).then_some(event.content.body)
    }

    // --- Send -------------------------------------------------------------

    /// Canonical-JSON `device_keys` object, signed with our Ed25519 key.
    pub fn device_keys_json(&self, user_id: &str, device_id: &str) -> String {
        let curve = self.identity_curve25519();
        let ed = self.identity_ed25519();
        // Keys must be in canonical (lexicographic) order for the signature.
        let signed = format!(
            "{{\"algorithms\":[\"m.olm.v1.curve25519-aes-sha2\",\"m.megolm.v1.aes-sha2\"],\"device_id\":\"{dev}\",\"keys\":{{\"curve25519:{dev}\":\"{curve}\",\"ed25519:{dev}\":\"{ed}\"}},\"user_id\":\"{user}\"}}",
            dev = json_escape(device_id),
            curve = json_escape(&curve),
            ed = json_escape(&ed),
            user = json_escape(user_id),
        );
        let sig = self.account.sign(signed.as_bytes()).to_base64();
        // Re-emit with the signatures block appended.
        format!(
            "{{\"algorithms\":[\"m.olm.v1.curve25519-aes-sha2\",\"m.megolm.v1.aes-sha2\"],\"device_id\":\"{dev}\",\"keys\":{{\"curve25519:{dev}\":\"{curve}\",\"ed25519:{dev}\":\"{ed}\"}},\"signatures\":{{\"{user}\":{{\"ed25519:{dev}\":\"{sig}\"}}}},\"user_id\":\"{user}\"}}",
            dev = json_escape(device_id),
            curve = json_escape(&curve),
            ed = json_escape(&ed),
            user = json_escape(user_id),
            sig = json_escape(&sig),
        )
    }

    /// Generate up to `count` one-time keys, never holding more than
    /// [`MAX_STORED_ONE_TIME_KEYS`] private ones, and return every unpublished
    /// one-time key as the signed `one_time_keys` object for `/keys/upload`.
    pub fn one_time_keys_json(&mut self, user_id: &str, device_id: &str, count: usize) -> String {
        let free =
            MAX_STORED_ONE_TIME_KEYS.saturating_sub(self.account.stored_one_time_key_count());
        self.account.generate_one_time_keys(count.min(free));
        self.signed_keys_json(user_id, device_id, self.account.one_time_keys(), false)
    }

    /// Return the signed `fallback_keys` object for `/keys/upload` with the
    /// unpublished fallback key, generating a new one when none is pending. The
    /// account keeps the private part of the current and the previous fallback
    /// key.
    pub fn fallback_key_json(&mut self, user_id: &str, device_id: &str) -> String {
        if self.account.fallback_key().is_empty() {
            self.account.generate_fallback_key();
        }
        self.signed_keys_json(user_id, device_id, self.account.fallback_key(), true)
    }

    /// Mark every one-time and fallback key returned so far as published.
    pub fn mark_keys_published(&mut self) {
        self.account.mark_keys_as_published();
    }

    /// Signed `signed_curve25519` key objects; a fallback key carries
    /// `"fallback":true` inside the signed content.
    fn signed_keys_json(
        &self,
        user_id: &str,
        device_id: &str,
        keys: impl IntoIterator<Item = (KeyId, Curve25519PublicKey)>,
        fallback: bool,
    ) -> String {
        let flag = if fallback { "\"fallback\":true," } else { "" };
        let mut entries: Vec<String> = Vec::new();
        for (key_id, key) in keys {
            let key_b64 = key.to_base64();
            let signed = format!("{{{}\"key\":\"{}\"}}", flag, json_escape(&key_b64));
            let sig = self.account.sign(signed.as_bytes()).to_base64();
            entries.push(format!(
                "\"signed_curve25519:{}\":{{{}\"key\":\"{}\",\"signatures\":{{\"{}\":{{\"ed25519:{}\":\"{}\"}}}}}}",
                json_escape(&key_id.to_base64()),
                flag,
                json_escape(&key_b64),
                json_escape(user_id),
                json_escape(device_id),
                json_escape(&sig),
            ));
        }
        format!("{{{}}}", entries.join(","))
    }

    /// True when at least one Olm session with this device exists.
    pub fn has_olm_session(&self, device_curve25519: &str) -> bool {
        self.olm
            .get(device_curve25519)
            .is_some_and(|v| !v.is_empty())
    }

    /// Establish an outbound Olm session to a device from its claimed OTK,
    /// appending it to that device's session list (never replacing sessions we
    /// may still need to decrypt incoming messages with).
    pub fn establish_olm(&mut self, device_curve25519: &str, one_time_key: &str) -> bool {
        let identity = match Curve25519PublicKey::from_base64(device_curve25519) {
            Ok(k) => k,
            Err(_) => return false,
        };
        let otk = match Curve25519PublicKey::from_base64(one_time_key) {
            Ok(k) => k,
            Err(_) => return false,
        };
        match self
            .account
            .create_outbound_session(OlmSessionConfig::version_1(), identity, otk)
        {
            Ok(session) => {
                let v = self.olm.entry(device_curve25519.to_string()).or_default();
                v.push(session);
                while v.len() > MAX_OLM_SESSIONS_PER_PEER {
                    v.remove(0);
                }
                true
            }
            Err(_) => false,
        }
    }

    /// Olm-encrypt `plaintext` for a device; returns `(message_type, body_b64)`.
    /// The base64 of the ciphertext is done by the host (offloads it from wasm).
    pub fn olm_encrypt(
        &mut self,
        device_curve25519: &str,
        plaintext: &str,
    ) -> Option<(u8, String)> {
        // Reuse this device's current send session (the most recently established).
        let session = self.olm.get_mut(device_curve25519)?.last_mut()?;
        let message = session.encrypt(plaintext.as_bytes()).ok()?;
        let (kind, bytes) = message.to_parts();
        let body = cdc_badge_plugin::crypto::base64_encode(&bytes).ok()?;
        Some((kind as u8, body))
    }

    /// Decrypt an incoming Olm to-device message from `sender_curve25519`. A
    /// pre-key message (`msg_type == 0`) creates a fresh inbound Olm session and
    /// uses up its one-time key, which marks the account dirty; a normal message
    /// (`msg_type == 1`) advances the existing one. Returns the
    /// decrypted to-device event JSON, or `None` on any failure.
    pub fn olm_decrypt(
        &mut self,
        sender_curve25519: &str,
        msg_type: u8,
        body_b64: &str,
    ) -> Option<String> {
        let sender = Curve25519PublicKey::from_base64(sender_curve25519).ok()?;
        let bytes = cdc_badge_plugin::crypto::base64_decode(body_b64).ok()?;
        let message = OlmMessage::from_parts(msg_type as usize, &bytes).ok()?;
        // Try every existing session for this peer first, so a received message
        // never clobbers the session we use for sending. Only a pre-key that
        // matches no existing session creates a new one, appended to the list.
        if let Some(sessions) = self.olm.get_mut(sender_curve25519) {
            for s in sessions.iter_mut() {
                if let Ok(pt) = s.decrypt(&message) {
                    return String::from_utf8(pt).ok();
                }
            }
        }
        if let OlmMessage::PreKey(pre) = &message {
            let result = self
                .account
                .create_inbound_session(OlmSessionConfig::version_1(), sender, pre)
                .ok()?;
            self.account_dirty = true;
            let plaintext = result.plaintext;
            let v = self.olm.entry(sender_curve25519.to_string()).or_default();
            v.push(result.session);
            while v.len() > MAX_OLM_SESSIONS_PER_PEER {
                v.remove(0);
            }
            return String::from_utf8(plaintext).ok();
        }
        None
    }

    /// Import a Megolm room key received via to-device from the device
    /// `sender_key`, so timeline events encrypted with it become decryptable.
    /// Returns false on a malformed or rejected key (see [`Self::insert_inbound`]).
    /// A new key beyond a cap evicts the oldest held one.
    pub fn import_room_key(
        &mut self,
        session_id: &str,
        session_key_b64: &str,
        room_id: &str,
        sender_key: &str,
    ) -> bool {
        let key = match SessionKey::from_base64(session_key_b64) {
            Ok(k) => k,
            Err(_) => return false,
        };
        let session = InboundGroupSession::new(&key, SessionConfig::version_1());
        self.insert_inbound(session_id, session, room_id, sender_key, false)
    }

    /// Forget the outbound session of a room, so the next message starts a
    /// fresh one that is distributed to the current members only.
    pub fn drop_outbound(&mut self, room_id: &str) {
        self.outbound.remove(room_id);
    }

    /// Forget every Megolm session of a room the account has left.
    pub fn forget_room(&mut self, room_id: &str) {
        self.inbound.retain(|_, e| e.room_id != room_id);
        self.drop_outbound(room_id);
    }

    /// `(session_id, session_key_b64)` of the live outbound session of a room
    /// at its current index, for sharing with members who joined later.
    pub fn outbound_key(&self, room_id: &str) -> Option<(String, String)> {
        let session = &self.outbound.get(room_id)?.session;
        Some((session.session_id(), session.session_key().to_base64()))
    }

    /// Get or create the outbound Megolm session for a room; returns
    /// `(session_id, session_key_b64, is_new)`. A session that has encrypted
    /// `rotation.period_msgs` messages or is `rotation.period_ms` old at
    /// `now_ms` (uptime) is replaced first. When `is_new` is false the room key
    /// was already distributed and need not be sent again.
    pub fn ensure_outbound(
        &mut self,
        room_id: &str,
        now_ms: u64,
        rotation: Rotation,
    ) -> (String, String, bool) {
        if self.outbound.get(room_id).is_some_and(|o| {
            o.session.message_index() >= rotation.period_msgs
                || now_ms.saturating_sub(o.created_ms) >= rotation.period_ms
        }) {
            self.drop_outbound(room_id);
        }
        let is_new = !self.outbound.contains_key(room_id);
        let session = &self
            .outbound
            .entry(room_id.to_string())
            .or_insert_with(|| Outbound {
                session: GroupSession::new(SessionConfig::version_1()),
                created_ms: now_ms,
            })
            .session;
        let session_id = session.session_id();
        let session_key = session.session_key();
        if is_new {
            // Keep the matching inbound session locally so the sender can decrypt
            // (and persist/back up) its own messages; recipients import the same
            // key via the to-device room-key distribution.
            let inbound = InboundGroupSession::new(&session_key, SessionConfig::version_1());
            let own_curve = self.account.curve25519_key().to_base64();
            self.hold(
                session_id.clone(),
                InboundEntry {
                    session: inbound,
                    room_id: room_id.to_string(),
                    sender_key: own_curve,
                    from_backup: false,
                    seq: 0,
                },
            );
        }
        (session_id, session_key.to_base64(), is_new)
    }

    /// Megolm-encrypt an event for a room; returns the ciphertext base64.
    pub fn encrypt_megolm(&mut self, room_id: &str, plaintext: &str) -> Option<String> {
        let outbound = self.outbound.get_mut(room_id)?;
        Some(outbound.session.encrypt(plaintext.as_bytes()).to_base64())
    }
}

/// `(session_key, sender_key)` from decrypted backup `session_data`, `None`
/// when either is missing or empty (both are required by the
/// `m.megolm_backup.v1.curve25519-aes-sha2` session data format).
fn session_key_from_backup(plain: &[u8]) -> Option<(String, String)> {
    #[derive(Deserialize)]
    struct SessionData {
        session_key: String,
        sender_key: String,
    }
    let data: SessionData = serde_json::from_slice(plain).ok()?;
    (!data.session_key.is_empty() && !data.sender_key.is_empty())
        .then_some((data.session_key, data.sender_key))
}

#[derive(Deserialize)]
struct MessageBody {
    body: String,
}

/// A decrypted Megolm event: the room it names and its message body.
#[derive(Deserialize)]
struct MegolmPlaintext {
    room_id: String,
    content: MessageBody,
}

#[cfg(test)]
fn body_from_event(plain: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct Event {
        content: MessageBody,
    }
    serde_json::from_slice::<Event>(plain)
        .ok()
        .map(|e| e.content.body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base58_encode(data: &[u8]) -> String {
        let mut digits: Vec<u8> = Vec::new();
        for &b in data {
            let mut carry = b as u32;
            for d in digits.iter_mut() {
                carry += (*d as u32) << 8;
                *d = (carry % 58) as u8;
                carry /= 58;
            }
            while carry > 0 {
                digits.push((carry % 58) as u8);
                carry /= 58;
            }
        }
        let mut out = String::new();
        for &b in data {
            if b == 0 {
                out.push('1');
            } else {
                break;
            }
        }
        for &d in digits.iter().rev() {
            out.push(B58[d as usize] as char);
        }
        out
    }

    fn encode_recovery_key(key: &[u8; 32]) -> String {
        let mut bytes = alloc::vec![0x8bu8, 0x01];
        bytes.extend_from_slice(key);
        let parity = bytes.iter().fold(0u8, |acc, &b| acc ^ b);
        bytes.push(parity);
        base58_encode(&bytes)
    }

    #[test]
    fn base58_roundtrip() {
        let data = b"\x00\x00hello base58";
        assert_eq!(base58_decode(&base58_encode(data)).unwrap(), data);
    }

    #[test]
    fn recovery_key_roundtrips() {
        let key = [
            1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
            24, 25, 26, 27, 28, 29, 30, 31, 32,
        ];
        let encoded = encode_recovery_key(&key);
        assert_eq!(parse_recovery_key(&encoded), Some(key));
        let spaced: String = encoded
            .as_bytes()
            .chunks(4)
            .map(|c| core::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(parse_recovery_key(&spaced), Some(key));
    }

    #[test]
    fn recovery_key_rejects_bad_parity() {
        let key = [7u8; 32];
        let mut encoded = encode_recovery_key(&key).into_bytes();
        let last = encoded.len() - 1;
        encoded[last] = if encoded[last] == b'A' { b'B' } else { b'A' };
        let s = String::from_utf8(encoded).unwrap();
        assert_eq!(parse_recovery_key(&s), None);
    }

    // Vector generated independently (Python `cryptography`): HKDF-SHA256 over
    // a 32-zero-byte salt with info "m.megolm_backup.v1", AES-256-CTR with a
    // big-endian 128-bit counter, HMAC-SHA256 over the ciphertext. The IV's low
    // 64 bits are all-ones so the counter carries into the high half within the
    // three ciphertext blocks; that pins the counter width, not just the key.
    const SSSS_CT_B64: &str = "5Vx13c0QmSpCfD2XrG3dVg1Sa9y1jqd6NQhgcrvUb7zfsGQoBYM1xCF6NvY=";
    const SSSS_IV_B64: &str = "EBESExQVFhf//////////w==";
    const SSSS_MAC_B64: &str = "7Lm0znsmS5B5B2rdDs462abWh9TqhWwTbp0m/buoyrk=";

    fn ssss_test_key() -> [u8; 32] {
        let mut key = [0u8; 32];
        for (i, b) in key.iter_mut().enumerate() {
            *b = i as u8;
        }
        key
    }

    #[test]
    fn ssss_decrypt_recovers_known_backup_key() {
        let expected = [
            0x0f, 0x61, 0x9a, 0x27, 0xcf, 0xf6, 0xe9, 0x5a, 0xe6, 0x84, 0x59, 0xba, 0x30, 0xc2,
            0x6b, 0x05, 0xa0, 0x8b, 0x0d, 0x5c, 0xad, 0x66, 0xb7, 0x66, 0x14, 0x69, 0x6b, 0xb4,
            0x01, 0x44, 0x98, 0xa9,
        ];
        assert_eq!(
            ssss_decrypt_backup_key(&ssss_test_key(), SSSS_CT_B64, SSSS_IV_B64, SSSS_MAC_B64),
            Some(expected)
        );
    }

    #[test]
    fn ssss_decrypt_rejects_tampered_ciphertext() {
        use cdc_badge_plugin::crypto::{base64_decode, base64_encode};

        let mut ct = base64_decode(SSSS_CT_B64).unwrap();
        ct[0] ^= 0x01;
        let tampered = base64_encode(&ct).unwrap();
        assert_eq!(
            ssss_decrypt_backup_key(&ssss_test_key(), &tampered, SSSS_IV_B64, SSSS_MAC_B64),
            None
        );
    }

    const ROOM: &str = "!r:s";
    const SENDER: &str = "senderCurve";

    fn room_event(body: &str, room: &str) -> String {
        format!(
            r#"{{"type":"m.room.message","room_id":"{}","content":{{"msgtype":"m.text","body":"{}"}}}}"#,
            room, body
        )
    }

    #[test]
    fn import_room_key_rejects_foreign_session_id() {
        let mut c = Crypto::new(Account::new());
        let group = GroupSession::new(SessionConfig::version_1());
        let key = group.session_key().to_base64();
        assert!(!c.import_room_key("victimSessionId", &key, ROOM, SENDER));
        assert_eq!(c.session_count(), 0);
        assert!(c.import_room_key(&group.session_id(), &key, ROOM, SENDER));
        assert_eq!(c.session_count(), 1);
    }

    #[test]
    fn import_room_key_never_replaces_with_unconnected_or_worse_session() {
        let mut c = Crypto::new(Account::new());
        let mut group = GroupSession::new(SessionConfig::version_1());
        let sid = group.session_id();
        let first = group.session_key().to_base64();
        assert!(c.import_room_key(&sid, &first, ROOM, SENDER));

        // Same session at a later index: worse, must not replace index 0.
        group.encrypt(b"x");
        let later = group.session_key().to_base64();
        assert!(!c.import_room_key(&sid, &later, ROOM, SENDER));

        // Same id, other room or sender: rejected.
        assert!(!c.import_room_key(&sid, &first, "!other:s", SENDER));
        assert!(!c.import_room_key(&sid, &first, ROOM, "otherCurve"));

        // The held index-0 key still decrypts the first message.
        let mut group2 = GroupSession::new(SessionConfig::version_1());
        let sid2 = group2.session_id();
        let k0 = group2.session_key().to_base64();
        let ct0 = group2
            .encrypt(room_event("first", ROOM).as_bytes())
            .to_base64();
        let k1 = group2.session_key().to_base64();
        // Later key first, then the earlier one: the earlier (better) replaces it.
        assert!(c.import_room_key(&sid2, &k1, ROOM, SENDER));
        assert!(c.decrypt_megolm(&sid2, &ct0, ROOM, SENDER).is_none());
        assert!(c.import_room_key(&sid2, &k0, ROOM, SENDER));
        assert_eq!(
            c.decrypt_megolm(&sid2, &ct0, ROOM, SENDER).as_deref(),
            Some("first")
        );
    }

    #[test]
    fn decrypt_megolm_enforces_room_and_sender_binding() {
        let mut c = Crypto::new(Account::new());
        let mut group = GroupSession::new(SessionConfig::version_1());
        let sid = group.session_id();
        assert!(c.import_room_key(&sid, &group.session_key().to_base64(), ROOM, SENDER));

        let ct = group.encrypt(room_event("hi", ROOM).as_bytes()).to_base64();
        assert_eq!(c.decrypt_megolm(&sid, &ct, "!other:s", SENDER), None);
        assert_eq!(c.decrypt_megolm(&sid, &ct, ROOM, "otherCurve"), None);
        // Stripping the sender key from the event does not bypass the binding.
        assert_eq!(c.decrypt_megolm(&sid, &ct, ROOM, ""), None);
        assert_eq!(
            c.decrypt_megolm(&sid, &ct, ROOM, SENDER).as_deref(),
            Some("hi")
        );

        // Plaintext naming another room is a replay, even if the binding fits.
        let replay = group
            .encrypt(room_event("x", "!other:s").as_bytes())
            .to_base64();
        assert_eq!(c.decrypt_megolm(&sid, &replay, ROOM, SENDER), None);
    }

    /// Import a fresh room key; returns its session id.
    fn import_new_key(c: &mut Crypto, room: &str, sender: &str) -> String {
        let group = GroupSession::new(SessionConfig::version_1());
        let sid = group.session_id();
        assert!(c.import_room_key(&sid, &group.session_key().to_base64(), room, sender));
        sid
    }

    #[test]
    fn inbound_sessions_are_capped_oldest_first() {
        let mut c = Crypto::new(Account::new());
        let first = import_new_key(&mut c, ROOM, SENDER);
        for _ in 0..MAX_INBOUND_PER_SENDER {
            import_new_key(&mut c, ROOM, SENDER);
        }
        assert_eq!(c.session_count(), MAX_INBOUND_PER_SENDER);
        assert!(!c.inbound.contains_key(&first));

        let other_room = import_new_key(&mut c, "!other:s", SENDER);
        let mut sender = 0;
        while c.session_count() < MAX_INBOUND_SESSIONS {
            import_new_key(&mut c, ROOM, &format!("sender{}", sender));
            sender += 1;
        }
        let oldest = c.oldest(|_| true).unwrap();
        let youngest = import_new_key(&mut c, ROOM, "late");
        assert_eq!(c.session_count(), MAX_INBOUND_SESSIONS);
        assert!(!c.inbound.contains_key(&oldest));

        // A backup session never evicts.
        let group = GroupSession::new(SessionConfig::version_1());
        let session = InboundGroupSession::new(&group.session_key(), SessionConfig::version_1());
        assert!(!c.insert_inbound(&group.session_id(), session, ROOM, "backup", true));
        assert!(c.inbound.contains_key(&youngest));

        c.forget_room(ROOM);
        assert_eq!(c.session_count(), 1);
        assert!(c.inbound.contains_key(&other_room));
    }

    #[test]
    fn olm_key_replaces_a_backup_session_of_the_same_id() {
        let mut c = Crypto::new(Account::new());
        let mut group = GroupSession::new(SessionConfig::version_1());
        let sid = group.session_id();
        let key = group.session_key();
        let ct = group.encrypt(room_event("hi", ROOM).as_bytes()).to_base64();
        // A backup entry under the real id with a forged binding comes first.
        let forged = InboundGroupSession::new(&key, SessionConfig::version_1());
        assert!(c.insert_inbound(&sid, forged, ROOM, "forgedCurve", true));
        assert_eq!(c.decrypt_megolm(&sid, &ct, ROOM, SENDER), None);
        // The key over Olm replaces it, binding included.
        assert!(c.import_room_key(&sid, &key.to_base64(), ROOM, SENDER));
        assert_eq!(
            c.decrypt_megolm(&sid, &ct, ROOM, SENDER).as_deref(),
            Some("hi")
        );
        assert!(!c.inbound[&sid].from_backup);
        // A backup entry never replaces the key from Olm.
        let again = InboundGroupSession::new(&key, SessionConfig::version_1());
        assert!(!c.insert_inbound(&sid, again, ROOM, "forgedCurve", true));
        // The origin survives a snapshot.
        let mut restored = Crypto::new(Account::new());
        restored.import_state(&c.export_state(usize::MAX).unwrap());
        assert!(!restored.inbound[&sid].from_backup);
    }

    #[test]
    fn backup_session_data_requires_a_sender_key() {
        assert_eq!(
            session_key_from_backup(br#"{"session_key":"K","sender_key":"S"}"#),
            Some((String::from("K"), String::from("S")))
        );
        assert_eq!(session_key_from_backup(br#"{"session_key":"K"}"#), None);
        assert_eq!(
            session_key_from_backup(br#"{"session_key":"K","sender_key":""}"#),
            None
        );
    }

    #[test]
    fn outbound_session_rotates_after_its_message_count_or_age() {
        let mut c = Crypto::new(Account::new());
        let rotation = Rotation {
            period_ms: 1000,
            period_msgs: 2,
        };
        let (first, _, new) = c.ensure_outbound(ROOM, 0, rotation);
        assert!(new);
        c.encrypt_megolm(ROOM, "a").unwrap();
        let (same, _, new) = c.ensure_outbound(ROOM, 10, rotation);
        assert!(!new && same == first);
        c.encrypt_megolm(ROOM, "b").unwrap();
        let (second, _, new) = c.ensure_outbound(ROOM, 20, rotation);
        assert!(new && second != first);
        let (third, _, new) = c.ensure_outbound(ROOM, 1020, rotation);
        assert!(new && third != second);
    }

    #[test]
    fn exported_state_fits_its_budget() {
        // Room ids are at most 255 bytes (Matrix spec): a full set of inbound
        // sessions fits the sealed snapshot budget on its own.
        let long_room = format!("!{}:s", "r".repeat(251));
        let mut c = Crypto::new(Account::new());
        let mut sender = 0;
        while c.session_count() < MAX_INBOUND_SESSIONS {
            import_new_key(&mut c, &long_room, &format!("sender{}", sender));
            sender += 1;
        }
        assert!(c.export_state(usize::MAX).unwrap().len() <= crate::store::CRYPTO_STATE_MAX);

        // Olm sessions on top are shed, largest first, down to the budget.
        for _ in 0..8 {
            let mut peer = Account::new();
            peer.generate_one_time_keys(1);
            let otk = peer.one_time_keys().values().next().unwrap().to_base64();
            assert!(c.establish_olm(&peer.curve25519_key().to_base64(), &otk));
        }
        let full = c.export_state(usize::MAX).unwrap().len();
        let budget = full - full / 8;
        let bytes = c.export_state(budget).unwrap();
        assert!(bytes.len() <= budget);
        let mut restored = Crypto::new(Account::new());
        restored.import_state(&bytes);
        assert_eq!(restored.session_count(), c.session_count());
    }

    #[test]
    fn claimed_one_time_keys_never_outgrow_the_account_budget() {
        const BATCH: usize = 30;
        // Every round the whole server-side pool is claimed and never used, the
        // fallback key is used, and every other upload fails.
        let mut c = Crypto::create();
        for round in 0..2 * MAX_STORED_ONE_TIME_KEYS {
            c.one_time_keys_json("@me:srv", "DEV", BATCH);
            let fallback = c.fallback_key_json("@me:srv", "DEV");
            assert!(fallback.contains("\"fallback\":true,\"key\""));
            if round % 2 == 0 {
                c.mark_keys_published();
            }
            assert!(c.account.stored_one_time_key_count() <= MAX_STORED_ONE_TIME_KEYS);
            assert!(c.account_pickle().unwrap().len() <= crate::store::ACCOUNT_PICKLE_MAX);
        }
        assert_eq!(
            c.account.stored_one_time_key_count(),
            MAX_STORED_ONE_TIME_KEYS
        );

        // Largest pickle: a full store of unpublished one-time keys next to the
        // current (unpublished) and the previous fallback key.
        let mut c = Crypto::create();
        c.fallback_key_json("@me:srv", "DEV");
        c.mark_keys_published();
        c.one_time_keys_json("@me:srv", "DEV", MAX_STORED_ONE_TIME_KEYS + 1);
        c.fallback_key_json("@me:srv", "DEV");
        assert_eq!(c.account.one_time_keys().len(), MAX_STORED_ONE_TIME_KEYS);
        let pickle = c.account_pickle().unwrap();
        assert!(pickle.len() <= crate::store::ACCOUNT_PICKLE_MAX);
        assert!(Crypto::from_account_pickle(&pickle).is_some());
    }

    #[test]
    fn used_one_time_key_is_gone_after_save_and_reload() {
        let mut badge = Crypto::create();
        let otks = badge.one_time_keys_json("@me:srv", "DEV", 1);
        badge.mark_keys_published();
        let otk = otks
            .split("\"key\":\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let badge_curve = badge.identity_curve25519();
        let mut peer = Crypto::create();
        let peer_curve = peer.identity_curve25519();
        assert!(peer.establish_olm(&badge_curve, otk));
        let (kind, body) = peer.olm_encrypt(&badge_curve, "{}").unwrap();
        let before = badge.account_pickle().unwrap();

        assert!(!badge.account_dirty());
        assert!(badge.olm_decrypt(&peer_curve, kind, &body).is_some());
        assert!(badge.account_dirty());
        let saved = badge.account_pickle().unwrap();
        badge.mark_account_saved();
        assert!(!badge.account_dirty());

        // The pickle from before the pre-key message still accepts it again.
        let mut stale = Crypto::from_account_pickle(&before).unwrap();
        assert!(stale.olm_decrypt(&peer_curve, kind, &body).is_some());

        let mut restored = Crypto::from_account_pickle(&saved).unwrap();
        assert_eq!(restored.account.stored_one_time_key_count(), 0);
        assert!(restored.olm_decrypt(&peer_curve, kind, &body).is_none());
    }

    #[test]
    fn account_pickle_roundtrip_and_device_keys() {
        let c = Crypto::new(Account::new());
        let pickle = c.account_pickle().unwrap();
        let restored = Crypto::from_account_pickle(&pickle).unwrap();
        assert_eq!(restored.identity_curve25519(), c.identity_curve25519());
        let dk = c.device_keys_json("@me:srv", "DEV");
        assert!(dk.contains("\"user_id\":\"@me:srv\""));
        assert!(dk.contains("\"signatures\""));
        assert!(dk.contains("curve25519:DEV"));
    }

    #[test]
    fn restored_state_still_decrypts_with_its_binding() {
        let mut c = Crypto::new(Account::new());
        let mut group = GroupSession::new(SessionConfig::version_1());
        let sid = group.session_id();
        assert!(c.import_room_key(&sid, &group.session_key().to_base64(), ROOM, SENDER));
        let ct = group
            .encrypt(room_event("persisted", ROOM).as_bytes())
            .to_base64();

        let mut restored = Crypto::new(Account::new());
        restored.import_state(&c.export_state(usize::MAX).unwrap());
        assert_eq!(restored.decrypt_megolm(&sid, &ct, "!other:s", SENDER), None);
        assert_eq!(
            restored.decrypt_megolm(&sid, &ct, ROOM, SENDER).as_deref(),
            Some("persisted")
        );
    }

    #[test]
    fn megolm_send_then_self_decrypt() {
        // Encrypt with an outbound session, decrypt by importing its key.
        let mut c = Crypto::new(Account::new());
        let (sid, key_b64, is_new) = c.ensure_outbound("!r:s", 0, Rotation::default());
        assert!(is_new);
        let event = r#"{"type":"m.room.message","content":{"msgtype":"m.text","body":"yo"}}"#;
        let ct = c.encrypt_megolm("!r:s", event).unwrap();

        let exported = ExportedSessionKey::from_base64(
            &vodozemac::megolm::SessionKey::from_base64(&key_b64)
                .map(|sk| {
                    InboundGroupSession::new(&sk, SessionConfig::version_1())
                        .export_at_first_known_index()
                        .to_base64()
                })
                .unwrap(),
        )
        .unwrap();
        let mut inbound = InboundGroupSession::import(&exported, SessionConfig::version_1());
        let _ = sid;
        let msg = MegolmMessage::from_base64(&ct).unwrap();
        let dec = inbound.decrypt(&msg).unwrap();
        assert_eq!(body_from_event(&dec.plaintext).as_deref(), Some("yo"));
    }
}
