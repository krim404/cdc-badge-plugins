//! \file
//! \brief Agent command grammar: list My day, add and remove favorites and alarms.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::consts::{IDX_NONE, TRAVEL_MAX_MIN};
use crate::core::bytes::{printable, truncate_utf8};
use crate::core::civil::to_local;
use crate::model::Model;
use crate::schedule::model::{event_key, Schedule, F_HUB_FAV, F_PERSONAL};

/// Bytes one `list` line holds at most.
pub const LINE_MAX: usize = 200;
/// Bytes kept free for the closing `CG MORE`/`CG END` line of a page, newline included.
const CLOSING_RESERVE: usize = 32;
const PREFIX: &str = "CG";
const NONE: &str = "-";
const ERR_NO_UIDS: &str = "no uids";
const ERR_FAV_FULL: &str = "favorites full";

/// \brief One parsed agent command; ids are exact iCal UIDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentCmd {
    /// First line offset of the page.
    List(usize),
    Fav(String),
    Unfav(String),
    Alarm(String, u16),
    Unalarm(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentError {
    Unknown,
    Args,
    TravelRange,
}

/// \brief Parse `list [offset]`, `fav <id>`, `unfav <id>`, `alarm <id> <travel_min>` or `unalarm <id>`.
pub fn parse(line: &str) -> Result<AgentCmd, AgentError> {
    let mut t = line.split_whitespace();
    let verb = t.next().ok_or(AgentError::Unknown)?;
    let args: Vec<&str> = t.collect();
    let id = |args: &[&str]| match args {
        [id] if *id != NONE => Ok(String::from(*id)),
        _ => Err(AgentError::Args),
    };
    match verb {
        "list" => match args.as_slice() {
            [] => Ok(AgentCmd::List(0)),
            [n] => n.parse().map(AgentCmd::List).map_err(|_| AgentError::Args),
            _ => Err(AgentError::Args),
        },
        "fav" => id(&args).map(AgentCmd::Fav),
        "unfav" => id(&args).map(AgentCmd::Unfav),
        "unalarm" => id(&args).map(AgentCmd::Unalarm),
        "alarm" => match args.as_slice() {
            [uid, travel] if *uid != NONE => {
                let n: u32 = travel.parse().map_err(|_| AgentError::Args)?;
                if n > TRAVEL_MAX_MIN {
                    return Err(AgentError::TravelRange);
                }
                Ok(AgentCmd::Alarm(String::from(*uid), n as u16))
            }
            _ => Err(AgentError::Args),
        },
        _ => Err(AgentError::Unknown),
    }
}

/// \brief Schedule index of the event with iCal UID `uid`.
pub fn find_event(s: &Schedule, uid: &str) -> Option<usize> {
    let key = event_key(uid, "", 0);
    s.events.iter().position(|e| e.key == key)
}

/// \brief One line per My day or alarm event in start order.
pub fn list_lines(model: &Model, offset_s: i32) -> Result<Vec<String>, String> {
    let Some(s) = model.schedule() else {
        return Ok(Vec::new());
    };
    if s.uids.len() != s.events.len() {
        return Err(String::from(ERR_NO_UIDS));
    }
    let mut out = Vec::new();
    for (i, e) in s.events.iter().enumerate() {
        if !model.mine(i) && !model.alarm(i) {
            continue;
        }
        let t = to_local(e.start, offset_s);
        let travel = model
            .alarms
            .get(e.key)
            .map_or(String::from(NONE), |a| format!("{}", a.travel_min));
        let source = if model.favs.contains(e.key) {
            "fav"
        } else if e.flags & F_HUB_FAV != 0 {
            "hub"
        } else if e.flags & F_PERSONAL != 0 {
            "personal"
        } else {
            NONE
        };
        let room = s
            .rooms
            .get(usize::from(e.room))
            .filter(|_| e.room != IDX_NONE)
            .map_or(String::from(NONE), |r| {
                printable(r, false).replace(' ', "_")
            });
        let uid = Some(s.uids[i].as_str())
            .filter(|u| !u.is_empty() && !u.contains(char::is_whitespace))
            .unwrap_or(NONE);
        let line = format!(
            "{PREFIX} {uid} {:04}-{:02}-{:02}T{:02}:{:02} {travel} {source} {room} {}",
            t.year,
            t.month,
            t.day,
            t.hour,
            t.minute,
            printable(&e.title, false)
        );
        out.push(String::from(truncate_utf8(&line, LINE_MAX)));
    }
    Ok(out)
}

/// \brief The lines from `offset` that fit `budget` bytes plus the closing `CG MORE <next>` or `CG END <total>`.
///        A page holds at least one line; a line that alone exceeds the room is cut to it.
pub fn list_page(lines: &[String], offset: usize, budget: usize) -> Vec<String> {
    let room = budget.saturating_sub(CLOSING_RESERVE);
    let mut used = 0;
    let mut next = offset.min(lines.len());
    let mut out = Vec::new();
    while let Some(l) = lines.get(next) {
        if used + l.len() + 1 > room {
            if out.is_empty() {
                out.push(String::from(truncate_utf8(l, room.saturating_sub(1))));
                next += 1;
            }
            break;
        }
        used += l.len() + 1;
        out.push(l.clone());
        next += 1;
    }
    out.push(if next < lines.len() {
        format!("{PREFIX} MORE {next}")
    } else {
        format!("{PREFIX} END {}", lines.len())
    });
    out
}

/// \brief Apply `Fav` or `Unfav` to the favorite set; idempotent, other commands change nothing.
pub fn apply_favs(cmd: AgentCmd, model: &mut Model) -> Result<(), String> {
    let (uid, want) = match cmd {
        AgentCmd::Fav(uid) => (uid, true),
        AgentCmd::Unfav(uid) => (uid, false),
        _ => return Ok(()),
    };
    let key = event_key(&uid, "", 0);
    if model.favs.contains(key) != want && model.favs.toggle(key) != want {
        return Err(String::from(ERR_FAV_FULL));
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
mod host {
    use super::*;
    use crate::cache;
    use crate::consts::{NVS_ALARMS, NVS_FAVS};
    use crate::i18n::{SdkTr, Tr};
    use crate::mine::alarms::{self, AlarmBook, AlarmError};
    use crate::mine::alarms_host::{clear, set};
    use crate::mine::favs::{self, FavSet};
    use crate::prefs;
    use cdc_badge_plugin::{cmd, nvs, Error};
    use core::result::Result;

    const ERR_LOAD: &str = "load failed";
    const REPLY_OK: &str = "CG OK";
    const ERR_UNKNOWN_EVENT: &str = "unknown event";
    const ERR_NO_SCHEDULE: &str = "no schedule";

    fn alarm_err(e: AlarmError) -> String {
        String::from(match e {
            AlarmError::ClockUnset => "clock unset",
            AlarmError::Full => "alarm list full",
            AlarmError::TooLate => "too late",
            AlarmError::Save => "save failed",
            AlarmError::Host(_) => "alarm failed",
        })
    }

    fn read_blob(key: &str, max: usize) -> Result<Vec<u8>, &'static str> {
        prefs::read_blob(key, max).map_err(|_| ERR_LOAD)
    }

    /// \brief Stored blob `key` parsed by `parse`; an unreadable or malformed blob is a load error.
    fn load_blob<T>(
        key: &str,
        max: usize,
        parse: impl FnOnce(&[u8]) -> Option<T>,
    ) -> Result<T, &'static str> {
        parse(&read_blob(key, max)?).ok_or(ERR_LOAD)
    }

    fn save(key: &str, blob: &[u8]) -> Result<(), String> {
        nvs::set_blob(key, blob).map_err(|_| String::from("save failed"))
    }

    /// \brief Run `cmd` on `model` and persist what it changed; returns the reply lines.
    pub fn execute(
        command: AgentCmd,
        model: &mut Model,
        tr: &dyn Tr,
        offset_s: i32,
    ) -> Result<Vec<String>, String> {
        match command {
            AgentCmd::List(offset) => {
                return Ok(list_page(
                    &list_lines(model, offset_s)?,
                    offset,
                    cmd::REPLY_MAX,
                ));
            }
            AgentCmd::Fav(_) | AgentCmd::Unfav(_) => {
                apply_favs(command, model)?;
                save(NVS_FAVS, &model.favs.to_blob())?;
            }
            AgentCmd::Unalarm(uid) => {
                let mut book = core::mem::take(&mut model.alarms);
                let r = clear(&mut book, event_key(&uid, "", 0)).map_err(alarm_err);
                model.alarms = book;
                r?;
                save(NVS_ALARMS, &model.alarms.to_blob())?;
            }
            AgentCmd::Alarm(uid, travel) => {
                let mut book = core::mem::take(&mut model.alarms);
                let r = model
                    .schedule()
                    .ok_or(String::from(ERR_NO_SCHEDULE))
                    .and_then(|s| {
                        let i = find_event(s, &uid).ok_or(String::from(ERR_UNKNOWN_EVENT))?;
                        set(&mut book, s, i, travel, tr, offset_s).map_err(alarm_err)
                    });
                model.alarms = book;
                r?;
                save(NVS_ALARMS, &model.alarms.to_blob())?;
                if model.favs.insert(event_key(&uid, "", 0)) {
                    save(NVS_FAVS, &model.favs.to_blob())?;
                }
            }
        }
        Ok(alloc::vec![String::from(REPLY_OK)])
    }

    /// \brief Parse `command`, load what it needs, execute it; for `plugin_on_cmd`.
    pub fn run(command: &str, offset_s: i32) -> Result<Vec<String>, String> {
        let c = parse(command).map_err(|e| {
            String::from(match e {
                AgentError::Unknown => "unknown command",
                AgentError::Args => "bad arguments",
                AgentError::TravelRange => "travel out of range",
            })
        })?;
        let mut model = Model::default();
        if matches!(
            c,
            AgentCmd::List(_) | AgentCmd::Fav(_) | AgentCmd::Unfav(_) | AgentCmd::Alarm(..)
        ) {
            model.favs = load_blob(NVS_FAVS, favs::BLOB_MAX, FavSet::from_blob)?;
        }
        if matches!(
            c,
            AgentCmd::List(_) | AgentCmd::Alarm(..) | AgentCmd::Unalarm(_)
        ) {
            model.alarms = load_blob(NVS_ALARMS, alarms::BLOB_MAX, AlarmBook::from_blob)?;
        }
        if matches!(c, AgentCmd::List(_) | AgentCmd::Alarm(..)) {
            if let Some(s) = cache::load_schedule() {
                model.set_schedule(s);
            }
        }
        execute(c, &mut model, &SdkTr, offset_s)
    }

    /// \brief Send the reply lines; an `Err` reason goes out as the last line and the result is the failure code.
    pub fn send(result: Result<Vec<String>, String>) -> Result<(), Error> {
        match result {
            Ok(lines) => lines.iter().try_for_each(|l| cmd::reply_line(l)),
            Err(reason) => {
                cmd::reply_line(&format!("{PREFIX} ERR {reason}"))?;
                Err(Error::InvalidArg)
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use host::{execute, run, send};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::civil::local_to_utc;
    use crate::core::hash::{fnv1a64, FNV_SEED};
    use crate::mine::alarms::AlarmEntry;
    use crate::model::Model;
    use crate::schedule::ical::IcalEvent;
    use crate::schedule::model::{ScheduleBuilder, F_HUB_FAV, F_PERSONAL};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const OFF: i32 = 3600;
    const UID_A: &str = "67fc59ed-a487-5e7c-97bf-1a508a460e10";

    fn ev(uid: &str, title: &str, room: &str, day: u8, hour: u8) -> IcalEvent {
        let start = local_to_utc(2026, 12, day, hour, 0, OFF);
        IcalEvent {
            uid: String::from(uid),
            summary: String::from(title),
            start,
            end: start + 1800,
            location: String::from(room),
            categories: vec![],
            description: String::new(),
        }
    }

    fn key(uid: &str) -> u64 {
        fnv1a64(FNV_SEED, uid.as_bytes())
    }

    fn model_fixture() -> Model {
        let mut b = ScheduleBuilder::new(2026);
        b.add(ev("late", "Late", "Fork", 29, 12), F_PERSONAL);
        b.add(ev(UID_A, "Talk A", "Fork", 28, 14), 0);
        b.add(ev("hub", "Hub talk", "Hall X", 28, 16), F_HUB_FAV);
        b.add(ev("alarmonly", "Alarm only", "", 28, 18), 0);
        b.add(ev("plain", "Plain", "Fork", 28, 20), 0);
        let (s, _) = b.finish(0);
        let mut m = Model::default();
        m.set_schedule(s);
        m.favs.toggle(key(UID_A));
        m.alarms.upsert(AlarmEntry {
            key: key(UID_A),
            travel_min: 10,
            id: 1,
            ring: 0,
        });
        m.alarms.upsert(AlarmEntry {
            key: key("alarmonly"),
            travel_min: 5,
            id: 2,
            ring: 0,
        });
        m
    }

    #[test]
    fn parse_ok() {
        assert_eq!(
            parse(&alloc::format!("fav {UID_A}")),
            Ok(AgentCmd::Fav(UID_A.into()))
        );
        assert_eq!(parse("alarm abc 15"), Ok(AgentCmd::Alarm("abc".into(), 15)));
        assert_eq!(parse("list"), Ok(AgentCmd::List(0)));
        assert_eq!(parse("list 7"), Ok(AgentCmd::List(7)));
        assert_eq!(parse("unalarm abc"), Ok(AgentCmd::Unalarm("abc".into())));
    }

    #[test]
    fn parse_errors() {
        assert_eq!(parse("dance"), Err(AgentError::Unknown));
        assert_eq!(parse(""), Err(AgentError::Unknown));
        assert_eq!(parse("fav"), Err(AgentError::Args));
        assert_eq!(parse("fav a b"), Err(AgentError::Args));
        assert_eq!(parse("list x"), Err(AgentError::Args));
        assert_eq!(parse("alarm abc"), Err(AgentError::Args));
        assert_eq!(parse("alarm abc x"), Err(AgentError::Args));
        assert_eq!(parse("alarm abc 999"), Err(AgentError::TravelRange));
        assert_eq!(parse("alarm abc 121"), Err(AgentError::TravelRange));
        assert_eq!(
            parse("alarm abc 120"),
            Ok(AgentCmd::Alarm("abc".into(), 120))
        );
    }

    #[test]
    fn foreign_uid_accepted() {
        assert_eq!(
            parse("unfav shift-4711@engel.example"),
            Ok(AgentCmd::Unfav("shift-4711@engel.example".into()))
        );
    }

    #[test]
    fn list_paging() {
        let lines: Vec<String> = (0..60).map(|i| alloc::format!("CG {:0>150}", i)).collect();
        let p = list_page(&lines, 0, 4096);
        assert!(p.iter().map(|l| l.len() + 1).sum::<usize>() <= 4096);
        assert!(p.last().unwrap().starts_with("CG MORE "));
        let next: usize = p.last().unwrap()[8..].parse().unwrap();
        assert_eq!(p[0], lines[0]);
        let q = list_page(&lines, next, 4096);
        assert_eq!(q[0], lines[next]);
        let mut at = next;
        loop {
            let q = list_page(&lines, at, 4096);
            let last = q.last().unwrap();
            if let Some(n) = last.strip_prefix("CG MORE ") {
                at = n.parse().unwrap();
            } else {
                assert_eq!(last, "CG END 60");
                break;
            }
        }
        assert_eq!(list_page(&lines, 99, 4096), vec![String::from("CG END 60")]);
        assert_eq!(list_page(&[], 0, 4096), vec![String::from("CG END 0")]);
    }

    #[test]
    fn list_page_always_advances() {
        let lines: Vec<String> = (0..5).map(|i| alloc::format!("CG {:0>150}", i)).collect();
        let budget = CLOSING_RESERVE + 20;
        let mut at = 0;
        let mut pages = 0;
        loop {
            let p = list_page(&lines, at, budget);
            assert_eq!(p.len(), 2, "{p:?}");
            assert!(!p[0].is_empty() && p[0].len() < budget - CLOSING_RESERVE);
            assert!(lines[at].starts_with(&p[0]));
            pages += 1;
            match p[1].strip_prefix("CG MORE ") {
                Some(n) => {
                    let next: usize = n.parse().unwrap();
                    assert_eq!(next, at + 1);
                    at = next;
                }
                None => {
                    assert_eq!(p[1], "CG END 5");
                    break;
                }
            }
        }
        assert_eq!(pages, 5);
    }

    #[test]
    fn list_page_cuts_at_a_char_boundary() {
        let lines = vec![String::from("CG äääääääääää")];
        let p = list_page(&lines, 0, CLOSING_RESERVE + 6);
        assert_eq!(p[0], "CG ä");
    }

    #[test]
    fn list_page_fills_the_room_exactly() {
        let lines: Vec<String> = (0..6).map(|i| alloc::format!("CG {:0>17}", i)).collect();
        let each = lines[0].len() + 1;
        let p = list_page(&lines, 0, 3 * each + CLOSING_RESERVE);
        assert_eq!(p.len(), 4);
        assert_eq!(p[3], "CG MORE 3");
        let p = list_page(&lines, 0, 3 * each + CLOSING_RESERVE - 1);
        assert_eq!(p.len(), 3);
        assert_eq!(p[2], "CG MORE 2");
        let p = list_page(&lines, 3, 3 * each + CLOSING_RESERVE);
        assert_eq!(p.len(), 4);
        assert_eq!(p[3], "CG END 6");
    }

    #[test]
    fn list_line_stays_one_line() {
        let mut b = ScheduleBuilder::new(2026);
        b.add(
            ev("x", "Two\nlines\r\tof title", "Hall\nX", 28, 14),
            F_PERSONAL,
        );
        let mut m = Model::default();
        m.set_schedule(b.finish(0).0);
        let l = list_lines(&m, OFF).unwrap();
        assert_eq!(
            l[0],
            "CG x 2026-12-28T14:00 - personal Hall_X Two lines  of title"
        );
        assert!(!l[0].contains(['\n', '\r', '\t']));
    }

    #[test]
    fn uid_with_whitespace_is_listed_as_dash() {
        let mut b = ScheduleBuilder::new(2026);
        b.add(ev("a b", "Spaced", "Fork", 28, 14), F_PERSONAL);
        b.add(ev("a\tb", "Tabbed", "Fork", 28, 15), F_PERSONAL);
        let mut m = Model::default();
        m.set_schedule(b.finish(0).0);
        let l = list_lines(&m, OFF).unwrap();
        assert_eq!(l[0], "CG - 2026-12-28T14:00 - personal Fork Spaced");
        assert_eq!(l[1], "CG - 2026-12-28T15:00 - personal Fork Tabbed");
    }

    #[test]
    fn list_format() {
        let m = model_fixture();
        let l = list_lines(&m, OFF).unwrap();
        assert_eq!(l.len(), 4);
        assert_eq!(
            l[0],
            alloc::format!("CG {UID_A} 2026-12-28T14:00 10 fav Fork Talk A")
        );
        assert_eq!(l[1], "CG hub 2026-12-28T16:00 - hub Hall_X Hub talk");
        assert_eq!(l[2], "CG alarmonly 2026-12-28T18:00 5 - - Alarm only");
        assert_eq!(l[3], "CG late 2026-12-29T12:00 - personal Fork Late");
        assert!(l.iter().all(|x| x.len() <= 200));
    }

    #[test]
    fn list_line_cut_to_200() {
        let mut b = ScheduleBuilder::new(2026);
        let title = "ä".repeat(60);
        let room = "ä".repeat(32);
        b.add(ev("x", &title, &room, 28, 14), F_PERSONAL);
        let mut m = Model::default();
        m.set_schedule(b.finish(0).0);
        let l = list_lines(&m, OFF).unwrap();
        assert!(l[0].len() <= 200 && l[0].len() > 190);
    }

    #[test]
    fn list_without_uids_fails() {
        let mut m = model_fixture();
        let mut s = m.schedule().unwrap().clone();
        s.uids.clear();
        m.set_schedule(s);
        assert_eq!(list_lines(&m, OFF), Err(String::from("no uids")));
    }

    #[test]
    fn empty_uid_listed_as_dash_and_unresolvable() {
        let mut b = ScheduleBuilder::new(2026);
        b.add(ev("", "No uid", "Fork", 28, 14), F_PERSONAL);
        let mut m = Model::default();
        m.set_schedule(b.finish(0).0);
        let l = list_lines(&m, OFF).unwrap();
        assert_eq!(l[0], "CG - 2026-12-28T14:00 - personal Fork No uid");
        assert_eq!(find_event(m.schedule().unwrap(), "-"), None);
        assert_eq!(parse("fav -"), Err(AgentError::Args));
        assert_eq!(parse("alarm - 5"), Err(AgentError::Args));
        assert_eq!(parse("unfav -"), Err(AgentError::Args));
    }

    #[test]
    fn uid_matches_schedule_key() {
        let m = model_fixture();
        let s = m.schedule().unwrap();
        let i = find_event(s, UID_A).unwrap();
        assert_eq!(s.events[i].title, "Talk A");
        assert_eq!(s.events[i].key, key(UID_A));
        assert_eq!(find_event(s, "nope"), None);
    }

    #[test]
    fn fav_unfav_pure() {
        let mut m = model_fixture();
        apply_favs(AgentCmd::Fav("shift-1".into()), &mut m).unwrap();
        assert!(m.favs.contains(key("shift-1")));
        apply_favs(AgentCmd::Fav("shift-1".into()), &mut m).unwrap();
        assert!(m.favs.contains(key("shift-1")));
        apply_favs(AgentCmd::Unfav("shift-1".into()), &mut m).unwrap();
        assert!(!m.favs.contains(key("shift-1")));
        apply_favs(AgentCmd::Unfav("shift-1".into()), &mut m).unwrap();
    }
}
