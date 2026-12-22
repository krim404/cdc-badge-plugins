//! \file
//! \brief Screen router: key handling, screen states, actions and the render dispatcher.

mod day;
mod detail;
mod empty;
#[cfg(any(test, feature = "preview"))]
pub mod fixture;
mod info;
pub mod layout;
mod myday;
#[cfg(test)]
mod render_tests;
mod start;

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::core::civil::{local_to_utc, to_local};
use crate::gfx::paint::Painter;
use crate::gfx::text::{truncate, width, wrap, Font};
use crate::gfx::widgets::{self, HeaderData, TimelineData, CLOCK_UNSET};
use crate::i18n::{fill, fmt_day, fmt_day_time, fmt_hhmm, Tr};
use crate::model::Model;
use crate::schedule::model::{Event, Schedule};
use crate::schedule::query::{self, Day};
use cdc_badge_plugin::describe;
use layout::*;

const KEY_PAGE_UP: u8 = 1;
const KEY_UP: u8 = 2;
const KEY_MENU: u8 = 3;
const KEY_PREV: u8 = 4;
const KEY_NEXT: u8 = 6;
const KEY_PAGE_DOWN: u8 = 7;
const KEY_DOWN: u8 = 8;
const KEY_HELP: u8 = 9;
const NOON_H: u8 = 12;
const LINES_ALL: usize = usize::MAX;
const HELP_PARAGRAPH: &str = "\n\n";

/// \brief Phone-style key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Digit(u8),
    Yes,
    No,
}

/// \brief Screen whose help text the app shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpTopic {
    Start,
    Day,
    Detail,
    MyDay,
    Info,
}

/// \brief What the app must do after a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    Redraw,
    OpenDetail(usize),
    Back,
    Exit,
    Menu,
    ToggleFav(u64),
    AlarmDialog(usize),
    /// Start a manual sync.
    Sync,
    Help(HelpTopic),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyKind {
    NoData,
    Syncing,
    NothingMine,
    NothingDay,
    NoInfo,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartState {
    pub sel: usize,
}

/// \brief Entry of the start menu; its position in `ALL` is its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartEntry {
    MyPlan,
    Schedule,
    Info,
}

impl StartEntry {
    pub const ALL: [Self; 3] = [Self::MyPlan, Self::Schedule, Self::Info];

    /// \brief The view as it opens: My plan and the schedule on today at the current time.
    pub fn open(self, cx: &Cx) -> Screen {
        match self {
            Self::MyPlan => Screen::MyDay(MyDayState {
                day: my_plan_day(cx),
            }),
            Self::Schedule => Screen::Day(schedule_open(cx)),
            Self::Info => Screen::Info(InfoState::default()),
        }
    }
}

