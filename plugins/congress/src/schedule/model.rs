//! \file
//! \brief Schedule model and its builder from parsed iCal events.

use alloc::string::String;
use alloc::vec::Vec;

use super::ical::IcalEvent;
use super::store::{base_len, record_len};
use crate::consts::{
    BUCKETS_MAX, BUCKET_MAX, BUILDER_SLACK, CAT_NOT_RECORDED, CAT_OFFICIAL, DESC_MAX, EVENTS_MAX,
    EVENT_DURATION_MAX_S, IDX_NONE, INDEX_MAX_BYTES, NAME_MAX, TITLE_MAX, UID_MAX,
};
use crate::core::bytes::{printable, truncate_utf8};
use crate::core::hash::{fnv1a64, FNV_SEED};

pub const F_OFFICIAL: u8 = 1;
pub const F_NOT_RECORDED: u8 = 2;
pub const F_PERSONAL: u8 = 4;
pub const F_HUB_FAV: u8 = 8;

const TABLE_MAX: usize = IDX_NONE as usize - 1;

/// Both name tables at their caps leave room for events inside the index limit.
const _: () = assert!(2 * (1 + TABLE_MAX * (1 + NAME_MAX)) < INDEX_MAX_BYTES / 2);

/// \brief Location of an event description inside a description bucket; `len == 0` means none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DescRef {
    pub bucket: u8,
    pub off: u32,
    pub len: u16,
}

/// \brief One schedule entry; `room`/`track` index the schedule tables, `IDX_NONE` means unset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub key: u64,
    pub start: i64,
    pub end: i64,
    pub room: u8,
    pub track: u8,
    pub flags: u8,
    pub title: String,
    pub desc: DescRef,
}

/// \brief Complete schedule; `uids[i]` belongs to `events[i]`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Schedule {
    pub year: i32,
    pub src_hash: u64,
    pub dropped: u16,
    pub rooms: Vec<String>,
    pub tracks: Vec<String>,
    pub events: Vec<Event>,
    pub uids: Vec<String>,
}

fn intern(table: &mut Vec<String>, name: &str) -> u8 {
    let name = printable(name, false);
    let name = truncate_utf8(name.trim(), NAME_MAX);
    if name.is_empty() {
        return IDX_NONE;
    }
    if let Some(i) = table.iter().position(|t| t == name) {
        return i as u8;
    }
    if table.len() >= TABLE_MAX {
        return IDX_NONE;
    }
    table.push(String::from(name));
    (table.len() - 1) as u8
}

/// \brief Event key: hash of the full UID, or of summary plus start without UID.
pub fn event_key(uid: &str, summary: &str, start: i64) -> u64 {
    if uid.is_empty() {
        fnv1a64(fnv1a64(FNV_SEED, summary.as_bytes()), &start.to_le_bytes())
    } else {
        fnv1a64(FNV_SEED, uid.as_bytes())
    }
}

struct Entry {
    ev: Event,
    uid: String,
    desc: String,
}

/// \brief Append `d` to the first bucket with room, opening a new one up to `buckets_max`.
/// `None` when `d` is empty or fits nowhere.
fn place_desc(
    buckets: &mut Vec<Vec<u8>>,
    d: &[u8],
    bucket_max: usize,
    buckets_max: usize,
) -> Option<DescRef> {
    if d.is_empty() {
        return None;
    }
    let len = u16::try_from(d.len()).ok()?;
    let i = match buckets.iter().position(|b| b.len() + d.len() <= bucket_max) {
        Some(i) => i,
        None if buckets.len() < buckets_max && d.len() <= bucket_max => {
            buckets.push(Vec::new());
            buckets.len() - 1
        }
        None => return None,
    };
    let off = u32::try_from(buckets[i].len()).ok()?;
    buckets[i].extend_from_slice(d);
    Some(DescRef {
        bucket: u8::try_from(i).ok()?,
        off,
        len,
    })
}

