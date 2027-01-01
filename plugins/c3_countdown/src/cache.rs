//! \file
//! \brief NVS cache blob codec and refresh interval presets.
//!
//! The blob layout is:
//!
//! | offset | size | field                                  |
//! |--------|------|----------------------------------------|
//! | 0      | 4    | magic `b"CC3C"`                        |
//! | 4      | 1    | format version (`1`)                   |
//! | 5      | 2    | entry count, u16 little-endian         |
//! | 7      | ...  | `count` entries, back to back          |
//!
//! Each entry is `start_day` as i32 little-endian, `end_day` as i32
//! little-endian (signed so pre-1970 days are representable), then `summary`,
//! `location` and `url` each as a u16 little-endian byte length followed by
//! that many UTF-8 bytes. Day numbers outside the i32 range are saturated on
//! encode.
//!
//! Encoding caps each field at a UTF-8 boundary (`SUMMARY_MAX`,
//! `LOCATION_MAX`, `URL_MAX` bytes, no ellipsis marker), keeps at most
//! `MAX_ENTRIES` entries and keeps the soonest ones by `(end_day, start_day)`
//! when the input overflows. A final size check stops before `MAX_BLOB_BYTES`
//! (a defensive ceiling: with the field caps and `MAX_ENTRIES` the largest
//! possible blob is 7 + 150 * (8 + 6 + 96 + 80 + 128) = 47,707 bytes, so the
//! check cannot trigger today). The output order is the soonest-first sort
//! order, independent of the input order.
//!
//! `decode` rejects the blob (`None`) on wrong magic, wrong version, a count
//! above `MAX_ENTRIES`, a field length above its cap, any length overrun,
//! invalid UTF-8 and trailing bytes after the declared entries.

use alloc::string::String;
use alloc::vec::Vec;

use crate::ics::Event;

/// \brief Maximum number of events stored in one blob.
pub const MAX_ENTRIES: usize = 150;
/// \brief Maximum encoded blob size in bytes.
pub const MAX_BLOB_BYTES: usize = 56 * 1024;
/// \brief Maximum `summary` length in bytes.
pub const SUMMARY_MAX: usize = 96;
/// \brief Maximum `location` length in bytes.
pub const LOCATION_MAX: usize = 80;
/// \brief Maximum `url` length in bytes.
pub const URL_MAX: usize = 128;

/// \brief Blob magic bytes.
const MAGIC: &[u8; 4] = b"CC3C";
/// \brief Current blob format version.
const VERSION: u8 = 1;
/// \brief Magic (4) + version (1) + count (2).
const HEADER_BYTES: usize = 7;

/// \brief Refresh interval presets in hours; `0` means never refresh
///        automatically (manual "Refresh now" only).
pub const INTERVAL_PRESETS: [u32; 5] = [12, 24, 168, 720, 0];
/// \brief Default refresh interval in hours.
pub const DEFAULT_INTERVAL_HOURS: u32 = 12;
/// \brief Highest accepted refresh interval in hours (30 days).
const MAX_INTERVAL_HOURS: u32 = 720;

/// \brief Clamps a persisted interval into the valid range.
///
/// `0` means never and is kept; values above 720 clamp to 720; any value in
/// `1..=720` is returned unchanged. A missing NVS key is handled by the
/// caller with `DEFAULT_INTERVAL_HOURS`, never passed here as `0`.
pub fn clamp_interval_hours(h: u32) -> u32 {
    h.min(MAX_INTERVAL_HOURS)
}

/// \brief Returns the preset slot for an exact preset value.
pub fn preset_index(hours: u32) -> Option<usize> {
    INTERVAL_PRESETS.iter().position(|&p| p == hours)
}

/// \brief Borrowed entry with fields already truncated to their caps.
struct Prepared<'a> {
    start_day: i64,
    end_day: i64,
    summary: &'a str,
    location: &'a str,
    url: &'a str,
}

