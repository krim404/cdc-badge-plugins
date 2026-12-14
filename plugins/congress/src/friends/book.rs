//! \file
//! \brief Friend book: received favorites per friend, stored as an NVS blob.

use crate::consts::{FAV_MAX, FRIENDS_MAX, NICK_MAX};
use crate::core::bytes::{seal, truncate_utf8, unseal, Reader, TRAILER_LEN};
use alloc::string::String;
use alloc::vec::Vec;

pub const NVS_KEY: &str = "friends";
const MAGIC: &[u8; 2] = b"CB";
const VERSION: u8 = 1;
const KEY_LEN: usize = 8;
/// Nick length byte, nick, receive time, key count.
const FRIEND_FIXED_LEN: usize = 1 + NICK_MAX + 8 + 2;
/// Bytes of the blob of a full book: magic, version, count, friends, trailer.
pub const BLOB_MAX: usize =
    MAGIC.len() + 2 + FRIENDS_MAX * (FRIEND_FIXED_LEN + FAV_MAX * KEY_LEN) + TRAILER_LEN;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Friend {
    pub nick: String,
    pub received_at: i64,
    pub keys: Vec<u64>,
}

/// \brief The book holds `FRIENDS_MAX` friends already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BookFull;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FriendBook {
    pub friends: Vec<Friend>,
}

impl FriendBook {
    /// \brief Replace the friend with the same nick or add a new one; the nick is cut to `NICK_MAX` bytes first.
    pub fn upsert(&mut self, mut f: Friend) -> Result<(), BookFull> {
        f.nick.truncate(truncate_utf8(&f.nick, NICK_MAX).len());
        if let Some(slot) = self.friends.iter_mut().find(|x| x.nick == f.nick) {
            *slot = f;
        } else if self.friends.len() < FRIENDS_MAX {
            self.friends.push(f);
        } else {
            return Err(BookFull);
        }
        Ok(())
    }

    pub fn remove(&mut self, nick: &str) {
        self.friends.retain(|f| f.nick != nick);
    }

    /// \brief Number of friends who favorited `key`.
    pub fn count_for(&self, key: u64) -> u8 {
        self.nicks_for(key).len() as u8
    }

    pub fn nicks_for(&self, key: u64) -> Vec<&str> {
        self.friends
            .iter()
            .filter(|f| f.keys.contains(&key))
            .map(|f| f.nick.as_str())
            .collect()
    }

    /// \brief Encode; nicks are cut to `NICK_MAX` bytes and keys to `FAV_MAX`, so the result always decodes.
    pub fn to_blob(&self) -> Vec<u8> {
        let mut o = Vec::new();
        o.extend_from_slice(MAGIC);
        o.push(VERSION);
        o.push(self.friends.len().min(FRIENDS_MAX) as u8);
        for f in self.friends.iter().take(FRIENDS_MAX) {
            let keys = &f.keys[..f.keys.len().min(FAV_MAX)];
            let nick = truncate_utf8(&f.nick, NICK_MAX);
            o.push(nick.len() as u8);
            o.extend_from_slice(nick.as_bytes());
            o.extend_from_slice(&f.received_at.to_le_bytes());
            o.extend_from_slice(&(keys.len() as u16).to_le_bytes());
            for k in keys {
                o.extend_from_slice(&k.to_le_bytes());
            }
        }
        seal(o)
    }

    /// \brief Decode; `None` on corruption, truncation or version mismatch.
    pub fn from_blob(b: &[u8]) -> Option<Self> {
        let mut r = Reader(unseal(b)?);
        if r.take(MAGIC.len())? != MAGIC || r.u8()? != VERSION {
            return None;
        }
        let count = usize::from(r.u8()?);
        if count > FRIENDS_MAX {
            return None;
        }
        let friends = (0..count)
            .map(|_| {
                let n = usize::from(r.u8()?);
                let nick = r.text(n, NICK_MAX)?;
                let received_at = r.i64()?;
                let kn = usize::from(r.u16()?);
                if kn > FAV_MAX {
                    return None;
                }
                let keys = (0..kn).map(|_| r.u64()).collect::<Option<_>>()?;
                Some(Friend {
                    nick,
                    received_at,
                    keys,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        (r.remaining() == 0).then_some(Self { friends })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn friend(nick: &str, keys: &[u64]) -> Friend {
        Friend {
            nick: nick.into(),
            received_at: 42,
            keys: keys.to_vec(),
        }
    }

    #[test]
    fn friends_upsert_and_count() {
        let mut b = FriendBook::default();
        b.upsert(friend("anna", &[1, 2])).unwrap();
        b.upsert(friend("bo", &[2])).unwrap();
        assert_eq!(b.count_for(2), 2);
        b.upsert(friend("anna", &[3])).unwrap();
        assert_eq!(b.count_for(2), 1);
        assert_eq!(b.count_for(3), 1);
        assert_eq!(b.nicks_for(3), ["anna"]);
        assert_eq!(b.friends.len(), 2);
    }

    #[test]
    fn full_and_remove() {
        let mut b = FriendBook::default();
        for i in 0..FRIENDS_MAX {
            b.upsert(friend(&alloc::format!("n{i}"), &[])).unwrap();
        }
        assert_eq!(b.upsert(friend("extra", &[])), Err(BookFull));
        b.upsert(friend("n0", &[9])).unwrap();
        b.remove("n1");
        b.upsert(friend("extra", &[])).unwrap();
        assert_eq!(b.friends.len(), FRIENDS_MAX);
    }

    #[test]
    fn blob_roundtrip_and_corruption() {
        let mut b = FriendBook::default();
        b.upsert(friend("anna", &[1, u64::MAX])).unwrap();
        b.upsert(friend("bö", &[])).unwrap();
        let blob = b.to_blob();
        assert_eq!(FriendBook::from_blob(&blob), Some(b));
        for n in 0..blob.len() {
            assert_eq!(FriendBook::from_blob(&blob[..n]), None);
        }
        let mut bad = blob.clone();
        bad[5] ^= 1;
        assert_eq!(FriendBook::from_blob(&bad), None);
        assert_eq!(FriendBook::from_blob(&[]), None);
    }

    #[test]
    fn long_nick_is_cut_and_book_stays_readable() {
        let mut b = FriendBook::default();
        b.upsert(friend(&"ä".repeat(NICK_MAX), &[1])).unwrap();
        assert!(b.friends[0].nick.len() <= NICK_MAX);
        b.upsert(friend(&"ä".repeat(NICK_MAX + 3), &[2])).unwrap();
        assert_eq!(b.friends.len(), 1);
        assert_eq!(FriendBook::from_blob(&b.to_blob()), Some(b));
        let raw = FriendBook {
            friends: alloc::vec![friend(&"x".repeat(3 * NICK_MAX), &[2])],
        };
        let back = FriendBook::from_blob(&raw.to_blob()).unwrap();
        assert_eq!(back.friends[0].nick, "x".repeat(NICK_MAX));
    }

    #[test]
    fn full_book_fits_blob_max() {
        let keys: Vec<u64> = (0..FAV_MAX as u64).collect();
        let mut b = FriendBook::default();
        for i in 0..FRIENDS_MAX {
            let nick = alloc::format!("{i:x>width$}", width = NICK_MAX);
            b.upsert(friend(&nick, &keys)).unwrap();
        }
        assert_eq!(b.to_blob().len(), BLOB_MAX);
    }
}
