//! \file
//! \brief Seek screen: which badge is searched, a segmented strength bar, the
//! proximity level, a trend icon and the score of the last minute, or the
//! details panel; plus the screen shown while waiting for a find-me AP.

use crate::estimate::{level, Code, Level, Trend};
use crate::gfx::{fitting_font, text_centered, truncate, width, Font, Painter, SCREEN_W};
use crate::seek::{Freshness, Source, Stats};
use crate::strings::{fill, Tr};
use crate::widgets::{
    code_str, footer, header, header_right, header_with_right, progress, sparkline, strength_bar,
    strength_bar_width, tag, tag_width, trend_icon, HEADER_H, MARGIN, SEG_MAX_H, TREND_ICON,
};
use alloc::format;
use alloc::string::{String, ToString};
use cdc_badge_plugin::describe;
use cdc_badge_plugin::msg::SendFailure;

/// Bottom of the strength bar.
const BAR_BOTTOM: i16 = HEADER_H + 5 + SEG_MAX_H;
/// Top of the level row.
const LEVEL_Y: i16 = 54;
/// Height of the level row.
const LEVEL_H: i16 = 31;
/// Gap between the level text and the trend icon.
const LEVEL_GAP: i16 = 8;
/// Fonts of the level text, largest first.
const LEVEL_FONTS: [Font; 3] = [Font::Bold18, Font::Bold12, Font::Bold9];
/// Top of the sparkline.
const LOWER_Y: i16 = 88;
/// Height of the sparkline.
const SPARK_H: i16 = 22;
/// Top of the sparkline label.
const SPARK_LABEL_Y: i16 = 95;
/// Top of the details panel.
const DETAIL_Y: i16 = 86;
/// Line pitch of the details panel.
const DETAIL_PITCH: i16 = 9;
/// Left edge of the second details column.
const DETAIL_COL2_X: i16 = 160;
/// Top of the header tag.
const TAG_Y: i16 = 3;
/// Gap between the freshness text and the source tag.
const TAG_GAP: i16 = 4;
/// Top of the main line of the waiting screen.
const WAIT_MAIN_Y: i16 = 30;
/// Top of the hint line of the waiting screen.
const WAIT_HINT_Y: i16 = 58;
/// Top of the waiting progress bar.
const WAIT_BAR_Y: i16 = 74;
/// Height of the waiting progress bar.
const WAIT_BAR_H: i16 = 12;
/// Inset of the waiting progress bar from the screen edges.
const WAIT_BAR_INSET: i16 = 24;
/// Top of the seconds below the waiting progress bar.
const WAIT_SECONDS_Y: i16 = 92;
/// Tenths per unit.
const TENTHS: u32 = 10;

/// \brief Content of the seek screen.
pub struct SeekData<'a> {
    pub code: Option<&'a Code>,
    pub name: &'a str,
    pub source: Option<Source>,
    pub freshness: Freshness,
    pub score: Option<u8>,
    pub trend: Trend,
    pub history: &'a [Option<u8>],
    /// Shows the details panel in place of the sparkline.
    pub details: Option<Stats>,
    /// The target is a BLE badge that can be asked to start Find me.
    pub can_request: bool,
}

/// \brief Content of the waiting screen.
pub struct WaitData<'a> {
    pub code: &'a Code,
    pub name: &'a str,
    /// Waits for the answer to a request, not for a typed code.
    pub request: bool,
    /// The request reached the other badge.
    pub delivered: bool,
    pub seconds_left: u32,
    pub total_seconds: u32,
}

/// \brief i18n key of a proximity level.
pub fn level_key(l: Level) -> &'static str {
    match l {
        Level::RightHere => "lvl_there",
        Level::VeryClose => "lvl_very_close",
        Level::Close => "lvl_close",
        Level::Nearby => "lvl_nearby",
        Level::Far => "lvl_far",
        Level::NoSignal => "lvl_none",
    }
}

