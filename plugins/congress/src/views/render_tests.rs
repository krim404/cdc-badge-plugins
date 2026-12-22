//! \file
//! \brief Rendering tests of every screen over the fixture contexts.

use super::fixture::{self, at, Fixture, Lang, ManifestTr, Opts, DAYS};
use super::{help, EmptyKind, HelpTopic, Screen};
use crate::gfx::paint::Recorder;
use crate::gfx::text::Font;
use crate::i18n::Tr;
use crate::mine::alarms::AlarmError;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

const SDK_I18N_VALUE_MAX: usize = crate::consts::I18N_VALUE_MAX_BYTES;

fn ctx(o: Opts) -> Fixture {
    Fixture::new(&o)
}

fn ctx_at(h: u8, m: u8) -> Fixture {
    ctx(Opts {
        now: Some(at(DAYS[0], h, m)),
        ..Default::default()
    })
}

fn ctx_no_clock() -> Fixture {
    ctx(Opts {
        now: None,
        ..Default::default()
    })
}

fn ctx_conflict() -> Fixture {
    ctx(Opts::default())
}

fn ctx_fav_alarm_friends() -> Fixture {
    ctx(Opts::default())
}

fn en() -> ManifestTr {
    ManifestTr::new("en")
}

fn render(s: &Screen, c: &Fixture) -> Recorder {
    let mut r = Recorder::default();
    super::render(s, &c.cx(), &mut r);
    r
}

/// \brief Left text of the title row.
fn title(r: &Recorder) -> String {
    r.ops
        .iter()
        .find_map(|o| match o {
            crate::gfx::paint::Op::Text { x, y, s, .. }
                if *x == super::layout::HEADER_LEFT_X && *y == super::layout::HEADER_TEXT_Y =>
            {
                Some(s.clone())
            }
            _ => None,
        })
        .expect("title row text")
}

fn render_all(c: &Fixture) -> Vec<Recorder> {
    fixture::screens(c)
        .iter()
        .map(|(_, _, s)| render(s, c))
        .collect()
}

fn detail_of(title: &str) -> Screen {
    let f = ctx_conflict();
    Screen::Detail(super::DetailState {
        event: f.event(title),
        scroll: 0,
    })
}

fn day_screen() -> Screen {
    let f = ctx_fav_alarm_friends();
    Screen::Day(super::day_state(&f.cx(), 0))
}

fn contexts() -> Vec<Fixture> {
    contexts_in(&[Lang::En, Lang::De])
}

fn contexts_in(langs: &[Lang]) -> Vec<Fixture> {
    let base = Opts::default();
    let mut v = Vec::new();
    for &lang in langs {
        let o = Opts { lang, ..base };
        v.push(ctx(o));
        v.push(ctx(Opts { now: None, ..o }));
        v.push(ctx(Opts {
            long_titles: true,
            ..o
        }));
        v.push(ctx(Opts { desc: false, ..o }));
        v.push(ctx(Opts { mine: false, ..o }));
        v.push(ctx(Opts { info: false, ..o }));
        v.push(ctx(Opts {
            schedule: false,
            ..o
        }));
        v.push(ctx(Opts {
            syncing: true,
            schedule: false,
            ..o
        }));
        v.push(ctx(Opts {
            now: Some(at(20, 12, 0)),
            ..o
        }));
        v.push(ctx(Opts {
            now: Some(at(DAYS[1], 23, 50)),
            ..o
        }));
        v.push(ctx(Opts {
            now: Some(fixture::at(31, 12, 0)),
            ..o
        }));
        v.push(ctx(Opts { battery: None, ..o }));
    }
    v
}

#[test]
fn every_screen_in_bounds() {
    for c in contexts() {
        for r in render_all(&c) {
            r.assert_in_bounds();
        }
    }
}

#[test]
fn every_screen_fits_the_host_display_list() {
    for c in contexts() {
        for ((name, state, _), r) in fixture::screens(&c).iter().zip(render_all(&c)) {
            assert!(
                r.ops.len() <= crate::consts::CANVAS_DRAW_COMMANDS_MAX,
                "{name}/{state}: {} draw commands",
                r.ops.len()
            );
        }
    }
}

#[test]
fn every_screen_shows_clock() {
    for r in render_all(&ctx_at(14, 32)) {
        assert!(r.texts().contains(&"14:32".into()));
    }
}

