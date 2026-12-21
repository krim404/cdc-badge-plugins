//! \file
//! \brief Command line grammar (`PLUGIN CMD ssh ...`), the byte escaping of
//! `send` and `out`, and the paging of buffered output.

use crate::keys::{self, NamedKey};
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// \brief Prefix of every reply line.
pub const PREFIX: &str = "SSH";
/// \brief PTY size of a session opened without one.
pub const DEFAULT_SIZE: (u16, u16) = (80, 24);
/// \brief Escaped bytes in one `OUT` line.
const OUT_CHUNK: usize = 160;
/// \brief Reply bytes kept free for the closing lines.
const CLOSING_RESERVE: usize = 96;
const HEX: &[u8; 16] = b"0123456789abcdef";

/// \brief One parsed command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Profiles,
    Keys,
    /// Profile slot number or name, and the PTY size (`None`: default).
    Open(String, Option<(u16, u16)>),
    Status,
    Send(Vec<u8>),
    Key(NamedKey),
    /// Most raw bytes to take, `None`: as many as fit the reply.
    Out(Option<usize>),
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliError {
    Unknown,
    Args,
    Escape,
    KeyName,
}

impl CliError {
    pub fn reason(self) -> &'static str {
        match self {
            CliError::Unknown => "unknown command",
            CliError::Args => "bad arguments",
            CliError::Escape => "bad escape",
            CliError::KeyName => "unknown key",
        }
    }
}

/// \brief First word and the trimmed rest.
fn split_word(s: &str) -> (&str, &str) {
    let s = s.trim();
    match s.split_once(char::is_whitespace) {
        Some((w, rest)) => (w, rest.trim()),
        None => (s, ""),
    }
}

/// \brief Parse `profiles`, `keys`, `open <profile> [<cols> <rows>]`,
///        `status`, `send <escaped>`, `key <name>`, `out [max]` or `close`.
pub fn parse(line: &str) -> Result<Cmd, CliError> {
    let (verb, rest) = split_word(line);
    let no_args = |c: Cmd| {
        if rest.is_empty() {
            Ok(c)
        } else {
            Err(CliError::Args)
        }
    };
    match verb {
        "profiles" => no_args(Cmd::Profiles),
        "keys" => no_args(Cmd::Keys),
        "status" => no_args(Cmd::Status),
        "close" => no_args(Cmd::Close),
        "open" => parse_open(rest),
        "send" => {
            let bytes = unescape(rest)?;
            if bytes.is_empty() {
                return Err(CliError::Args);
            }
            Ok(Cmd::Send(bytes))
        }
        "key" => keys::named(rest).map(Cmd::Key).ok_or(CliError::KeyName),
        "out" => match rest {
            "" => Ok(Cmd::Out(None)),
            n => n
                .parse()
                .ok()
                .filter(|&n| n > 0)
                .map(|n| Cmd::Out(Some(n)))
                .ok_or(CliError::Args),
        },
        _ => Err(CliError::Unknown),
    }
}

fn parse_open(rest: &str) -> Result<Cmd, CliError> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let size = match words.as_slice() {
        [.., c, r] if words.len() >= 3 => match (c.parse::<u16>(), r.parse::<u16>()) {
            (Ok(c), Ok(r)) if c > 0 && r > 0 => Some((c, r)),
            (Ok(_), Ok(_)) => return Err(CliError::Args),
            _ => None,
        },
        _ => None,
    };
    let name_words = if size.is_some() {
        &words[..words.len() - 2]
    } else {
        &words[..]
    };
    if name_words.is_empty() {
        return Err(CliError::Args);
    }
    Ok(Cmd::Open(name_words.join(" "), size))
}

fn hex_digit(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// \brief Bytes of C-style escaped text: `\r`, `\n`, `\t`, `\\`, `\xNN`;
///        every other byte as it is.
pub fn unescape(s: &str) -> Result<Vec<u8>, CliError> {
    let mut out = Vec::new();
    let mut it = s.bytes();
    while let Some(b) = it.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match it.next().ok_or(CliError::Escape)? {
            b'r' => out.push(b'\r'),
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'\\' => out.push(b'\\'),
            b'x' => {
                let hi = it.next().and_then(hex_digit).ok_or(CliError::Escape)?;
                let lo = it.next().and_then(hex_digit).ok_or(CliError::Escape)?;
                out.push(hi << 4 | lo);
            }
            _ => return Err(CliError::Escape),
        }
    }
    Ok(out)
}

/// \brief Appends `b` escaped: printable ASCII as it is, `\\`, `\r`, `\n`,
///        `\t`, every other byte as `\xNN`.
pub fn escape_byte(b: u8, out: &mut String) {
    match b {
        b'\\' => out.push_str("\\\\"),
        b'\r' => out.push_str("\\r"),
        b'\n' => out.push_str("\\n"),
        b'\t' => out.push_str("\\t"),
        0x20..=0x7E => out.push(b as char),
        _ => {
            out.push_str("\\x");
            out.push(HEX[usize::from(b >> 4)] as char);
            out.push(HEX[usize::from(b & 0xF)] as char);
        }
    }
}

