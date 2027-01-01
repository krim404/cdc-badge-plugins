//! \file
//! \brief Reminder lead presets and the alarm schedule of upcoming events.
//!
//! The plugin reminders are firmware one-shot alarms (`alarm` capability):
//! they ring whether the plugin is loaded or not, the frontlight blinks and
//! an alarm view shows the time with the event title.

use alloc::vec::Vec;

use crate::ics::Event;

/// Lead times in seconds: off, one day, one week, 30 days.
pub const LEADS: [u32; 4] = [0, 86_400, 604_800, 2_592_000];
/// i18n keys of the lead presets, parallel to [`LEADS`].
pub const LEAD_KEYS: [&str; 4] = ["lead_off", "lead_1d", "lead_7d", "lead_30d"];
/// Most alarms scheduled at once (the firmware pool of 64 is shared with the
/// user's alarms).
pub const MAX_ALARMS: usize = 8;
/// Delay of a reminder whose lead time already passed but whose event has not
/// started yet (the alarm must be after now).
pub const SOON_SECS: i64 = 60;

/// \brief Clamps a persisted lead into `0` or `1 day..=30 days`.
pub fn clamp_lead(secs: u32) -> u32 {
    if secs == 0 {
        0
    } else {
        secs.clamp(LEADS[1], LEADS[3])
    }
}

/// \brief Returns the preset slot for an exact lead value.
pub fn lead_index(secs: u32) -> Option<usize> {
    LEADS.iter().position(|&l| l == secs)
}

/// \brief Alarm times for the upcoming events, soonest first.
///
/// The event is all-day and starts at local midnight of `start_day`;
/// `offset_secs` is the badge's local timezone offset (east of UTC positive).
/// The alarm rings `lead_secs` before that. Events that already started are
/// skipped; if the lead time has passed but the event has not started yet,
/// the alarm rings [`SOON_SECS`] from `now`. `lead_secs == 0` (off) and
/// `max == 0` schedule nothing.
pub fn plan_alarms<'a>(
    events: &'a [Event],
    now: i64,
    offset_secs: i32,
    lead_secs: u32,
    max: usize,
) -> Vec<(i64, &'a Event)> {
    let mut plan: Vec<(i64, &'a Event)> = Vec::new();
    if lead_secs == 0 || max == 0 {
        return plan;
    }
    let mut sorted: Vec<&'a Event> = events.iter().collect();
    sorted.sort_by(|a, b| {
        (a.start_day, a.end_day, &a.summary).cmp(&(b.start_day, b.end_day, &b.summary))
    });
    for event in sorted {
        let start_midnight = event.start_day * 86_400 - offset_secs as i64;
        if start_midnight <= now {
            // Already running or ended.
            continue;
        }
        let ring = start_midnight - lead_secs as i64;
        let ring = if ring <= now { now + SOON_SECS } else { ring };
        plan.push((ring, event));
        if plan.len() >= max {
            break;
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ics::Event;

    fn ev(start_day: i64, end_day: i64, summary: &str) -> Event {
        Event {
            start_day,
            end_day,
            summary: alloc::string::String::from(summary),
            location: alloc::string::String::new(),
            url: alloc::string::String::new(),
        }
    }

    const DAY: i64 = 86_400;

    #[test]
    fn clamp_and_index() {
        assert_eq!(clamp_lead(0), 0);
        assert_eq!(clamp_lead(1), LEADS[1]);
        assert_eq!(clamp_lead(LEADS[1]), LEADS[1]);
        assert_eq!(clamp_lead(LEADS[1] + 5), LEADS[1] + 5);
        assert_eq!(clamp_lead(LEADS[3]), LEADS[3]);
        assert_eq!(clamp_lead(u32::MAX), LEADS[3]);
        assert_eq!(lead_index(0), Some(0));
        assert_eq!(lead_index(LEADS[1]), Some(1));
        assert_eq!(lead_index(LEADS[2]), Some(2));
        assert_eq!(lead_index(LEADS[3]), Some(3));
        assert_eq!(lead_index(123), None);
    }

    #[test]
    fn off_schedules_nothing() {
        let events = [ev(100, 101, "A")];
        assert!(plan_alarms(&events, 0, 3600, 0, MAX_ALARMS).is_empty());
        assert!(plan_alarms(&events, 0, 3600, LEADS[1], 0).is_empty());
    }

    #[test]
    fn alarm_is_lead_before_local_midnight() {
        let events = [ev(100, 102, "CLT")];
        let now = 0;
        // Badge at UTC+1: local midnight is start_day * DAY - 3600.
        let start_local = 100 * DAY - 3600;
        for lead in [LEADS[1], LEADS[2], LEADS[3]] {
            let plan = plan_alarms(&events, now, 3600, lead, MAX_ALARMS);
            assert_eq!(plan.len(), 1);
            assert_eq!(plan[0].0, start_local - lead as i64);
            assert_eq!(plan[0].1.summary, "CLT");
        }
        // UTC offset shifts the ring time the other way.
        let plan = plan_alarms(&events, now, -18_000, LEADS[1], MAX_ALARMS);
        assert_eq!(plan[0].0, 100 * DAY + 18_000 - LEADS[1] as i64);
    }

    #[test]
    fn lead_already_passed_rings_soon_but_running_event_is_skipped() {
        let events = [ev(100, 101, "A"), ev(101, 102, "B")];
        let start = 100 * DAY; // offset 0
        let now = start - 10; // inside the 1-day lead window of A, A not started
        let plan = plan_alarms(&events, now, 0, LEADS[1], MAX_ALARMS);
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].0, now + SOON_SECS);
        assert_eq!(plan[0].1.summary, "A");
        assert_eq!(plan[1].0, 101 * DAY - LEADS[1] as i64);
        // Once A started it is skipped.
        let plan = plan_alarms(&events, start, 0, LEADS[1], MAX_ALARMS);
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].1.summary, "B");
    }

    #[test]
    fn max_caps_and_order_is_soonest_first() {
        let events = [ev(30, 31, "C"), ev(10, 11, "A"), ev(20, 21, "B")];
        let plan = plan_alarms(&events, 0, 0, LEADS[1], 2);
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].1.summary, "A");
        assert_eq!(plan[1].1.summary, "B");
        let all = plan_alarms(&events, 0, 0, LEADS[1], MAX_ALARMS);
        assert_eq!(
            all.iter()
                .map(|(_, e)| e.summary.as_str())
                .collect::<Vec<_>>(),
            ["A", "B", "C"]
        );
    }
}
