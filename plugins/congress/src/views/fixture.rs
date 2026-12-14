//! \file
//! \brief Realistic congress data, translations and screen lists for view tests and PNG previews.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    day_state, my_plan_day, schedule_open, Cx, DayState, DetailState, EmptyKind, InfoState,
    MyDayState, Screen, StartState,
};
use crate::core::civil::{local_to_utc, SECS_PER_MIN};
use crate::friends::book::Friend;
use crate::i18n::Tr;
use crate::info::{InfoCache, Post, Weather};
use crate::mine::alarms::AlarmEntry;
use crate::model::Model;
use crate::schedule::ical::IcalEvent;
use crate::schedule::model::{ScheduleBuilder, F_PERSONAL};
use crate::schedule::query;

const META: &str = include_str!("../../meta.json");

pub const OFFSET_S: i32 = 3600;
pub const YEAR: i32 = 2026;
pub const MONTH: u8 = 12;
pub const DAYS: [u8; 2] = [28, 29];
pub const STAGES: [&str; 5] = ["access", "distribute", "fork", "inspect", "modify"];
const SLOTS: u8 = 11;
const FIRST_SLOT_MIN: i64 = 10 * 60 + 30;
const SLOT_MIN: i64 = 80;
const STAGE_SHIFT_MIN: i64 = 10;
const SHORT_MIN: i64 = 40;
const LONG_MIN: i64 = 60;
const NOT_RECORDED_EVERY: usize = 5;
const LONG_TITLE_CHARS: usize = 300;

/// Favorite that overlaps `CONFLICT_OTHER` on the first day.
pub const CONFLICT_TITLE: &str = "APDU Smuggling: Attacking Calypso-based Ticketing Systems";
pub const CONFLICT_OTHER: &str = "Fake Devs, Real Threat: Supply Chain Attacks on Open Source";
pub const FRIENDS_TITLE: &str = "KI-Bullshit im Beruf: Wie Arbeitgeber Überwachung schönreden";
const PAST_FAV_TITLE: &str = "Hacking the Medical-Industrial Complex";
const HUB_FAV_TITLE: &str = "Liberating RF Calibration Data from Proprietary Test Gear";
const DAY2_FAV_TITLE: &str = "Wärmepumpen hacken für Anfänger*innen";
const SHIFT_TITLE: &str = "Engel-Schicht: Garderobe Ost";
const SHIFT_ROOM: &str = "Garderobe Ost";

const TITLES: [&str; 16] = [
    "Notes from AI Hell",
    "Grüße aus der Hölle der Bürokratie: Digitalisierung in Ämtern",
    "Open Source Firmware for E-Paper Badges",
    "Breaking BLE Locks with a Five Euro Board",
    "Die Zukunft der Überwachungsgesamtrechnung",
    "Satellite Ground Stations on a Budget",
    "Kommunale Datenräume: Öffentliches Geld, öffentlicher Code",
    "How We Reverse Engineered the Seat Reservation Displays",
    "Lightning Talks",
    "Rechtsgrundlagen für Sicherheitsforschung",
    "Infrastructure Review",
    "Smart Meter: Fünf Jahre später",
    "Climate Modelling with Open Data",
    "Exploiting Keyless Entry in Modern Cars",
    "Chatkontrolle: Der Kampf geht weiter",
    "A Gentle Introduction to Side Channels",
];

const TRACKS: [&str; 5] = [
    "Security",
    "Ethics, Society & Politics",
    "Hardware & Making",
    "Science",
    "Art & Beauty",
];

const DESCS: [&str; 3] = [
    "Calypso cards are used for public transport in many cities. We show how the APDU exchange between card and reader can be smuggled through a relay, what the operators did about it and what is still possible today.",
    "Ein Erfahrungsbericht über Software, die angeblich Produktivität misst. Wir zeigen, welche Daten gesammelt werden, wie Betriebsräte reagieren können und warum Überwachung kein Führungsstil ist.",
    "Short talk.",
];

const LONG_WORD: &str = "Über die Unmöglichkeit, Größenordnungen äußerst präzise zu schätzen ";

const NICKS: [&str; 2] = ["anna", "bo"];

const POSTS: [&str; 5] = [
    "Cloakroom East is full, please use Cloakroom West in Hall H. Lost and found is now at the infodesk in the foyer.",
    "Die Garderobe Ost ist voll, bitte nutzt die Garderobe West in Halle H.",
    "Tea house opens at 16:00 today.",
    "",
    "Reminder: drink water, sleep 6 hours, eat 2 meals a day.",
];