#[test]
fn start_menu_without_clock() {
    let f = ctx_no_clock();
    let r = render(&Screen::Start(Default::default()), &f);
    assert!(r.texts().contains(&"--:--".into()));
    assert!(
        r.texts().contains(&"40C3 schedule".into()),
        "{:?}",
        r.texts()
    );
    let n = super::myday::items(&f.cx(), super::my_plan_day(&f.cx())).len();
    assert!(n > 0);
    let plan = alloc::format!("My plan ({n})");
    assert!(r.texts().contains(&plan), "{:?}", r.texts());
}

#[test]
fn start_menu_title_entries_and_footer() {
    for lang in [Lang::En, Lang::De] {
        let f = ctx(Opts {
            lang,
            ..Default::default()
        });
        let tr = ManifestTr::new(lang.code());
        let today = super::today_day(&f.cx()).unwrap();
        let n = super::myday::items(&f.cx(), today).len();
        assert!(n > 0);
        let texts = render(&Screen::Start(Default::default()), &f).texts();
        let want = [
            crate::i18n::fill(&tr.tr("title_start"), &[("label", "40C3")]),
            alloc::format!("{} ({n})", tr.tr("name_my_plan")),
            tr.tr("name_schedule"),
            tr.tr("start_info"),
            tr.tr("hint_start"),
        ];
        for w in want {
            assert!(texts.contains(&w), "{lang:?} {w}: {texts:?}");
        }
    }
    let de = ManifestTr::new("de");
    assert_eq!(de.tr("name_my_plan"), "Mein Plan");
    assert_eq!(de.tr("start_info"), "Info & Sync");
}

#[test]
fn start_menu_marks_the_selection() {
    let f = ctx(Opts::default());
    for sel in 0..super::StartEntry::ALL.len() {
        let r = render(&Screen::Start(super::StartState { sel }), &f);
        let inverted: Vec<String> = r
            .ops
            .iter()
            .filter_map(|o| match o {
                crate::gfx::paint::Op::Text {
                    s,
                    font: Font::Bold9,
                    inverted: true,
                    ..
                } => Some(s.clone()),
                _ => None,
            })
            .collect();
        let label = super::start::label(&f.cx(), super::StartEntry::ALL[sel]);
        assert_eq!(inverted, [label]);
    }
}

#[test]
fn every_screen_names_itself_in_the_title_row() {
    let tr = en();
    let f = ctx(Opts::default());
    for (screen, _, s) in fixture::screens(&f) {
        let name = match screen {
            "start" => tr.tr("title_start").replace("{label}", "40C3"),
            "day" => tr.tr("name_schedule"),
            "myday" => tr.tr("name_my_plan"),
            "info" => tr.tr("name_info"),
            "detail" => tr.tr("name_talk"),
            _ => tr.tr("title_plugin"),
        };
        let left = title(&render(&s, &f));
        assert!(left.starts_with(&name), "{screen}: {left}");
    }
}

#[test]
fn schedule_title_names_the_day_and_footer_the_position() {
    let f = ctx(Opts::default());
    let st = super::schedule_open(&f.cx());
    let position = alloc::format!("{}/{}", st.sel + 1, st.list.len());
    assert!(st.list.len() > super::layout::DAY_ROWS);
    let r = render(&Screen::Day(st), &f);
    assert_eq!(title(&r), "Schedule · Mon 12/28");
    assert!(r.texts().contains(&en().tr("hint_day")), "{:?}", r.texts());
    assert!(r.texts().contains(&position), "{:?}", r.texts());
}

#[test]
fn running_event_has_an_inverted_start_time() {
    let f = ctx_at(14, 32);
    let mut st = super::schedule_open(&f.cx());
    let running = st.list[st.sel];
    let time = super::hhmm(&f.cx(), f.model.schedule().unwrap().events[running].start);
    let time_inverted = |r: &Recorder| {
        r.ops.iter().find_map(|o| match o {
            crate::gfx::paint::Op::Text { s, inverted, .. } if *s == time => Some(*inverted),
            _ => None,
        })
    };
    let box_w = super::layout::ROW_TIME_BOX_W;
    let selected = render(&Screen::Day(st.clone()), &f);
    assert_eq!(time_inverted(&selected), Some(false));
    st.sel += 1;
    let unselected = render(&Screen::Day(st), &f);
    assert_eq!(time_inverted(&unselected), Some(true));
    assert!(unselected.ops.iter().any(
        |o| matches!(o, crate::gfx::paint::Op::Rect { x: 0, w, filled: true, .. } if *w == box_w)
    ));
}

