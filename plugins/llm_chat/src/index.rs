//! \file
//! \brief List of saved chats, most recently used first.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

/// \brief Most chats kept at once (32 KiB each fits the 512 KiB folder).
pub const MAX_CHATS: usize = 12;
/// \brief First chat id; 0 is the list's "new chat" row.
const FIRST_ID: u32 = 1;

/// \brief One saved chat.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: u32,
    pub title: String,
}

/// \brief The saved chats and the next free id.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Index {
    pub next_id: u32,
    pub chats: Vec<Entry>,
}

impl Index {
    /// \brief Parse a stored index; unreadable data gives an empty one.
    pub fn decode(bytes: &[u8]) -> Self {
        serde_json::from_slice(bytes).unwrap_or_default()
    }

    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("index serializes")
    }

    pub fn is_full(&self) -> bool {
        self.chats.len() >= MAX_CHATS
    }

    /// \brief Add a chat in front. `None` when [`MAX_CHATS`] are saved.
    pub fn add(&mut self, title: &str) -> Option<u32> {
        if self.is_full() {
            return None;
        }
        let id = self.next_id.max(FIRST_ID);
        self.next_id = id.wrapping_add(1).max(FIRST_ID);
        self.chats.insert(
            0,
            Entry {
                id,
                title: title.into(),
            },
        );
        Some(id)
    }

    /// \brief Move a chat to the front and update its title.
    pub fn touch(&mut self, id: u32, title: &str) {
        if let Some(pos) = self.chats.iter().position(|e| e.id == id) {
            let mut e = self.chats.remove(pos);
            e.title = title.into();
            self.chats.insert(0, e);
        }
    }

    pub fn remove(&mut self, id: u32) {
        self.chats.retain(|e| e.id != id);
    }
}

/// \brief Name of a chat's file in the plugin folder.
pub fn file_name(id: u32) -> String {
    format!("c{id}.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(i: &Index) -> Vec<u32> {
        i.chats.iter().map(|e| e.id).collect()
    }

    #[test]
    fn add_touch_remove() {
        let mut i = Index::default();
        assert_eq!(i.add("a"), Some(1));
        assert_eq!(i.add("b"), Some(2));
        assert_eq!(ids(&i), [2, 1]);
        i.touch(1, "a2");
        assert_eq!(ids(&i), [1, 2]);
        assert_eq!(i.chats[0].title, "a2");
        i.touch(99, "x");
        i.remove(1);
        assert_eq!(ids(&i), [2]);
        assert_eq!(i.add("c"), Some(3));
    }

    #[test]
    fn full_at_limit() {
        let mut i = Index::default();
        for n in 0..MAX_CHATS {
            assert!(i.add(&format!("{n}")).is_some());
        }
        assert!(i.is_full());
        assert_eq!(i.add("x"), None);
    }

    #[test]
    fn round_trip_and_garbage() {
        let mut i = Index::default();
        i.add("t");
        assert_eq!(Index::decode(&i.encode()), i);
        assert_eq!(Index::decode(b"[1"), Index::default());
        assert_eq!(file_name(7), "c7.json");
    }
}