/// \brief Truncates `s` to at most `max_bytes` bytes at a UTF-8 boundary,
///        without adding any marker.
fn fit_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// \brief Saturating conversion of a day number to the i32 blob encoding.
fn day_to_i32(day: i64) -> i32 {
    day.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// \brief Encoded size of one entry with the given field byte lengths.
fn entry_size(summary_len: usize, location_len: usize, url_len: usize) -> usize {
    8 + 2 + summary_len + 2 + location_len + 2 + url_len
}

/// \brief Appends one prepared entry to `out`.
fn write_entry(out: &mut Vec<u8>, ev: &Prepared<'_>) {
    out.extend_from_slice(&day_to_i32(ev.start_day).to_le_bytes());
    out.extend_from_slice(&day_to_i32(ev.end_day).to_le_bytes());
    for field in [ev.summary, ev.location, ev.url] {
        out.extend_from_slice(&(field.len() as u16).to_le_bytes());
        out.extend_from_slice(field.as_bytes());
    }
}

/// \brief Encodes events into the cache blob.
///
/// Fields are truncated at UTF-8 boundaries to their caps, the events are
/// ordered by `(end_day, start_day)` then their text fields, only the first
/// `MAX_ENTRIES` entries are kept and the loop stops if the next entry would
/// push the blob past `MAX_BLOB_BYTES`. The result always is a valid blob of
/// at most `MAX_BLOB_BYTES` bytes.
pub fn encode(events: &[Event]) -> Vec<u8> {
    let mut prepared: Vec<Prepared<'_>> = events
        .iter()
        .map(|ev| Prepared {
            start_day: ev.start_day,
            end_day: ev.end_day,
            summary: fit_bytes(&ev.summary, SUMMARY_MAX),
            location: fit_bytes(&ev.location, LOCATION_MAX),
            url: fit_bytes(&ev.url, URL_MAX),
        })
        .collect();
    prepared.sort_by(|a, b| {
        (a.end_day, a.start_day, a.summary, a.location, a.url).cmp(&(
            b.end_day,
            b.start_day,
            b.summary,
            b.location,
            b.url,
        ))
    });

    let mut out = Vec::with_capacity(HEADER_BYTES);
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&[0u8, 0u8]);

    let mut count: u16 = 0;
    for ev in &prepared {
        if usize::from(count) >= MAX_ENTRIES {
            break;
        }
        let size = entry_size(ev.summary.len(), ev.location.len(), ev.url.len());
        if out.len() + size > MAX_BLOB_BYTES {
            break;
        }
        write_entry(&mut out, ev);
        count += 1;
    }
    out[5..7].copy_from_slice(&count.to_le_bytes());
    out
}

