//! \file
//! \brief Mastodon status parsing and HTML-to-text conversion.

use super::FirstN;
use crate::consts::{POSTS_MAX, POST_TEXT_MAX};
use crate::core::bytes::{printable, truncate_utf8};
use crate::core::civil::{
    civil_from_days, days_from_civil, SECS_PER_DAY, SECS_PER_HOUR, SECS_PER_MIN,
};
use alloc::string::String;
use alloc::vec::Vec;
use serde::Deserialize;

const ISO_DATE_LEN: usize = 10;
const ISO_TIME_LEN: usize = 8;
const ENTITY_MAX_LEN: usize = 10;

/// \brief One infodesk post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub created_at: i64,
    pub text: String,
    /// No text, only attachments.
    pub media_only: bool,
}

#[derive(Deserialize)]
struct Status {
    created_at: String,
    content: String,
    #[serde(default)]
    media_attachments: FirstN<serde::de::IgnoredAny, 1>,
}

/// Digits of the widest numeric field (the year).
const NUM_DIGITS_MAX: usize = 4;
const ZONE_HOURS_MAX: i64 = 23;
const MINUTES_MAX: i64 = 59;
const SECONDS_MAX: i64 = 60;
const HOURS_MAX: i64 = 23;
const MONTH_MAX: i64 = 12;
/// Elements whose content is not text.
const HIDDEN_CONTENT_TAGS: [&str; 2] = ["script", "style"];

fn num(s: &str) -> Option<i64> {
    if s.is_empty() || s.len() > NUM_DIGITS_MAX || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// \brief Parse `YYYY-MM-DDTHH:MM:SS[.fff](Z|+HH:MM|-HH:MM)` to a UTC epoch.
pub fn parse_iso8601(s: &str) -> Option<i64> {
    let (date, rest) = s.split_once('T')?;
    if date.len() != ISO_DATE_LEN || rest.len() < ISO_TIME_LEN {
        return None;
    }
    let mut d = date.split('-');
    let (y, m, day) = (num(d.next()?)?, num(d.next()?)?, num(d.next()?)?);
    let (time, zone) = (rest.get(..ISO_TIME_LEN)?, rest.get(ISO_TIME_LEN..)?);
    let mut t = time.split(':');
    let (hh, mm, ss) = (num(t.next()?)?, num(t.next()?)?, num(t.next()?)?);
    if !(1..=MONTH_MAX).contains(&m)
        || day < 1
        || hh > HOURS_MAX
        || mm > MINUTES_MAX
        || ss > SECONDS_MAX
    {
        return None;
    }
    let zone = match zone.strip_prefix('.') {
        Some(f) => f.trim_start_matches(|c: char| c.is_ascii_digit()),
        None => zone,
    };
    let offset = match zone.as_bytes().first()? {
        b'Z' if zone.len() == 1 => 0,
        sign @ (b'+' | b'-') => {
            let (oh, om) = zone[1..].split_once(':')?;
            let (oh, om) = (num(oh)?, num(om)?);
            if oh > ZONE_HOURS_MAX || om > MINUTES_MAX {
                return None;
            }
            let v = oh * SECS_PER_HOUR + om * SECS_PER_MIN;
            if *sign == b'+' {
                v
            } else {
                -v
            }
        }
        _ => return None,
    };
    let (y, m, day) = (i32::try_from(y).ok()?, m as u8, day as u8);
    let days = days_from_civil(y, m, day);
    if civil_from_days(days) != (y, m, day) {
        return None;
    }
    Some(days * SECS_PER_DAY + hh * SECS_PER_HOUR + mm * SECS_PER_MIN + ss - offset)
}

/// \brief Result of decoding one entity.
enum Entity {
    Char(char),
    /// Valid syntax but not a printable character: removed from the text.
    Dropped,
}

fn decode_entity(name: &str) -> Option<Entity> {
    let named = match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        _ => None,
    };
    if let Some(c) = named {
        return Some(Entity::Char(c));
    }
    let n = name.strip_prefix('#')?;
    let code = match n.strip_prefix(['x', 'X']) {
        Some(h) => u32::from_str_radix(h, 16).ok()?,
        None => n.parse().ok()?,
    };
    Some(match char::from_u32(code) {
        Some(c) if !c.is_control() => Entity::Char(c),
        _ => Entity::Dropped,
    })
}

/// \brief Lowercase element name of the tag text between `<` and `>`, and whether it closes.
fn tag_name(inner: &str) -> (bool, String) {
    let (closing, body) = match inner.strip_prefix('/') {
        Some(b) => (true, b),
        None => (false, inner),
    };
    let name = body
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    (closing, name)
}

/// \brief The text after the closing tag of element `name` that starts `rest`; empty if it never closes.
fn skip_element<'a>(rest: &'a str, name: &str) -> &'a str {
    let close = alloc::format!("</{name}");
    let Some(at) = rest
        .as_bytes()
        .windows(close.len())
        .position(|w| w.eq_ignore_ascii_case(close.as_bytes()))
    else {
        return "";
    };
    match rest[at..].find('>') {
        Some(end) => &rest[at + end + 1..],
        None => "",
    }
}