const _: () = assert!(StartEntry::ALL.len() == START_ENTRIES as usize);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DayState {
    pub day: usize,
    pub list: Vec<usize>,
    pub sel: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MyDayState {
    pub day: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InfoState {
    pub post: usize,
    pub scroll: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DetailState {
    pub event: usize,
    pub scroll: usize,
}

/// \brief View state of the shown screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    Start(StartState),
    Day(DayState),
    MyDay(MyDayState),
    Info(InfoState),
    Detail(DetailState),
    Empty(EmptyKind),
}

/// \brief Everything a view reads; views never touch the SDK or the clock.
pub struct Cx<'a> {
    pub data: &'a Model,
    pub now: Option<i64>,
    pub offset_s: i32,
    pub battery: Option<u8>,
    pub tr: &'a dyn Tr,
}

/// \brief Day screen of congress day `day` with the initial selection at the first event ending after now.
pub fn day_state(cx: &Cx, day: usize) -> DayState {
    let Some(s) = cx.data.schedule() else {
        return DayState::default();
    };
    let days = query::days(s, cx.offset_s);
    let Some(d) = days.get(day) else {
        return DayState::default();
    };
    let list = query::day_events(s, d, cx.data.official_only, cx.offset_s);
    let sel = cx
        .now
        .and_then(|now| list.iter().position(|&i| s.events[i].end > now))
        .unwrap_or(0);
    DayState { day, list, sel }
}

/// \brief Index of today's congress day; `None` without clock or when today is no congress day.
fn today_day(cx: &Cx) -> Option<usize> {
    let now = cx.now?;
    let today = query::day_of(now, cx.offset_s);
    query::days(cx.data.schedule()?, cx.offset_s)
        .iter()
        .position(|d| *d == today)
}

/// \brief Schedule as it opens: today with the running or next event selected; without events today the
///        first congress day from its first event.
pub fn schedule_open(cx: &Cx) -> DayState {
    today_day(cx)
        .map(|d| day_state(cx, d))
        .filter(|st| !st.list.is_empty())
        .unwrap_or_else(|| DayState {
            sel: 0,
            ..day_state(cx, 0)
        })
}

/// \brief Day My plan opens on: today while it has items to come, else the first day with items, else the
///        first day.
pub fn my_plan_day(cx: &Cx) -> usize {
    let has_items = |d: &usize| !myday::items(cx, *d).is_empty();
    today_day(cx)
        .filter(has_items)
        .or_else(|| (0..day_count(cx)).find(has_items))
        .unwrap_or(0)
}

/// \brief Top-level screen state clamped to the current data: days, lists and posts that no longer exist are
/// replaced by the nearest valid ones. Start, detail and empty screens are returned unchanged.
pub fn rebuild(s: &Screen, cx: &Cx) -> Screen {
    let last_day = day_count(cx).saturating_sub(1);
    match s {
        Screen::Day(st) => Screen::Day(day_state(cx, st.day.min(last_day))),
        Screen::MyDay(st) => Screen::MyDay(MyDayState {
            day: st.day.min(last_day),
        }),
        Screen::Info(st) => {
            let posts = cx.data.info.as_ref().map_or(0, |i| i.posts.len());
            Screen::Info(InfoState {
                post: st.post.min(posts.saturating_sub(1)),
                scroll: 0,
            })
        }
        Screen::Start(_) | Screen::Detail(_) | Screen::Empty(_) => s.clone(),
    }
}

/// \brief Title and body of the help text of a screen: its keys, then symbols and timeline legend on schedule screens.
pub fn help(tr: &dyn Tr, t: HelpTopic) -> (String, String) {
    let (title, keys, schedule) = match t {
        HelpTopic::Start => ("help_title_start", "help_start", false),
        HelpTopic::Day => ("help_title_day", "help_day", true),
        HelpTopic::Detail => ("help_title_detail", "help_detail", true),
        HelpTopic::MyDay => ("help_title_my_day", "help_my_day", true),
        HelpTopic::Info => ("help_title_info", "help_info", false),
    };
    let mut body = tr.tr(keys);
    if schedule {
        for k in ["help_symbols", "help_timeline"] {
            body.push_str(HELP_PARAGRAPH);
            body.push_str(&tr.tr(k));
        }
    }
    (tr.tr(title), body)
}

fn topic(s: &Screen) -> HelpTopic {
    match s {
        Screen::Start(_) | Screen::Empty(_) => HelpTopic::Start,
        Screen::Day(_) => HelpTopic::Day,
        Screen::MyDay(_) => HelpTopic::MyDay,
        Screen::Info(_) => HelpTopic::Info,
        Screen::Detail(_) => HelpTopic::Detail,
    }
}

fn day_count(cx: &Cx) -> usize {
    cx.data
        .schedule()
        .map_or(0, |s| query::days(s, cx.offset_s).len())
}

fn changed(c: bool) -> Action {
    if c {
        Action::Redraw
    } else {
        Action::None
    }
}

fn move_to(v: &mut usize, to: usize) -> Action {
    let old = *v;
    *v = to;
    changed(old != to)
}

fn step(v: &mut usize, up: bool, max: usize) -> Action {
    let to = if up {
        v.saturating_sub(1)
    } else {
        (*v + 1).min(max)
    };
    move_to(v, to)
}

fn key_day(st: &mut DayState, cx: &Cx, k: Key) -> Action {
    let last = st.list.len().saturating_sub(1);
    match k {
        Key::Digit(KEY_UP) => step(&mut st.sel, true, last),
        Key::Digit(KEY_DOWN) => step(&mut st.sel, false, last),
        Key::Digit(KEY_PAGE_UP) => {
            let to = st.sel.saturating_sub(DAY_PAGE_ROWS);
            move_to(&mut st.sel, to)
        }
        Key::Digit(KEY_PAGE_DOWN) => {
            let to = (st.sel + DAY_PAGE_ROWS).min(last);
            move_to(&mut st.sel, to)
        }
        Key::Digit(d @ (KEY_PREV | KEY_NEXT)) => {
            let mut day = st.day;
            let action = step(&mut day, d == KEY_PREV, day_count(cx).saturating_sub(1));
            if action == Action::Redraw {
                *st = day_state(cx, day);
            }
            action
        }
        Key::Yes => st
            .list
            .get(st.sel)
            .map_or(Action::None, |&i| Action::OpenDetail(i)),
        _ => Action::None,
    }
}

fn my_day_list(cx: &Cx, day: usize) -> Vec<usize> {
    let Some(s) = cx.data.schedule() else {
        return Vec::new();
    };
    let days = query::days(s, cx.offset_s);
    days.get(day).map_or_else(Vec::new, |d| {
        query::my_day(s, (&cx.data.favs, &cx.data.alarms), d, cx.offset_s)
    })
}

fn key_my_day(st: &mut MyDayState, cx: &Cx, k: Key) -> Action {
    match k {
        Key::Digit(d @ (KEY_PREV | KEY_NEXT)) => {
            step(&mut st.day, d == KEY_PREV, day_count(cx).saturating_sub(1))
        }
        Key::Yes => {
            let (Some(s), Some(now)) = (cx.data.schedule(), cx.now) else {
                return Action::None;
            };
            my_day_list(cx, st.day)
                .into_iter()
                .find(|&i| s.events[i].end > now)
                .map_or(Action::None, Action::OpenDetail)
        }
        _ => Action::None,
    }
}

fn max_scroll(text: &str, width: i16, visible: usize) -> usize {
    wrap(text, width, Font::Small, LINES_ALL)
        .len()
        .saturating_sub(visible)
}

fn key_info(st: &mut InfoState, cx: &Cx, k: Key) -> Action {
    let posts = cx.data.info.as_ref().map_or(&[][..], |i| &i.posts[..]);
    match k {
        Key::Digit(d @ (KEY_PREV | KEY_NEXT)) => {
            let action = step(&mut st.post, d == KEY_PREV, posts.len().saturating_sub(1));
            if action == Action::Redraw {
                st.scroll = 0;
            }
            action
        }
        Key::Digit(d @ (KEY_UP | KEY_DOWN)) => {
            let text = posts.get(st.post).map_or("", |p| p.text.as_str());
            let max = max_scroll(text, INFO_POST_W, INFO_POST_LINES);
            step(&mut st.scroll, d == KEY_UP, max)
        }
        Key::Yes => Action::Sync,
        _ => Action::None,
    }
}

fn key_detail(st: &mut DetailState, cx: &Cx, k: Key) -> Action {
    match k {
        Key::Yes => cx
            .data
            .schedule()
            .and_then(|s| s.events.get(st.event))
            .map_or(Action::None, |e| Action::ToggleFav(e.key)),
        Key::Digit(KEY_PAGE_UP) => cx
            .data
            .schedule()
            .and_then(|s| s.events.get(st.event))
            .map_or(Action::None, |_| Action::AlarmDialog(st.event)),
        Key::Digit(d @ (KEY_UP | KEY_DOWN)) => {
            let max = max_scroll(
                cx.data.desc(st.event),
                DETAIL_DESC_W,
                detail::desc_visible(cx, st.event),
            );
            step(&mut st.scroll, d == KEY_UP, max)
        }
        _ => Action::None,
    }
}

/// \brief N goes back one level: the detail closes, a view returns to the start menu on its own entry, the
///        start menu leaves the plugin.
fn back(s: &mut Screen) -> Action {
    let entry = match s {
        Screen::Detail(_) => return Action::Back,
        Screen::Start(_) => return Action::Exit,
        Screen::Day(_) => StartEntry::Schedule,
        Screen::Info(_) => StartEntry::Info,
        Screen::MyDay(_) | Screen::Empty(_) => StartEntry::MyPlan,
    };
    *s = Screen::Start(StartState {
        sel: entry as usize,
    });
    Action::Redraw
}

/// \brief Handle one key: changes only the screen state and says what the app must do.
pub fn key(s: &mut Screen, cx: &Cx, k: Key) -> Action {
    match k {
        Key::Digit(KEY_MENU) => return Action::Menu,
        Key::Digit(KEY_HELP) => return Action::Help(topic(s)),
        Key::No => return back(s),
        _ => {}
    }
    match s {
        Screen::Start(st) => match k {
            Key::Digit(d @ (KEY_UP | KEY_DOWN)) => {
                step(&mut st.sel, d == KEY_UP, StartEntry::ALL.len() - 1)
            }
            Key::Yes => match StartEntry::ALL.get(st.sel) {
                Some(e) => {
                    *s = e.open(cx);
                    Action::Redraw
                }
                None => Action::None,
            },
            _ => Action::None,
        },
        Screen::Day(st) => key_day(st, cx, k),
        Screen::MyDay(st) => key_my_day(st, cx, k),
        Screen::Info(st) => key_info(st, cx, k),
        Screen::Detail(st) => key_detail(st, cx, k),
        Screen::Empty(_) => Action::None,
    }
}

fn day_at(cx: &Cx, idx: usize) -> Option<Day> {
    let s = cx.data.schedule()?;
    query::days(s, cx.offset_s).get(idx).copied()
}

fn day_label(cx: &Cx, d: &Day) -> String {
    let noon = local_to_utc(d.year, d.month, d.day, NOON_H, 0, cx.offset_s);
    fmt_day(cx.tr, &to_local(noon, cx.offset_s))
}

/// \brief `name` alone, or `name · ctx` when there is a context.
fn titled(cx: &Cx, name: &str, ctx: &str) -> String {
    let name = cx.tr.tr(name);
    if ctx.is_empty() {
        name
    } else {
        fill(&cx.tr.tr("title_ctx"), &[("name", &name), ("ctx", ctx)])
    }
}

/// \brief Title row text: the screen's name and its context (day, congress phase, room).
fn header_text(s: &Screen, cx: &Cx) -> String {
    let day = |d: Option<Day>| d.map_or_else(String::new, |d| day_label(cx, &d));
    match s {
        Screen::Start(_) => start::title(cx),
        Screen::Day(st) => titled(cx, "name_schedule", &day(day_at(cx, st.day))),
        Screen::MyDay(st) => titled(cx, "name_my_plan", &day(day_at(cx, st.day))),
        Screen::Info(_) => titled(cx, "name_info", &info::header(cx)),
        Screen::Empty(_) => cx.tr.tr("title_plugin"),
        Screen::Detail(st) => {
            let room = cx
                .data
                .schedule()
                .and_then(|sched| Some(room_of(sched, sched.events.get(st.event)?)))
                .unwrap_or_default();
            titled(cx, "name_talk", room)
        }
    }
}

/// \brief Local `HH:MM` of a UTC time.
fn hhmm(cx: &Cx, t: i64) -> String {
    fmt_hhmm(&to_local(t, cx.offset_s))
}

/// \brief Day label and `HH:MM` of a UTC time.
fn day_time(cx: &Cx, t: i64) -> String {
    fmt_day_time(cx.tr, &to_local(t, cx.offset_s))
}

/// \brief Room name of an event; empty without room.
fn room_of<'a>(s: &'a Schedule, e: &Event) -> &'a str {
    s.rooms.get(usize::from(e.room)).map_or("", String::as_str)
}

