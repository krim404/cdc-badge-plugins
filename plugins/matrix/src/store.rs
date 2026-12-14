//! \file
//! \brief Persistence: NVS for non-secrets, rmem for secrets.
//!
//! Secrets (access token, password, recovery key, pickle key) live only in
//! named rmem slots. A write the secure element rejects is reported to the
//! caller; nothing secret is ever written to NVS. Every NVS value is written
//! in one `set_blob`/`set_str` call and read back with its size bound.

use crate::model::{Config, Session};
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::{crypto, log, nvs, random, rmem, Error, Result};

const TAG: &str = "matrix";

const K_SRV: &str = "srv";
const K_USER: &str = "user";
const K_UID: &str = "uid";
const K_DEVICE: &str = "device";

const R_TOKEN: &str = "mtx_token";
const R_PASS: &str = "mtx_pass";
const R_RECKEY: &str = "mtx_reckey";
const R_PICKLE: &str = "mtx_pickle";

const K_ACCOUNT: &str = "acct";
const K_MG_STATE: &str = "mg_state";
const K_ENC_ROOMS: &str = "enc_rooms";

const STR_CAP: usize = 1024;
const PICKLE_KEY_LEN: usize = 32;
/// Sealed blob layout: `iv(12) || tag(16) || ciphertext`.
const SEAL_IV_LEN: usize = 12;
const SEAL_TAG_LEN: usize = 16;
const SEAL_HEADER_LEN: usize = SEAL_IV_LEN + SEAL_TAG_LEN;
/// NVS budget of the plugin namespace (160 KiB, 5120 entries). A rewrite keeps
/// the old copy of a value until the new one is written, so the worst case is
/// two copies of `mg_state` (48 KiB, 1565 entries each), `acct` up to 16 KiB
/// (525 entries), `enc_rooms` (40 KiB, 1305 entries) and the small values
/// (under 100 entries): 5060 entries.
///
/// Largest sealed Olm account (`acct`).
const ACCOUNT_MAX: usize = 16 * 1024;
/// Largest account pickle that seals within [`ACCOUNT_MAX`].
pub const ACCOUNT_PICKLE_MAX: usize = ACCOUNT_MAX - SEAL_HEADER_LEN;
/// Largest sealed session snapshot (`mg_state`).
const MG_STATE_MAX: usize = 48 * 1024;
/// Largest plaintext session snapshot that seals within [`MG_STATE_MAX`].
pub const CRYPTO_STATE_MAX: usize = MG_STATE_MAX - SEAL_HEADER_LEN;
/// Largest serialized set of encrypted room ids (`enc_rooms`).
const ENC_ROOMS_MAX: usize = 40 * 1024;

