//! \file
//! \brief PNG previews of every canvas screen in English and German for
//! design review, drawn with the congress preview painter (firmware fonts).
//!
//! Run with `cargo test -p badge_finder --features preview -- --ignored previews`;
//! the files land in `target/preview`.

extern crate std;

use crate::bearing::{Confidence, Step};
use crate::estimate::{Trend, BEARING_SLOTS};
use crate::gfx::{Bitmap, Font, Painter};
use crate::home::{HomeList, HomeNav};
use crate::scan::{ApSighting, BadgeSighting, Nearby};
use crate::seek::{Ap, Freshness, Peer, Source, Stats, HISTORY_LEN};
use crate::strings::Tr;
use crate::view_bearing::BearingData;
use crate::view_findme::FindMeData;
use crate::view_home::HomeData;
use crate::view_seek::{SeekData, WaitData};
use crate::{view_bearing, view_findme, view_home, view_seek};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use congress::gfx::preview::BitmapPainter;
use congress::gfx::{Font as CFont, Painter as CPainter};
use std::collections::HashMap;

const MANIFEST_DIR: &str = env!("CARGO_MANIFEST_DIR");
const OUT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/preview");
const PNG_SCALE: u32 = 3;

/// \brief Translations of one language read from the manifest and lang file.
struct FileTr(HashMap<String, String>);

impl FileTr {
    fn load(lang: &str) -> Self {
        let read = |name: &str| {
            let text = std::fs::read_to_string(format!("{MANIFEST_DIR}/{name}")).unwrap();
            serde_json::from_str::<serde_json::Value>(&text).unwrap()
        };
        let meta = read("meta.json");
        let mut map: HashMap<String, String> = meta["i18n"]["strings"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), String::from(v["en"].as_str().unwrap())))
            .collect();
        if lang != "en" {
            let langs = read("badge_finder.lang.json");
            for (k, v) in langs["translations"][lang].as_object().unwrap() {
                map.insert(k.clone(), String::from(v.as_str().unwrap()));
            }
        }
        Self(map)
    }
}

impl Tr for FileTr {
    fn tr<'a>(&'a self, key: &'a str) -> &'a str {
        self.0.get(key).map_or(key, String::as_str)
    }
}

/// \brief The congress preview painter behind this plugin's painter trait.
struct Png(BitmapPainter);

impl Painter for Png {
    fn text(&mut self, x: i16, y: i16, s: &str, font: Font, inverted: bool) {
        let font = match font {
            Font::Small => CFont::Small,
            Font::Bold9 => CFont::Bold9,
            Font::Bold12 => CFont::Bold12,
            Font::Bold18 => CFont::Bold18,
            Font::Bold24 => CFont::Bold24,
        };
        self.0.text(x, y, s, font, inverted);
    }
    fn rect(&mut self, x: i16, y: i16, w: i16, h: i16, filled: bool) {
        self.0.rect(x, y, w, h, filled);
    }
    fn hline(&mut self, x: i16, y: i16, w: i16) {
        self.0.hline(x, y, w);
    }
    fn bitmap(&mut self, x: i16, y: i16, bmp: &Bitmap) {
        self.0.bitmap(x, y, bmp.w, bmp.h, &bmp.data);
    }
    fn set_ink_white(&mut self, white: bool) {
        self.0.set_ink_white(white);
    }
}

/// \brief A score curve that climbs with dips, gaps at the start.
fn history(end: u8) -> Vec<Option<u8>> {
    (0..HISTORY_LEN)
        .map(|i| {
            let i = i as u32;
            (i >= 6).then(|| {
                let base = u32::from(end) * i / HISTORY_LEN as u32;
                let wobble = (i * 37 % 11) as i32 - 5;
                (base as i32 + wobble).clamp(0, 100) as u8
            })
        })
        .collect()
}

/// Names and RSSI of the devices in the home previews.
const PEOPLE: [(&str, i8); 9] = [
    ("krim", -48),
    ("Alice", -63),
    ("bob_42", -71),
    ("Jürgen", -80),
    ("Chaos Mate", -88),
    ("eve", -58),
    ("Mallory", -93),
    ("Trent", -67),
    ("Peggy", -76),
];
/// Find-me codes in the home previews.
const CODES: [&[u8; 4]; 6] = [b"7K2Q", b"M4XT", b"Z9AB", b"3HJP", b"QR5W", b"B2C8"];

/// \brief `aps` find-me APs and `badges` badges as the scans would see them.
fn nearby(aps: usize, badges: usize) -> Nearby {
    let mut n = Nearby::default();
    let ssids: Vec<String> = (0..aps)
        .map(|i| {
            let code = core::str::from_utf8(CODES[i]).unwrap();
            format!("FM:{code}:{}", PEOPLE[i].0)
        })
        .collect();
    let seen: Vec<ApSighting> = ssids
        .iter()
        .enumerate()
        .map(|(i, ssid)| ApSighting {
            ssid,
            ap: Ap {
                bssid: [i as u8; 6],
                channel: 6,
            },
            rssi: PEOPLE[i].1,
        })
        .collect();
    n.merge_aps(&seen);
    let seen: Vec<BadgeSighting> = (0..badges)
        .map(|i| BadgeSighting {
            peer: Peer {
                addr: [0x40 + i as u8; 6],
                addr_type: 0,
            },
            name: if i == 2 {
                ""
            } else {
                PEOPLE[PEOPLE.len() - 1 - i].0
            },
            rssi: PEOPLE[i].1,
        })
        .collect();
    n.merge_badges(&seen);
    n
}