/// \brief `<br>` and `</p>` become newlines, other tags vanish, script and style content is dropped,
/// entities are decoded, whitespace is collapsed.
pub fn html_to_text(html: &str) -> String {
    let mut raw = String::new();
    let mut rest = html;
    while let Some(i) = rest.find(['<', '&']) {
        raw.push_str(&rest[..i].replace('\n', " "));
        let tail = &rest[i..];
        if let Some(body) = tail.strip_prefix('<') {
            let end = body
                .find(['<', '>'])
                .filter(|&e| body[e..].starts_with('>'));
            let Some(end) = end else {
                raw.push('<');
                rest = body;
                continue;
            };
            let (closing, name) = tag_name(&body[..end]);
            rest = &body[end + 1..];
            if !closing && HIDDEN_CONTENT_TAGS.contains(&name.as_str()) {
                rest = skip_element(rest, &name);
            } else if (!closing && name == "br") || (closing && name == "p") {
                raw.push('\n');
            }
        } else {
            let decoded = tail[1..]
                .find(';')
                .filter(|&e| e <= ENTITY_MAX_LEN)
                .and_then(|e| decode_entity(&tail[1..1 + e]).map(|c| (c, e)));
            match decoded {
                Some((c, e)) => {
                    if let Entity::Char(c) = c {
                        raw.push(c);
                    }
                    rest = &tail[e + 2..];
                }
                None => {
                    raw.push('&');
                    rest = &tail[1..];
                }
            }
        }
    }
    raw.push_str(&rest.replace('\n', " "));
    let mut lines: Vec<String> = Vec::new();
    for line in printable(&raw, true).split('\n') {
        let words: Vec<&str> = line.split_whitespace().collect();
        if !words.is_empty() {
            lines.push(words.join(" "));
        }
    }
    lines.join("\n")
}

/// \brief Parse the first `POSTS_MAX` statuses of a Mastodon statuses array; statuses without text and
/// attachments or with a bad date are skipped, an array that does not parse gives none.
pub fn parse_statuses(json: &[u8]) -> Vec<Post> {
    let Ok(items) = serde_json::from_slice::<FirstN<Status, POSTS_MAX>>(json) else {
        return Vec::new();
    };
    items
        .0
        .into_iter()
        .filter_map(|s| {
            let text = html_to_text(&s.content);
            let media_only = text.is_empty() && !s.media_attachments.0.is_empty();
            if text.is_empty() && !media_only {
                return None;
            }
            Some(Post {
                created_at: parse_iso8601(&s.created_at)?,
                text: truncate_utf8(&text, POST_TEXT_MAX).into(),
                media_only,
            })
        })
        .collect()
}

