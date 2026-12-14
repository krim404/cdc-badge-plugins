//! \file
//! \brief Bounds-checked little-endian reader and FNV-sealed blobs.

use super::hash::{fnv1a64, FNV_SEED};
use alloc::string::String;
use alloc::vec::Vec;

pub const TRAILER_LEN: usize = 8;

/// \brief Append the FNV-1a 64 trailer.
pub fn seal(mut body: Vec<u8>) -> Vec<u8> {
    let h = fnv1a64(FNV_SEED, &body);
    body.extend_from_slice(&h.to_le_bytes());
    body
}

/// \brief Verify and strip the FNV trailer.
pub fn unseal(b: &[u8]) -> Option<&[u8]> {
    let (body, tail) = b.split_at(b.len().checked_sub(TRAILER_LEN)?);
    let want = u64::from_le_bytes(tail.try_into().ok()?);
    (fnv1a64(FNV_SEED, body) == want).then_some(body)
}

/// \brief Cursor over a byte slice; every read fails with `None` instead of panicking.
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }

    pub fn remaining(&self) -> usize {
        self.0.len()
    }

    pub fn arr<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    pub fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    pub fn i16(&mut self) -> Option<i16> {
        Some(i16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    pub fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    pub fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    /// \brief `len` bytes as UTF-8, rejecting a `len` above `max`.
    pub fn text(&mut self, len: usize, max: usize) -> Option<String> {
        if len > max {
            return None;
        }
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }
}

/// \brief `s` with every control character replaced by a space; `\n` stays when `newlines` is set.
pub fn printable(s: &str, newlines: bool) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() && !(newlines && c == '\n') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// \brief Cut `s` to at most `max` bytes on a char boundary.
pub fn truncate_utf8(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_roundtrip_and_corruption() {
        let b = seal(alloc::vec![1, 2, 3]);
        assert_eq!(unseal(&b), Some(&[1u8, 2, 3][..]));
        let mut bad = b.clone();
        bad[0] ^= 1;
        assert_eq!(unseal(&bad), None);
        assert_eq!(unseal(&b[..4]), None);
    }

    #[test]
    fn truncate_on_boundary() {
        assert_eq!(truncate_utf8("aäb", 2), "a");
        assert_eq!(truncate_utf8("ab", 9), "ab");
    }

    #[test]
    fn printable_replaces_control_characters() {
        assert_eq!(printable("a\nb\r\t\u{1b}c\u{85}", false), "a b   c ");
        assert_eq!(printable("a\nb\r", true), "a\nb ");
    }

    #[test]
    fn reader_short_input() {
        let mut r = Reader(&[1]);
        assert_eq!(r.u16(), None);
        assert_eq!(r.u8(), Some(1));
        assert_eq!(r.u8(), None);
    }
}
