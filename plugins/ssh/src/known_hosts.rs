//! \file
//! \brief Trust-on-first-use store of server host key fingerprints, one record
//! per `host:port`.

use crate::authkeys::base64;
use crate::store::{Kv, StoreError};
use alloc::format;
use alloc::string::String;

/// \brief Result of comparing a server's host key with the stored one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKeyStatus {
    Known,
    Unknown,
    /// The stored fingerprint differs; it is carried here.
    Changed([u8; 32]),
}

const KEY_PREFIX: &str = "kh_";
const FNV_OFFSET: u32 = 0x811C_9DC5;
const FNV_PRIME: u32 = 0x0100_0193;
const FP_LEN: usize = 32;
const SEPARATOR: u8 = 0;

fn identity(host: &str, port: u16) -> String {
    format!("{host}:{port}")
}

/// \brief NVS key of the record for `host:port`.
pub fn key_for(host: &str, port: u16) -> String {
    let hash = identity(host, port)
        .bytes()
        .fold(FNV_OFFSET, |h, b| (h ^ b as u32).wrapping_mul(FNV_PRIME));
    format!("{KEY_PREFIX}{hash:08x}")
}

/// \brief Compares `fp` (SHA-256 of the host key blob) with the stored record.
pub fn check(kv: &dyn Kv, host: &str, port: u16, fp: &[u8; 32]) -> HostKeyStatus {
    let Some(rec) = kv.get(&key_for(host, port)) else {
        return HostKeyStatus::Unknown;
    };
    let id = identity(host, port);
    let expected_len = id.len() + 1 + FP_LEN;
    if rec.len() != expected_len || &rec[..id.len()] != id.as_bytes() || rec[id.len()] != SEPARATOR
    {
        return HostKeyStatus::Unknown;
    }
    let mut stored = [0u8; FP_LEN];
    stored.copy_from_slice(&rec[id.len() + 1..]);
    if &stored == fp {
        HostKeyStatus::Known
    } else {
        HostKeyStatus::Changed(stored)
    }
}

/// \brief Stores `fp` as the trusted key of `host:port`.
pub fn remember(kv: &mut dyn Kv, host: &str, port: u16, fp: &[u8; 32]) -> Result<(), StoreError> {
    let mut rec = identity(host, port).into_bytes();
    rec.push(SEPARATOR);
    rec.extend_from_slice(fp);
    kv.set(&key_for(host, port), &rec)
}

/// \brief Removes the trusted key of `host:port`.
pub fn forget(kv: &mut dyn Kv, host: &str, port: u16) {
    kv.erase(&key_for(host, port));
}

/// \brief OpenSSH-style text: `SHA256:` and base64 without padding.
pub fn fingerprint_text(fp: &[u8; 32]) -> String {
    format!("SHA256:{}", base64(fp).trim_end_matches('='))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::test_support::MemKv;

    #[test]
    fn unknown_then_known() {
        let mut kv = MemKv::default();
        let fp = [7u8; 32];
        assert_eq!(check(&kv, "h", 22, &fp), HostKeyStatus::Unknown);
        remember(&mut kv, "h", 22, &fp).unwrap();
        assert_eq!(check(&kv, "h", 22, &fp), HostKeyStatus::Known);
    }

    #[test]
    fn changed_key_detected() {
        let mut kv = MemKv::default();
        remember(&mut kv, "h", 22, &[1; 32]).unwrap();
        assert_eq!(
            check(&kv, "h", 22, &[2; 32]),
            HostKeyStatus::Changed([1; 32])
        );
    }

    #[test]
    fn port_is_part_of_identity() {
        let mut kv = MemKv::default();
        remember(&mut kv, "h", 22, &[1; 32]).unwrap();
        assert_eq!(check(&kv, "h", 2222, &[1; 32]), HostKeyStatus::Unknown);
    }

    #[test]
    fn forget_makes_unknown() {
        let mut kv = MemKv::default();
        remember(&mut kv, "h", 22, &[1; 32]).unwrap();
        forget(&mut kv, "h", 22);
        assert_eq!(check(&kv, "h", 22, &[1; 32]), HostKeyStatus::Unknown);
    }

    #[test]
    fn hash_collision_counts_as_unknown() {
        let mut kv = MemKv::default();
        let mut rec = alloc::vec::Vec::from(&b"other:22\0"[..]);
        rec.extend_from_slice(&[1; 32]);
        kv.set(&key_for("h", 22), &rec).unwrap();
        assert_eq!(check(&kv, "h", 22, &[1; 32]), HostKeyStatus::Unknown);
    }

    #[test]
    fn fingerprint_format() {
        assert_eq!(
            fingerprint_text(&[0u8; 32]),
            "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
        );
    }

    #[test]
    fn fingerprint_known_value() {
        let fp: [u8; 32] = core::array::from_fn(|i| i as u8);
        assert_eq!(
            fingerprint_text(&fp),
            "SHA256:AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8"
        );
    }

    #[test]
    fn key_names_fit_nvs() {
        let k = key_for("a-very-long-hostname.example.org", 65535);
        assert!(k.len() <= 15, "{k}");
        assert!(k.starts_with("kh_"));
        assert_ne!(key_for("a", 22), key_for("b", 22));
    }
}