/// \brief Alt text of the seek screen: the strength bar out of 100 and the
///        trend icon in words.
pub fn seek_alt(score: Option<u8>, trend: Trend, tr: &dyn Tr) -> String {
    let Some(score) = score else {
        return String::from(tr.tr(level_key(Level::NoSignal)));
    };
    let strength = fill(tr.tr("a11y_strength"), &score.to_string());
    let trend = tr.tr(match trend {
        Trend::Warmer => "a11y_warmer",
        Trend::Colder => "a11y_colder",
        Trend::Steady => "a11y_steady",
    });
    describe::words(&[strength.as_str(), trend])
}

/// \brief i18n key of the toast for a request that was not delivered.
pub fn failure_key(f: SendFailure) -> &'static str {
    match f {
        SendFailure::Declined => "req_declined",
        SendFailure::NoHandler => "req_no_plugin",
        SendFailure::Unconfirmed => "req_unconfirmed",
        SendFailure::Timeout | SendFailure::Disconnected => "req_unreachable",
        SendFailure::Cancelled => "req_cancelled",
        SendFailure::Busy | SendFailure::PeerSending => "req_retry",
        SendFailure::PairFailed | SendFailure::Refused | SendFailure::Other(_) => "req_failed",
    }
}

/// \brief Short label of a score source.
pub fn source_label(s: Source) -> &'static str {
    match s {
        Source::Ftm => "FTM",
        Source::Wifi => "WiFi",
        Source::Ble => "BLE",
    }
}

fn freshness_text(f: Freshness, tr: &dyn Tr) -> String {
    match f {
        Freshness::Live => String::from(tr.tr("live")),
        Freshness::Age(s) => fill(tr.tr("seconds_ago"), &format!("{s}")),
        Freshness::Lost => String::from(tr.tr("lost")),
    }
}

/// \brief Header with code, name, freshness and the source tag; inverted
/// while the target is right here.
fn seek_header<P: Painter + ?Sized>(p: &mut P, d: &SeekData, tr: &dyn Tr, there: bool) {
    let fresh = freshness_text(d.freshness, tr);
    let label = d.source.map(source_label);
    let tag_w = label.map_or(0, |l| tag_width(l) + TAG_GAP);
    header(
        p,
        d.code.map(code_str).unwrap_or(""),
        d.name,
        tag_w + width(&fresh, Font::Small),
        there,
    );
    let mut right = SCREEN_W - MARGIN;
    if let Some(label) = label {
        right = if there {
            header_right(p, right, label, true)
        } else {
            tag(p, right, TAG_Y, label, true)
        } - TAG_GAP;
    }
    header_right(p, right, &fresh, there);
}

fn details<P: Painter + ?Sized>(p: &mut P, s: &Stats, d: &SeekData, tr: &dyn Tr) {
    let source = d
        .source
        .map(|s| {
            tr.tr(match s {
                Source::Ftm => "src_ftm",
                Source::Wifi => "src_wifi",
                Source::Ble => "src_ble",
            })
        })
        .unwrap_or("-");
    let rate = format!("{}.{}", s.rate_tenths / TENTHS, s.rate_tenths % TENTHS);
    let success = s
        .ftm_success_pct
        .map_or(String::from("-"), |v| format!("{v} %"));
    let dbm = s.dbm.map_or(String::from("-"), |v| format!("{v} dBm"));
    let score = d.score.map_or(String::from("-"), |v| format!("{v}/100"));
    let left = [
        format!("{}: {source}", tr.tr("det_source")),
        format!("{}: {rate}", tr.tr("det_rate")),
        format!("{}: {success}", tr.tr("det_ftm_ok")),
    ];
    let right = [
        format!("{}: {dbm}", tr.tr("det_rssi")),
        format!("{}: {score}", tr.tr("det_score")),
    ];
    for (i, line) in left.iter().enumerate() {
        p.text(
            MARGIN,
            DETAIL_Y + i as i16 * DETAIL_PITCH,
            line,
            Font::Small,
            false,
        );
    }
    for (i, line) in right.iter().enumerate() {
        p.text(
            DETAIL_COL2_X,
            DETAIL_Y + i as i16 * DETAIL_PITCH,
            line,
            Font::Small,
            false,
        );
    }
}

