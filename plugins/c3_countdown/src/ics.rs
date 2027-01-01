//! \file
//! \brief Minimal RFC 5545 subset parser for the CCC calendar feed:
//!        unfolds continuation lines, scans `VEVENT` components and turns
//!        all-day or datetime `DTSTART`/`DTEND` values into day numbers.

use alloc::string::String;
use alloc::vec::Vec;

use crate::date::{civil_from_days, days_from_civil};

/// \brief One calendar event with a half-open day range.
///
/// `start_day` is the first day of the event (inclusive, days since
/// 1970-01-01) and `end_day` is the ICS `DTEND` day number, which is
/// exclusive: an event on 20-21 Mar 2027 has `start_day` of 20 Mar and
/// `end_day` of 22 Mar 2027. `summary` is required; `location` and `url` are
/// empty strings when the feed omits them. Text is raw unescaped input
/// (display sanitisation happens later).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub start_day: i64,
    pub end_day: i64,
    pub summary: String,
    pub location: String,
    pub url: String,
}

/// \brief Splits a content line at the first `:` into the property name
///        (parameters after `;` stripped) and the raw value.
fn split_property(line: &str) -> Option<(&str, &str)> {
    let colon = line.find(':')?;
    let head = &line[..colon];
    let name = head.split(';').next().unwrap_or(head);
    Some((name, &line[colon + 1..]))
}

/// \brief Parses `YYYYMMDD` or `YYYYMMDDTHHMMSS[Z]` into a day number.
///
/// Only the date part is used (feed times are Europe/Berlin). Returns `None`
/// for malformed values or impossible calendar dates.
fn parse_date(value: &str) -> Option<i64> {
    let v = value.trim();
    let bytes = v.as_bytes();
    if bytes.len() < 8 || !bytes[..8].iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let rest = &bytes[8..];
    if !rest.is_empty() {
        // Only datetime forms `THHMMSS` and `THHMMSSZ` are accepted.
        if rest.len() != 7 && rest.len() != 8 {
            return None;
        }
        if rest[0] != b'T' {
            return None;
        }
        let time = if rest.len() == 8 {
            if rest[7] != b'Z' {
                return None;
            }
            &rest[1..7]
        } else {
            &rest[1..]
        };
        if !time.iter().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    let y = v[0..4].parse::<i32>().ok()?;
    let m = v[4..6].parse::<u8>().ok()?;
    let d = v[6..8].parse::<u8>().ok()?;
    if y < 1 || !(1..=12).contains(&m) || d == 0 {
        return None;
    }
    let day = days_from_civil(y, m, d);
    if civil_from_days(day) != (y, m, d) {
        return None;
    }
    Some(day)
}

/// \brief Unescapes ICS text: `\,` `,`, `\;` `;`, `\\` `\`, `\n`/`\N` a space
///        (a single-line display string cannot carry newlines), any other
///        `\x` becomes `x`; a trailing lone backslash is kept. Leading and
///        trailing ASCII whitespace is trimmed.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(',') => out.push(','),
            Some(';') => out.push(';'),
            Some('\\') => out.push('\\'),
            Some('n') | Some('N') => out.push(' '),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out.trim_matches(|c: char| c.is_ascii_whitespace()).into()
}

/// \brief Collects the properties of one `VEVENT` while scanning.
#[derive(Default)]
struct EventBuf {
    summary: Option<String>,
    location: String,
    url: String,
    start: Option<i64>,
    end: Option<i64>,
    bad_date: bool,
}

impl EventBuf {
    /// \brief Turns the collected properties into a valid event.
    ///
    /// An event is dropped when `DTSTART` is missing or unparseable, when a
    /// present `DTEND` is unparseable, when the resulting range is empty or
    /// reversed (`end_day <= start_day`), or when `SUMMARY` is missing or
    /// empty after unescaping and trimming.
    fn finish(self) -> Option<Event> {
        if self.bad_date {
            return None;
        }
        let start_day = self.start?;
        let end_day = match self.end {
            Some(e) => e,
            None => start_day + 1,
        };
        if end_day <= start_day {
            return None;
        }
        let summary = self.summary?;
        if summary.is_empty() {
            return None;
        }
        Some(Event {
            start_day,
            end_day,
            summary,
            location: self.location,
            url: self.url,
        })
    }
}

