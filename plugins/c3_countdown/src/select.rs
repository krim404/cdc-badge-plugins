//! \file
//! \brief Event filtering, selection and canonical sorting for the
//!        countdown: ended events are dropped, the running set wins over
//!        the next start date, and `capacity` limits the shown entries.

use alloc::vec::Vec;
use core::cmp::Ordering;

use crate::ics::Event;

/// \brief Selection result: indices into the input slice plus the count of
///        selected events that did not fit the display capacity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    /// Indices into the original `events` slice, in canonical order.
    pub shown: Vec<usize>,
    /// Number of selected events that did not fit, for the `+M more` line.
    pub more: usize,
}

/// \brief Canonical event order: `(start_day, end_day, summary, location,
///        url)`.
fn cmp_event(a: &Event, b: &Event) -> Ordering {
    (a.start_day, a.end_day, &a.summary, &a.location, &a.url).cmp(&(
        b.start_day,
        b.end_day,
        &b.summary,
        &b.location,
        &b.url,
    ))
}

/// \brief Returns a copy of `events` sorted in canonical order.
pub fn canonical_order(events: &[Event]) -> Vec<Event> {
    let mut out = events.to_vec();
    out.sort_by(cmp_event);
    out
}

/// \brief Drops ended events (`end_day <= today`) and returns the rest in
///        canonical order.
pub fn active_future(events: &[Event], today: i64) -> Vec<Event> {
    let mut out: Vec<Event> = events
        .iter()
        .filter(|e| e.end_day > today)
        .cloned()
        .collect();
    out.sort_by(cmp_event);
    out
}

/// \brief Whether an event is running on `today`: `start_day <= today <
///        end_day`.
fn is_running(e: &Event, today: i64) -> bool {
    e.start_day <= today && today < e.end_day
}