fn seek<'a>(h: &'a [Option<u8>], score: Option<u8>, source: Source, trend: Trend) -> SeekData<'a> {
    SeekData {
        code: (source != Source::Ble).then_some(b"7K2Q"),
        name: "krim",
        source: score.map(|_| source),
        freshness: if score.is_some() {
            Freshness::Live
        } else {
            Freshness::Lost
        },
        score,
        trend,
        history: h,
        details: None,
        can_request: source == Source::Ble,
    }
}

fn save(name: &str, lang: &str, draw: impl FnOnce(&mut Png)) {
    let mut p = Png(BitmapPainter::new());
    draw(&mut p);
    assert!(p.0.ink_count() > 0);
    let path = format!("{OUT_DIR}/badge_finder-{name}-{lang}.png");
    p.0.save_png(&path, PNG_SCALE).unwrap();
    std::println!("{path}");
}

#[test]
#[ignore = "previews"]
fn previews() {
    for lang in ["en", "de"] {
        let tr = FileTr::load(lang);
        // (name, find-me APs, badges, selection steps down from the tile)
        let homes: [(&str, usize, usize, usize); 4] = [
            ("home-empty", 0, 0, 0),
            ("home-few", 2, 2, 0),
            ("home-many", 6, 9, 0),
            ("home-scrolled", 6, 9, 10),
        ];
        for (name, aps, badges, steps) in homes {
            let n = nearby(aps, badges);
            save(name, lang, |p| {
                let list = HomeList::new(&n, &tr);
                let mut nav = HomeNav::default();
                for _ in 0..steps {
                    nav.step(&list, true);
                }
                let d = HomeData {
                    title: "Badge Finder",
                    list: &list,
                    selected: nav.selected(),
                    top: nav.top(),
                };
                view_home::render(&d, &tr, p);
            });
        }
        save("findme", lang, |p| {
            let d = FindMeData {
                code: b"7K2Q",
                name: "krim",
            };
            view_findme::render(&d, &tr, p);
        });
        let cases: [(&str, Option<u8>, Source, Trend); 5] = [
            ("seek-far", Some(18), Source::Ftm, Trend::Colder),
            ("seek-close", Some(57), Source::Ftm, Trend::Warmer),
            ("seek-there", Some(93), Source::Ftm, Trend::Steady),
            ("seek-ble", Some(38), Source::Ble, Trend::Warmer),
            ("seek-lost", None, Source::Ftm, Trend::Steady),
        ];
        for (name, score, source, trend) in cases {
            let h = history(score.unwrap_or(30));
            save(name, lang, |p| {
                view_seek::render(&seek(&h, score, source, trend), &tr, p)
            });
        }
        let h = history(70);
        save("seek-details", lang, |p| {
            let mut d = seek(&h, Some(66), Source::Ftm, Trend::Warmer);
            d.details = Some(Stats {
                rate_tenths: 9,
                ftm_success_pct: Some(83),
                dbm: Some(-58),
            });
            view_seek::render(&d, &tr, p);
        });
        let waits = [
            ("wait-request", true, false),
            ("wait-delivered", true, true),
            ("wait-code", false, false),
        ];
        for (name, request, delivered) in waits {
            save(name, lang, |p| {
                let d = WaitData {
                    code: b"7K2Q",
                    name: "krim",
                    request,
                    delivered,
                    seconds_left: 63,
                    total_seconds: 90,
                };
                view_seek::render_wait(&d, &tr, p);
            });
        }
        type Case = (&'static str, Step, usize, Option<(usize, Confidence)>);
        let steps: [Case; 5] = [
            ("bearing-intro", Step::Intro, 0, None),
            (
                "bearing-measuring",
                Step::Collecting {
                    slot: 3,
                    since_ms: 0,
                },
                3,
                None,
            ),
            ("bearing-turn", Step::Turn { slot: 3 }, 4, None),
            (
                "bearing-clear",
                Step::Done,
                BEARING_SLOTS,
                Some((3, Confidence::Clear)),
            ),
            (
                "bearing-uncertain",
                Step::Done,
                BEARING_SLOTS,
                Some((6, Confidence::Uncertain)),
            ),
        ];
        for (name, step, measured, result) in steps {
            save(name, lang, |p| {
                let d = BearingData {
                    code: Some(b"7K2Q"),
                    name: "krim",
                    step,
                    measured,
                    elapsed_ms: 1800,
                    starved: false,
                    result,
                };
                view_bearing::render(&d, &tr, p);
            });
        }
    }
}
