//! \file
//! \brief Compact on-flash encoding of the schedule: index, UID file and description lookup.

use alloc::string::String;
use alloc::vec::Vec;

use super::model::{DescRef, Event, Schedule};
use crate::core::bytes::{self, seal, truncate_utf8, Reader, TRAILER_LEN};
#[cfg(test)]
use crate::core::hash::{fnv1a64, FNV_SEED};

const MAGIC: &[u8; 4] = b"CGS1";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 4 + 1 + 4 + 8 + 2;
const COUNT_LEN: usize = 2;
/// Bytes of one event record without its title text.
const RECORD_FIXED_LEN: usize = 8 + 8 + 8 + 1 + 1 + 1 + 1 + 1 + 4 + 2;

const UUID_TEXT_LEN: usize = 36;
const UUID_BYTES: usize = 16;
const UUID_DASHES: [usize; 4] = [8, 13, 18, 23];
const TAG_UUID: u8 = 0;
const TAG_RAW: u8 = 1;

/// \brief Decoding failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    BadMagic,
    BadVersion,
    Truncated,
    Checksum,
}

fn table_len(t: &[String]) -> usize {
    1 + t.iter().map(|s| 1 + s.len()).sum::<usize>()
}

/// \brief Encoded size of the index without any event record.
pub fn base_len(rooms: &[String], tracks: &[String]) -> usize {
    HEADER_LEN + table_len(rooms) + table_len(tracks) + COUNT_LEN + TRAILER_LEN
}

/// \brief Encoded size of one event record.
pub fn record_len(title: &str) -> usize {
    RECORD_FIXED_LEN + title.len()
}

/// \brief Encoded size of the index of `s`.
pub fn index_len(s: &Schedule) -> usize {
    base_len(&s.rooms, &s.tracks) + s.events.iter().map(|e| record_len(&e.title)).sum::<usize>()
}