/// A secret from rmem, `None` when the slot is empty or not UTF-8. A read
/// error other than an empty slot is returned.
fn secret_read(slot: &str) -> Result<Option<String>> {
    match rmem::read(slot, STR_CAP) {
        Ok(bytes) if bytes.is_empty() => Ok(None),
        Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
        Err(Error::NotFound) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Erase a secret slot; a slot that holds nothing counts as erased.
fn secret_erase(slot: &str) -> Result<()> {
    match rmem::erase(slot) {
        Err(Error::NotFound) => Ok(()),
        r => r,
    }
}

pub fn load_config() -> Result<Config> {
    Ok(Config {
        server: nvs::get_str(K_SRV, 256)?.unwrap_or_default(),
        user: nvs::get_str(K_USER, 256)?.unwrap_or_default(),
    })
}

pub fn save_server(value: &str) -> Result<()> {
    nvs::set_str(K_SRV, value)
}

pub fn save_user(value: &str) -> Result<()> {
    nvs::set_str(K_USER, value)
}

pub fn save_password(value: &str) -> Result<()> {
    rmem::write(R_PASS, value.as_bytes())
}

/// Remove the stored password; the access token keeps the session.
pub fn erase_password() -> Result<()> {
    secret_erase(R_PASS)
}

pub fn load_password() -> Result<Option<String>> {
    secret_read(R_PASS)
}

pub fn save_recovery_key(value: &str) -> Result<()> {
    rmem::write(R_RECKEY, value.as_bytes())
}

pub fn load_recovery_key() -> Result<Option<String>> {
    secret_read(R_RECKEY)
}

/// Whether `token` fits into one rmem slot, the only place it is stored.
pub fn token_fits(token: &str) -> bool {
    token.len() <= usize::from(rmem::slot_size())
}

pub fn save_login(user_id: &str, device_id: &str, token: &str) -> Result<()> {
    nvs::set_str(K_UID, user_id)?;
    nvs::set_str(K_DEVICE, device_id)?;
    rmem::write(R_TOKEN, token.as_bytes())
}

pub fn load_device_id() -> Result<Option<String>> {
    Ok(nvs::get_str(K_DEVICE, 256)?.filter(|s| !s.is_empty()))
}

/// Build a session from storage, `None` when not logged in.
pub fn load_session() -> Result<Option<Session>> {
    let Some(base_url) = nvs::get_str(K_SRV, 256)?.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let Some(token) = secret_read(R_TOKEN)? else {
        return Ok(None);
    };
    Ok(Some(Session {
        base_url,
        token,
        user_id: nvs::get_str(K_UID, 256)?.unwrap_or_default(),
        device_id: load_device_id()?.unwrap_or_default(),
        next_batch: String::new(),
    }))
}

/// Wipe everything this plugin owns (NVS namespace + secret slots). Every
/// slot and the namespace are erased even when one erase fails; the first
/// error is returned.
pub fn reset_all() -> Result<()> {
    let mut result = Ok(());
    for slot in [R_TOKEN, R_PASS, R_RECKEY, R_PICKLE] {
        let erased = secret_erase(slot);
        if result.is_ok() {
            result = erased;
        }
    }
    let erased = nvs::erase_all();
    result.and(erased)
}

// --- Sealed Olm account persistence -----------------------------------------

fn key_from(bytes: &[u8]) -> Option<[u8; PICKLE_KEY_LEN]> {
    let mut k = [0u8; PICKLE_KEY_LEN];
    if bytes.len() != PICKLE_KEY_LEN {
        return None;
    }
    k.copy_from_slice(bytes);
    Some(k)
}

/// The 32-byte key for at-rest sealing, held in rmem only; `None` when the
/// slot holds none. `Err`, with the error logged, when the key is unreadable
/// or has an unexpected size.
fn stored_pickle_key() -> Result<Option<[u8; PICKLE_KEY_LEN]>> {
    match rmem::read(R_PICKLE, PICKLE_KEY_LEN) {
        Ok(b) => match key_from(&b) {
            Some(k) => Ok(Some(k)),
            None => {
                log::error(TAG, "pickle key: slot has an unexpected size");
                Err(Error::InvalidArg)
            }
        },
        Err(Error::NotFound) => Ok(None),
        Err(e) => {
            log::error(
                TAG,
                &alloc::format!("pickle key: rmem read failed: {:?}", e),
            );
            Err(e)
        }
    }
}

/// The key that seals new values. A stable value is critical: if it ever
/// changes, the sealed account no longer unseals and the device identity is
/// lost. A new key is therefore minted only while neither a sealed account
/// nor a sealed session snapshot is stored; a missing key next to sealed data
/// is an error. `Err`, with the error logged, also when the key cannot be
/// created.
fn sealing_key() -> Result<[u8; PICKLE_KEY_LEN]> {
    if let Some(k) = stored_pickle_key()? {
        return Ok(k);
    }
    if nvs::get_blob(K_ACCOUNT, ACCOUNT_MAX)?.is_some()
        || nvs::get_blob(K_MG_STATE, MG_STATE_MAX)?.is_some()
    {
        log::error(TAG, "pickle key: missing while sealed data is stored");
        return Err(Error::NotFound);
    }
    let mut k = [0u8; PICKLE_KEY_LEN];
    if let Err(e) = random::fill(&mut k) {
        log::error(TAG, "pickle key: rng failed");
        return Err(e);
    }
    if let Err(e) = rmem::write(R_PICKLE, &k) {
        log::error(TAG, "pickle key: rmem write failed");
        return Err(e);
    }
    Ok(k)
}

/// Seal `plain` as `iv(12) || tag(16) || ciphertext` with AES-256-GCM.
fn seal(plain: &[u8]) -> Result<Vec<u8>> {
    let key = crypto::sha256(&sealing_key()?)?;
    let mut iv = [0u8; SEAL_IV_LEN];
    random::fill(&mut iv)?;
    let sealed = crypto::aes_gcm_encrypt(&key, &iv, &[], plain)?;
    let mut out = Vec::with_capacity(SEAL_HEADER_LEN + sealed.ciphertext.len());
    out.extend_from_slice(&iv);
    out.extend_from_slice(&sealed.tag);
    out.extend_from_slice(&sealed.ciphertext);
    Ok(out)
}

/// Open a blob sealed by [`seal`]. `Error::InvalidArg` when it is shorter
/// than the header, `Error::NotFound` when no pickle key is stored (none is
/// minted here); a failing key read or decryption is returned as is.
fn unseal(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() < SEAL_HEADER_LEN {
        return Err(Error::InvalidArg);
    }
    let Some(stored) = stored_pickle_key()? else {
        log::error(TAG, "pickle key: missing while sealed data is stored");
        return Err(Error::NotFound);
    };
    let key = crypto::sha256(&stored)?;
    crypto::aes_gcm_decrypt(
        &key,
        &data[..SEAL_IV_LEN],
        &[],
        &data[SEAL_HEADER_LEN..],
        &data[SEAL_IV_LEN..SEAL_HEADER_LEN],
    )
}

/// Persist the sealed Olm account. False, with the error logged, when the
/// pickle exceeds [`ACCOUNT_PICKLE_MAX`] (nothing is written) or sealing or
/// the NVS write fails.
pub fn save_account(pickle: &[u8]) -> bool {
    if pickle.len() > ACCOUNT_PICKLE_MAX {
        log::error(TAG, "save_account: account exceeds its budget");
        return false;
    }
    let sealed = match seal(pickle) {
        Ok(s) => s,
        Err(e) => {
            log::error(TAG, &alloc::format!("save_account: seal failed: {:?}", e));
            return false;
        }
    };
    if let Err(e) = nvs::set_blob(K_ACCOUNT, &sealed) {
        log::error(
            TAG,
            &alloc::format!("save_account: nvs set_blob failed: {:?}", e),
        );
        return false;
    }
    true
}

/// The unsealed Olm account pickle, `None` only when no account is stored. A
/// stored account that cannot be read or unsealed is an `Err`, so the caller
/// never mistakes it for a first run and rotates the device identity.
pub fn load_account() -> Result<Option<Vec<u8>>> {
    nvs::get_blob(K_ACCOUNT, ACCOUNT_MAX)?
        .map(|sealed| unseal(&sealed))
        .transpose()
}

/// Persist the sealed Megolm/Olm session snapshot. False, with the error
/// logged, when sealing or the NVS write fails (`Error::NoMemory` once the
/// namespace quota is exhausted).
pub fn save_crypto_state(state: &[u8]) -> bool {
    let sealed = match seal(state) {
        Ok(s) => s,
        Err(e) => {
            log::error(
                TAG,
                &alloc::format!("save_crypto_state: seal failed: {:?}", e),
            );
            return false;
        }
    };
    if let Err(e) = nvs::set_blob(K_MG_STATE, &sealed) {
        log::error(
            TAG,
            &alloc::format!("save_crypto_state: nvs write failed: {:?}", e),
        );
        return false;
    }
    true
}

/// The unsealed session snapshot, `None` only when none is stored. A stored
/// snapshot that cannot be read or unsealed is an `Err`.
pub fn load_crypto_state() -> Result<Option<Vec<u8>>> {
    nvs::get_blob(K_MG_STATE, MG_STATE_MAX)?
        .map(|sealed| unseal(&sealed))
        .transpose()
}

/// Persist the ids of rooms known to be encrypted (JSON array).
/// `Error::NoMemory`, with nothing written, when the array exceeds
/// [`ENC_ROOMS_MAX`].
pub fn save_encrypted_rooms(ids: &[String]) -> Result<()> {
    let json = serde_json::to_vec(ids).map_err(|_| cdc_badge_plugin::Error::InvalidArg)?;
    if json.len() > ENC_ROOMS_MAX {
        return Err(cdc_badge_plugin::Error::NoMemory);
    }
    nvs::set_blob(K_ENC_ROOMS, &json)
}

/// Ids of rooms known to be encrypted; empty when none are stored or the
/// stored set does not parse. A read error is returned.
pub fn load_encrypted_rooms() -> Result<Vec<String>> {
    Ok(nvs::get_blob(K_ENC_ROOMS, ENC_ROOMS_MAX)?
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store_test_stubs::{nvs_keys, reset};

    #[test]
    fn oversized_secret_is_not_stored() {
        reset();
        let long = "x".repeat(STR_CAP + 1);
        assert!(save_password(&long).is_err());
        assert_eq!(load_password(), Ok(None));
        assert!(nvs_keys().is_empty());
    }

    #[test]
    fn pickle_key_is_minted_once_and_stable() {
        reset();
        let fresh = sealing_key().unwrap();
        assert_ne!(fresh, [0u8; PICKLE_KEY_LEN]);
        assert_eq!(sealing_key(), Ok(fresh));
        assert!(nvs_keys().is_empty());
    }

    #[test]
    fn missing_pickle_key_next_to_sealed_data_is_never_replaced() {
        reset();
        assert!(save_account(&[1u8; 8]));
        rmem::erase(R_PICKLE).unwrap();
        assert_eq!(load_account(), Err(Error::NotFound));
        assert!(!save_crypto_state(&[2u8; 8]));
        assert_eq!(stored_pickle_key(), Ok(None));
    }

    #[test]
    fn every_seal_uses_a_fresh_nonce() {
        reset();
        let first = seal(b"same").unwrap();
        let second = seal(b"same").unwrap();
        assert_ne!(first[..SEAL_IV_LEN], second[..SEAL_IV_LEN]);
        assert_eq!(unseal(&first).unwrap(), b"same");
        assert_eq!(unseal(&seal(b"").unwrap()).unwrap(), b"");
    }

    #[test]
    fn token_longer_than_a_slot_does_not_fit() {
        let slot = usize::from(rmem::slot_size());
        assert!(token_fits(&"t".repeat(slot)));
        assert!(!token_fits(&"t".repeat(slot + 1)));
    }

    #[test]
    fn encrypted_rooms_round_trip() {
        reset();
        assert!(load_encrypted_rooms().unwrap().is_empty());
        let ids = alloc::vec![
            String::from("!a:hs.example"),
            String::from("!b\n\"c:hs.example")
        ];
        save_encrypted_rooms(&ids).unwrap();
        assert_eq!(load_encrypted_rooms(), Ok(ids));
    }

    #[test]
    fn sealed_values_are_single_nvs_blobs() {
        reset();
        let account = alloc::vec![1u8; ACCOUNT_PICKLE_MAX];
        assert!(save_account(&account));
        assert_eq!(load_account(), Ok(Some(account)));
        let state = alloc::vec![2u8; CRYPTO_STATE_MAX];
        assert!(save_crypto_state(&state));
        assert_eq!(load_crypto_state(), Ok(Some(state)));
        let mut keys = nvs_keys();
        keys.sort();
        assert_eq!(keys, [K_ACCOUNT, K_MG_STATE]);
        assert!(!save_account(&alloc::vec![0u8; ACCOUNT_PICKLE_MAX + 1]));
    }

    #[test]
    fn unreadable_pickle_key_is_an_error_not_a_missing_value() {
        reset();
        assert!(save_account(&[1u8; 8]));
        assert!(save_crypto_state(&[2u8; 8]));
        // A slot larger than the read buffer fails the read with ERR_GENERIC.
        let oversized = [3u8; PICKLE_KEY_LEN + 1];
        rmem::write(R_PICKLE, &oversized).unwrap();
        assert!(sealing_key().is_err());
        assert!(load_account().is_err());
        assert!(load_crypto_state().is_err());
        assert!(!save_crypto_state(&[4u8; 8]));
        assert_eq!(rmem::read(R_PICKLE, STR_CAP).unwrap(), oversized);
    }

    #[test]
    fn missing_values_are_none() {
        reset();
        assert_eq!(load_account(), Ok(None));
        assert_eq!(load_crypto_state(), Ok(None));
        assert!(matches!(load_session(), Ok(None)));
        assert_eq!(load_device_id(), Ok(None));
    }

    #[test]
    fn reset_all_tolerates_empty_slots() {
        reset();
        save_password("pw").unwrap();
        assert_eq!(reset_all(), Ok(()));
        assert_eq!(load_password(), Ok(None));
    }
}