/// \brief Split `user@host` (an optional leading `@` is accepted).
pub fn split_account(acct: &str) -> Option<(String, String)> {
    let (user, host) = acct.strip_prefix('@').unwrap_or(acct).split_once('@')?;
    if user.is_empty() || host.is_empty() || host.contains('@') {
        return None;
    }
    Some((user.into(), host.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASTODON_STATUSES: &[u8] = br#"[
{"id":"1002","created_at":"2026-12-28T13:58:00.000Z","content":"<p>Lost &amp; Found at <a href=\"https://example.org\">desk</a> &#39;1&#x32;&#39;</p>","media_attachments":[]},
{"id":"1001","created_at":"2026-12-28T09:00:00.000Z","content":"","media_attachments":[{"id":"7","type":"image"}]},
{"id":"1000","created_at":"2026-12-28T08:00:00.000Z","content":"","media_attachments":[]}
]"#;

    #[test]
    fn html_text() {
        assert_eq!(
            html_to_text("<p>Garderobe &amp; Lost<br>Found</p><p>1033</p>"),
            "Garderobe & Lost\nFound\n1033"
        );
        assert_eq!(html_to_text("a &lt;b&gt; &bogus; &"), "a <b> &bogus; &");
        assert_eq!(html_to_text("x\n  y\t z<br/>"), "x y z");
    }

    #[test]
    fn statuses_parsed() {
        let p = parse_statuses(MASTODON_STATUSES);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].created_at, 1_798_466_280);
        assert_eq!(p[0].text, "Lost & Found at desk '12'");
        assert!(!p[0].media_only);
        assert!(p[1].media_only);
        assert!(p[1].text.is_empty());
    }

    #[test]
    fn statuses_limits_and_garbage() {
        assert!(parse_statuses(b"{}").is_empty());
        let item =
            r#"{"created_at":"2026-12-28T12:58:00.000Z","content":"x","media_attachments":[]}"#;
        let many = alloc::format!("[{}]", alloc::vec![item; 9].join(","));
        assert_eq!(parse_statuses(many.as_bytes()).len(), POSTS_MAX);
        let long = alloc::format!(
            r#"[{{"created_at":"2026-12-28T12:58:00Z","content":"{}"}}]"#,
            "ä".repeat(POST_TEXT_MAX)
        );
        assert!(parse_statuses(long.as_bytes())[0].text.len() <= POST_TEXT_MAX);
        let junk_after_cap =
            alloc::format!("[{},0,[1,2],{{}}]", alloc::vec![item; POSTS_MAX].join(","));
        assert_eq!(parse_statuses(junk_after_cap.as_bytes()).len(), POSTS_MAX);
    }

    #[test]
    fn iso8601_forms() {
        assert_eq!(
            parse_iso8601("2026-12-28T13:58:00.000Z"),
            Some(1_798_466_280)
        );
        assert_eq!(
            parse_iso8601("2026-12-28T14:58:00+01:00"),
            Some(1_798_466_280)
        );
        assert_eq!(
            parse_iso8601("2026-12-28T11:28:00-02:30"),
            Some(1_798_466_280)
        );
        assert_eq!(parse_iso8601("2026-12-28 12:58:00Z"), None);
        assert_eq!(parse_iso8601("2026-13-28T12:58:00Z"), None);
        assert_eq!(parse_iso8601("2026-12-28T12:58:00"), None);
        assert_eq!(parse_iso8601(""), None);
        assert_eq!(parse_iso8601("2026-12-28T12:58:0ä"), None);
        assert_eq!(parse_iso8601("2026-12-2ä"), None);
    }

    #[test]
    fn accounts() {
        assert_eq!(
            split_account("c3infodesk@chaos.social"),
            Some(("c3infodesk".into(), "chaos.social".into()))
        );
        assert_eq!(split_account("@a@b"), Some(("a".into(), "b".into())));
        assert_eq!(split_account("nohost"), None);
        assert_eq!(split_account("a@"), None);
        assert_eq!(split_account("a@b@c"), None);
    }

    #[test]
    fn invalid_and_control_entities_are_dropped() {
        assert_eq!(html_to_text("a&#xD800;b"), "ab");
        assert_eq!(html_to_text("a&#0;b"), "ab");
        assert_eq!(html_to_text("a&#10;b&#x7f;c&#9;d"), "abcd");
        assert_eq!(html_to_text("a&#x110000;b"), "ab");
        assert_eq!(html_to_text("a&#99999999999;b"), "a&#99999999999;b");
        assert_eq!(html_to_text("&#65;&#x42;"), "AB");
    }

    #[test]
    fn control_characters_become_spaces() {
        assert_eq!(html_to_text("a\u{1b}[2Jb\u{7}<br>c"), "a [2Jb\nc");
    }

    #[test]
    fn script_and_style_content_is_dropped() {
        assert_eq!(html_to_text("a<script>alert(1)</script>b"), "ab");
        assert_eq!(html_to_text("a<STYLE type=x>p{}</Style>b"), "ab");
        assert_eq!(html_to_text("a<script>x &amp; y"), "a");
        assert_eq!(html_to_text("a<script src=x></script>b"), "ab");
    }

    #[test]
    fn unterminated_tag_start_is_literal_text() {
        assert_eq!(html_to_text("a < b"), "a < b");
        assert_eq!(html_to_text("x <b y"), "x <b y");
        assert_eq!(html_to_text("x <a <b>y</b>"), "x <a y");
    }

    #[test]
    fn only_exact_br_and_closing_p_break_lines() {
        assert_eq!(html_to_text("a<bring>b"), "ab");
        assert_eq!(html_to_text("a</pre>b"), "ab");
        assert_eq!(html_to_text("a<p>b"), "ab");
        assert_eq!(html_to_text("a<BR>b<br/>c<br />d</P>e"), "a\nb\nc\nd\ne");
        assert_eq!(html_to_text("<p><b>bold <i>it</i></b></p>x"), "bold it\nx");
    }

    #[test]
    fn iso8601_rejects_bad_days_and_offsets() {
        assert_eq!(parse_iso8601("2026-02-30T00:00:00Z"), None);
        assert_eq!(parse_iso8601("2026-04-31T00:00:00Z"), None);
        assert_eq!(parse_iso8601("2026-12-00T00:00:00Z"), None);
        assert!(parse_iso8601("2024-02-29T00:00:00Z").is_some());
        assert_eq!(parse_iso8601("2025-02-29T00:00:00Z"), None);
        assert_eq!(parse_iso8601("2026-12-28T12:00:00+99999999999999:00"), None);
        assert_eq!(parse_iso8601("2026-12-28T12:00:00+01:60"), None);
        assert_eq!(parse_iso8601("2026-12-28T12:00:00+24:00"), None);
        assert_eq!(parse_iso8601("2026-12-28T12:00:00+01:"), None);
    }
}