/// \brief Fill `tpl` with `args` and `flex`, the value of `flex` cut so that the result fits `max_px`.
fn fit(tpl: &str, args: &[(&str, &str)], flex: (&str, &str), max_px: i16, font: Font) -> String {
    let mut all: Vec<(&str, &str)> = args.to_vec();
    all.push((flex.0, ""));
    let rest = width(&fill(tpl, &all), font);
    let value = truncate(flex.1, max_px - rest, font);
    all.pop();
    all.push((flex.0, &value));
    truncate(&fill(tpl, &all), max_px, font)
}

/// \brief Whether event `e` runs now.
fn running(cx: &Cx, e: &Event) -> bool {
    cx.now.is_some_and(|now| e.start <= now && now < e.end)
}

/// \brief What a drawn screen shows only as graphics.
#[derive(Default)]
pub(super) struct Graphics {
    /// Event whose symbols the screen shows: the selected one of a day, the next one of "My day", the shown one
    /// of a detail.
    pub event: Option<usize>,
    /// "My day" blocks and conflicts the timeline shows.
    pub timeline: Option<(usize, usize)>,
}

/// \brief Alt text for speech output of what a screen shows only as graphics: the selected event of a day with
///        its time, title and whether it runs, the symbols of the event in `g`, then the "My day" timeline. A
///        changed alt text is announced after a key, so scrolling a day reads the selected event. `None` for a
///        screen without such graphics.
fn alt(s: &Screen, cx: &Cx, g: &Graphics) -> Option<String> {
    // A day list names its selected event first, with time and title.
    let (fav, selected) = match s {
        Screen::Day(_) => (true, true),
        Screen::MyDay(_) => (false, false),
        Screen::Detail(_) => (true, false),
        _ => return None,
    };
    let sched = cx.data.schedule()?;
    let mut parts: Vec<String> = Vec::new();
    if let Some(i) = g.event {
        let e = sched.events.get(i)?;
        if selected {
            parts.push(alloc::format!("{} {}", hhmm(cx, e.start), e.title));
            if running(cx, e) {
                parts.push(cx.tr.tr("a11y_running"));
            }
        }
        if fav && cx.data.mine(i) {
            parts.push(cx.tr.tr("a11y_fav"));
        }
        if cx.data.alarm(i) {
            parts.push(cx.tr.tr("a11y_alarm"));
        }
        let friends = cx.data.friends(i);
        if friends > 0 {
            parts.push(fill(
                &cx.tr.tr("a11y_friends"),
                &[("n", &friends.to_string())],
            ));
        }
    }
    if let Some((blocks, conflicts)) = g.timeline {
        parts.push(fill(
            &cx.tr.tr("a11y_timeline"),
            &[("n", &blocks.to_string()), ("c", &conflicts.to_string())],
        ));
    }
    (!parts.is_empty()).then(|| describe::words(&parts))
}