const FETCHED_H: u8 = 14;
const FETCHED_M: u8 = 20;
const POST_AGE_MIN: i64 = 22;
const TEMP_DC: i16 = 31;
const WIND_KMH: u16 = 22;
const LATER_MIN_DC: i16 = -12;
const LATER_MAX_DC: i16 = 45;
const WEATHER_ICON: &str = "rain";
pub const ACCOUNT: &str = "c3infodesk@chaos.social";
const BATTERY_PCT: u8 = 76;

/// \brief Local time on a congress day.
pub fn at(day: u8, h: u8, m: u8) -> i64 {
    local_to_utc(YEAR, MONTH, day, h, m, OFFSET_S)
}

/// \brief Translations of one language from `meta.json`; missing keys yield the key.
pub struct ManifestTr(Vec<(String, String)>);

impl ManifestTr {
    pub fn new(lang: &str) -> Self {
        Self::from_json(META, lang)
    }

    /// \brief Translations of `lang` from a manifest JSON text.
    pub fn from_json(json: &str, lang: &str) -> Self {
        let v: serde_json::Value = serde_json::from_str(json).expect("manifest parses");
        let strings = v["i18n"]["strings"].as_object().expect("i18n.strings");
        Self(
            strings
                .iter()
                .filter_map(|(k, t)| Some((k.clone(), t[lang].as_str()?.to_string())))
                .collect(),
        )
    }

    /// \brief Every key with its text.
    pub fn entries(&self) -> &[(String, String)] {
        &self.0
    }
}

impl Tr for ManifestTr {
    fn tr(&self, key: &str) -> String {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map_or_else(|| key.to_string(), |(_, v)| v.clone())
    }
}

/// \brief Translation that shows the key in brackets, so hard-coded text stands out.
pub struct KeyTr;

impl Tr for KeyTr {
    fn tr(&self, key: &str) -> String {
        format!("[{key}]")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    De,
    /// `KeyTr` and short data strings that all start with `[` and fit one line.
    Keys,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En | Lang::Keys => "en",
            Lang::De => "de",
        }
    }
}

/// \brief Knobs of one fixture.
#[derive(Debug, Clone, Copy)]
pub struct Opts {
    pub lang: Lang,
    pub now: Option<i64>,
    pub long_titles: bool,
    pub desc: bool,
    pub info: bool,
    pub mine: bool,
    pub battery: Option<u8>,
    pub syncing: bool,
    pub schedule: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            lang: Lang::En,
            now: Some(at(DAYS[0], 14, 32)),
            long_titles: false,
            desc: true,
            info: true,
            mine: true,
            battery: Some(BATTERY_PCT),
            syncing: false,
            schedule: true,
        }
    }
}

/// \brief Model plus the inputs of `Cx`.
pub struct Fixture {
    pub model: Model,
    pub now: Option<i64>,
    pub battery: Option<u8>,
    tr: Box<dyn Tr>,
}

impl Fixture {
    pub fn new(o: &Opts) -> Self {
        let tr: Box<dyn Tr> = match o.lang {
            Lang::Keys => Box::new(KeyTr),
            l => Box::new(ManifestTr::new(l.code())),
        };
        let mut model = Model::default();
        if o.schedule {
            fill_schedule(&mut model, o);
        }
        if o.info {
            model.info = Some(info(o));
            model.info_at = Some(at(DAYS[0], FETCHED_H, FETCHED_M));
        }
        model.status.syncing = o.syncing;
        Self {
            model,
            now: o.now,
            battery: o.battery,
            tr,
        }
    }

    pub fn cx(&self) -> Cx<'_> {
        Cx {
            data: &self.model,
            now: self.now,
            offset_s: OFFSET_S,
            battery: self.battery,
            tr: &*self.tr,
        }
    }

    /// \brief Index of the first event titled `title`.
    pub fn event(&self, title: &str) -> usize {
        self.model
            .schedule()
            .and_then(|s| s.events.iter().position(|e| e.title == title))
            .expect("fixture event")
    }
}

fn tag(o: &Opts, s: &str) -> String {
    if o.lang == Lang::Keys {
        format!("[{s}]")
    } else {
        s.to_string()
    }
}