/// \brief Append `s` with a one-byte length; the builder caps keep it within `u8::MAX`.
fn push_str8(out: &mut Vec<u8>, s: &str) {
    debug_assert!(s.len() <= usize::from(u8::MAX));
    let s = truncate_utf8(s, usize::from(u8::MAX));
    out.push(u8::try_from(s.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(s.as_bytes());
}

fn push_table(out: &mut Vec<u8>, t: &[String]) {
    debug_assert!(t.len() <= usize::from(u8::MAX));
    let n = u8::try_from(t.len()).unwrap_or(u8::MAX);
    out.push(n);
    for s in t.iter().take(usize::from(n)) {
        push_str8(out, s);
    }
}

/// \brief Verify and strip the FNV trailer.
fn unseal(b: &[u8]) -> Result<&[u8], StoreError> {
    if b.len() < TRAILER_LEN {
        return Err(StoreError::Truncated);
    }
    bytes::unseal(b).ok_or(StoreError::Checksum)
}

/// \brief Encode the index file (everything except UIDs and descriptions).
pub fn encode_index(s: &Schedule) -> Vec<u8> {
    let mut o = Vec::with_capacity(index_len(s));
    o.extend_from_slice(MAGIC);
    o.push(VERSION);
    o.extend_from_slice(&s.year.to_le_bytes());
    o.extend_from_slice(&s.src_hash.to_le_bytes());
    o.extend_from_slice(&s.dropped.to_le_bytes());
    push_table(&mut o, &s.rooms);
    push_table(&mut o, &s.tracks);
    debug_assert!(s.events.len() <= usize::from(u16::MAX));
    let n = u16::try_from(s.events.len()).unwrap_or(u16::MAX);
    o.extend_from_slice(&n.to_le_bytes());
    for e in s.events.iter().take(usize::from(n)) {
        o.extend_from_slice(&e.key.to_le_bytes());
        o.extend_from_slice(&e.start.to_le_bytes());
        o.extend_from_slice(&e.end.to_le_bytes());
        o.extend_from_slice(&[e.room, e.track, e.flags]);
        push_str8(&mut o, &e.title);
        o.push(e.desc.bucket);
        o.extend_from_slice(&e.desc.off.to_le_bytes());
        o.extend_from_slice(&e.desc.len.to_le_bytes());
    }
    seal(o)
}

fn truncated<T>(v: Option<T>) -> Result<T, StoreError> {
    v.ok_or(StoreError::Truncated)
}

fn string(r: &mut Reader) -> Result<String, StoreError> {
    let n = usize::from(truncated(r.u8())?);
    String::from_utf8(truncated(r.take(n))?.to_vec()).map_err(|_| StoreError::Checksum)
}

fn table(r: &mut Reader) -> Result<Vec<String>, StoreError> {
    (0..truncated(r.u8())?).map(|_| string(r)).collect()
}

/// \brief Decode the index file; the result has empty `uids`.
pub fn decode_index(b: &[u8]) -> Result<Schedule, StoreError> {
    if b.len() >= MAGIC.len() && &b[..MAGIC.len()] != MAGIC {
        return Err(StoreError::BadMagic);
    }
    if b.len() > MAGIC.len() && b[MAGIC.len()] != VERSION {
        return Err(StoreError::BadVersion);
    }
    let mut r = Reader(unseal(b)?);
    truncated(r.take(MAGIC.len() + 1))?;
    let year = i32::from_le_bytes(truncated(r.arr())?);
    let src_hash = u64::from_le_bytes(truncated(r.arr())?);
    let dropped = u16::from_le_bytes(truncated(r.arr())?);
    let rooms = table(&mut r)?;
    let tracks = table(&mut r)?;
    let n = u16::from_le_bytes(truncated(r.arr())?);
    let mut events = Vec::with_capacity(usize::from(n).min(r.remaining() / RECORD_FIXED_LEN));
    for _ in 0..n {
        let key = u64::from_le_bytes(truncated(r.arr())?);
        let start = i64::from_le_bytes(truncated(r.arr())?);
        let end = i64::from_le_bytes(truncated(r.arr())?);
        let [room, track, flags] = truncated(r.arr())?;
        let title = string(&mut r)?;
        let bucket = truncated(r.u8())?;
        let off = u32::from_le_bytes(truncated(r.arr())?);
        let len = u16::from_le_bytes(truncated(r.arr())?);
        events.push(Event {
            key,
            start,
            end,
            room,
            track,
            flags,
            title,
            desc: DescRef { bucket, off, len },
        });
    }
    Ok(Schedule {
        year,
        src_hash,
        dropped,
        rooms,
        tracks,
        events,
        uids: Vec::new(),
    })
}

fn hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

/// \brief Binary form of a lowercase canonical UUID, `None` for any other text.
fn uuid_to_bytes(s: &str) -> Option<[u8; UUID_BYTES]> {
    let b = s.as_bytes();
    if b.len() != UUID_TEXT_LEN {
        return None;
    }
    let mut digits =
        b.iter()
            .enumerate()
            .filter_map(|(i, &c)| match (UUID_DASHES.contains(&i), c) {
                (true, b'-') => None,
                (true, _) => Some(None),
                (false, c) => Some(hex_val(c)),
            });
    let mut out = [0u8; UUID_BYTES];
    for o in &mut out {
        *o = digits.next()??.checked_shl(4)? | digits.next()??;
    }
    Some(out)
}

fn uuid_to_string(b: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(UUID_TEXT_LEN);
    for (i, &x) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            s.push('-');
        }
        s.push(char::from(HEX[usize::from(x >> 4)]));
        s.push(char::from(HEX[usize::from(x & 15)]));
    }
    s
}

/// \brief Encode the UID file (`u.bin`), one entry per event.
pub fn encode_uids(s: &Schedule) -> Vec<u8> {
    let mut o = Vec::new();
    for u in &s.uids {
        match uuid_to_bytes(u) {
            Some(b) => {
                o.push(TAG_UUID);
                o.extend_from_slice(&b);
            }
            None => {
                o.push(TAG_RAW);
                push_str8(&mut o, u);
            }
        }
    }
    seal(o)
}

/// \brief Decode `n` UIDs from the UID file.
pub fn decode_uids(b: &[u8], n: usize) -> Result<Vec<String>, StoreError> {
    let mut r = Reader(unseal(b)?);
    (0..n)
        .map(|_| match truncated(r.u8())? {
            TAG_UUID => Ok(uuid_to_string(truncated(r.take(UUID_BYTES))?)),
            TAG_RAW => string(&mut r),
            _ => Err(StoreError::Checksum),
        })
        .collect()
}