/// \brief Timeline bar of a congress day with its "My day" events.
/// \return The number of "My day" blocks and of conflicts drawn; `None` without a timeline.
fn timeline_of(p: &mut dyn Painter, cx: &Cx, day: Option<Day>) -> Option<(usize, usize)> {
    let (w0, w1, mine) = day.and_then(|d| cx.data.timeline(&d, cx.offset_s))?;
    Some(widgets::timeline(
        p,
        &TimelineData {
            w0,
            w1,
            now: cx.now,
            offset_s: cx.offset_s,
            mine: &mine,
        },
    ))
}

/// \brief Empty state that replaces the screen body: the screen's data is missing, or a sync is filling it.
fn empty_kind(s: &Screen, cx: &Cx) -> Option<EmptyKind> {
    let no_schedule = cx.data.schedule().is_none_or(|s| s.events.is_empty());
    let missing = match s {
        Screen::Empty(k) => return Some(*k),
        Screen::Start(_) => None,
        Screen::Info(_) if cx.data.info.is_none() => Some(EmptyKind::NoInfo),
        Screen::Info(_) => None,
        _ if no_schedule => Some(EmptyKind::NoData),
        Screen::MyDay(st) if myday::items(cx, st.day).is_empty() => Some(EmptyKind::NothingMine),
        Screen::Day(st) if st.list.is_empty() => Some(EmptyKind::NothingDay),
        _ => None,
    };
    missing.map(|k| {
        if cx.data.status.syncing {
            EmptyKind::Syncing
        } else {
            k
        }
    })
}

