//! \file
//! \brief Find-me request received while the plugin was not open: its nonce,
//! the sender name and when it arrived, stored so it survives a reload until
//! the plugin is opened and offers it.

use crate::estimate::NONCE_LEN;
use alloc::string::String;
use alloc::vec::Vec;

/// First byte of the stored form: the layout that follows.
const FORMAT: u8 = 1;
/// Clock tag of a stamp in seconds of uptime.
const CLOCK_UPTIME: u8 = 0;
/// Clock tag of a stamp in Unix seconds.
const CLOCK_UNIX: u8 = 1;
/// Bytes of the stamp, little-endian.
const STAMP_LEN: usize = 8;
/// Bytes in front of the sender name: format, clock tag, stamp and nonce.
const HEADER_LEN: usize = 2 + STAMP_LEN + NONCE_LEN;
/// Longest stored sender name in bytes.
pub const NAME_MAX: usize = 96;
/// Longest stored form in bytes.
pub const STORED_MAX: usize = HEADER_LEN + NAME_MAX;
/// Age in seconds up to which a request is still offered.
pub const MAX_AGE_S: u64 = 600;

/// \brief Clock readings at one moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Now {
    pub uptime_s: u64,
    /// `None` while the wall clock is not set.
    pub unix_s: Option<u64>,
}

/// \brief Clock a stamp was taken on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clock {
    Uptime,
    Unix,
}

/// \brief A received find-me request waiting to be offered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingRequest {
    pub nonce: [u8; NONCE_LEN],
    /// Sender name as received; empty when the firmware named none.
    pub name: String,
    clock: Clock,
    stamp_s: u64,
}

/// \brief `name` cut to at most `NAME_MAX` bytes on a character boundary.
fn bounded(name: &str) -> String {
    let mut end = name.len().min(NAME_MAX);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    String::from(&name[..end])
}

impl PendingRequest {
    /// \brief Request received at `now`, stamped by the wall clock when it is
    /// set, else by the uptime.
    pub fn new(nonce: [u8; NONCE_LEN], name: &str, now: Now) -> Self {
        let (clock, stamp_s) = match now.unix_s {
            Some(s) => (Clock::Unix, s),
            None => (Clock::Uptime, now.uptime_s),
        };
        Self {
            nonce,
            name: bounded(name),
            clock,
            stamp_s,
        }
    }

    /// \brief Whether the request is at most `MAX_AGE_S` old at `now`. A
    /// wall-clock stamp without a set wall clock, or a stamp in the future
    /// (a reboot in between), counts as expired.
    pub fn is_fresh(&self, now: Now) -> bool {
        let current = match self.clock {
            Clock::Unix => now.unix_s,
            Clock::Uptime => Some(now.uptime_s),
        };
        current
            .and_then(|c| c.checked_sub(self.stamp_s))
            .is_some_and(|age| age <= MAX_AGE_S)
    }

    /// \brief Stored form: `FORMAT`, the clock tag, the stamp (64 bit,
    /// little-endian), the nonce and the UTF-8 sender name.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.name.len());
        out.push(FORMAT);
        out.push(match self.clock {
            Clock::Uptime => CLOCK_UPTIME,
            Clock::Unix => CLOCK_UNIX,
        });
        out.extend_from_slice(&self.stamp_s.to_le_bytes());
        out.extend_from_slice(&self.nonce);
        out.extend_from_slice(self.name.as_bytes());
        out
    }

    /// \brief Request of a stored form, or `None` for another format, an
    /// unknown clock, a cut header, an over-long name or one not UTF-8.
    pub fn decode(blob: &[u8]) -> Option<Self> {
        if blob.len() < HEADER_LEN || blob.len() > STORED_MAX || blob[0] != FORMAT {
            return None;
        }
        let clock = match blob[1] {
            CLOCK_UPTIME => Clock::Uptime,
            CLOCK_UNIX => Clock::Unix,
            _ => return None,
        };
        let stamp_s = u64::from_le_bytes(blob[2..2 + STAMP_LEN].try_into().ok()?);
        let nonce = blob[2 + STAMP_LEN..HEADER_LEN].try_into().ok()?;
        let name = String::from_utf8(blob[HEADER_LEN..].to_vec()).ok()?;
        Some(Self {
            nonce,
            name,
            clock,
            stamp_s,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPTIME: Now = Now {
        uptime_s: 1_000,
        unix_s: None,
    };
    const WALL: Now = Now {
        uptime_s: 1_000,
        unix_s: Some(1_766_000_000),
    };

    fn later(now: Now, s: u64) -> Now {
        Now {
            uptime_s: now.uptime_s + s,
            unix_s: now.unix_s.map(|u| u + s),
        }
    }

    #[test]
    fn stored_form_reads_back() {
        for now in [UPTIME, WALL] {
            for name in ["krim", "", "Jürgen"] {
                let r = PendingRequest::new(*b"\x01\x02\x03\x04", name, now);
                assert_eq!(PendingRequest::decode(&r.encode()), Some(r));
            }
        }
    }

    #[test]
    fn damaged_form_is_refused() {
        let blob = PendingRequest::new([9; NONCE_LEN], "ab", WALL).encode();
        assert_eq!(PendingRequest::decode(&[]), None);
        assert_eq!(PendingRequest::decode(&blob[..HEADER_LEN - 1]), None);
        let mut other = blob.clone();
        other[0] = FORMAT + 1;
        assert_eq!(PendingRequest::decode(&other), None);
        let mut clock = blob.clone();
        clock[1] = 7;
        assert_eq!(PendingRequest::decode(&clock), None);
        let mut not_utf8 = blob;
        not_utf8[HEADER_LEN] = 0xFF;
        assert_eq!(PendingRequest::decode(&not_utf8), None);
        let mut long = PendingRequest::new([0; NONCE_LEN], "", WALL).encode();
        long.extend_from_slice(&[b'x'; NAME_MAX + 1]);
        assert_eq!(PendingRequest::decode(&long), None);
    }

    #[test]
    fn name_is_cut_on_a_character_boundary() {
        let r = PendingRequest::new([0; NONCE_LEN], &"ä".repeat(NAME_MAX), UPTIME);
        assert!(r.name.len() <= NAME_MAX && r.name.chars().all(|c| c == 'ä'));
        assert!(r.encode().len() <= STORED_MAX);
    }

    #[test]
    fn expires_after_max_age() {
        for now in [UPTIME, WALL] {
            let r = PendingRequest::new([0; NONCE_LEN], "x", now);
            assert!(r.is_fresh(now));
            assert!(r.is_fresh(later(now, MAX_AGE_S)));
            assert!(!r.is_fresh(later(now, MAX_AGE_S + 1)));
        }
    }

    #[test]
    fn unusable_clock_counts_as_expired() {
        let wall = PendingRequest::new([0; NONCE_LEN], "x", WALL);
        assert!(!wall.is_fresh(UPTIME));
        let up = PendingRequest::new([0; NONCE_LEN], "x", later(UPTIME, 50));
        assert!(!up.is_fresh(UPTIME));
        assert!(up.is_fresh(later(WALL, 60)));
    }
}