fn special(stage: usize, day: usize, slot: u8) -> Option<&'static str> {
    match (stage, day, slot) {
        (0, 0, 3) => Some(CONFLICT_TITLE),
        (3, 0, 3) => Some(CONFLICT_OTHER),
        (1, 0, 4) => Some(FRIENDS_TITLE),
        (2, 0, 1) => Some(PAST_FAV_TITLE),
        (2, 0, 5) => Some(HUB_FAV_TITLE),
        (4, 1, 2) => Some(DAY2_FAV_TITLE),
        _ => None,
    }
}

fn long_title(n: usize) -> String {
    let mut t = format!("{n} ");
    while t.chars().count() < LONG_TITLE_CHARS {
        t.push_str(LONG_WORD);
    }
    t.chars().take(LONG_TITLE_CHARS).collect()
}

fn title_of(o: &Opts, stage: usize, day: usize, slot: u8) -> String {
    let n = stage * 7 + usize::from(slot) * 3 + day;
    if o.lang == Lang::Keys {
        return String::from("[t]");
    }
    match special(stage, day, slot) {
        Some(t) => t.to_string(),
        None if o.long_titles => long_title(n),
        None => TITLES[n % TITLES.len()].to_string(),
    }
}

fn desc_of(o: &Opts, n: usize) -> String {
    match (o.desc, o.lang) {
        (false, _) => String::new(),
        (true, Lang::Keys) => String::from("[d]"),
        (true, _) => DESCS[n % DESCS.len()].to_string(),
    }
}

fn fill_schedule(m: &mut Model, o: &Opts) {
    let mut b = ScheduleBuilder::new(YEAR);
    for (stage, room) in STAGES.iter().enumerate() {
        for (day, &d) in DAYS.iter().enumerate() {
            for slot in 0..SLOTS {
                let n = stage * 7 + usize::from(slot) * 3 + day;
                let start = at(d, 0, 0)
                    + (FIRST_SLOT_MIN
                        + i64::from(slot) * SLOT_MIN
                        + stage as i64 * STAGE_SHIFT_MIN)
                        * SECS_PER_MIN;
                let len = if slot % 2 == 0 { SHORT_MIN } else { LONG_MIN };
                let mut categories = vec![String::from("official")];
                if o.lang != Lang::Keys {
                    categories.push(String::from(TRACKS[n % TRACKS.len()]));
                }
                if n % NOT_RECORDED_EVERY == 0 {
                    categories.push(String::from("not recorded"));
                }
                b.add(
                    IcalEvent {
                        uid: format!("{room}-{d}-{slot}"),
                        summary: title_of(o, stage, day, slot),
                        start,
                        end: start + len * SECS_PER_MIN,
                        location: tag(o, room),
                        categories,
                        description: if special(stage, day, slot) == Some(CONFLICT_TITLE) {
                            desc_of(o, 0)
                        } else {
                            desc_of(o, n)
                        },
                    },
                    0,
                );
            }
        }
    }
    if o.mine {
        b.add(
            IcalEvent {
                uid: String::from("shift-1"),
                summary: if o.lang == Lang::Keys {
                    String::from("[s]")
                } else {
                    SHIFT_TITLE.to_string()
                },
                start: at(DAYS[0], 19, 0),
                end: at(DAYS[0], 21, 0),
                location: tag(o, SHIFT_ROOM),
                categories: Vec::new(),
                description: String::new(),
            },
            F_PERSONAL,
        );
    }
    let uid_key = |uid: &str| crate::schedule::model::event_key(uid, "", 0);
    if o.mine {
        b.mark_hub_favorites(&[uid_key("fork-28-5")]);
    }
    let (s, buckets) = b.finish(0);
    m.set_schedule(s);
    if let Some(first) = buckets.into_iter().next() {
        m.bucket = Some((0, first));
    }
    if !o.mine {
        return;
    }
    let favs = [
        "access-28-3",
        "inspect-28-3",
        "distribute-28-4",
        "fork-28-1",
        "modify-29-2",
    ];
    for uid in favs {
        m.favs.toggle(uid_key(uid));
    }
    for (i, uid) in ["access-28-3", "distribute-28-4"].iter().enumerate() {
        m.alarms.upsert(AlarmEntry {
            key: uid_key(uid),
            travel_min: 10,
            id: i as u32 + 1,
            ring: 0,
        });
    }
    for nick in NICKS {
        m.friends
            .upsert(Friend {
                nick: tag(o, nick),
                received_at: 0,
                keys: vec![uid_key("distribute-28-4")],
            })
            .expect("friend book has room");
    }
}