/// \brief Draw the screen: title row, then the body of the view or of its empty state. While a sync runs the
///        title row shows it in place of the battery.
/// \return The alt text of what the screen shows only as graphics, see [`alt`].
pub fn render(s: &Screen, cx: &Cx, p: &mut dyn Painter) -> Option<String> {
    let left = header_text(s, cx);
    let syncing = cx.data.status.syncing.then(|| cx.tr.tr("header_syncing"));
    widgets::header(
        p,
        &HeaderData {
            left: &left,
            right: syncing.as_deref(),
            clock: cx.now.map(|t| to_local(t, cx.offset_s)),
            battery_pct: cx.battery,
        },
    );
    if let Some(k) = empty_kind(s, cx) {
        empty::render(k, cx, p);
        return None;
    }
    let graphics = match s {
        Screen::Start(st) => {
            start::render(st, cx, p);
            return None;
        }
        Screen::Info(st) => {
            info::render(st, cx, p);
            return None;
        }
        Screen::Empty(_) => return None,
        Screen::Day(st) => day::render(st, cx, p),
        Screen::MyDay(st) => myday::render(st, cx, p),
        Screen::Detail(st) => detail::render(st, cx, p),
    };
    alt(s, cx, &graphics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::civil::local_to_utc;
    use crate::i18n::MapTr;
    use crate::model::Model;
    use crate::schedule::model::{DescRef, Event, Schedule, F_OFFICIAL};
    use alloc::string::ToString;
    use alloc::vec;

    const OFF: i32 = 3600;

    fn model() -> Model {
        let ev = |n: u64, d: u8, h: u8| Event {
            key: 100 + n,
            start: local_to_utc(2026, 12, d, h, 0, OFF),
            end: local_to_utc(2026, 12, d, h, 50, OFF),
            room: 0,
            track: 0,
            flags: F_OFFICIAL,
            title: n.to_string(),
            desc: DescRef::default(),
        };
        let mut m = Model::default();
        m.set_schedule(Schedule {
            year: 2026,
            rooms: vec!["a".into()],
            events: (0..12)
                .map(|n| match n {
                    0..=3 => ev(n, 28, 10 + n as u8),
                    _ => ev(n, 29, n as u8 + 4),
                })
                .collect(),
            ..Default::default()
        });
        m
    }

    static TR: MapTr = MapTr(&[]);

    fn cx(m: &Model) -> Cx<'_> {
        Cx {
            data: m,
            now: None,
            offset_s: OFF,
            battery: Some(50),
            tr: &TR,
        }
    }

    fn detail(i: usize) -> Screen {
        Screen::Detail(DetailState {
            event: i,
            scroll: 0,
        })
    }

    fn day_with(n: usize) -> Screen {
        Screen::Day(DayState {
            day: 0,
            list: (0..n).collect(),
            sel: 0,
        })
    }

    fn sel(s: &Screen) -> usize {
        match s {
            Screen::Day(d) => d.sel,
            _ => panic!(),
        }
    }

    #[test]
    fn detail_keys() {
        let m = model();
        let mut s = detail(3);
        assert_eq!(key(&mut s, &cx(&m), Key::Yes), Action::ToggleFav(103));
        assert_eq!(key(&mut s, &cx(&m), Key::Digit(1)), Action::AlarmDialog(3));
        assert_eq!(key(&mut s, &cx(&m), Key::No), Action::Back);
    }

    #[test]
    fn help_key() {
        let m = model();
        assert_eq!(
            key(
                &mut Screen::Info(Default::default()),
                &cx(&m),
                Key::Digit(9)
            ),
            Action::Help(HelpTopic::Info)
        );
        assert_eq!(
            key(&mut detail(3), &cx(&m), Key::Digit(9)),
            Action::Help(HelpTopic::Detail)
        );
    }

    #[test]
    fn n_goes_back_one_level() {
        let m = model();
        let c = cx(&m);
        assert_eq!(key(&mut detail(3), &c, Key::No), Action::Back);
        for (view, entry) in [
            (Screen::MyDay(Default::default()), StartEntry::MyPlan),
            (day_with(3), StartEntry::Schedule),
            (Screen::Info(Default::default()), StartEntry::Info),
            (Screen::Empty(EmptyKind::NoData), StartEntry::MyPlan),
        ] {
            let mut s = view;
            assert_eq!(key(&mut s, &c, Key::No), Action::Redraw);
            assert_eq!(
                s,
                Screen::Start(StartState {
                    sel: entry as usize
                })
            );
            assert_eq!(key(&mut s, &c, Key::No), Action::Exit);
        }
    }

    #[test]
    fn start_menu_selects_and_opens() {
        let m = model();
        let c = cx_at(&m, at(29, 10, 0));
        let mut s = Screen::Start(StartState::default());
        assert_eq!(key(&mut s, &c, Key::Digit(2)), Action::None);
        assert_eq!(key(&mut s, &c, Key::Digit(8)), Action::Redraw);
        assert_eq!(key(&mut s, &c, Key::Digit(8)), Action::Redraw);
        assert_eq!(key(&mut s, &c, Key::Digit(8)), Action::None);
        assert_eq!(s, Screen::Start(StartState { sel: 2 }));
        for (sel, want) in [
            (0, Screen::MyDay(MyDayState { day: 0 })),
            (1, Screen::Day(schedule_open(&c))),
            (2, Screen::Info(InfoState::default())),
        ] {
            let mut s = Screen::Start(StartState { sel });
            assert_eq!(key(&mut s, &c, Key::Yes), Action::Redraw);
            assert_eq!(s, want);
        }
    }

    #[test]
    fn no_key_cycles_the_top_screens() {
        let m = model();
        for mut s in [
            Screen::Start(StartState::default()),
            day_with(3),
            Screen::MyDay(Default::default()),
            Screen::Info(Default::default()),
        ] {
            let before = s.clone();
            assert_eq!(key(&mut s, &cx(&m), Key::Digit(0)), Action::None);
            assert_eq!(s, before);
        }
    }

    #[test]
    fn info_yes_syncs() {
        let m = model();
        let mut s = Screen::Info(Default::default());
        assert_eq!(key(&mut s, &cx(&m), Key::Yes), Action::Sync);
    }

    #[test]
    fn selection_clamps() {
        let m = model();
        let mut s = day_with(3);
        for _ in 0..10 {
            key(&mut s, &cx(&m), Key::Digit(8));
        }
        assert_eq!(sel(&s), 2);
        for _ in 0..10 {
            key(&mut s, &cx(&m), Key::Digit(2));
        }
        assert_eq!(sel(&s), 0);
    }

    #[test]
    fn day_open_and_menu() {
        let m = model();
        let mut s = day_with(3);
        key(&mut s, &cx(&m), Key::Digit(8));
        assert_eq!(key(&mut s, &cx(&m), Key::Yes), Action::OpenDetail(1));
        assert_eq!(key(&mut s, &cx(&m), Key::Digit(3)), Action::Menu);
    }

    #[test]
    fn day_page_keys() {
        let m = model();
        let mut s = Screen::Day(DayState {
            day: 0,
            list: (0..20).collect(),
            sel: 0,
        });
        key(&mut s, &cx(&m), Key::Digit(7));
        assert_eq!(sel(&s), layout::DAY_PAGE_ROWS);
        key(&mut s, &cx(&m), Key::Digit(1));
        assert_eq!(sel(&s), 0);
    }

    #[test]
    fn day_change_rebuilds_list() {
        let m = model();
        let c = cx(&m);
        let mut st = day_state(&c, 0);
        assert_eq!(st.list.len(), 4);
        st.sel = 2;
        let mut s = Screen::Day(st);
        assert_eq!(key(&mut s, &c, Key::Digit(6)), Action::Redraw);
        match &s {
            Screen::Day(d) => {
                assert_eq!(d.day, 1);
                assert_eq!(d.list.len(), 8);
                assert_eq!(d.sel, 0);
            }
            _ => panic!(),
        }
        assert_eq!(key(&mut s, &c, Key::Digit(6)), Action::None);
        assert_eq!(key(&mut s, &c, Key::Digit(4)), Action::Redraw);
    }

    fn at(d: u8, h: u8, m: u8) -> Option<i64> {
        Some(local_to_utc(2026, 12, d, h, m, OFF))
    }

    fn cx_at<'a>(m: &'a Model, now: Option<i64>) -> Cx<'a> {
        Cx { now, ..cx(m) }
    }

    #[test]
    fn day_state_initial_selection() {
        let m = model();
        assert_eq!(day_state(&cx_at(&m, at(28, 11, 20)), 0).sel, 1);
        assert_eq!(day_state(&cx_at(&m, at(28, 23, 0)), 0).sel, 0);
        assert_eq!(day_state(&cx_at(&m, None), 0).sel, 0);
        assert_eq!(day_state(&cx(&m), 9), DayState::default());
    }

    #[test]
    fn my_day_yes_opens_next_unfinished() {
        let mut m = model();
        m.favs.toggle(102);
        m.favs.toggle(103);
        let mut s = Screen::MyDay(Default::default());
        assert_eq!(
            key(&mut s, &cx_at(&m, at(28, 12, 10)), Key::Yes),
            Action::OpenDetail(2)
        );
        assert_eq!(
            key(&mut s, &cx_at(&m, at(28, 12, 55)), Key::Yes),
            Action::OpenDetail(3)
        );
        assert_eq!(
            key(&mut s, &cx_at(&m, at(28, 14, 30)), Key::Yes),
            Action::None
        );
        assert_eq!(key(&mut s, &cx_at(&m, None), Key::Yes), Action::None);
    }

    fn info_model(text: &str) -> Model {
        use crate::info::{InfoCache, Post};
        let post = |t: &str| Post {
            created_at: 0,
            text: t.into(),
            media_only: false,
        };
        let mut m = Model::default();
        m.info = Some(InfoCache {
            posts: alloc::vec![post(text), post("b"), post("c")],
            ..Default::default()
        });
        m
    }

    #[test]
    fn info_keys() {
        let m = info_model(&["x"; 10].join("\n"));
        let c = cx(&m);
        let mut s = Screen::Info(Default::default());
        for _ in 0..20 {
            key(&mut s, &c, Key::Digit(8));
        }
        assert_eq!(s, Screen::Info(InfoState { post: 0, scroll: 6 }));
        assert_eq!(key(&mut s, &c, Key::Digit(6)), Action::Redraw);
        assert_eq!(s, Screen::Info(InfoState { post: 1, scroll: 0 }));
        assert_eq!(key(&mut s, &c, Key::Digit(8)), Action::None);
        key(&mut s, &c, Key::Digit(6));
        assert_eq!(key(&mut s, &c, Key::Digit(6)), Action::None);
        assert_eq!(key(&mut s, &c, Key::Digit(2)), Action::None);
        assert_eq!(key(&mut s, &c, Key::Digit(4)), Action::Redraw);
    }

    #[test]
    fn detail_on_empty_schedule_is_inert() {
        let m = Model::default();
        let mut s = detail(0);
        assert_eq!(key(&mut s, &cx(&m), Key::Yes), Action::None);
        assert_eq!(key(&mut s, &cx(&m), Key::Digit(1)), Action::None);
    }

    #[test]
    fn schedule_opens_on_today_at_the_current_time() {
        let m = model();
        let st = schedule_open(&cx_at(&m, at(29, 10, 0)));
        assert_eq!((st.day, st.list.len(), st.sel), (1, 8, 2));
        for now in [None, at(20, 12, 0), at(31, 12, 0)] {
            let st = schedule_open(&cx_at(&m, now));
            assert_eq!((st.day, st.list.len(), st.sel), (0, 4, 0), "{now:?}");
        }
        assert_eq!(schedule_open(&cx(&Model::default())), DayState::default());
    }

    #[test]
    fn my_plan_opens_on_today_else_the_first_day_with_items() {
        let mut m = model();
        m.favs.toggle(105);
        assert_eq!(my_plan_day(&cx_at(&m, at(29, 8, 0))), 1);
        assert_eq!(my_plan_day(&cx_at(&m, at(28, 9, 0))), 1);
        assert_eq!(my_plan_day(&cx_at(&m, None)), 1);
        m.favs.toggle(101);
        assert_eq!(my_plan_day(&cx_at(&m, at(28, 9, 0))), 0);
        assert_eq!(my_plan_day(&cx_at(&m, at(28, 23, 0))), 1);
        assert_eq!(my_plan_day(&cx_at(&m, at(31, 12, 0))), 0);
        assert_eq!(my_plan_day(&cx(&Model::default())), 0);
    }

    #[test]
    fn every_key_on_every_screen_is_safe() {
        let populated = {
            let mut m = model();
            m.favs.toggle(101);
            m.info = info_model("a\nb").info;
            m
        };
        for m in [Model::default(), populated] {
            let len = m.schedule().map_or(0, |s| s.events.len());
            for now in [None, at(28, 11, 0), at(30, 9, 0)] {
                let c = cx_at(&m, now);
                let screens = [
                    Screen::Start(StartState::default()),
                    Screen::Start(StartState { sel: 2 }),
                    Screen::Day(day_state(&c, 0)),
                    Screen::MyDay(Default::default()),
                    Screen::Info(Default::default()),
                    detail(0),
                    Screen::Empty(EmptyKind::NoData),
                ];
                let keys = (0..=9).map(Key::Digit).chain([Key::Yes, Key::No]);
                for scr in &screens {
                    for k in keys.clone() {
                        let mut s = scr.clone();
                        match key(&mut s, &c, k) {
                            Action::OpenDetail(i) | Action::AlarmDialog(i) => assert!(i < len),
                            _ => {}
                        }
                        let mut p = crate::gfx::paint::Recorder::default();
                        render(&s, &c, &mut p);
                        p.assert_in_bounds();
                    }
                }
            }
        }
    }

    #[test]
    fn detail_scroll_clamps_at_top() {
        let m = model();
        let mut s = detail(0);
        assert_eq!(key(&mut s, &cx(&m), Key::Digit(2)), Action::None);
        assert_eq!(key(&mut s, &cx(&m), Key::Digit(8)), Action::None);
    }

    #[test]
    fn rebuild_clamps_to_the_data() {
        let m = model();
        let c = cx(&m);
        let start = Screen::Start(StartState { sel: 1 });
        assert_eq!(rebuild(&start, &c), start);
        let stale = DayState {
            day: 7,
            list: vec![99],
            sel: 5,
        };
        match rebuild(&Screen::Day(stale.clone()), &c) {
            Screen::Day(d) => {
                assert_eq!(d.day, 1);
                assert_eq!(d.list.len(), 8);
                assert!(d.sel < d.list.len());
            }
            _ => panic!(),
        }
        assert_eq!(
            rebuild(&Screen::MyDay(MyDayState { day: 9 }), &c),
            Screen::MyDay(MyDayState { day: 1 })
        );
        let empty = Model::default();
        assert_eq!(
            rebuild(&Screen::Day(stale), &cx(&empty)),
            Screen::Day(DayState::default())
        );
        let im = info_model("a");
        assert_eq!(
            rebuild(&Screen::Info(InfoState { post: 9, scroll: 4 }), &cx(&im)),
            Screen::Info(InfoState { post: 2, scroll: 0 })
        );
        assert_eq!(
            rebuild(&Screen::Info(InfoState { post: 1, scroll: 4 }), &cx(&empty)),
            Screen::Info(InfoState::default())
        );
    }

    #[test]
    fn rebuild_follows_the_filter() {
        let mut m = model();
        let mut s = m.schedule().unwrap().clone();
        s.events[4].flags = 0;
        m.set_schedule(s);
        m.official_only = true;
        match rebuild(
            &Screen::Day(DayState {
                day: 1,
                list: vec![],
                sel: 0,
            }),
            &cx(&m),
        ) {
            Screen::Day(d) => assert_eq!(d.list.len(), 7),
            _ => panic!(),
        }
    }
}
