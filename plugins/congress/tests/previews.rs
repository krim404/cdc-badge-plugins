//! \file
//! \brief PNG previews of every screen and state in German and English for design review.
//!
//! Run with `cargo test -p congress --features preview -- --ignored previews`.

#![cfg(feature = "preview")]

use congress::gfx::preview::BitmapPainter;
use congress::views::fixture::{at, screens, Fixture, Lang, Opts, DAYS};
use congress::views::render;

const OUT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/preview");
const PNG_SCALE: u32 = 3;

/// \brief Data context, then (screen, state in the fixture, state in the file name); `None` takes every screen.
type Case = (
    Opts,
    Option<&'static [(&'static str, &'static str, &'static str)]>,
);

fn cases(lang: Lang) -> Vec<Case> {
    let o = Opts {
        lang,
        ..Default::default()
    };
    vec![
        (o, None),
        (
            Opts { now: None, ..o },
            Some(&[
                ("start", "sel0", "noclock"),
                ("day", "open", "noclock"),
                ("myday", "open", "noclock"),
                ("detail", "conflict", "noclock"),
                ("info", "post1", "noclock"),
            ]),
        ),
        (
            Opts {
                long_titles: true,
                ..o
            },
            Some(&[
                ("day", "open", "long"),
                ("myday", "open", "long"),
                ("detail", "long", "long"),
            ]),
        ),
        (
            Opts { desc: false, ..o },
            Some(&[("detail", "conflict", "nodesc")]),
        ),
        (
            Opts { mine: false, ..o },
            Some(&[
                ("start", "sel0", "nothing"),
                ("myday", "open", "nothing"),
                ("day", "open", "nomine"),
            ]),
        ),
        (
            Opts {
                now: Some(at(20, 12, 0)),
                ..o
            },
            Some(&[
                ("info", "post1", "before"),
                ("start", "sel0", "before"),
                ("day", "open", "before"),
                ("myday", "open", "before"),
            ]),
        ),
        (
            Opts {
                now: Some(at(DAYS[0], 18, 0)),
                ..o
            },
            Some(&[("myday", "open", "evening"), ("day", "open", "evening")]),
        ),
        (
            Opts {
                now: Some(at(DAYS[1], 23, 30)),
                ..o
            },
            Some(&[("myday", "open", "late"), ("day", "open", "late")]),
        ),
        (
            Opts {
                now: Some(at(31, 12, 0)),
                ..o
            },
            Some(&[("info", "post1", "after"), ("day", "open", "after")]),
        ),
        (
            Opts {
                schedule: false,
                info: false,
                ..o
            },
            Some(&[
                ("start", "sel0", "nodata"),
                ("day", "open", "nodata"),
                ("info", "post1", "noinfo"),
            ]),
        ),
        (
            Opts {
                schedule: false,
                info: false,
                syncing: true,
                ..o
            },
            Some(&[("start", "sel0", "syncing"), ("day", "open", "syncing")]),
        ),
    ]
}

#[test]
#[ignore = "previews"]
fn previews() {
    let mut written = 0;
    for lang in [Lang::De, Lang::En] {
        for (opts, picks) in cases(lang) {
            let f = Fixture::new(&opts);
            for (screen, state, s) in screens(&f) {
                let out = match picks {
                    None => state,
                    Some(p) => match p.iter().find(|(a, b, _)| *a == screen && *b == state) {
                        Some((_, _, out)) => out,
                        None => continue,
                    },
                };
                let mut b = BitmapPainter::new();
                render(&s, &f.cx(), &mut b);
                assert!(b.ink_count() > 0);
                let path = format!("{OUT_DIR}/congress-{screen}-{out}-{}.png", lang.code());
                b.save_png(&path, PNG_SCALE).unwrap();
                println!("{path}");
                written += 1;
            }
        }
    }
    assert!(written > 0);
}