/// \brief Parses the feed subset of RFC 5545 into events.
///
/// Reads `SUMMARY`, `DTSTART`, `DTEND`, `LOCATION` and `URL` inside `VEVENT`
/// components only; properties of nested components (`VALARM`, `VTIMEZONE`,
/// unknowns) and properties outside `VEVENT` are ignored. Returns valid
/// events in feed order (does not sort).
pub fn parse(input: &str) -> Vec<Event> {
    let mut events: Vec<Event> = Vec::new();
    let mut current: Option<(EventBuf, u32)> = None;
    let mut scratch = String::new();
    let mut has_line = false;

    for raw in input.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let mut chars = line.chars();
        if has_line && matches!(chars.next(), Some(' ') | Some('\t')) {
            // Continuation line: append everything after the leading whitespace
            // to the current logical line.
            scratch.push_str(chars.as_str());
            continue;
        }
        if has_line {
            feed_line(&scratch, &mut events, &mut current);
            scratch.clear();
        }
        scratch.push_str(line);
        has_line = true;
    }
    if has_line {
        feed_line(&scratch, &mut events, &mut current);
    }
    events
}

/// \brief Applies one unfolded logical content line to the parser state.
fn feed_line(line: &str, events: &mut Vec<Event>, current: &mut Option<(EventBuf, u32)>) {
    let Some((raw_name, value)) = split_property(line) else {
        return;
    };
    let name = raw_name.trim();

    if name.eq_ignore_ascii_case("BEGIN") {
        if let Some((_, depth)) = current.as_mut() {
            *depth += 1;
        } else if value.trim().eq_ignore_ascii_case("VEVENT") {
            *current = Some((EventBuf::default(), 0));
        }
        return;
    }

    if name.eq_ignore_ascii_case("END") {
        let closes_event =
            matches!(current.as_ref(), Some((_, 0))) && value.trim().eq_ignore_ascii_case("VEVENT");
        if closes_event {
            if let Some((buf, _)) = current.take() {
                if let Some(event) = buf.finish() {
                    events.push(event);
                }
            }
        } else if let Some((_, depth)) = current.as_mut() {
            if *depth > 0 {
                *depth -= 1;
            }
        }
        return;
    }

    let Some((buf, depth)) = current.as_mut() else {
        return;
    };
    if *depth != 0 {
        return;
    }

    if name.eq_ignore_ascii_case("SUMMARY") {
        buf.summary = Some(unescape(value));
    } else if name.eq_ignore_ascii_case("LOCATION") {
        buf.location = unescape(value);
    } else if name.eq_ignore_ascii_case("URL") {
        buf.url = unescape(value);
    } else if name.eq_ignore_ascii_case("DTSTART") {
        match parse_date(value) {
            Some(day) => buf.start = Some(day),
            None => buf.bad_date = true,
        }
    } else if name.eq_ignore_ascii_case("DTEND") {
        match parse_date(value) {
            Some(day) => buf.end = Some(day),
            None => buf.bad_date = true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const SNAPSHOT: &str = include_str!("../tests/fixtures/feed_snapshot.ics");
    const EDGE: &str = include_str!("../tests/fixtures/edge_cases.ics");

    fn day(y: i32, m: u8, d: u8) -> i64 {
        days_from_civil(y, m, d)
    }

    fn find<'a>(events: &'a [Event], needle: &str) -> &'a Event {
        events
            .iter()
            .find(|e| e.summary.contains(needle))
            .unwrap_or_else(|| panic!("no event containing {needle:?}"))
    }

    #[test]
    fn snapshot_parses_full_fixture() {
        let events = parse(SNAPSHOT);
        assert_eq!(events.len(), 43);
        assert!(events.len() >= 40);
        for e in &events {
            assert!(!e.summary.is_empty());
            assert!(e.end_day > e.start_day, "{}", e.summary);
            assert!(!e.summary.contains('\\'), "{}", e.summary);
            assert!(!e.summary.contains('\r'), "{}", e.summary);
            assert!(!e.url.contains('\r'), "{}", e.summary);
        }
        let clt = find(&events, "Chemnitzer Linux-Tage");
        assert_eq!(clt.location, "Chemnitz");
        assert_eq!(clt.url, "https://events.ccc.de/clt/2027");
        // Past events are kept: the parser does not filter by date.
        assert!(find(&events, "38C3").start_day < day(2026, 1, 1));
        // First entries after 2027-01-01 are Chemnitzer Linux-Tage then
        // Tag des offenen Hackspace (spec feed finding).
        let mut after: Vec<&Event> = events
            .iter()
            .filter(|e| e.start_day > day(2027, 1, 1))
            .collect();
        after.sort_by_key(|e| e.start_day);
        assert_eq!(after[0].summary, "Chemnitzer Linux-Tage");
        assert_eq!(after[1].summary, "Tag des offenen Hackspace");
    }

    #[test]
    fn snapshot_documented_overlaps_parse_with_expected_dates() {
        let events = parse(SNAPSHOT);

        let emf = find(&events, "Electromagnetic Field 2026");
        assert_eq!(
            (emf.start_day, emf.end_day),
            (day(2026, 7, 16), day(2026, 7, 20))
        );
        let hackover = find(&events, "Hackover 2026");
        assert_eq!(
            (hackover.start_day, hackover.end_day),
            (day(2026, 7, 16), day(2026, 7, 20))
        );

        let hip = find(&events, "Hack im Pott – HIP7");
        assert_eq!(
            (hip.start_day, hip.end_day),
            (day(2026, 3, 6), day(2026, 3, 9))
        );
        let uplink = find(&events, "Uplink 26");
        assert_eq!(
            (uplink.start_day, uplink.end_day),
            (day(2026, 3, 6), day(2026, 3, 9))
        );

        let fedi = find(&events, "FediDay 2026");
        let beach = find(&events, "Hacks on the Beach 2026");
        let mrmcd = find(&events, "MetaRheinMainChaosDays 2026");
        for e in [fedi, beach, mrmcd] {
            assert_eq!(
                (e.start_day, e.end_day),
                (day(2026, 9, 11), day(2026, 9, 14)),
                "{}",
                e.summary
            );
        }

        let dhcp = find(&events, "DHCP26");
        let fiff = find(&events, "FIfFKon42");
        for e in [dhcp, fiff] {
            assert_eq!(
                (e.start_day, e.end_day),
                (day(2026, 10, 30), day(2026, 11, 2)),
                "{}",
                e.summary
            );
        }

        let interfug = find(&events, "Interfug 2026");
        let mostly = find(&events, "Mostly Harmless 2026");
        for e in [interfug, mostly] {
            assert_eq!(
                (e.start_day, e.end_day),
                (day(2026, 10, 9), day(2026, 10, 12)),
                "{}",
                e.summary
            );
        }

        let clt = find(&events, "Chemnitzer Linux-Tage");
        assert_eq!(
            (clt.start_day, clt.end_day),
            (day(2027, 3, 20), day(2027, 3, 22))
        );
        let tdoh = find(&events, "Tag des offenen Hackspace");
        assert_eq!(
            (tdoh.start_day, tdoh.end_day),
            (day(2027, 3, 27), day(2027, 3, 29))
        );
    }

    #[test]
    fn dtend_is_exclusive_day_after_last_day() {
        let events = parse(EDGE);
        let single = find(&events, "Vergangenes Event");
        assert_eq!(
            (single.start_day, single.end_day),
            (day(2025, 1, 1), day(2025, 1, 2))
        );

        // 20-21 Mar 2027: DTSTART 20270320, DTEND 20270322 (exclusive).
        let snapshot = parse(SNAPSHOT);
        let clt = find(&snapshot, "Chemnitzer Linux-Tage");
        assert_eq!(clt.start_day, day(2027, 3, 20));
        assert_eq!(clt.end_day, day(2027, 3, 22));
        // Last visible day is end_day - 1.
        assert_eq!(clt.end_day - 1, day(2027, 3, 21));
        // Running semantics: start <= today < end.
        assert!(clt.start_day <= day(2027, 3, 21) && day(2027, 3, 21) < clt.end_day);
        assert!(!(day(2027, 3, 22) < clt.end_day));
    }

    #[test]
    fn escapes_are_unescaped_and_folded_lines_joined() {
        let events = parse(EDGE);
        let a = find(&events, "Chaos Communication");
        assert_eq!(
            a.summary,
            "Chaos Communication, mit Ümläuten; und \\ Pfad und gefalteter Fortsetzung"
        );
        assert_eq!(a.location, "Raum 1, Erdgeschoss; Eingang B\\C");
        assert_eq!(a.url, "https://example.org/edge-a");

        let s = find(&events, "Silvester");
        assert_eq!(s.summary, "Silvester, \\, mit Komma");
        assert_eq!(s.url, "https://example.org/events/a,b");

        let q = find(&events, "Tab gefaltet");
        assert_eq!(q.summary, "Tab gefaltet Zeile zwei");
        assert_eq!(q.location, "Wiki");
        assert_eq!(q.url, "https://example.org/edge-q");
    }

    #[test]
    fn unknown_escape_sequence_keeps_the_character() {
        let input = "BEGIN:VEVENT\nSUMMARY:A\\:B\\\nDTSTART:20270101\nEND:VEVENT\n";
        let events = parse(input);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].summary, "A:B\\");
    }

    #[test]
    fn missing_dtend_falls_back_to_one_day() {
        let events = parse(EDGE);
        let b = find(&events, "Ohne Ende");
        assert_eq!((b.start_day, b.end_day), (day(2027, 2, 1), day(2027, 2, 2)));
        assert_eq!(b.location, "");
        assert_eq!(b.url, "");

        let q = find(&events, "Tab gefaltet");
        assert_eq!((q.start_day, q.end_day), (day(2027, 7, 1), day(2027, 7, 2)));
    }

    #[test]
    fn datetime_forms_use_the_date_part() {
        let events = parse(EDGE);
        let c = find(&events, "Zeitform mit TZID");
        assert_eq!(
            (c.start_day, c.end_day),
            (day(2027, 3, 20), day(2027, 3, 22))
        );
        let d = find(&events, "Zeitform UTC");
        assert_eq!((d.start_day, d.end_day), (day(2027, 4, 1), day(2027, 4, 3)));
    }

    #[test]
    fn invalid_events_are_dropped() {
        let events = parse(EDGE);
        assert_eq!(events.len(), 8);
        for bad in [
            "Ohne Titel",
            "Ungültiges Datum",
            "Ungültiger Monat",
            "Leeres Startdatum",
            "Kaputte Zeitform",
            "Kein Startdatum",
            "Nulltage",
            "Rückwärts",
            "Kaputtes Ende",
        ] {
            assert!(!events.iter().any(|e| e.summary == bad), "{bad}");
        }
        assert!(events.iter().all(|e| !e.summary.trim().is_empty()));

        let zero = "BEGIN:VEVENT\nSUMMARY:Zero\nDTSTART:20270502\nDTEND:20270502\nEND:VEVENT\n";
        assert!(parse(zero).is_empty());
        let reversed =
            "BEGIN:VEVENT\nSUMMARY:Reversed\nDTSTART:20270510\nDTEND:20270508\nEND:VEVENT\n";
        assert!(parse(reversed).is_empty());
    }

    #[test]
    fn nested_components_do_not_leak_properties() {
        let events = parse(EDGE);
        let p = find(&events, "Mit Wecker");
        assert_eq!(
            (p.start_day, p.end_day),
            (day(2027, 6, 10), day(2027, 6, 12))
        );
        assert_eq!(p.summary, "Mit Wecker");
        assert_eq!(p.location, "Chaos Computer Club");
        assert!(!events.iter().any(|e| e.summary.contains("Alarm")));
        assert!(!events.iter().any(|e| e.summary.contains("ausserhalb")));
        // VTIMEZONE carries DTSTART lines but yields no events.
        assert_eq!(events.len(), 8);
    }

    #[test]
    fn unknown_nested_component_body_is_skipped() {
        let input = "BEGIN:VEVENT\nSUMMARY:Aussen\nDTSTART:20270101\nBEGIN:X-CUSTOM\nSUMMARY:Innen\nDTSTART:20280101\nEND:X-CUSTOM\nEND:VEVENT\n";
        let events = parse(input);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].summary, "Aussen");
        assert_eq!(events[0].start_day, day(2027, 1, 1));
    }

    #[test]
    fn properties_outside_vevent_are_ignored() {
        let input =
            "BEGIN:VCALENDAR\nVERSION:2.0\nSUMMARY:Kalender\nDTSTART:20200101\nEND:VCALENDAR\n";
        assert!(parse(input).is_empty());
    }

    #[test]
    fn feed_order_is_preserved_and_not_sorted() {
        let events = parse(EDGE);
        let names: Vec<&str> = events.iter().map(|e| e.summary.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Silvester, \\, mit Komma",
                "Chaos Communication, mit Ümläuten; und \\ Pfad und gefalteter Fortsetzung",
                "Mit Wecker",
                "Tab gefaltet Zeile zwei",
                "Ohne Ende",
                "Vergangenes Event",
                "Zeitform mit TZID",
                "Zeitform UTC",
            ]
        );
        // Non-chronological fixture: Dec 2027 appears before Jan 2027.
        assert!(events[0].start_day > events[1].start_day);
    }

    #[test]
    fn utf8_text_is_preserved_verbatim() {
        let events = parse(SNAPSHOT);
        assert_eq!(
            find(&events, "Tag des offenen Hackspace").location,
            "Überall"
        );
        assert_eq!(find(&events, "DHCP26").location, "Düsseldorf");
        assert_eq!(find(&events, "FIfFKon42").location, "Nürnberg");
    }

    #[test]
    fn crlf_and_lf_line_endings_parse_the_same() {
        let lf = "BEGIN:VEVENT\nSUMMARY:Test\nDTSTART:20270101\nEND:VEVENT\n";
        let crlf = "BEGIN:VEVENT\r\nSUMMARY:Test\r\nDTSTART:20270101\r\nEND:VEVENT\r\n";
        assert_eq!(parse(lf), parse(crlf));
        assert_eq!(parse(lf).len(), 1);
        assert_eq!(parse(""), Vec::<Event>::new());
    }
}
