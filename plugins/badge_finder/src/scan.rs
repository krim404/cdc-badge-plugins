//! \file
//! \brief Find-me APs and badges seen nearby, folded from the WiFi and BLE
//! scans of the home screen.

use crate::estimate::{parse_ssid, rssi_score, Code, SCORE_MAX};
use crate::seek::{Ap, Peer};
use crate::strings::Tr;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Scans in a row a device may be missing before its row goes.
pub const STALE_AFTER: u8 = 3;
/// Most find-me APs kept.
pub const MAX_APS: usize = 16;
/// Most badges kept.
pub const MAX_BADGES: usize = 24;
/// Signal bars of a device.
pub const BARS: u8 = 4;
/// Shown in place of a control character in a name.
const CONTROL_MARK: char = '?';

/// \brief A find-me AP seen nearby.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApSeen {
    pub code: Code,
    pub name: String,
    pub ap: Ap,
    pub rssi: i8,
    missed: u8,
}

/// \brief A badge seen nearby over BLE.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadgeSeen {
    pub peer: Peer,
    pub name: String,
    pub rssi: i8,
    missed: u8,
}

/// \brief One AP of a WiFi scan.
pub struct ApSighting<'a> {
    pub ssid: &'a str,
    pub ap: Ap,
    pub rssi: i8,
}

/// \brief One badge of a BLE scan.
pub struct BadgeSighting<'a> {
    pub peer: Peer,
    pub name: &'a str,
    pub rssi: i8,
}

/// \brief Devices seen nearby.
#[derive(Default)]
pub struct Nearby {
    pub aps: Vec<ApSeen>,
    pub badges: Vec<BadgeSeen>,
}

/// \brief Signal bars 0..`BARS` of an RSSI.
pub fn bars(dbm: i8) -> u8 {
    let score = u16::from(rssi_score(dbm));
    (score * u16::from(BARS)).div_ceil(u16::from(SCORE_MAX)) as u8
}

/// \brief `name` with control characters replaced, so it stays on one row.
pub fn printable(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { CONTROL_MARK } else { c })
        .collect()
}

/// \brief Short id of a nameless badge from its address.
fn addr_short(addr: &[u8; 6]) -> String {
    format!("{:02X}{:02X}{:02X}", addr[3], addr[4], addr[5])
}

/// \brief Drops the stale entries, then the weakest ones beyond `max`; the
/// others keep their order of first sighting.
fn age_out<T>(
    list: &mut Vec<T>,
    max: usize,
    missed: impl Fn(&mut T) -> &mut u8,
    rssi: impl Fn(&T) -> i8,
) {
    list.retain_mut(|e| *missed(e) < STALE_AFTER);
    while list.len() > max {
        let weakest = (0..list.len()).min_by_key(|&i| rssi(&list[i])).unwrap_or(0);
        list.remove(weakest);
    }
}

impl Nearby {
    /// \brief Folds a WiFi scan in; only find-me SSIDs count.
    pub fn merge_aps(&mut self, seen: &[ApSighting]) {
        for a in &mut self.aps {
            a.missed = a.missed.saturating_add(1);
        }
        for s in seen {
            let Some((code, name)) = parse_ssid(s.ssid) else {
                continue;
            };
            let name = printable(name);
            match self.aps.iter_mut().find(|a| a.ap.bssid == s.ap.bssid) {
                Some(a) => {
                    a.code = code;
                    a.name = name;
                    a.ap = s.ap;
                    a.rssi = s.rssi;
                    a.missed = 0;
                }
                None => self.aps.push(ApSeen {
                    code,
                    name,
                    ap: s.ap,
                    rssi: s.rssi,
                    missed: 0,
                }),
            }
        }
        age_out(&mut self.aps, MAX_APS, |a| &mut a.missed, |a| a.rssi);
    }

    /// \brief Folds a BLE scan in; pass only badges.
    pub fn merge_badges(&mut self, seen: &[BadgeSighting]) {
        for b in &mut self.badges {
            b.missed = b.missed.saturating_add(1);
        }
        for s in seen {
            let name = printable(s.name.trim());
            match self.badges.iter_mut().find(|b| b.peer.addr == s.peer.addr) {
                Some(b) => {
                    if !name.is_empty() {
                        b.name = name;
                    }
                    b.peer = s.peer;
                    b.rssi = s.rssi;
                    b.missed = 0;
                }
                None => self.badges.push(BadgeSeen {
                    peer: s.peer,
                    name,
                    rssi: s.rssi,
                    missed: 0,
                }),
            }
        }
        age_out(&mut self.badges, MAX_BADGES, |b| &mut b.missed, |b| b.rssi);
    }

    /// \brief Shown name of a badge.
    pub fn badge_name(b: &BadgeSeen, tr: &dyn Tr) -> String {
        if b.name.is_empty() {
            format!("{} {}", tr.tr("badge"), addr_short(&b.peer.addr))
        } else {
            b.name.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ap(n: u8, ssid: &str, rssi: i8) -> ApSighting<'_> {
        ApSighting {
            ssid,
            ap: Ap {
                bssid: [n; 6],
                channel: 6,
            },
            rssi,
        }
    }

    fn badge(n: u8, name: &str, rssi: i8) -> BadgeSighting<'_> {
        BadgeSighting {
            peer: Peer {
                addr: [n; 6],
                addr_type: 0,
            },
            name,
            rssi,
        }
    }

    #[test]
    fn bars_from_rssi() {
        assert_eq!(bars(-100), 0);
        assert_eq!(bars(-94), 1);
        assert_eq!(bars(-70), 2);
        assert_eq!(bars(-60), 3);
        assert_eq!(bars(-40), 4);
    }

    #[test]
    fn only_find_me_ssids_and_stale_drop() {
        let mut n = Nearby::default();
        n.merge_aps(&[ap(1, "FM:7K2Q:krim", -60), ap(2, "eduroam", -40)]);
        assert_eq!(n.aps.len(), 1);
        assert_eq!(n.aps[0].code, *b"7K2Q");
        for _ in 1..STALE_AFTER {
            n.merge_aps(&[]);
            assert_eq!(n.aps.len(), 1);
        }
        n.merge_aps(&[]);
        assert!(n.aps.is_empty());
    }

    #[test]
    fn rows_keep_first_sighting_order_and_drop_weakest_beyond_max() {
        let mut n = Nearby::default();
        n.merge_badges(&[badge(1, "a", -90), badge(2, "b", -40)]);
        n.merge_badges(&[badge(1, "a", -30), badge(2, "b", -95)]);
        assert_eq!(n.badges[0].peer.addr, [1; 6]);
        assert_eq!(n.badges[1].peer.addr, [2; 6]);
        let many: Vec<BadgeSighting> = (0..=MAX_BADGES as u8)
            .map(|i| badge(10 + i, "x", if i == 5 { -99 } else { -50 }))
            .collect();
        n.merge_badges(&many);
        assert_eq!(n.badges.len(), MAX_BADGES);
        assert!(n.badges.iter().all(|b| b.peer.addr != [15; 6]));
    }

    #[test]
    fn badge_keeps_name_when_scan_has_none() {
        let mut n = Nearby::default();
        n.merge_badges(&[badge(1, "kr\x07im", -60)]);
        n.merge_badges(&[badge(1, "", -50)]);
        assert_eq!(n.badges[0].name, "kr?im");
        assert_eq!(n.badges[0].rssi, -50);
    }
}
