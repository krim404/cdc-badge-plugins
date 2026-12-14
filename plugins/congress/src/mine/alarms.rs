//! \file
//! \brief Pure alarm planning: ring times, labels, persisted book, sync diff.

use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::alarm::{LABEL_MAX, MAX_ALARMS};

use crate::consts::IDX_NONE;
use crate::core::civil::{to_local, SECS_PER_MIN};
use crate::i18n::{fill, fmt_hhmm, Tr};
use crate::schedule::model::Schedule;

const BLOB_VERSION: u8 = 1;
const COUNT_LEN: usize = 2;
const ENTRY_LEN: usize = 8 + 2 + 4 + 8;
/// Bytes of the blob of a full book.
pub const BLOB_MAX: usize = 1 + COUNT_LEN + MAX_ALARMS * ENTRY_LEN;
const KEY_LABEL: &str = "alarm_label";
const KEY_LABEL_NOROOM: &str = "alarm_label_noroom";

/// \brief `N` bytes of `c` from `at`; `c` is a whole entry, so the range is always in bounds.
fn array_at<const N: usize>(c: &[u8; ENTRY_LEN], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    out.copy_from_slice(&c[at..at + N]);
    out
}

/// \brief One planned alarm of an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlarmEntry {
    pub key: u64,
    pub travel_min: u16,
    /// Firmware alarm id returned by `add_once`.
    pub id: u32,
    /// Ring time in Unix seconds the firmware alarm was set to.
    pub ring: i64,
}

/// \brief Alarms the plugin set, persisted as a blob.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlarmBook {
    pub entries: Vec<AlarmEntry>,
}

impl AlarmBook {
    /// \brief Parse `u8 version`, `u16 LE count`, entries; an empty blob is an empty book, anything short,
    /// foreign or incomplete yields `None`.
    pub fn from_blob(blob: &[u8]) -> Option<Self> {
        let Some((&version, rest)) = blob.split_first() else {
            return Some(Self::default());
        };
        let (head, body) = rest.split_first_chunk::<COUNT_LEN>()?;
        let count = usize::from(u16::from_le_bytes(*head));
        if version != BLOB_VERSION || count > MAX_ALARMS || body.len() != count * ENTRY_LEN {
            return None;
        }
        let entries = body
            .as_chunks::<ENTRY_LEN>()
            .0
            .iter()
            .map(|c| AlarmEntry {
                key: u64::from_le_bytes(array_at(c, 0)),
                travel_min: u16::from_le_bytes(array_at(c, 8)),
                id: u32::from_le_bytes(array_at(c, 10)),
                ring: i64::from_le_bytes(array_at(c, 14)),
            })
            .collect();
        Some(Self { entries })
    }

    pub fn to_blob(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(1 + COUNT_LEN + self.entries.len() * ENTRY_LEN);
        out.push(BLOB_VERSION);
        out.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
        for e in &self.entries {
            out.extend_from_slice(&e.key.to_le_bytes());
            out.extend_from_slice(&e.travel_min.to_le_bytes());
            out.extend_from_slice(&e.id.to_le_bytes());
            out.extend_from_slice(&e.ring.to_le_bytes());
        }
        out
    }

    pub fn get(&self, key: u64) -> Option<&AlarmEntry> {
        self.entries.iter().find(|e| e.key == key)
    }

    /// \brief Insert `entry`, replacing an entry of the same event.
    pub fn upsert(&mut self, entry: AlarmEntry) {
        self.remove(entry.key);
        self.entries.push(entry);
    }

    pub fn remove(&mut self, key: u64) {
        self.entries.retain(|e| e.key != key);
    }

    /// \brief Keep only entries whose `(id, ring time)` is among the firmware's `live` alarms.
    pub fn retain_live(&mut self, live: &[(u32, i64)]) {
        self.entries.retain(|e| live.contains(&(e.id, e.ring)));
    }
}

/// \brief Why an alarm could not be set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlarmError {
    ClockUnset,
    Full,
    TooLate,
    /// The alarm book could not be stored.
    Save,
    Host(i32),
}

impl AlarmError {
    /// \brief i18n key of the message for this error.
    pub fn text_key(self) -> &'static str {
        match self {
            Self::ClockUnset => "alarm_clock_unset",
            Self::Full => "alarm_full",
            Self::TooLate => "alarm_too_late",
            Self::Save => "err_save",
            Self::Host(_) => "alarm_failed",
        }
    }
}

/// \brief What `after_sync` wants done with one book entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlarmChange {
    Keep,
    /// The event at schedule index `idx` starts at another time; `entry` is the current book entry.
    Move {
        idx: usize,
        entry: AlarmEntry,
    },
    Remove(AlarmEntry),
}