/// \brief Description text of `r` inside `bucket`; empty when absent or out of range.
pub fn desc<'a>(bucket: &'a [u8], r: &DescRef) -> &'a str {
    let start = r.off as usize;
    start
        .checked_add(usize::from(r.len))
        .and_then(|end| bucket.get(start..end))
        .and_then(|b| core::str::from_utf8(b).ok())
        .unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::{BUCKETS_MAX, BUCKET_MAX, EVENTS_MAX, INDEX_MAX_BYTES, NAME_MAX};
    use crate::core::bytes::seal;
    use crate::schedule::ical::IcalEvent;
    use crate::schedule::model::{ScheduleBuilder, F_OFFICIAL};

    const UUID0: &str = "67fc59ed-a487-5e7c-97bf-1a508a460e10";

    fn ev(uid: &str, start: i64) -> IcalEvent {
        IcalEvent {
            uid: uid.into(),
            summary: "Talk".into(),
            start,
            end: start + 3600,
            location: "Saal 1".into(),
            categories: vec!["official".into(), "Ethics, Society and Politics".into()],
            description: "This talk".into(),
        }
    }

    fn build(evs: Vec<IcalEvent>) -> (Schedule, Vec<Vec<u8>>) {
        let mut b = ScheduleBuilder::new(2026);
        for e in evs {
            b.add(e, 0);
        }
        b.finish(7)
    }

    fn sample() -> Vec<IcalEvent> {
        let mut late = ev("other", 2000);
        late.location = "Saal 2".into();
        late.categories.clear();
        vec![late, ev(UUID0, 1000)]
    }

    fn with_uid(uid: &str) -> Vec<IcalEvent> {
        vec![ev(uid, 1000)]
    }

    fn many(n: usize) -> Vec<IcalEvent> {
        (0..n).map(|i| ev(&format!("u{i}"), i as i64)).collect()
    }

    #[test]
    fn roundtrip() {
        let (s, _) = build(sample());
        assert_eq!(
            decode_index(&encode_index(&s)).unwrap(),
            Schedule {
                uids: Vec::new(),
                ..s
            }
        );
    }

    #[test]
    fn corrupt_detected() {
        let mut b = encode_index(&build(sample()).0);
        let n = b.len();
        b[n / 2] ^= 1;
        assert_eq!(decode_index(&b), Err(StoreError::Checksum));
    }

    #[test]
    fn bad_header() {
        let b = encode_index(&build(sample()).0);
        assert_eq!(decode_index(b"XXXX1"), Err(StoreError::BadMagic));
        let mut v = b.clone();
        v[4] = 9;
        assert_eq!(decode_index(&v), Err(StoreError::BadVersion));
        assert_eq!(decode_index(&b[..6]), Err(StoreError::Truncated));
    }

    #[test]
    fn track_and_flags() {
        let (s, _) = build(sample());
        assert_eq!(
            s.tracks[s.events[0].track as usize],
            "Ethics, Society and Politics"
        );
        assert!(s.events[0].flags & F_OFFICIAL != 0);
    }

    #[test]
    fn overflow_is_reported() {
        let (s, b) = build(many(EVENTS_MAX + 50));
        assert_eq!(s.events.len(), EVENTS_MAX);
        assert_eq!(s.dropped, 50);
        assert!(encode_index(&s).len() <= 128 * 1024);
        assert!(b.len() <= BUCKETS_MAX && b.iter().all(|x| x.len() <= BUCKET_MAX));
    }

    #[test]
    fn index_size_limit_drops_latest() {
        let evs = (0..EVENTS_MAX)
            .map(|i| IcalEvent {
                summary: "x".repeat(120),
                ..ev(&format!("u{i}"), i as i64)
            })
            .collect();
        let (s, _) = build(evs);
        assert!(s.events.len() < EVENTS_MAX);
        assert_eq!(usize::from(s.dropped), EVENTS_MAX - s.events.len());
        assert!(encode_index(&s).len() <= 128 * 1024);
        assert_eq!(s.events.last().unwrap().start, s.events.len() as i64 - 1);
    }

    #[test]
    fn uids_roundtrip() {
        let (s, _) = build(sample());
        assert_eq!(
            decode_uids(&encode_uids(&s), s.events.len()).unwrap(),
            s.uids
        );
        assert_eq!(s.uids[0], UUID0);
    }

    #[test]
    fn non_uuid_uid_kept() {
        let (s, _) = build(with_uid("shift-4711@engel.example"));
        let u = decode_uids(&encode_uids(&s), s.events.len()).unwrap();
        assert_eq!(u[0], "shift-4711@engel.example");
    }

    #[test]
    fn uppercase_uuid_kept_verbatim() {
        let up = UUID0.to_uppercase();
        let (s, _) = build(with_uid(&up));
        assert_eq!(decode_uids(&encode_uids(&s), 1).unwrap()[0], up);
    }

    #[test]
    fn desc_lookup() {
        let (s, b) = build(sample());
        let e = &s.events[0];
        assert_eq!(desc(&b[e.desc.bucket as usize], &e.desc), "This talk");
    }

    #[test]
    fn key_uses_full_uid_and_long_uid_is_not_stored() {
        let long = "a".repeat(100);
        let (s, _) = build(with_uid(&long));
        assert_eq!(s.uids[0], "");
        assert!(crate::cache::uids_match(&s));
        assert_eq!(s.events[0].key, fnv1a64(FNV_SEED, long.as_bytes()));
    }

    #[test]
    fn truncation_sweep_is_err() {
        let b = encode_index(&build(sample()).0);
        for k in 0..b.len() {
            assert!(decode_index(&b[..k]).is_err(), "k {k}");
        }
        assert!(decode_index(&b).is_ok());
    }

    #[test]
    fn huge_event_count_is_truncated_not_allocated() {
        let mut o = Vec::new();
        o.extend_from_slice(MAGIC);
        o.push(VERSION);
        o.extend_from_slice(&[0; 4 + 8 + 2]);
        o.extend_from_slice(&[0, 0]);
        o.extend_from_slice(&u16::MAX.to_le_bytes());
        assert_eq!(decode_index(&seal(o)), Err(StoreError::Truncated));
    }

    #[test]
    fn index_len_matches_encoding() {
        for evs in [Vec::new(), sample(), many(50)] {
            let s = build(evs).0;
            assert_eq!(index_len(&s), encode_index(&s).len());
        }
    }

    #[test]
    fn room_and_track_names_capped() {
        let mut e = ev("a", 1);
        e.location = "r".repeat(200);
        e.categories = vec!["t".repeat(200)];
        let (s, _) = build(vec![e]);
        assert_eq!(s.rooms[0].len(), NAME_MAX);
        assert_eq!(s.tracks[0].len(), NAME_MAX);
    }

    #[test]
    fn tables_fit_index_cap() {
        let evs = (0..300)
            .map(|i| IcalEvent {
                location: format!("{i}{}", "r".repeat(100)),
                categories: vec![format!("{i}{}", "t".repeat(100))],
                ..ev(&format!("u{i}"), i)
            })
            .collect();
        let (s, _) = build(evs);
        assert!(encode_index(&s).len() <= INDEX_MAX_BYTES);
        assert_eq!(decode_index(&encode_index(&s)).unwrap().rooms, s.rooms);
    }

    #[test]
    fn same_start_orders_by_room_then_insertion() {
        let at = |uid: &str, room: &str| IcalEvent {
            location: room.into(),
            ..ev(uid, 500)
        };
        let (s, _) = build(vec![
            at("b1", "B"),
            at("a1", "A"),
            at("b2", "B"),
            at("a2", "A"),
        ]);
        // Rooms are interned in insertion order: B = 0, A = 1.
        assert_eq!(s.uids, ["b1", "b2", "a1", "a2"]);
    }

    #[test]
    fn empty_description_has_no_ref() {
        let mut e = ev("a", 1);
        e.description.clear();
        let (s, b) = build(vec![e]);
        assert_eq!(s.events[0].desc, DescRef::default());
        assert_eq!(
            desc(&b.first().cloned().unwrap_or_default(), &s.events[0].desc),
            ""
        );
    }

    #[test]
    fn desc_out_of_range_is_empty() {
        let r = DescRef {
            bucket: 0,
            off: u32::MAX,
            len: u16::MAX,
        };
        assert_eq!(desc(b"abc", &r), "");
    }

    #[test]
    fn empty_uid_key_from_summary_and_start() {
        let (s, _) = build(with_uid(""));
        let k = fnv1a64(fnv1a64(FNV_SEED, b"Talk"), &1000i64.to_le_bytes());
        assert_eq!(s.events[0].key, k);
    }
}
