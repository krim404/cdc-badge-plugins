//! \file
//! \brief Loaded plugin state and the read helpers the screens use.

use alloc::vec::Vec;

use crate::core::congress::Congress;
use crate::friends::book::FriendBook;
use crate::info::InfoCache;
use crate::mine::alarms::AlarmBook;
use crate::mine::favs::FavSet;
use crate::schedule::model::Schedule;
use crate::schedule::query::{self, Day};
use crate::schedule::store;
use crate::sync::SyncError;

/// \brief Timeline window start, end and the spans of the "My day" events.
pub type Timeline = (i64, i64, Vec<(i64, i64)>);

/// \brief Sync progress shown on the info screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Status {
    pub schedule_at: Option<i64>,
    pub last_error: Option<SyncError>,
    pub syncing: bool,
    /// Response body kilobytes the running sync received, as last drawn.
    pub received_kb: usize,
}

/// \brief Everything loaded from the cache plus the user's lists; filled by the app layer.
#[derive(Debug, Clone, Default)]
pub struct Model {
    schedule: Option<Schedule>,
    pub favs: FavSet,
    pub alarms: AlarmBook,
    pub friends: FriendBook,
    pub info: Option<InfoCache>,
    /// Fetch time of `info`.
    pub info_at: Option<i64>,
    pub official_only: bool,
    /// Loaded description bucket: number and bytes.
    pub bucket: Option<(u8, Vec<u8>)>,
    pub status: Status,
    stages: Vec<u8>,
}

impl Model {
    /// \brief Install a schedule and refresh the cached stage list.
    pub fn set_schedule(&mut self, s: Schedule) {
        self.stages = query::stages(&s);
        self.schedule = Some(s);
    }

    /// \brief Drop the schedule and the cached stage list.
    pub fn clear_schedule(&mut self) {
        self.stages.clear();
        self.schedule = None;
    }

    pub fn schedule(&self) -> Option<&Schedule> {
        self.schedule.as_ref()
    }

    /// \brief Stage rooms of the schedule in display order.
    pub fn stages(&self) -> &[u8] {
        &self.stages
    }

    pub fn mine(&self, i: usize) -> bool {
        self.schedule
            .as_ref()
            .is_some_and(|s| i < s.events.len() && query::is_mine(s, &self.favs, i))
    }

    pub fn alarm(&self, i: usize) -> bool {
        self.schedule
            .as_ref()
            .and_then(|s| s.events.get(i))
            .is_some_and(|e| self.alarms.get(e.key).is_some())
    }

    /// \brief Number of friends who favorited event `i`.
    pub fn friends(&self, i: usize) -> u8 {
        self.schedule
            .as_ref()
            .and_then(|s| s.events.get(i))
            .map_or(0, |e| self.friends.count_for(e.key))
    }

    /// \brief Description of event `i`; empty without a description or loaded bucket.
    pub fn desc(&self, i: usize) -> &str {
        let Some(e) = self.schedule.as_ref().and_then(|s| s.events.get(i)) else {
            return "";
        };
        match &self.bucket {
            Some((n, bytes)) if e.desc.len > 0 && *n == e.desc.bucket => {
                store::desc(bytes, &e.desc)
            }
            _ => "",
        }
    }

    /// \brief Timeline window of `day` and the spans of its "My day" events.
    pub fn timeline(&self, day: &Day, offset_s: i32) -> Option<Timeline> {
        let s = self.schedule.as_ref()?;
        let (w0, w1) = query::window_with(s, &self.stages, day, offset_s)?;
        let spans = query::my_day(s, (&self.favs, &self.alarms), day, offset_s)
            .into_iter()
            .map(|i| (s.events[i].start, s.events[i].end))
            .collect();
        Some((w0, w1, spans))
    }