#[test]
fn conflict_box_in_detail() {
    let r = render(&detail_of(fixture::CONFLICT_TITLE), &ctx_conflict());
    assert!(r.texts().iter().any(|t| t.starts_with("! ")));
}

#[test]
fn no_display_text_in_code() {
    for c in contexts_in(&[Lang::Keys]) {
        for r in render_all(&c) {
            for t in r.texts() {
                assert!(
                    !t.chars().any(|c| c.is_alphabetic()) || t.starts_with('['),
                    "display text in code: {t:?}"
                );
            }
        }
    }
}

#[test]
fn list_symbols() {
    let r = render(&day_screen(), &ctx_fav_alarm_friends());
    assert!(r.texts().contains(&"*".into()));
}

#[test]
fn alt_names_the_symbols_and_the_timeline() {
    let f = ctx_fav_alarm_friends();
    let alt = |s: &Screen| super::render(s, &f.cx(), &mut Recorder::default());
    let named = alt(&day_screen()).unwrap_or_default();
    for word in ["favorite", "alarm set", "My day:"] {
        assert!(named.contains(word), "{named:?} lacks {word:?}");
    }
    let Screen::Day(mut st) = day_screen() else {
        unreachable!()
    };
    let first = alt(&Screen::Day(st.clone()));
    st.sel += 1;
    assert_ne!(
        alt(&Screen::Day(st)),
        first,
        "scrolling names the selected event"
    );
}

/// \brief Records every key it is asked for.
struct RecordingTr(RefCell<Vec<String>>);

impl Tr for RecordingTr {
    fn tr(&self, key: &str) -> String {
        self.0.borrow_mut().push(key.to_string());
        alloc::format!("[{key}]")
    }
}

fn used_keys() -> Vec<String> {
    let rec = RecordingTr(RefCell::new(Vec::new()));
    for f in contexts() {
        let cx = super::Cx { tr: &rec, ..f.cx() };
        for (_, _, s) in fixture::screens(&f) {
            super::render(&s, &cx, &mut Recorder::default());
        }
    }
    for t in crate::app::HELP_TOPICS {
        help(&rec, t);
    }
    for e in [
        AlarmError::ClockUnset,
        AlarmError::Full,
        AlarmError::TooLate,
        AlarmError::Save,
        AlarmError::Host(0),
    ] {
        rec.tr(e.text_key());
    }
    for (id, _) in crate::gfx::icons::WEATHER_16X16 {
        rec.tr(&super::info::weather_key(id));
    }
    for wd in 0..7 {
        rec.tr(&alloc::format!("wd_{wd}"));
    }
    let mut keys = rec.0.into_inner();
    keys.sort();
    keys.dedup();
    keys
}

#[test]
fn every_used_i18n_key_exists_in_en_and_de() {
    let keys = used_keys();
    assert!(keys.iter().any(|k| k == "hint_clock_settings"));
    for lang in ["en", "de"] {
        let tr = ManifestTr::new(lang);
        for k in &keys {
            assert!(
                tr.entries().iter().any(|(key, _)| key == k),
                "missing {lang} key {k}"
            );
        }
    }
}