/// \brief Ring time of an alarm `travel_min` minutes before `start`.
pub fn ring_time(start: i64, travel_min: u16) -> i64 {
    start - i64::from(travel_min) * SECS_PER_MIN
}

/// \brief Alarm label of event `i`: room, local start time and title, cut to the firmware label limit, without NUL characters.
pub fn label(tr: &dyn Tr, s: &Schedule, i: usize, offset_s: i32) -> String {
    let Some(e) = s.events.get(i) else {
        return String::new();
    };
    let time = fmt_hhmm(&to_local(e.start, offset_s));
    let room = s
        .rooms
        .get(usize::from(e.room))
        .filter(|_| e.room != IDX_NONE);
    let text = match room {
        Some(room) => fill(
            &tr.tr(KEY_LABEL),
            &[("room", room), ("time", &time), ("title", &e.title)],
        ),
        None => fill(
            &tr.tr(KEY_LABEL_NOROOM),
            &[("time", &time), ("title", &e.title)],
        ),
    };
    text.chars()
        .filter(|&c| c != '\0')
        .take(LABEL_MAX)
        .collect()
}

/// \brief One change per book entry, in book order, after the schedule was replaced.
pub fn after_sync(book: &AlarmBook, s: &Schedule, now: i64) -> Vec<AlarmChange> {
    book.entries
        .iter()
        .map(|entry| {
            let Some(idx) = s.events.iter().position(|e| e.key == entry.key) else {
                return AlarmChange::Remove(*entry);
            };
            let ring = ring_time(s.events[idx].start, entry.travel_min);
            if ring <= now {
                AlarmChange::Remove(*entry)
            } else if ring != entry.ring {
                AlarmChange::Move { idx, entry: *entry }
            } else {
                AlarmChange::Keep
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::civil::local_to_utc;
    use crate::i18n::MapTr;
    use crate::schedule::ical::IcalEvent;
    use crate::schedule::model::ScheduleBuilder;
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn full_book_fits_blob_max() {
        let book = AlarmBook {
            entries: (0..MAX_ALARMS as u64)
                .map(|key| AlarmEntry {
                    key,
                    travel_min: 0,
                    id: 0,
                    ring: 0,
                })
                .collect(),
        };
        assert_eq!(book.to_blob().len(), BLOB_MAX);
    }

    const OFF: i32 = 3600;
    const KEY_B: u64 = 0;

    const EN: MapTr = MapTr(&[
        ("alarm_label", "{room} {time} {title}"),
        ("alarm_label_noroom", "{time} {title}"),
    ]);

    fn at(h: u8, m: u8) -> i64 {
        local_to_utc(2026, 12, 28, h, m, OFF)
    }

    fn ev(uid: &str, title: &str, room: &str, start: i64) -> IcalEvent {
        IcalEvent {
            uid: String::from(uid),
            summary: String::from(title),
            start,
            end: start + 3600,
            location: String::from(room),
            categories: Vec::new(),
            description: String::new(),
        }
    }

    fn sched(evs: Vec<IcalEvent>) -> Schedule {
        let mut b = ScheduleBuilder::new(2026);
        for e in evs {
            b.add(e, 0);
        }
        b.finish(0).0
    }

    fn fixture() -> Schedule {
        sched(vec![
            ev("a", "Talk A", "fork", at(14, 0)),
            ev("b", "Talk B", "fork", at(15, 0)),
        ])
    }

    fn key_b() -> u64 {
        let s = fixture();
        s.events.iter().find(|e| e.title == "Talk B").unwrap().key
    }

    fn idx_of(s: &Schedule, title: &str) -> usize {
        s.events.iter().position(|e| e.title == title).unwrap()
    }

    fn book_with(key: u64, travel_min: u16, id: u32, ring: i64) -> AlarmBook {
        AlarmBook {
            entries: vec![AlarmEntry {
                key,
                travel_min,
                id,
                ring,
            }],
        }
    }

    #[test]
    fn ring_with_travel() {
        assert_eq!(ring_time(1_000_000, 15), 1_000_000 - 900);
    }

    #[test]
    fn label_format_and_cut() {
        let s = fixture();
        assert_eq!(
            label(&EN, &s, idx_of(&s, "Talk B"), OFF),
            "fork 15:00 Talk B"
        );
        let long = sched(vec![ev("x", &"T".repeat(100), "fork", at(9, 0))]);
        assert_eq!(label(&EN, &long, 0, OFF).chars().count(), LABEL_MAX);
        let multi = sched(vec![ev("x", &"ä".repeat(100), "fork", at(9, 0))]);
        assert_eq!(label(&EN, &multi, 0, OFF).chars().count(), LABEL_MAX);
    }

    #[test]
    fn label_drops_nul_characters() {
        let s = sched(vec![ev("x", "A\0B", "fo\0rk", at(9, 0))]);
        let l = label(&EN, &s, 0, OFF);
        assert!(!l.contains('\0'));
        assert_eq!(l, "fo rk 09:00 A B");
    }

    #[test]
    fn prune_matches_id_and_ring_time() {
        let mut book = AlarmBook {
            entries: vec![
                AlarmEntry {
                    key: 1,
                    travel_min: 0,
                    id: 5,
                    ring: 100,
                },
                AlarmEntry {
                    key: 2,
                    travel_min: 0,
                    id: 6,
                    ring: 200,
                },
                AlarmEntry {
                    key: 3,
                    travel_min: 0,
                    id: 7,
                    ring: 300,
                },
            ],
        };
        book.retain_live(&[(5, 100), (6, 999), (8, 300)]);
        assert_eq!(book.entries.len(), 1);
        assert_eq!(book.entries[0].key, 1);
    }

    #[test]
    fn label_without_room_has_no_leading_space() {
        let s = sched(vec![ev("x", "Solo", "", at(9, 5))]);
        assert_eq!(label(&EN, &s, 0, OFF), "09:05 Solo");
    }

    #[test]
    fn label_values_are_not_substituted_again() {
        let s = sched(vec![ev("x", "{time} {room}", "{title}", at(9, 5))]);
        assert_eq!(label(&EN, &s, 0, OFF), "{title} 09:05 {time} {room}");
    }

    #[test]
    fn moved_event_moves_alarm() {
        let kb = key_b();
        let book = book_with(kb, 10, 7, at(15, 0) - 600);
        let moved = sched(vec![ev("b", "Talk B", "fork", at(15, 30))]);
        let ch = after_sync(&book, &moved, 0);
        assert!(
            matches!(&ch[..], [AlarmChange::Move { idx: 0, entry }] if entry.travel_min == 10 && entry.id == 7)
        );
    }

    #[test]
    fn unchanged_event_keeps_alarm() {
        let book = book_with(key_b(), 10, 7, at(15, 0) - 600);
        assert!(matches!(
            &after_sync(&book, &fixture(), 0)[..],
            [AlarmChange::Keep]
        ));
    }

    #[test]
    fn vanished_event_removed() {
        let s = sched(vec![ev("a", "Talk A", "fork", at(14, 0))]);
        let book = book_with(key_b(), 10, 7, at(15, 0) - 600);
        assert!(matches!(
            &after_sync(&book, &s, 0)[..],
            [AlarmChange::Remove(_)]
        ));
    }

    #[test]
    fn past_ring_time_removed() {
        let book = book_with(key_b(), 10, 7, at(15, 0) - 600);
        let now = at(15, 0) - 600;
        assert!(matches!(
            &after_sync(&book, &fixture(), now)[..],
            [AlarmChange::Remove(_)]
        ));
    }

    #[test]
    fn blob_roundtrip() {
        let mut book = book_with(KEY_B, 10, 7, 123);
        book.entries.push(AlarmEntry {
            key: u64::MAX,
            travel_min: 120,
            id: u32::MAX,
            ring: -5,
        });
        assert_eq!(AlarmBook::from_blob(&book.to_blob()), Some(book.clone()));
        assert_eq!(book.get(u64::MAX).unwrap().id, u32::MAX);
        assert!(book.get(42).is_none());
    }

    #[test]
    fn blob_truncated_or_foreign_is_rejected() {
        assert_eq!(AlarmBook::from_blob(&[]), Some(AlarmBook::default()));
        assert_eq!(AlarmBook::from_blob(&[BLOB_VERSION]), None);
        assert_eq!(AlarmBook::from_blob(&[BLOB_VERSION + 1, 1, 0]), None);
        let mut b = book_with(1, 5, 2, 3).to_blob();
        b.pop();
        assert_eq!(AlarmBook::from_blob(&b), None);
        let mut huge = vec![BLOB_VERSION, 0xFF, 0xFF];
        huge.extend_from_slice(&[0u8; 64]);
        assert_eq!(AlarmBook::from_blob(&huge), None);
    }

    #[test]
    fn upsert_and_remove() {
        let mut book = book_with(1, 5, 2, 3);
        book.upsert(AlarmEntry {
            key: 1,
            travel_min: 9,
            id: 4,
            ring: 8,
        });
        assert_eq!(book.entries.len(), 1);
        assert_eq!(book.get(1).unwrap().id, 4);
        book.remove(1);
        assert!(book.entries.is_empty());
    }
}