    /// \brief Congress span: official events' extent, else the default span of `year`.
    pub fn span(&self, offset_s: i32, year: i32) -> (i64, i64) {
        self.schedule
            .as_ref()
            .and_then(|s| query::span(s, offset_s))
            .unwrap_or_else(|| Congress { year }.default_span(offset_s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::civil::local_to_utc;
    use crate::friends::book::Friend;
    use crate::mine::alarms::AlarmEntry;
    use crate::schedule::ical::IcalEvent;
    use crate::schedule::model::ScheduleBuilder;
    use alloc::string::String;
    use alloc::vec;

    const OFF: i32 = 3600;
    const YEAR: i32 = 2026;
    const DESC: &str = "About A";

    fn t(d: u8, h: u8) -> i64 {
        local_to_utc(YEAR, 12, d, h, 0, OFF)
    }

    fn ev(uid: &str, title: &str, room: &str, start: i64, desc: &str) -> IcalEvent {
        IcalEvent {
            uid: String::from(uid),
            summary: String::from(title),
            start,
            end: start + 1800,
            location: String::from(room),
            categories: vec![String::from("Official")],
            description: String::from(desc),
        }
    }

    fn d28() -> Day {
        Day {
            year: YEAR,
            month: 12,
            day: 28,
        }
    }

    fn model_fixture() -> Model {
        let mut b = ScheduleBuilder::new(YEAR);
        for n in 0..10u8 {
            b.add(
                ev(&alloc::format!("f{n}"), "Filler", "Fork", t(27, 10 + n), ""),
                0,
            );
        }
        b.add(ev("a", "Talk A", "Fork", t(28, 14), DESC), 0);
        b.add(ev("b", "Talk B", "Fork", t(28, 16), ""), 0);
        b.add(ev("c", "Talk C", "Fork", t(29, 12), ""), 0);
        let (s, buckets) = b.finish(0);
        let mut m = Model::default();
        let key = |m: &Model, title: &str| {
            m.schedule()
                .unwrap()
                .events
                .iter()
                .find(|e| e.title == title)
                .unwrap()
                .key
        };
        m.set_schedule(s);
        let (a, c) = (key(&m, "Talk A"), key(&m, "Talk C"));
        m.favs.toggle(a);
        m.favs.toggle(c);
        m.alarms.upsert(AlarmEntry {
            key: a,
            travel_min: 10,
            id: 1,
            ring: 0,
        });
        m.friends
            .upsert(Friend {
                nick: String::from("x"),
                received_at: 0,
                keys: vec![a],
            })
            .unwrap();
        m.friends
            .upsert(Friend {
                nick: String::from("y"),
                received_at: 0,
                keys: vec![a],
            })
            .unwrap();
        m.bucket = Some((0, buckets[0].clone()));
        m
    }

    fn idx(m: &Model, title: &str) -> usize {
        m.schedule()
            .unwrap()
            .events
            .iter()
            .position(|e| e.title == title)
            .unwrap()
    }

    #[test]
    fn helpers() {
        let m = model_fixture();
        let a = idx(&m, "Talk A");
        assert!(m.mine(a));
        assert!(m.alarm(a));
        assert_eq!(m.friends(a), 2);
        let b = idx(&m, "Talk B");
        assert!(!m.mine(b) && !m.alarm(b));
        assert_eq!(m.friends(b), 0);
    }

    #[test]
    fn alarm_favorite_outlives_the_alarm_and_alarm_only_stays_in_plan() {
        let mut m = model_fixture();
        let b = idx(&m, "Talk B");
        let key = m.schedule().unwrap().events[b].key;
        let in_plan = |m: &Model| m.timeline(&d28(), OFF).unwrap().2.len();
        assert_eq!(in_plan(&m), 1);
        m.alarms.upsert(AlarmEntry {
            key,
            travel_min: 10,
            id: 2,
            ring: 0,
        });
        assert!(!m.mine(b) && m.alarm(b));
        assert_eq!(in_plan(&m), 2);
        assert!(m.favs.insert(key));
        m.alarms.remove(key);
        assert!(m.mine(b) && !m.alarm(b));
        assert_eq!(in_plan(&m), 2);
        m.favs.toggle(key);
        assert_eq!(in_plan(&m), 1);
    }

    #[test]
    fn out_of_range_is_empty() {
        let m = model_fixture();
        assert!(!m.mine(999) && !m.alarm(999));
        assert_eq!(m.friends(999), 0);
        assert_eq!(m.desc(999), "");
        assert!(Model::default().timeline(&d28(), OFF).is_none());
    }

    #[test]
    fn desc_needs_matching_bucket() {
        let mut m = model_fixture();
        let a = idx(&m, "Talk A");
        assert_eq!(m.desc(a), DESC);
        assert_eq!(m.desc(idx(&m, "Talk B")), "");
        m.bucket = Some((1, m.bucket.take().unwrap().1));
        assert_eq!(m.desc(a), "");
        m.bucket = None;
        assert_eq!(m.desc(a), "");
    }

    #[test]
    fn timeline_only_mine() {
        let m = model_fixture();
        let (w0, w1, spans) = m.timeline(&d28(), OFF).unwrap();
        assert!(w0 < w1);
        assert_eq!(spans, vec![(t(28, 14), t(28, 14) + 1800)]);
    }

    #[test]
    fn replacing_and_clearing_schedule_refreshes_stages() {
        let mut m = model_fixture();
        assert_eq!(m.stages().len(), 1);
        assert!(m.timeline(&d28(), OFF).is_some());
        m.set_schedule(Schedule::default());
        assert!(m.stages().is_empty());
        assert!(m.timeline(&d28(), OFF).is_none());
        let mut m = model_fixture();
        m.clear_schedule();
        assert!(m.schedule().is_none());
        assert!(m.stages().is_empty());
        assert!(m.timeline(&d28(), OFF).is_none());
    }

    #[test]
    fn span_falls_back_to_default() {
        let m = model_fixture();
        assert_eq!(m.span(OFF, YEAR), (t(27, 10), t(29, 12) + 1800));
        assert_eq!(
            Model::default().span(OFF, YEAR),
            Congress { year: YEAR }.default_span(OFF)
        );
    }
}