/// \brief Reads a little-endian u16 at `pos`.
fn read_u16(bytes: &[u8], pos: usize) -> Option<u16> {
    let end = pos.checked_add(2)?;
    let slice = bytes.get(pos..end)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

/// \brief Reads a little-endian i32 at `pos`.
fn read_i32(bytes: &[u8], pos: usize) -> Option<i32> {
    let end = pos.checked_add(4)?;
    let slice = bytes.get(pos..end)?;
    Some(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// \brief Reads a length-prefixed UTF-8 string capped at `max` bytes,
///        advancing `pos`.
fn read_string(bytes: &[u8], pos: &mut usize, max: usize) -> Option<String> {
    let len = usize::from(read_u16(bytes, *pos)?);
    let start = pos.checked_add(2)?;
    let end = start.checked_add(len)?;
    if len > max || end > bytes.len() {
        return None;
    }
    let slice = bytes.get(start..end)?;
    let text = core::str::from_utf8(slice).ok()?;
    *pos = end;
    Some(String::from(text))
}

/// \brief Decodes a cache blob; returns `None` for anything that is not a
///        complete, valid version 1 blob.
pub fn decode(bytes: &[u8]) -> Option<Vec<Event>> {
    if bytes.len() < HEADER_BYTES || bytes.len() > MAX_BLOB_BYTES {
        return None;
    }
    if bytes.get(0..4)? != MAGIC {
        return None;
    }
    if *bytes.get(4)? != VERSION {
        return None;
    }
    let count = usize::from(read_u16(bytes, 5)?);
    if count > MAX_ENTRIES {
        return None;
    }

    let mut pos = HEADER_BYTES;
    let mut events = Vec::with_capacity(count);
    for _ in 0..count {
        let start = read_i32(bytes, pos)?;
        let end = read_i32(bytes, pos + 4)?;
        pos += 8;
        let summary = read_string(bytes, &mut pos, SUMMARY_MAX)?;
        let location = read_string(bytes, &mut pos, LOCATION_MAX)?;
        let url = read_string(bytes, &mut pos, URL_MAX)?;
        events.push(Event {
            start_day: i64::from(start),
            end_day: i64::from(end),
            summary,
            location,
            url,
        });
    }
    if pos != bytes.len() {
        return None;
    }
    Some(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::vec;
    use alloc::vec::Vec;

    fn event(start_day: i64, end_day: i64, summary: &str, location: &str, url: &str) -> Event {
        Event {
            start_day,
            end_day,
            summary: String::from(summary),
            location: String::from(location),
            url: String::from(url),
        }
    }

    #[test]
    fn round_trip_mixed_events() {
        let events = vec![
            event(
                20861,
                20863,
                "Congress Eröffnung mit Grüßen",
                "CCH Hamburg, Saal 1",
                "https://events.ccc.de/congress/2027",
            ),
            event(-1, 0, "New Year's Eve 1969", "", ""),
            event(
                20000,
                20001,
                "One day only",
                "Berlin",
                "https://example.org/e",
            ),
        ];
        let blob = encode(&events);
        let decoded = decode(&blob).expect("valid blob");
        // Encoded order is soonest-first: pre-1970, then 20000, then 20861.
        let want = vec![events[1].clone(), events[2].clone(), events[0].clone()];
        assert_eq!(decoded, want);
        // Re-encoding the decoded set reproduces the same bytes.
        assert_eq!(encode(&decoded), blob);
    }

    #[test]
    fn empty_set_round_trips() {
        let blob = encode(&[]);
        assert_eq!(blob, vec![b'C', b'C', b'3', b'C', 1, 0, 0]);
        assert_eq!(decode(&blob), Some(Vec::new()));
    }

    #[test]
    fn encode_is_order_independent() {
        let a = event(10, 11, "b", "", "");
        let b = event(10, 11, "a", "", "");
        let first = encode(&[a.clone(), b.clone()]);
        let second = encode(&[b, a]);
        assert_eq!(first, second);
    }

    #[test]
    fn field_caps_truncate_at_utf8_boundaries() {
        // 'a' is 1 byte; each 'ä' is 2 bytes. 96 bytes = 'a' + 47 * 'ä'
        // (95 bytes); the 48th 'ä' would straddle the 96 byte limit.
        let long_summary = {
            let mut s = String::from("a");
            for _ in 0..99 {
                s.push('ä');
            }
            s
        };
        // '€' is 3 bytes; 80 bytes = 26 * '€' (78 bytes).
        let mut long_location = String::new();
        for _ in 0..40 {
            long_location.push('€');
        }
        let long_url = "u".repeat(300);
        assert!(long_summary.len() > SUMMARY_MAX);
        assert!(long_location.len() > LOCATION_MAX);
        assert!(long_url.len() > URL_MAX);

        let blob = encode(&[event(5, 6, &long_summary, &long_location, &long_url)]);
        let decoded = decode(&blob).expect("valid blob");
        assert_eq!(decoded.len(), 1);
        let ev = &decoded[0];

        let mut want_summary = String::from("a");
        for _ in 0..47 {
            want_summary.push('ä');
        }
        assert_eq!(ev.summary, want_summary);
        assert_eq!(ev.summary.len(), 95);
        assert!(ev.summary.len() <= SUMMARY_MAX);

        let mut want_location = String::new();
        for _ in 0..26 {
            want_location.push('€');
        }
        assert_eq!(ev.location, want_location);
        assert_eq!(ev.location.len(), 78);

        assert_eq!(ev.url.len(), URL_MAX);
        assert_eq!(ev.url, "u".repeat(URL_MAX));
        assert!(!ev.summary.ends_with("..."));
    }

    #[test]
    fn over_max_entries_keeps_soonest() {
        let mut events = Vec::new();
        for i in 0..200i64 {
            let start = 1000 + i * 2;
            events.push(event(start, start + 1, &format!("e{i}"), "", ""));
        }
        // Shuffle the input to prove the result does not depend on order.
        events.reverse();
        let blob = encode(&events);
        let decoded = decode(&blob).expect("valid blob");
        assert_eq!(decoded.len(), MAX_ENTRIES);
        for (i, ev) in decoded.iter().enumerate() {
            assert_eq!(ev.summary, format!("e{i}"));
            assert_eq!(ev.start_day, 1000 + i as i64 * 2);
        }
    }

    #[test]
    fn keeps_soonest_by_end_day_then_start_day() {
        // Equal end days must be ordered by start day first.
        let events = vec![
            event(30, 100, "late-start", "", ""),
            event(20, 100, "early-start", "", ""),
            event(40, 90, "earliest-end", "", ""),
        ];
        let decoded = decode(&encode(&events)).expect("valid blob");
        let summaries: Vec<&str> = decoded.iter().map(|e| e.summary.as_str()).collect();
        assert_eq!(summaries, vec!["earliest-end", "early-start", "late-start"]);
    }

    #[test]
    fn encode_respects_blob_and_entry_limits_with_large_events() {
        let mut events = Vec::new();
        for i in 0..400i64 {
            let start = 5000 + i;
            events.push(event(
                start,
                start + 1,
                &"ä".repeat(100),
                &"ö".repeat(100),
                &"u".repeat(300),
            ));
        }
        events.reverse();
        let blob = encode(&events);
        assert!(blob.len() <= MAX_BLOB_BYTES);
        let decoded = decode(&blob).expect("valid blob");
        assert!(decoded.len() <= MAX_ENTRIES);
        assert_eq!(decoded.len(), MAX_ENTRIES);
        assert_eq!(decoded[0].start_day, 5000);
        for ev in &decoded {
            assert!(ev.summary.len() <= SUMMARY_MAX);
            assert!(ev.location.len() <= LOCATION_MAX);
            assert!(ev.url.len() <= URL_MAX);
        }
        assert_eq!(encode(&decoded), blob);
    }

    #[test]
    fn every_truncated_prefix_is_rejected() {
        let events = vec![
            event(1, 2, "one", "loc", "url"),
            event(3, 4, "zwei", "", ""),
            event(5, 6, "drei", "hier", "https://example.org/x"),
        ];
        let blob = encode(&events);
        for cut in 0..blob.len() {
            assert_eq!(decode(&blob[..cut]), None, "prefix of {cut} bytes");
        }
    }

    #[test]
    fn wrong_magic_is_rejected() {
        let mut blob = encode(&[event(1, 2, "x", "", "")]);
        blob[3] = b'D';
        assert_eq!(decode(&blob), None);
    }

    #[test]
    fn wrong_version_is_rejected() {
        let mut blob = encode(&[event(1, 2, "x", "", "")]);
        blob[4] = 2;
        assert_eq!(decode(&blob), None);
    }

    #[test]
    fn count_above_max_is_rejected() {
        let mut blob = vec![b'C', b'C', b'3', b'C', 1];
        blob.extend_from_slice(&((MAX_ENTRIES as u16) + 1).to_le_bytes());
        assert_eq!(decode(&blob), None);
    }

    #[test]
    fn trailing_bytes_are_rejected() {
        let mut blob = encode(&[event(1, 2, "x", "", "")]);
        blob.push(0);
        assert_eq!(decode(&blob), None);
    }

    #[test]
    fn length_overrun_is_rejected() {
        // One entry whose summary claims 10 bytes but has only 2.
        let mut blob = vec![b'C', b'C', b'3', b'C', 1, 1, 0];
        blob.extend_from_slice(&1i32.to_le_bytes());
        blob.extend_from_slice(&2i32.to_le_bytes());
        blob.extend_from_slice(&10u16.to_le_bytes());
        blob.extend_from_slice(b"ab");
        assert_eq!(decode(&blob), None);
    }

    #[test]
    fn invalid_utf8_is_rejected() {
        let mut blob = vec![b'C', b'C', b'3', b'C', 1, 1, 0];
        blob.extend_from_slice(&1i32.to_le_bytes());
        blob.extend_from_slice(&2i32.to_le_bytes());
        blob.extend_from_slice(&2u16.to_le_bytes());
        blob.extend_from_slice(&[0xFF, 0xFE]);
        blob.extend_from_slice(&0u16.to_le_bytes());
        blob.extend_from_slice(&0u16.to_le_bytes());
        assert_eq!(decode(&blob), None);
    }

    #[test]
    fn field_longer_than_cap_is_rejected() {
        let mut blob = vec![b'C', b'C', b'3', b'C', 1, 1, 0];
        blob.extend_from_slice(&1i32.to_le_bytes());
        blob.extend_from_slice(&2i32.to_le_bytes());
        let len = (SUMMARY_MAX as u16) + 1;
        blob.extend_from_slice(&len.to_le_bytes());
        blob.extend_from_slice(&vec![b'a'; usize::from(len)]);
        blob.extend_from_slice(&0u16.to_le_bytes());
        blob.extend_from_slice(&0u16.to_le_bytes());
        assert_eq!(decode(&blob), None);
    }

    #[test]
    fn oversized_blob_is_rejected() {
        let mut blob = vec![b'C', b'C', b'3', b'C', 1, 0, 0];
        blob.resize(MAX_BLOB_BYTES + 1, 0);
        assert_eq!(decode(&blob), None);
    }

    #[test]
    fn day_numbers_saturate_to_i32() {
        let events = vec![event(
            i64::from(i32::MIN) - 5,
            i64::from(i32::MAX) + 5,
            "s",
            "",
            "",
        )];
        let decoded = decode(&encode(&events)).expect("valid blob");
        assert_eq!(decoded[0].start_day, i64::from(i32::MIN));
        assert_eq!(decoded[0].end_day, i64::from(i32::MAX));
    }

    #[test]
    fn clamp_interval_cases() {
        assert_eq!(clamp_interval_hours(0), 0);
        assert_eq!(clamp_interval_hours(1), 1);
        assert_eq!(clamp_interval_hours(5), 5);
        assert_eq!(clamp_interval_hours(12), 12);
        assert_eq!(clamp_interval_hours(720), 720);
        assert_eq!(clamp_interval_hours(721), 720);
        assert_eq!(clamp_interval_hours(u32::MAX), 720);
        for preset in INTERVAL_PRESETS {
            assert_eq!(clamp_interval_hours(preset), preset);
        }
    }

    #[test]
    fn preset_index_matches_presets_only() {
        assert_eq!(preset_index(12), Some(0));
        assert_eq!(preset_index(24), Some(1));
        assert_eq!(preset_index(168), Some(2));
        assert_eq!(preset_index(720), Some(3));
        assert_eq!(preset_index(0), Some(4));
        assert_eq!(preset_index(1), None);
        assert_eq!(preset_index(6), None);
        assert_eq!(preset_index(2), None);
        assert_eq!(preset_index(5), None);
        assert_eq!(preset_index(169), None);
        assert_eq!(preset_index(DEFAULT_INTERVAL_HOURS), Some(0));
    }
}