/// \brief Draws the seek screen.
pub fn render<P: Painter + ?Sized>(d: &SeekData, tr: &dyn Tr, p: &mut P) {
    let lvl = level(d.score);
    let there = lvl == Level::RightHere;
    seek_header(p, d, tr, there);

    strength_bar(
        p,
        (SCREEN_W - strength_bar_width()) / 2,
        BAR_BOTTOM,
        d.score,
    );

    let text_w = SCREEN_W - 2 * MARGIN - TREND_ICON - LEVEL_GAP;
    let label = tr.tr(level_key(lvl));
    let font = fitting_font(label, text_w, &LEVEL_FONTS);
    let label = truncate(label, text_w, font);
    let text_y = LEVEL_Y + (LEVEL_H - font.cell_height()) / 2;
    let icon_x = SCREEN_W - MARGIN - TREND_ICON;
    if there {
        p.rect(0, LEVEL_Y - 1, SCREEN_W, LEVEL_H + 2, true);
        p.text(MARGIN, text_y, &label, font, true);
    } else {
        p.text(MARGIN, text_y, &label, font, false);
    }
    if d.score.is_some() {
        p.set_ink_white(there);
        p.bitmap(icon_x, LEVEL_Y, &trend_icon(d.trend));
        p.set_ink_white(false);
    }

    match &d.details {
        Some(s) => details(p, s, d, tr),
        None => {
            let spark = sparkline(d.history, SPARK_H);
            p.text(
                MARGIN,
                SPARK_LABEL_Y,
                tr.tr("last_minute"),
                Font::Small,
                false,
            );
            p.bitmap(SCREEN_W - MARGIN - spark.w, LOWER_Y, &spark);
        }
    }

    footer(
        p,
        tr.tr(if d.can_request {
            "hint_seek_ble"
        } else {
            "hint_seek"
        }),
    );
}