#[test]
fn clock_hint_on_info_is_complete() {
    for lang in [Lang::En, Lang::De] {
        let f = ctx(Opts {
            lang,
            now: None,
            ..Default::default()
        });
        let r = render(&Screen::Info(Default::default()), &f);
        let hint = ManifestTr::new(lang.code()).tr("hint_clock_settings");
        let block: Vec<String> = r
            .ops
            .iter()
            .filter_map(|o| match o {
                crate::gfx::paint::Op::Text {
                    x,
                    s,
                    font: Font::Small,
                    ..
                } if *x == super::layout::INFO_CD_X && !s.is_empty() => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(block.join(" "), hint, "{lang:?}");
    }
}

#[test]
fn i18n_values_fit_the_sdk_lookup_buffer() {
    for lang in ["en", "de"] {
        for (k, v) in ManifestTr::new(lang).entries() {
            assert!(
                v.len() <= SDK_I18N_VALUE_MAX,
                "{lang} {k} is {} bytes",
                v.len()
            );
        }
    }
}

#[test]
fn help_mentions_timeline_on_schedule_screens() {
    let tr = en();
    let legend = tr.tr("help_timeline");
    for t in [HelpTopic::Day, HelpTopic::Detail, HelpTopic::MyDay] {
        let (title, body) = help(&tr, t);
        assert!(!title.is_empty());
        assert!(body.contains(&legend));
    }
    for t in [HelpTopic::Start, HelpTopic::Info] {
        assert!(!help(&tr, t).1.contains(&legend));
    }
}

#[test]
fn bold_text_uses_font_sizes_of_the_contract() {
    for c in contexts() {
        for r in render_all(&c) {
            for op in &r.ops {
                if let crate::gfx::paint::Op::Text { font, .. } = op {
                    assert!(matches!(font, Font::Small | Font::Bold9 | Font::Bold18));
                }
            }
        }
    }
}

#[test]
fn info_post_meta_names_the_account() {
    let r = render(&Screen::Info(Default::default()), &ctx_at(14, 32));
    let account = alloc::format!("@{} · ", fixture::ACCOUNT);
    assert!(
        r.texts().iter().any(|t| t.starts_with(&account)),
        "{:?}",
        r.texts()
    );
}

#[test]
fn empty_day_list_shows_the_empty_state() {
    let f = ctx(Opts::default());
    let r = render(&Screen::Day(Default::default()), &f);
    assert!(
        r.texts().contains(&en().tr("empty_nothing_day")),
        "{:?}",
        r.texts()
    );
}

#[test]
fn empty_my_plan_shows_the_key_footer() {
    for lang in [Lang::En, Lang::De] {
        let tr = ManifestTr::new(lang.code());
        let f = ctx(Opts {
            lang,
            ..Default::default()
        });
        let r = render(&Screen::Empty(EmptyKind::NothingMine), &f);
        let texts = r.texts();
        assert!(texts.contains(&tr.tr("empty_nothing_mine")), "{texts:?}");
        assert!(texts.contains(&tr.tr("hint_empty")), "{texts:?}");
    }
}

#[test]
fn info_header_names_the_congress_through_i18n() {
    assert!(used_keys().iter().any(|k| k == "congress_label"));
    let r = render(&Screen::Info(Default::default()), &ctx_at(14, 32));
    assert!(
        r.texts().iter().any(|t| t.starts_with("Info · 40C3")),
        "{:?}",
        r.texts()
    );
}

#[test]
fn syncing_keeps_every_title_and_shows_in_the_title_row() {
    let tr = en();
    let busy = ctx(Opts {
        syncing: true,
        ..Default::default()
    });
    let f = ctx(Opts::default());
    let sync = tr.tr("header_syncing");
    for ((_, _, s), (_, _, idle)) in fixture::screens(&busy).iter().zip(fixture::screens(&f)) {
        let (r, idle) = (render(s, &busy), render(&idle, &f));
        assert!(r.texts().contains(&sync), "{:?}", r.texts());
        assert!(!idle.texts().contains(&sync), "{:?}", idle.texts());
        assert_eq!(title(&r), title(&idle));
    }
}

#[test]
fn detail_scroll_ends_on_the_last_description_line() {
    let f = ctx_fav_alarm_friends();
    for title in [fixture::CONFLICT_TITLE, fixture::FRIENDS_TITLE] {
        let event = f.event(title);
        let mut s = Screen::Detail(super::DetailState { event, scroll: 0 });
        for _ in 0..100 {
            super::key(&mut s, &f.cx(), super::Key::Digit(8));
        }
        let Screen::Detail(st) = &s else { panic!() };
        let lines = crate::gfx::text::wrap(
            f.model.desc(event),
            super::layout::DETAIL_DESC_W,
            Font::Small,
            usize::MAX,
        );
        let visible = super::detail::desc_visible(&f.cx(), event);
        assert!(lines.len() > visible, "{title}: {} lines", lines.len());
        assert_eq!(lines.len() - st.scroll, visible, "{title}");
        let r = render(&s, &f);
        assert!(r.texts().contains(lines.last().unwrap()), "{title}");
    }
}