/// \brief Collects events, interns rooms and tracks, then sorts, limits and packs descriptions.
///
/// It holds at most `EVENTS_MAX + BUILDER_SLACK` events: on reaching that it keeps the first `EVENTS_MAX` in
/// schedule order, so feeds of any length build in bounded memory.
pub struct ScheduleBuilder {
    year: i32,
    rooms: Vec<String>,
    tracks: Vec<String>,
    entries: Vec<Entry>,
    /// Events dropped so far, and how many of them were personal.
    dropped: usize,
    dropped_personal: usize,
}

impl ScheduleBuilder {
    pub fn new(year: i32) -> Self {
        Self {
            year,
            rooms: Vec::new(),
            tracks: Vec::new(),
            entries: Vec::new(),
            dropped: 0,
            dropped_personal: 0,
        }
    }

    /// \brief Add one parsed event; `extra_flags` are ORed into the category-derived flags. Text is made
    /// printable and cut to its limit, the end is kept within `EVENT_DURATION_MAX_S` after the start.
    pub fn add(&mut self, ev: IcalEvent, extra_flags: u8) {
        let mut flags = extra_flags;
        let mut track = IDX_NONE;
        for c in &ev.categories {
            if c.eq_ignore_ascii_case(CAT_OFFICIAL) {
                flags |= F_OFFICIAL;
            } else if c.eq_ignore_ascii_case(CAT_NOT_RECORDED) {
                flags |= F_NOT_RECORDED;
            } else if track == IDX_NONE {
                track = intern(&mut self.tracks, c);
            }
        }
        let room = intern(&mut self.rooms, &ev.location);
        let key = event_key(&ev.uid, &ev.summary, ev.start);
        let end_max = ev.start.saturating_add(EVENT_DURATION_MAX_S);
        self.entries.push(Entry {
            ev: Event {
                key,
                start: ev.start,
                end: ev.end.clamp(ev.start, end_max),
                room,
                track,
                flags,
                title: String::from(truncate_utf8(&printable(&ev.summary, false), TITLE_MAX)),
                desc: DescRef::default(),
            },
            uid: if ev.uid.len() <= UID_MAX {
                ev.uid
            } else {
                String::new()
            },
            desc: String::from(truncate_utf8(&printable(&ev.description, true), DESC_MAX)),
        });
        if self.entries.len() >= EVENTS_MAX + BUILDER_SLACK {
            self.prune();
        }
    }

    /// \brief Keep the first `EVENTS_MAX` entries in schedule order; equal keys keep the order of adding.
    fn prune(&mut self) {
        self.entries.sort_by_key(|e| (e.ev.start, e.ev.room));
        let cut = self.entries.get(EVENTS_MAX..).unwrap_or_default();
        self.dropped += cut.len();
        self.dropped_personal += cut.iter().filter(|e| e.ev.flags & F_PERSONAL != 0).count();
        self.entries.truncate(EVENTS_MAX);
    }

    /// \brief Events without `F_PERSONAL` dropped so far.
    pub fn dropped_public(&self) -> usize {
        self.dropped - self.dropped_personal
    }

    /// \brief Remove the personal events, for an optional feed that is skipped after it was read in part.
    pub fn discard_personal(&mut self) {
        self.entries.retain(|e| e.ev.flags & F_PERSONAL == 0);
        self.dropped -= self.dropped_personal;
        self.dropped_personal = 0;
    }

    /// \brief Set `F_HUB_FAV` on every event whose key is in `keys`.
    pub fn mark_hub_favorites(&mut self, keys: &[u64]) {
        for e in &mut self.entries {
            if keys.contains(&e.ev.key) {
                e.ev.flags |= F_HUB_FAV;
            }
        }
    }