/// \brief Selects the events to show on `today` and fits them into
///        `capacity` entries.
///
/// Only active/future events (`end_day > today`) are considered. If any of
/// them is running, the selected group is all running events; otherwise the
/// selected group is all events starting on the earliest start date strictly
/// after `today`. The group is returned in canonical order as indices into
/// `events`; `more` counts the selected entries beyond `capacity`.
pub fn select(events: &[Event], today: i64, capacity: usize) -> Selected {
    let mut indexed: Vec<(usize, &Event)> = events
        .iter()
        .enumerate()
        .filter(|(_, e)| e.end_day > today)
        .collect();

    if indexed.iter().any(|(_, e)| is_running(e, today)) {
        indexed.retain(|(_, e)| is_running(e, today));
    } else {
        let next_start = indexed.iter().map(|(_, e)| e.start_day).min();
        if let Some(next_start) = next_start {
            indexed.retain(|(_, e)| e.start_day == next_start);
        }
    }

    indexed.sort_by(|(ia, a), (ib, b)| cmp_event(a, b).then_with(|| ia.cmp(ib)));

    let total = indexed.len();
    let shown: Vec<usize> = indexed
        .into_iter()
        .take(capacity)
        .map(|(index, _)| index)
        .collect();

    Selected {
        more: total.saturating_sub(shown.len()),
        shown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;
    use alloc::string::ToString;
    use alloc::vec;

    /// \brief Builds an event with empty location and url.
    fn ev(start_day: i64, end_day: i64, summary: &str) -> Event {
        Event {
            start_day,
            end_day,
            summary: summary.to_string(),
            location: String::new(),
            url: String::new(),
        }
    }

    #[test]
    fn empty_input_selects_nothing() {
        let got = select(&[], 100, 3);
        assert_eq!(
            got,
            Selected {
                shown: vec![],
                more: 0
            }
        );
        assert!(active_future(&[], 100).is_empty());
        assert!(canonical_order(&[]).is_empty());
    }

    #[test]
    fn ended_boundary_end_day_equal_today_is_dropped() {
        let e = ev(90, 100, "ended exactly today");
        assert!(active_future(core::slice::from_ref(&e), 100).is_empty());
        let got = select(&[e], 100, 3);
        assert!(got.shown.is_empty());
        assert_eq!(got.more, 0);
    }

    #[test]
    fn ended_event_before_today_is_dropped() {
        let e = ev(98, 99, "past");
        assert!(active_future(core::slice::from_ref(&e), 100).is_empty());
        let got = select(&[e], 100, 3);
        assert!(got.shown.is_empty());
        assert_eq!(got.more, 0);
    }

    #[test]
    fn multi_day_event_ending_today_is_dropped() {
        let e = ev(95, 100, "multi-day ended today");
        let got = select(&[e], 100, 3);
        assert!(got.shown.is_empty());
        assert_eq!(got.more, 0);
    }

    #[test]
    fn one_day_event_starting_today_is_running() {
        let e = ev(100, 101, "one day today");
        let got = select(&[e], 100, 3);
        assert_eq!(
            got,
            Selected {
                shown: vec![0],
                more: 0
            }
        );
    }

    #[test]
    fn multi_day_event_running_today() {
        let e = ev(99, 102, "running");
        let got = select(&[e], 100, 3);
        assert_eq!(
            got,
            Selected {
                shown: vec![0],
                more: 0
            }
        );
    }

    #[test]
    fn overlapping_running_set_lists_all_running_events() {
        let events = vec![
            ev(95, 98, "ended"),
            ev(98, 105, "running A"),
            ev(100, 101, "running B"),
            ev(99, 101, "running C"),
            ev(100, 102, "running D"),
            ev(101, 103, "future after running"),
        ];
        let got = select(&events, 100, 10);
        // Indices 3, 2, 1, 4 in canonical order:
        // start 98/end 105/A, start 99/end 101/C, start 100/end 101/B,
        // start 100/end 102/D.
        assert_eq!(got.shown, vec![1, 3, 2, 4]);
        assert_eq!(got.more, 0);
    }

    #[test]
    fn simultaneous_next_start_group_lists_all() {
        let events = vec![
            ev(110, 112, "B"),
            ev(105, 106, "next 1"),
            ev(105, 107, "next 2"),
            ev(105, 106, "next 0"),
            ev(120, 121, "later"),
        ];
        let got = select(&events, 100, 10);
        // The three start_day == 105 events in canonical order:
        // (105,106,"next 0") idx 3, (105,106,"next 1") idx 1, (105,107,"next 2") idx 2.
        assert_eq!(got.shown, vec![3, 1, 2]);
        assert_eq!(got.more, 0);
    }

    #[test]
    fn nearest_start_date_wins_over_later_future_events() {
        let events = vec![
            ev(200, 201, "far future"),
            ev(150, 151, "near future"),
            ev(180, 181, "middle future"),
        ];
        let got = select(&events, 100, 3);
        assert_eq!(got.shown, vec![1]);
        assert_eq!(got.more, 0);
    }

    #[test]
    fn running_group_does_not_include_future_events() {
        let events = vec![
            ev(90, 95, "ended"),
            ev(90, 100, "ends today"),
            ev(95, 102, "running"),
        ];
        let got = select(&events, 100, 3);
        assert_eq!(got.shown, vec![2]);
        assert_eq!(got.more, 0);
    }

    #[test]
    fn capacity_overflow_reports_more() {
        let events = vec![
            ev(105, 106, "d"),
            ev(105, 106, "a"),
            ev(105, 106, "e"),
            ev(105, 106, "b"),
            ev(105, 106, "c"),
        ];
        let got = select(&events, 100, 2);
        // Canonical order: a (1), b (3), c (4), d (0), e (2).
        assert_eq!(got.shown, vec![1, 3]);
        assert_eq!(got.more, 3);

        let all = select(&events, 100, 5);
        assert_eq!(all.shown, vec![1, 3, 4, 0, 2]);
        assert_eq!(all.more, 0);
    }

    #[test]
    fn capacity_zero_shows_nothing_and_reports_all_as_more() {
        let events = vec![ev(105, 106, "a"), ev(105, 107, "b")];
        let got = select(&events, 100, 0);
        assert!(got.shown.is_empty());
        assert_eq!(got.more, 2);
    }

    #[test]
    fn shown_indices_map_back_to_original_slice() {
        let events = vec![
            ev(50, 60, "past"),
            ev(105, 106, "z"),
            ev(104, 106, "running"),
            ev(105, 107, "a"),
        ];
        let got = select(&events, 100, 10);
        assert_eq!(got.shown.len(), 1);
        for &i in &got.shown {
            assert!(i < events.len());
        }
        assert_eq!(events[got.shown[0]].summary, "running");

        let events_no_running = vec![
            ev(50, 60, "past"),
            ev(110, 111, "later"),
            ev(105, 107, "b"),
            ev(105, 106, "a"),
        ];
        let got = select(&events_no_running, 100, 10);
        let summaries: Vec<&str> = got
            .shown
            .iter()
            .map(|&i| events_no_running[i].summary.as_str())
            .collect();
        assert_eq!(summaries, vec!["a", "b"]);
    }

    #[test]
    fn canonical_order_is_deterministic_independent_of_input_order() {
        let a = Event {
            start_day: 105,
            end_day: 107,
            summary: "a".to_string(),
            location: "loc".to_string(),
            url: "u1".to_string(),
        };
        let mut b = a.clone();
        b.summary = "b".to_string();
        let mut c = a.clone();
        c.summary = "b".to_string();
        c.location = "loc2".to_string();
        let mut d = a.clone();
        d.summary = "b".to_string();
        d.location = "loc2".to_string();
        d.url = "u2".to_string();
        let mut e = a.clone();
        e.end_day = 108;
        let mut f = a.clone();
        f.start_day = 106;

        let forward = vec![
            a.clone(),
            b.clone(),
            c.clone(),
            d.clone(),
            e.clone(),
            f.clone(),
        ];
        let mut reverse = forward.clone();
        reverse.reverse();
        let shuffled = vec![
            d.clone(),
            a.clone(),
            f.clone(),
            c.clone(),
            e.clone(),
            b.clone(),
        ];

        let expected = vec![
            a.clone(),
            b.clone(),
            c.clone(),
            d.clone(),
            e.clone(),
            f.clone(),
        ];
        assert_eq!(canonical_order(&forward), expected);
        assert_eq!(canonical_order(&reverse), expected);
        assert_eq!(canonical_order(&shuffled), expected);
        assert_eq!(canonical_order(&forward), canonical_order(&shuffled));

        // select keeps the same order for the whole simultaneous group
        // (start_day 105: a..e; f starts on 106 and is not selected).
        let all_capacity = select(&forward, 100, 10);
        assert_eq!(all_capacity.shown, vec![0, 1, 2, 3, 4]);
        let rev_capacity = select(&reverse, 100, 10);
        let rev_summaries: Vec<(i64, i64, &str, &str, &str)> = rev_capacity
            .shown
            .iter()
            .map(|&i| {
                let ev = &reverse[i];
                (
                    ev.start_day,
                    ev.end_day,
                    ev.summary.as_str(),
                    ev.location.as_str(),
                    ev.url.as_str(),
                )
            })
            .collect();
        let fwd_summaries: Vec<(i64, i64, &str, &str, &str)> = all_capacity
            .shown
            .iter()
            .map(|&i| {
                let ev = &forward[i];
                (
                    ev.start_day,
                    ev.end_day,
                    ev.summary.as_str(),
                    ev.location.as_str(),
                    ev.url.as_str(),
                )
            })
            .collect();
        assert_eq!(rev_summaries, fwd_summaries);
    }

    #[test]
    fn active_future_sorts_canonically() {
        let events = vec![
            ev(105, 108, "later"),
            ev(103, 104, "earlier"),
            ev(90, 100, "ended"),
        ];
        let got = active_future(&events, 100);
        assert_eq!(got, vec![ev(103, 104, "earlier"), ev(105, 108, "later")]);
    }
}