fn info(o: &Opts) -> InfoCache {
    let fetched = at(DAYS[0], FETCHED_H, FETCHED_M);
    InfoCache {
        fetched_at: fetched,
        weather: Some(Weather {
            temp_dc: Some(TEMP_DC),
            icon: String::from(WEATHER_ICON),
            wind_kmh: Some(WIND_KMH),
            later_min_dc: Some(LATER_MIN_DC),
            later_max_dc: Some(LATER_MAX_DC),
        }),
        posts: POSTS
            .iter()
            .enumerate()
            .map(|(i, t)| Post {
                created_at: fetched - (i as i64 + 1) * POST_AGE_MIN * SECS_PER_MIN,
                text: if o.lang == Lang::Keys && !t.is_empty() {
                    String::from("[p]")
                } else {
                    t.to_string()
                },
                media_only: t.is_empty(),
            })
            .collect(),
        masto_id: Some(String::from("111932")),
        account: String::from(ACCOUNT),
    }
}

/// \brief Every screen and state for one fixture: (screen, state, screen value).
pub fn screens(f: &Fixture) -> Vec<(&'static str, &'static str, Screen)> {
    let cx = f.cx();
    let days = f
        .model
        .schedule()
        .map_or(0, |s| query::days(s, cx.offset_s).len());
    let mut v: Vec<(&'static str, &'static str, Screen)> = ["sel0", "sel1", "sel2"]
        .into_iter()
        .enumerate()
        .map(|(sel, state)| ("start", state, Screen::Start(StartState { sel })))
        .collect();
    v.push(("day", "open", Screen::Day(schedule_open(&cx))));
    v.push((
        "myday",
        "open",
        Screen::MyDay(MyDayState {
            day: my_plan_day(&cx),
        }),
    ));
    let today = day_state(&cx, 0);
    let last = today.list.len().saturating_sub(1);
    v.push(("day", "now", Screen::Day(today.clone())));
    v.push((
        "day",
        "top",
        Screen::Day(DayState {
            sel: 0,
            ..today.clone()
        }),
    ));
    v.push(("day", "end", Screen::Day(DayState { sel: last, ..today })));
    v.push(("day", "empty", Screen::Day(DayState::default())));
    for d in 1..days {
        v.push(("day", "day2", Screen::Day(day_state(&cx, d))));
        v.push(("myday", "day2", Screen::MyDay(MyDayState { day: d })));
    }
    v.push(("myday", "today", Screen::MyDay(MyDayState { day: 0 })));
    if let Some(s) = f.model.schedule() {
        let pick = |pred: &dyn Fn(usize) -> bool| (0..s.events.len()).find(|&i| pred(i));
        let conflict = pick(&|i| {
            f.model.mine(i) && !query::conflicts(s, (&f.model.favs, &f.model.alarms), i).is_empty()
        });
        let friends = pick(&|i| f.model.friends(i) > 0);
        let longest = (0..s.events.len()).max_by_key(|&i| s.events[i].title.len());
        for (state, ev) in [
            ("conflict", conflict),
            ("friends", friends),
            ("long", longest),
        ] {
            if let Some(event) = ev {
                v.push((
                    "detail",
                    state,
                    Screen::Detail(DetailState { event, scroll: 0 }),
                ));
            }
        }
        if let Some(event) = conflict {
            v.push((
                "detail",
                "scrolled",
                Screen::Detail(DetailState { event, scroll: 2 }),
            ));
        }
    }
    v.push(("info", "post1", Screen::Info(InfoState::default())));
    v.push((
        "info",
        "post2",
        Screen::Info(InfoState { post: 1, scroll: 0 }),
    ));
    v.push((
        "info",
        "media",
        Screen::Info(InfoState { post: 3, scroll: 0 }),
    ));
    for (state, k) in [
        ("nodata", EmptyKind::NoData),
        ("syncing", EmptyKind::Syncing),
        ("nothing", EmptyKind::NothingMine),
        ("nothingday", EmptyKind::NothingDay),
        ("noinfo", EmptyKind::NoInfo),
    ] {
        v.push(("empty", state, Screen::Empty(k)));
    }
    v
}