    /// \brief Sort, drop events beyond the limits, pack descriptions into buckets.
    pub fn finish(mut self, src_hash: u64) -> (Schedule, Vec<Vec<u8>>) {
        self.prune();
        let total = self.entries.len() + self.dropped;
        let mut size = base_len(&self.rooms, &self.tracks);
        let mut s = Schedule {
            year: self.year,
            src_hash,
            rooms: self.rooms,
            tracks: self.tracks,
            ..Schedule::default()
        };
        let fit = self
            .entries
            .iter()
            .take_while(|e| {
                size += record_len(&e.ev.title);
                size <= INDEX_MAX_BYTES
            })
            .count();
        self.entries.truncate(fit);
        s.dropped = (total - fit).min(u16::MAX as usize) as u16;

        let mut buckets: Vec<Vec<u8>> = Vec::new();
        for mut e in self.entries {
            if let Some(r) = place_desc(&mut buckets, e.desc.as_bytes(), BUCKET_MAX, BUCKETS_MAX) {
                e.ev.desc = r;
            }
            s.events.push(e.ev);
            s.uids.push(e.uid);
        }
        (s, buckets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(n: i64, flags_hint: &str) -> IcalEvent {
        IcalEvent {
            uid: alloc::format!("u{n}{flags_hint}"),
            summary: alloc::format!("t{n}"),
            start: n,
            end: n + 1,
            ..IcalEvent::default()
        }
    }

    #[test]
    fn long_feeds_keep_the_earliest_events_in_bounded_memory() {
        let mut b = ScheduleBuilder::new(2026);
        let n = 4 * EVENTS_MAX as i64;
        for i in (0..n).rev() {
            b.add(ev(i, ""), 0);
            assert!(b.entries.len() < EVENTS_MAX + BUILDER_SLACK);
        }
        let (s, _) = b.finish(0);
        assert_eq!(s.events.len(), EVENTS_MAX);
        assert_eq!(usize::from(s.dropped), n as usize - EVENTS_MAX);
        assert!(s
            .events
            .iter()
            .enumerate()
            .all(|(i, e)| e.start == i as i64));
    }

    #[test]
    fn discarded_personal_events_are_not_counted() {
        let mut b = ScheduleBuilder::new(2026);
        for i in 0..EVENTS_MAX as i64 {
            b.add(ev(i + 1, "p"), 0);
        }
        b.add(ev(0, "x"), F_PERSONAL);
        for i in 0..2 * EVENTS_MAX as i64 {
            b.add(ev(EVENTS_MAX as i64 + i, "x"), F_PERSONAL);
        }
        assert_eq!(b.dropped_public(), 1);
        b.discard_personal();
        assert_eq!(b.dropped_public(), 1);
        let (s, _) = b.finish(0);
        assert_eq!((s.events.len(), s.dropped), (EVENTS_MAX - 1, 1));
        assert!(s.events.iter().all(|e| e.flags & F_PERSONAL == 0));
    }

    #[test]
    fn text_is_printable_and_spans_are_bounded() {
        let mut b = ScheduleBuilder::new(2026);
        b.add(
            IcalEvent {
                summary: "a\nb\u{1b}c".into(),
                location: "Hall\r1".into(),
                categories: alloc::vec!["x\ty".into()],
                description: "d\ne\u{7}".into(),
                start: 100,
                end: i64::MAX,
                ..IcalEvent::default()
            },
            0,
        );
        b.add(
            IcalEvent {
                summary: "back".into(),
                start: 200,
                end: 50,
                ..IcalEvent::default()
            },
            0,
        );
        let (s, buckets) = b.finish(0);
        let e = &s.events[0];
        assert_eq!(e.title, "a b c");
        assert_eq!(s.rooms[0], "Hall 1");
        assert_eq!(s.tracks[0], "x y");
        assert_eq!(super::super::store::desc(&buckets[0], &e.desc), "d\ne ");
        assert_eq!(e.end, 100 + EVENT_DURATION_MAX_S);
        assert_eq!(s.events[1].end, 200);
    }

    #[test]
    fn place_fills_then_opens_buckets_then_gives_up() {
        let mut buckets: Vec<Vec<u8>> = Vec::new();
        let a = place_desc(&mut buckets, b"aaaa", 6, 2).unwrap();
        assert_eq!((a.bucket, a.off, a.len), (0, 0, 4));
        let b = place_desc(&mut buckets, b"bbbb", 6, 2).unwrap();
        assert_eq!((b.bucket, b.off, b.len), (1, 0, 4));
        let c = place_desc(&mut buckets, b"cc", 6, 2).unwrap();
        assert_eq!((c.bucket, c.off, c.len), (0, 4, 2));
        assert_eq!(place_desc(&mut buckets, b"dddddd", 6, 2), None);
        assert_eq!(buckets.len(), 2);
    }
}
