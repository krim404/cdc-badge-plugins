//! \file
//! \brief Streaming iCal (RFC 5545 subset) parser fed in arbitrary byte chunks.

use alloc::string::String;
use alloc::vec::Vec;

use crate::consts::{
    CAT_NOT_RECORDED, CAT_OFFICIAL, ICAL_CATEGORIES_MAX, ICAL_DEFAULT_DURATION_S,
    ICAL_HEADING_MAX_CHARS, ICAL_LINE_MAX, NAME_MAX,
};
use crate::core::bytes::truncate_utf8;
use crate::core::civil::local_to_utc;

const LOCATION_PLACEHOLDERS: [&str; 5] = ["tba", "tbd", "t.b.d.", "tba.", "tbd."];
const DATE_LEN: usize = 8;
const DATETIME_LEN: usize = 15;
const TIME_START: usize = 9;

/// \brief One parsed VEVENT.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IcalEvent {
    pub uid: String,
    pub summary: String,
    pub start: i64,
    pub end: i64,
    pub location: String,
    pub categories: Vec<String>,
    pub description: String,
}

#[derive(Default)]
struct Partial {
    ev: IcalEvent,
    start: Option<i64>,
    end: Option<i64>,
}

/// \brief Incremental parser; holds one pending unfolded line and the open event.
pub struct IcalParser {
    desc_max: usize,
    offset_s: i32,
    line: Vec<u8>,
    at_line_start: bool,
    cur: Option<Partial>,
    sub_depth: u32,
    /// Open components other than VCALENDAR outside any event.
    outer_depth: u32,
    calendar_seen: bool,
    complete: bool,
}

impl IcalParser {
    /// \brief Create a parser; descriptions are cut to `desc_max` bytes, floating times use `offset_s`.
    pub fn new(desc_max: usize, offset_s: i32) -> Self {
        Self {
            desc_max,
            offset_s,
            line: Vec::new(),
            at_line_start: true,
            cur: None,
            sub_depth: 0,
            outer_depth: 0,
            calendar_seen: false,
            complete: false,
        }
    }

    /// \brief Consume the next body chunk; `out` is called for every completed event.
    pub fn feed(&mut self, chunk: &[u8], out: &mut dyn FnMut(IcalEvent)) {
        for &b in chunk {
            match b {
                b'\r' => {}
                b'\n' => self.at_line_start = true,
                _ => {
                    if self.at_line_start {
                        self.at_line_start = false;
                        if b == b' ' || b == b'\t' {
                            continue;
                        }
                        self.flush(out);
                    }
                    if self.line.len() < ICAL_LINE_MAX {
                        self.line.push(b);
                    }
                }
            }
        }
    }

    /// \brief Whether `BEGIN:VCALENDAR` was seen, i.e. the body is an iCal calendar.
    pub fn calendar_seen(&self) -> bool {
        self.calendar_seen
    }

    /// \brief Whether `END:VCALENDAR` was seen with no event open; meaningful after `finish`.
    pub fn complete(&self) -> bool {
        self.complete
    }

    /// \brief Process the last pending line at end of body.
    pub fn finish(&mut self, out: &mut dyn FnMut(IcalEvent)) {
        self.flush(out);
    }

    fn flush(&mut self, out: &mut dyn FnMut(IcalEvent)) {
        if self.line.is_empty() {
            return;
        }
        let line = core::mem::take(&mut self.line);
        self.handle_line(&line, out);
        self.line = line;
        self.line.clear();
    }

