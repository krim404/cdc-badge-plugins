//! \file
//! \brief Local favorite set, persisted as a blob.

use alloc::vec::Vec;

use crate::consts::FAV_MAX;

const COUNT_LEN: usize = 2;
const KEY_LEN: usize = 8;
/// Bytes of the blob of a full set.
pub const BLOB_MAX: usize = COUNT_LEN + FAV_MAX * KEY_LEN;

/// \brief Sorted set of event keys, at most `FAV_MAX` entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FavSet {
    keys: Vec<u64>,
}

impl FavSet {
    /// \brief Parse `u16 LE count` + `u64 LE keys`; an empty blob is an empty set, any other length or
    /// count mismatch yields `None`.
    pub fn from_blob(blob: &[u8]) -> Option<Self> {
        if blob.is_empty() {
            return Some(Self::default());
        }
        let (head, body) = blob.split_first_chunk::<COUNT_LEN>()?;
        let count = usize::from(u16::from_le_bytes(*head));
        if count > FAV_MAX || body.len() != count * KEY_LEN {
            return None;
        }
        let mut keys: Vec<u64> = body
            .as_chunks::<KEY_LEN>()
            .0
            .iter()
            .map(|c| u64::from_le_bytes(*c))
            .collect();
        keys.sort_unstable();
        keys.dedup();
        Some(Self { keys })
    }

    pub fn to_blob(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(COUNT_LEN + self.keys.len() * KEY_LEN);
        out.extend_from_slice(&(self.keys.len() as u16).to_le_bytes());
        for k in &self.keys {
            out.extend_from_slice(&k.to_le_bytes());
        }
        out
    }

    /// \brief The keys in ascending order.
    pub fn keys(&self) -> &[u64] {
        &self.keys
    }

    pub fn contains(&self, key: u64) -> bool {
        self.keys.binary_search(&key).is_ok()
    }

    /// \brief Flip membership; returns the new state. A full set refuses additions and returns `false`.
    pub fn toggle(&mut self, key: u64) -> bool {
        match self.keys.binary_search(&key) {
            Ok(i) => {
                self.keys.remove(i);
                false
            }
            Err(_) if self.keys.len() >= FAV_MAX => false,
            Err(i) => {
                self.keys.insert(i, key);
                true
            }
        }
    }

    /// \brief Add `key`; returns whether the set changed. A key already present or a full set leaves it unchanged.
    pub fn insert(&mut self, key: u64) -> bool {
        !self.contains(key) && self.toggle(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fav_cap() {
        let mut f = FavSet::default();
        for k in 0..FAV_MAX as u64 {
            assert!(f.toggle(k));
        }
        assert!(!f.toggle(99_999));
        assert!(!f.contains(99_999));
        assert!(!f.toggle(3));
        assert!(!f.contains(3));
    }

    #[test]
    fn insert_adds_once_and_respects_the_cap() {
        let mut f = FavSet::default();
        assert!(f.insert(7));
        assert!(!f.insert(7));
        assert!(f.contains(7));
        for k in 0..FAV_MAX as u64 {
            f.insert(k);
        }
        assert!(!f.insert(99_999));
        assert!(!f.contains(99_999));
        assert!(!f.insert(7) && f.contains(7));
    }

    #[test]
    fn blob_roundtrip_sorted() {
        let mut f = FavSet::default();
        for k in [9u64, 2, 5] {
            f.toggle(k);
        }
        let b = f.to_blob();
        assert_eq!(b.len(), 2 + 24);
        assert_eq!(&b[..2], &[3, 0]);
        assert_eq!(FavSet::from_blob(&b), Some(f.clone()));
        assert!(f.contains(5) && !f.contains(6));
    }

    #[test]
    fn full_set_fits_blob_max_and_lists_keys() {
        let mut f = FavSet::default();
        for k in (0..FAV_MAX as u64).rev() {
            f.toggle(k);
        }
        assert_eq!(f.to_blob().len(), BLOB_MAX);
        assert_eq!(f.keys()[..3], [0, 1, 2]);
    }

    #[test]
    fn blob_truncated_or_foreign_is_rejected() {
        assert_eq!(FavSet::from_blob(&[]), Some(FavSet::default()));
        assert_eq!(FavSet::from_blob(&[7]), None);
        let mut b = alloc::vec![5u8, 0];
        b.extend_from_slice(&1u64.to_le_bytes());
        b.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
        assert_eq!(FavSet::from_blob(&b), None);
        assert_eq!(FavSet::from_blob(&[0xFF, 0xFF]), None);
        assert_eq!(FavSet::from_blob(&[0, 0]), Some(FavSet::default()));
        let mut ok = alloc::vec![1u8, 0];
        ok.extend_from_slice(&9u64.to_le_bytes());
        assert!(FavSet::from_blob(&ok).unwrap().contains(9));
        ok.push(0);
        assert_eq!(FavSet::from_blob(&ok), None);
    }
}