/// \brief Draws the waiting screen.
pub fn render_wait<P: Painter + ?Sized>(d: &WaitData, tr: &dyn Tr, p: &mut P) {
    let code = code_str(d.code);
    header_with_right(p, code, d.name, tr.tr("waiting_tag"));
    let (main, hint) = match (d.request, d.delivered) {
        (true, true) => (
            String::from(tr.tr("req_delivered")),
            fill(tr.tr("wait_hint_delivered"), d.name),
        ),
        (true, false) => (
            fill(tr.tr("waiting_for"), d.name),
            String::from(tr.tr("wait_hint_request")),
        ),
        (false, _) => (
            fill(tr.tr("looking_for"), code),
            String::from(tr.tr("wait_hint_code")),
        ),
    };
    let w = SCREEN_W - 2 * MARGIN;
    let font = fitting_font(&main, w, &[Font::Bold12, Font::Bold9, Font::Small]);
    text_centered(p, MARGIN, w, WAIT_MAIN_Y, &main, font);
    text_centered(p, MARGIN, w, WAIT_HINT_Y, &hint, Font::Small);
    progress(
        p,
        WAIT_BAR_INSET,
        WAIT_BAR_Y,
        SCREEN_W - 2 * WAIT_BAR_INSET,
        WAIT_BAR_H,
        d.seconds_left,
        d.total_seconds,
    );
    let secs = fill(tr.tr("seconds_left"), &format!("{}", d.seconds_left));
    text_centered(p, MARGIN, w, WAIT_SECONDS_Y, &secs, Font::Small);
    footer(p, tr.tr("hint_cancel"));
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::gfx::{Op, Recorder, SCREEN_H};
    use crate::seek::HISTORY_LEN;
    use crate::strings::test_support::KeyTr;
    use alloc::vec;

    /// Draw calls a frame may use, well below the 128 of the canvas.
    const DRAW_BUDGET: usize = 64;
    /// Text bytes a frame may use, below the 2 KiB of the canvas.
    const TEXT_BUDGET: usize = 1024;
    /// Bitmap bytes a frame may use, below the 8 KiB of the canvas.
    const BITMAP_BUDGET: usize = 6 * 1024;

    /// \brief Panics when a frame reaches outside the screen or past the
    /// display-list budget.
    pub fn assert_frame_ok(r: &Recorder) {
        assert!(r.ops.len() <= DRAW_BUDGET, "{} draw calls", r.ops.len());
        let text: usize = r.texts().iter().map(|t| t.len()).sum();
        assert!(text <= TEXT_BUDGET, "{text} text bytes");
        let mut bitmap = 0;
        for op in &r.ops {
            let (x, y, w, h) = op.bounds();
            assert!(
                x >= 0 && y >= 0 && x + w <= SCREEN_W && y + h <= SCREEN_H,
                "out of bounds: {op:?}"
            );
            if let Op::Bitmap { bmp, .. } = op {
                bitmap += bmp.data.len();
            }
        }
        assert!(bitmap <= BITMAP_BUDGET, "{bitmap} bitmap bytes");
    }

    fn data<'a>(history: &'a [Option<u8>], score: Option<u8>) -> SeekData<'a> {
        SeekData {
            code: Some(b"7K2Q"),
            name: "krim",
            source: Some(Source::Ftm),
            freshness: Freshness::Live,
            score,
            trend: Trend::Warmer,
            history,
            details: None,
            can_request: true,
        }
    }

    #[test]
    fn seek_frames() {
        let history = vec![Some(40); HISTORY_LEN];
        for score in [None, Some(10), Some(50), Some(90)] {
            let mut r = Recorder::default();
            render(&data(&history, score), &KeyTr, &mut r);
            assert_frame_ok(&r);
            assert!(r.texts().contains(&"7K2Q"));
        }
        let mut d = data(&history, Some(60));
        d.details = Some(Stats {
            rate_tenths: 42,
            ftm_success_pct: Some(87),
            dbm: Some(-61),
        });
        let mut r = Recorder::default();
        render(&d, &KeyTr, &mut r);
        assert_frame_ok(&r);
        assert!(r.texts().iter().any(|t| t.contains("4.2")));
        assert!(!r
            .texts()
            .iter()
            .any(|t| t.contains(" m") || t.contains("cm")));
    }

    #[test]
    fn there_inverts_header() {
        let history = vec![None; HISTORY_LEN];
        let mut r = Recorder::default();
        render(&data(&history, Some(95)), &KeyTr, &mut r);
        assert_eq!(
            r.ops[0],
            Op::Rect {
                x: 0,
                y: 0,
                w: SCREEN_W,
                h: HEADER_H,
                filled: true
            }
        );
        assert!(r.texts().contains(&"lvl_there"));
    }

    #[test]
    fn wait_frame() {
        let mut r = Recorder::default();
        render_wait(
            &WaitData {
                code: b"7K2Q",
                name: "krim",
                request: true,
                delivered: false,
                seconds_left: 87,
                total_seconds: 90,
            },
            &KeyTr,
            &mut r,
        );
        assert_frame_ok(&r);
        assert!(r.texts().contains(&"krim"));
    }

    #[test]
    fn delivered_request_says_so() {
        let mut r = Recorder::default();
        let d = WaitData {
            code: b"7K2Q",
            name: "krim",
            request: true,
            delivered: true,
            seconds_left: 50,
            total_seconds: 90,
        };
        render_wait(&d, &KeyTr, &mut r);
        assert_frame_ok(&r);
        assert!(r.texts().contains(&"req_delivered"));
        assert!(r.texts().contains(&"krim"));
    }

    #[test]
    fn every_failure_has_a_reason() {
        assert_eq!(failure_key(SendFailure::Declined), "req_declined");
        assert_eq!(failure_key(SendFailure::NoHandler), "req_no_plugin");
        assert_eq!(failure_key(SendFailure::Disconnected), "req_unreachable");
        assert_eq!(failure_key(SendFailure::PeerSending), "req_retry");
        assert_eq!(failure_key(SendFailure::Other(9)), "req_failed");
    }

    #[test]
    fn seek_alt_reads_strength_and_trend_or_no_signal() {
        assert_eq!(seek_alt(Some(42), Trend::Warmer, &KeyTr), "42, a11y_warmer");
        assert_eq!(seek_alt(Some(0), Trend::Steady, &KeyTr), "0, a11y_steady");
        assert_eq!(seek_alt(None, Trend::Colder, &KeyTr), "lvl_none");
    }
}