    fn handle_line(&mut self, line: &[u8], out: &mut dyn FnMut(IcalEvent)) {
        let Some((head, value)) = split_property(line) else {
            return;
        };
        let name_end = head.iter().position(|&c| c == b';').unwrap_or(head.len());
        let name = &head[..name_end];
        let value = String::from_utf8_lossy(value);
        let kind = value.trim();
        let (is_begin, is_end) = (
            name.eq_ignore_ascii_case(b"BEGIN"),
            name.eq_ignore_ascii_case(b"END"),
        );
        if (is_begin || is_end) && kind.eq_ignore_ascii_case("VCALENDAR") {
            let discarded = self.cur.take().is_some();
            self.sub_depth = 0;
            self.outer_depth = 0;
            self.calendar_seen |= is_begin;
            self.complete = is_end && !discarded;
            return;
        }
        if is_begin {
            if self.cur.is_some() {
                self.sub_depth += 1;
            } else if kind.eq_ignore_ascii_case("VEVENT") && self.outer_depth == 0 {
                self.cur = Some(Partial::default());
                self.sub_depth = 0;
            } else {
                self.outer_depth += 1;
            }
            return;
        }
        if is_end {
            if self.cur.is_none() {
                self.outer_depth = self.outer_depth.saturating_sub(1);
            } else if self.sub_depth > 0 {
                self.sub_depth -= 1;
            } else if kind.eq_ignore_ascii_case("VEVENT") {
                if let Some(p) = self.cur.take() {
                    self.emit(p, out);
                }
            }
            return;
        }
        if self.sub_depth > 0 {
            return;
        }
        let offset_s = self.offset_s;
        let Some(p) = self.cur.as_mut() else {
            return;
        };
        let is = |key: &[u8]| name.eq_ignore_ascii_case(key);
        if is(b"UID") {
            p.ev.uid = unescape(&value);
        } else if is(b"SUMMARY") {
            p.ev.summary = unescape(&value);
        } else if is(b"LOCATION") {
            p.ev.location = unescape(&value);
        } else if is(b"DESCRIPTION") {
            p.ev.description = unescape(&value);
        } else if is(b"CATEGORIES") {
            for c in split_categories(&value) {
                add_category(&mut p.ev.categories, c);
            }
        } else if is(b"DTSTART") {
            p.start = parse_time(&value, offset_s);
        } else if is(b"DTEND") {
            p.end = parse_time(&value, offset_s);
        }
    }

    fn emit(&self, p: Partial, out: &mut dyn FnMut(IcalEvent)) {
        let Some(start) = p.start else {
            return;
        };
        let mut ev = p.ev;
        ev.start = start;
        ev.end = p.end.unwrap_or(start + ICAL_DEFAULT_DURATION_S);
        let loc = ev.location.trim();
        if LOCATION_PLACEHOLDERS
            .iter()
            .any(|t| loc.eq_ignore_ascii_case(t))
        {
            ev.location.clear();
        }
        ev.description = clean_description(&ev.description, self.desc_max);
        out(ev);
    }
}