/// \brief Takes at most `max` bytes from the front of `buf` that fit `budget`
///        reply bytes as `SSH OUT <escaped>` lines, closed by
///        `SSH MORE <bytes left>` or `SSH END`.
pub fn drain_out(buf: &mut VecDeque<u8>, max: usize, budget: usize) -> Vec<String> {
    let budget = budget.saturating_sub(CLOSING_RESERVE);
    let line_overhead = PREFIX.len() + " OUT \n".len();
    let mut lines = Vec::new();
    let mut used = 0;
    let mut taken = 0;
    let mut chunk = String::new();
    while taken < max {
        let Some(&b) = buf.front() else { break };
        let before = chunk.len();
        escape_byte(b, &mut chunk);
        let grew = chunk.len() - before;
        let new_line = before == 0;
        let cost = grew + if new_line { line_overhead } else { 0 };
        if used + cost > budget {
            chunk.truncate(before);
            break;
        }
        used += cost;
        buf.pop_front();
        taken += 1;
        if chunk.len() >= OUT_CHUNK {
            lines.push(format!("{PREFIX} OUT {chunk}"));
            chunk.clear();
        }
    }
    if !chunk.is_empty() {
        lines.push(format!("{PREFIX} OUT {chunk}"));
    }
    lines.push(if buf.is_empty() {
        format!("{PREFIX} END")
    } else {
        format!("{PREFIX} MORE {}", buf.len())
    });
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn parses_commands() {
        assert_eq!(parse(" profiles "), Ok(Cmd::Profiles));
        assert_eq!(parse("keys"), Ok(Cmd::Keys));
        assert_eq!(parse("status"), Ok(Cmd::Status));
        assert_eq!(parse("close"), Ok(Cmd::Close));
        assert_eq!(parse("open 3"), Ok(Cmd::Open("3".into(), None)));
        assert_eq!(
            parse("open my lab 120 40"),
            Ok(Cmd::Open("my lab".into(), Some((120, 40))))
        );
        assert_eq!(parse("open lab 120"), Ok(Cmd::Open("lab 120".into(), None)));
        assert_eq!(parse("send ls -l\\r"), Ok(Cmd::Send(b"ls -l\r".to_vec())));
        assert_eq!(
            parse("key ctrl-c"),
            Ok(Cmd::Key(NamedKey::Bytes(b"\x03".to_vec())))
        );
        assert_eq!(parse("out"), Ok(Cmd::Out(None)));
        assert_eq!(parse("out 100"), Ok(Cmd::Out(Some(100))));
    }

    #[test]
    fn rejects_bad_commands() {
        assert_eq!(parse(""), Err(CliError::Unknown));
        assert_eq!(parse("ls"), Err(CliError::Unknown));
        assert_eq!(parse("status x"), Err(CliError::Args));
        assert_eq!(parse("open"), Err(CliError::Args));
        assert_eq!(parse("open 80 24"), Ok(Cmd::Open("80 24".into(), None)));
        assert_eq!(parse("open lab 0 24"), Err(CliError::Args));
        assert_eq!(parse("send"), Err(CliError::Args));
        assert_eq!(parse("send \\q"), Err(CliError::Escape));
        assert_eq!(parse("send \\x4"), Err(CliError::Escape));
        assert_eq!(parse("send a\\"), Err(CliError::Escape));
        assert_eq!(parse("key"), Err(CliError::KeyName));
        assert_eq!(parse("key hyper"), Err(CliError::KeyName));
        assert_eq!(parse("out 0"), Err(CliError::Args));
        assert_eq!(parse("out x"), Err(CliError::Args));
    }

    #[test]
    fn escapes_round_trip() {
        let all: Vec<u8> = (0..=255).collect();
        let mut s = String::new();
        for &b in &all {
            escape_byte(b, &mut s);
        }
        assert!(s.bytes().all(|b| (0x20..=0x7E).contains(&b)));
        assert_eq!(unescape(&s), Ok(all));
        assert_eq!(unescape("\\x1B[A"), Ok(b"\x1b[A".to_vec()));
    }

    #[test]
    fn drains_in_pages() {
        let mut buf: VecDeque<u8> = b"a\x1bb\r\n".iter().copied().collect();
        assert_eq!(
            drain_out(&mut buf, usize::MAX, 4096),
            vec!["SSH OUT a\\x1bb\\r\\n", "SSH END"]
        );
        assert!(buf.is_empty());

        let mut buf: VecDeque<u8> = core::iter::repeat_n(b'x', 1000).collect();
        let lines = drain_out(&mut buf, 300, 4096);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], format!("SSH OUT {}", "x".repeat(OUT_CHUNK)));
        assert_eq!(lines[2], "SSH MORE 700");

        let mut buf: VecDeque<u8> = core::iter::repeat_n(0u8, 5000).collect();
        let lines = drain_out(&mut buf, usize::MAX, 4096);
        let total: usize = lines.iter().map(|l| l.len() + 1).sum();
        assert!(total <= 4096, "{total}");
        assert!(lines.last().unwrap().starts_with("SSH MORE "));
    }
}