/// \brief Split a content line at the first colon outside double quotes.
fn split_property(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut quoted = false;
    for (i, &c) in line.iter().enumerate() {
        match c {
            b'"' => quoted = !quoted,
            b':' if !quoted => return Some((&line[..i], &line[i + 1..])),
            _ => {}
        }
    }
    None
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

fn is_marker(c: &str) -> bool {
    c.eq_ignore_ascii_case(CAT_OFFICIAL) || c.eq_ignore_ascii_case(CAT_NOT_RECORDED)
}

/// \brief Append `c` cut to `NAME_MAX` bytes; the category cap applies to other categories, markers are kept once.
fn add_category(list: &mut Vec<String>, mut c: String) {
    c.truncate(truncate_utf8(&c, NAME_MAX).len());
    if is_marker(&c) {
        if !list.iter().any(|x| x.eq_ignore_ascii_case(&c)) {
            list.push(c);
        }
    } else if list.iter().filter(|x| !is_marker(x)).count() < ICAL_CATEGORIES_MAX {
        list.push(c);
    }
}

fn split_categories(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            ',' => parts.push(core::mem::take(&mut cur)),
            '\\' => {
                cur.push('\\');
                if let Some(o) = it.next() {
                    cur.push(o);
                }
            }
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    parts
        .iter()
        .map(|p| unescape(p).trim().into())
        .filter(|p: &String| !p.is_empty())
        .collect()
}

fn digits(b: &[u8]) -> Option<u32> {
    b.iter().try_fold(0u32, |acc, &c| {
        c.is_ascii_digit().then(|| acc * 10 + u32::from(c - b'0'))
    })
}

/// \brief Parse `YYYYMMDD` or `YYYYMMDDTHHMMSS[Z]` into a UTC epoch.
fn parse_time(v: &str, offset_s: i32) -> Option<i64> {
    let b = v.trim().as_bytes();
    let y = digits(b.get(0..4)?)? as i32;
    let mo = digits(b.get(4..6)?)? as u8;
    let d = digits(b.get(6..DATE_LEN)?)? as u8;
    if b.len() == DATE_LEN {
        return Some(local_to_utc(y, mo, d, 0, 0, offset_s));
    }
    if b.len() < DATETIME_LEN || b[DATE_LEN] != b'T' {
        return None;
    }
    let hh = digits(&b[TIME_START..TIME_START + 2])? as u8;
    let mm = digits(&b[TIME_START + 2..TIME_START + 4])? as u8;
    let ss = digits(&b[TIME_START + 4..DATETIME_LEN])?;
    let off = if b.get(DATETIME_LEN) == Some(&b'Z') {
        0
    } else {
        offset_s
    };
    Some(local_to_utc(y, mo, d, hh, mm, off) + i64::from(ss))
}

/// \brief Drop the hub link preamble, then cut to `max` bytes on a char boundary.
fn clean_description(desc: &str, max: usize) -> String {
    let mut lines = desc.split('\n');
    if let (Some(first), Some("")) = (lines.next(), lines.next()) {
        if first.contains("://") {
            let mut tail: Vec<&str> = lines.collect();
            if let Some(h) = tail.first() {
                if h.chars().count() < ICAL_HEADING_MAX_CHARS && h.ends_with(':') {
                    tail.remove(0);
                }
            }
            return String::from(truncate_utf8(&tail.join("\n"), max));
        }
    }
    String::from(truncate_utf8(desc, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = concat!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\n",
        "BEGIN:VEVENT\r\n",
        "SUMMARY:Opening\\, the show\r\n",
        "DTSTART:20261227T100000Z\r\n",
        "DTEND:20261227T103000Z\r\n",
        "UID:00000000-0000-4000-8000-000000000001\r\n",
        "CATEGORIES:official,Ethics\\, Society and Politics\r\n",
        "DESCRIPTION:Alle Details: https://example.org/hub/de/event/opening-the-sho\r\n",
        " w/\\n\\nBeschreibung:\\nThis talk is synthetic and long enough to need a fol\r\n",
        " d, with a \\; and a \\\\ inside.\r\n",
        "LOCATION:access\r\n",
        "URL:https://example.org/hub/en/event/opening-the-show/\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );

    const WITH_VALARM: &str = concat!(
        "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:A\nDTSTART:20261227T100000Z\n",
        "BEGIN:VALARM\nSUMMARY:alarm\nDTSTART:20000101T000000Z\nEND:VALARM\n",
        "END:VEVENT\nEND:VCALENDAR\n",
    );

    const UMLAUT_DESC: &str =
        "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nDESCRIPTION:aaa\u{e4}\u{e4}\u{e4}\nEND:VEVENT\n";

    const TBA_LOC: &str = "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nLOCATION: TBA \nEND:VEVENT\n";

    fn run(chunks: &[&[u8]], desc_max: usize, offset: i32) -> Vec<IcalEvent> {
        let mut p = IcalParser::new(desc_max, offset);
        let mut v = Vec::new();
        for c in chunks {
            p.feed(c, &mut |e| v.push(e));
        }
        p.finish(&mut |e| v.push(e));
        v
    }

    fn parse_all(s: &str) -> Vec<IcalEvent> {
        run(&[s.as_bytes()], 280, 3600)
    }

    fn parse_split(s: &str, at: usize) -> Vec<IcalEvent> {
        let (a, b) = s.as_bytes().split_at(at);
        run(&[a, b], 280, 3600)
    }

    fn parse_desc(s: &str, max: usize) -> Vec<IcalEvent> {
        run(&[s.as_bytes()], max, 3600)
    }

    #[test]
    fn hub_event() {
        let ev = parse_all(FIXTURE);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "Opening, the show");
        assert_eq!(ev[0].start, 1_798_365_600);
        assert_eq!(ev[0].end, 1_798_367_400);
        assert_eq!(ev[0].location, "access");
        assert_eq!(
            ev[0].categories,
            vec!["official", "Ethics, Society and Politics"]
        );
        assert!(ev[0].description.starts_with("This talk"));
        assert!(ev[0].description.ends_with("a ; and a \\ inside."));
    }

    #[test]
    fn folding_across_chunks() {
        let all = parse_all(FIXTURE);
        for split in 1..FIXTURE.len() {
            assert_eq!(parse_split(FIXTURE, split), all, "split {split}");
        }
    }

    #[test]
    fn lf_only() {
        assert_eq!(
            parse_all(&FIXTURE.replace("\r\n", "\n")),
            parse_all(FIXTURE)
        );
    }

    #[test]
    fn valarm_ignored() {
        let ev = parse_all(WITH_VALARM);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "A");
        assert_eq!(ev[0].start, 1_798_365_600);
    }

    #[test]
    fn desc_cut_on_char() {
        let ev = parse_desc(UMLAUT_DESC, 5);
        assert!(ev[0].description.len() <= 5);
        assert_eq!(ev[0].description, "aaa\u{e4}");
    }

    #[test]
    fn tba_location() {
        assert_eq!(parse_all(TBA_LOC)[0].location, "");
    }

    #[test]
    fn local_and_date_times() {
        let ev = parse_all(
            "BEGIN:VEVENT\nDTSTART;TZID=X:20261227T110000\nEND:VEVENT\n\
             BEGIN:VEVENT\nDTSTART;VALUE=DATE:20261227\nEND:VEVENT\n\
             BEGIN:VEVENT\nSUMMARY:no start\nEND:VEVENT\n",
        );
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[0].start, 1_798_365_600);
        assert_eq!(ev[0].end, 1_798_365_600 + 1800);
        assert_eq!(ev[1].start, 1_798_365_600 - 10 * 3600 - 3600);
    }

    #[test]
    fn long_line_is_cut() {
        let s = alloc::format!(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nSUMMARY:{}\nEND:VEVENT\n",
            "x".repeat(20_000)
        );
        assert_eq!(
            parse_all(&s)[0].summary.len(),
            ICAL_LINE_MAX - "SUMMARY:".len()
        );
    }

    #[test]
    fn short_heading_dropped() {
        let ev = parse_all(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nDESCRIPTION:see http://x\\n\\nAbstract:\\nBody\nEND:VEVENT\n",
        );
        assert_eq!(ev[0].description, "Body");
    }

    #[test]
    fn complete_only_after_end_of_calendar() {
        let done = |s: &str| {
            let mut p = IcalParser::new(100, 0);
            p.feed(s.as_bytes(), &mut |_| {});
            p.finish(&mut |_| {});
            p.complete()
        };
        assert!(done(FIXTURE));
        assert!(!done(&FIXTURE[..FIXTURE.len() - 20]));
        assert!(!done(""));
        assert!(!done(
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261227T100000Z\nEND:VCALENDAR\n"
        ));
    }

    fn done(s: &str) -> bool {
        let mut p = IcalParser::new(100, 0);
        p.feed(s.as_bytes(), &mut |_| {});
        p.finish(&mut |_| {});
        p.complete()
    }

    #[test]
    fn repeated_categories_extend() {
        let ev = parse_all(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nCATEGORIES:a,b\nCATEGORIES:c\nEND:VEVENT\n",
        );
        assert_eq!(ev[0].categories, vec!["a", "b", "c"]);
    }

    #[test]
    fn escaped_comma_in_categories() {
        let ev =
            parse_all("BEGIN:VEVENT\nDTSTART:20261227T100000Z\nCATEGORIES:x\\,y,z\nEND:VEVENT\n");
        assert_eq!(ev[0].categories, vec!["x,y", "z"]);
    }

    #[test]
    fn lowercase_property_names() {
        let ev = parse_all("begin:vevent\ndtstart:20261227T100000Z\nsummary:low\nend:vevent\n");
        assert_eq!(ev[0].summary, "low");
    }

    #[test]
    fn event_nested_in_other_component_ignored() {
        let ev = parse_all(
            "BEGIN:VCALENDAR\nBEGIN:VTODO\nBEGIN:VEVENT\nDTSTART:20261227T100000Z\nEND:VEVENT\nEND:VTODO\n\
             BEGIN:VEVENT\nDTSTART:20261227T110000Z\nSUMMARY:real\nEND:VEVENT\nEND:VCALENDAR\n",
        );
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "real");
        assert!(done(
            "BEGIN:VCALENDAR\nBEGIN:VTIMEZONE\nBEGIN:STANDARD\nEND:STANDARD\nEND:VTIMEZONE\nEND:VCALENDAR\n"
        ));
    }

    #[test]
    fn last_line_without_newline() {
        let ev = parse_all("BEGIN:VEVENT\nDTSTART:20261227T100000Z\nSUMMARY:tail\nEND:VEVENT");
        assert_eq!(ev[0].summary, "tail");
    }

    #[test]
    fn chunk_split_in_overlong_line() {
        let long = "x".repeat(ICAL_LINE_MAX + 500);
        let head = alloc::format!(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nSUMMARY:{}",
            &long[..600]
        );
        let tail = alloc::format!("{}\nLOCATION:room\nEND:VEVENT\n", &long[600..]);
        let ev = run(&[head.as_bytes(), tail.as_bytes()], 280, 3600);
        assert_eq!(ev[0].summary.len(), ICAL_LINE_MAX - "SUMMARY:".len());
        assert_eq!(ev[0].location, "room");
    }

    #[test]
    fn non_matching_preamble_kept() {
        let ev = parse_all(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nDESCRIPTION:Beschreibung:\\nBody\nEND:VEVENT\n",
        );
        assert_eq!(ev[0].description, "Beschreibung:\nBody");
    }

    #[test]
    fn categories_are_capped() {
        let line = |n: usize| {
            let items: Vec<String> = (0..n).map(|i| alloc::format!("c{i}")).collect();
            alloc::format!("CATEGORIES:{}\n", items.join(","))
        };
        let s = alloc::format!(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\n{}{}END:VEVENT\n",
            line(10),
            line(30)
        );
        let ev = parse_all(&s);
        assert_eq!(ev[0].categories.len(), ICAL_CATEGORIES_MAX);
        assert_eq!(ev[0].categories[0], "c0");
        assert_eq!(ev[0].categories[10], "c0");
    }

    #[test]
    fn unclosed_component_does_not_leak_into_next_calendar() {
        let s = "BEGIN:VCALENDAR\nBEGIN:VTIMEZONE\nEND:VCALENDAR\n\
                 BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261227T100000Z\nSUMMARY:ok\nEND:VEVENT\n";
        let ev = parse_all(s);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "ok");
        assert!(!done(s));
        assert!(done(&alloc::format!("{s}END:VCALENDAR\n")));
    }

    #[test]
    fn long_categories_are_cut() {
        let s = alloc::format!(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nCATEGORIES:{}\nEND:VEVENT\n",
            "c".repeat(ICAL_LINE_MAX)
        );
        assert_eq!(parse_all(&s)[0].categories[0].len(), NAME_MAX);
    }

    #[test]
    fn markers_survive_the_category_cap() {
        let mut items: Vec<String> = (0..20).map(|i| alloc::format!("c{i}")).collect();
        items.push("Official".into());
        items.push("not recorded".into());
        let s = alloc::format!(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nCATEGORIES:{}\nEND:VEVENT\n",
            items.join(",")
        );
        let c = &parse_all(&s)[0].categories;
        assert_eq!(c.len(), ICAL_CATEGORIES_MAX + 2);
        assert!(c.iter().any(|x| x == "Official"));
        assert!(c.iter().any(|x| x == "not recorded"));
    }

    #[test]
    fn end_calendar_with_open_event_discards_it() {
        let s = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261227T100000Z\nSUMMARY:cut\nEND:VCALENDAR\n\
                 BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261227T110000Z\nSUMMARY:next\nEND:VEVENT\n";
        let ev = parse_all(s);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "next");
        assert!(!done("BEGIN:VCALENDAR\nBEGIN:VEVENT\nEND:VCALENDAR\n"));
        assert!(done(&alloc::format!("{s}END:VCALENDAR\n")));
    }

    #[test]
    fn begin_calendar_with_open_event_starts_clean() {
        let s = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nBEGIN:VALARM\nBEGIN:VCALENDAR\n\
                 BEGIN:VEVENT\nDTSTART:20261227T110000Z\nSUMMARY:fresh\nEND:VEVENT\nEND:VCALENDAR\n";
        let ev = parse_all(s);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "fresh");
        assert!(done(s));
    }

    #[test]
    fn calendar_seen_only_with_begin() {
        let seen = |s: &str| {
            let mut p = IcalParser::new(100, 0);
            p.feed(s.as_bytes(), &mut |_| {});
            p.finish(&mut |_| {});
            p.calendar_seen()
        };
        assert!(seen("BEGIN:VCALENDAR\nVERSION:2.0\n"));
        assert!(!seen("<html>not a feed</html>"));
        assert!(!seen("BEGIN:VEVENT\nEND:VEVENT\n"));
    }

    #[test]
    fn end_calendar_trailing_whitespace() {
        assert!(done("BEGIN:VCALENDAR\nEND:VCALENDAR  \r\n"));
        assert!(done("BEGIN:VCALENDAR\r\nEND:VCALENDAR \t"));
    }
}
