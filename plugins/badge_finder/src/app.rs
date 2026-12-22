//! \file
//! \brief Radio and UI glue: lifecycle exports, the home, find-me, seek and
//! bearing screens on one canvas and the find-me request message.
//!
//! One `App` lives while the plugin is in the foreground; dropping it drops
//! the radio hold, the FTM responder and the BLE tracking. The tick drives
//! every scan and FTM session and redraws the screen at most once per
//! `FRAME_MS`, only when the frame differs from the shown one.
//!
//! A request received while the plugin is not open (loaded in the
//! background) is only stored in NVS; opening the plugin offers it while it
//! is younger than `pending::MAX_AGE_S`.

use crate::bearing::{BearingRun, Step};
use crate::estimate::{
    code_from_nonce, decode_request, encode_request, level, parse_code, parse_ssid, Code, Level,
    CODE_LEN, NONCE_LEN,
};
use crate::findme::{display_name, fresh_code, FindMe};
use crate::gfx::{CanvasPainter, Recorder};
use crate::home::{HomeList, HomeNav, Pick};
use crate::pending::{Now, PendingRequest, STORED_MAX};
use crate::scan::{printable, ApSighting, BadgeSighting, Nearby};
use crate::sched::Every;
use crate::seek::{Ap, FtmSchedule, Peer, Signal, Source, Target, FTM_FRAMES, WAIT_MS};
use crate::strings::{fill, Tr};
use crate::view_bearing::{sector_alt, BearingData};
use crate::view_findme::FindMeData;
use crate::view_home::HomeData;
use crate::view_seek::{failure_key, seek_alt, SeekData, WaitData};
use crate::widgets::code_str;
use crate::{view_bearing, view_findme, view_home, view_seek};
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::msg::SendStatus;
use cdc_badge_plugin::{
    ble, canvas, describe, display, i18n, log, msg, nvs, plugin_main, random, time, ui, wifi,
    PluginCell, Result,
};

plugin_main!();

const TAG: &str = "badge_finder";
/// MIME type of a find-me request.
const REQUEST_MIME: &str = "application/x-badge-finder-request";
/// NVS key of a request received while the plugin was not open.
const NVS_PENDING: &str = "pending";

/// The canvas got covered by another view.
const ACT_HIDDEN: u32 = 1;
/// The canvas shows again.
const ACT_SHOWN: u32 = 7;
/// Canvas key (`user_data` = ASCII key).
const ACT_KEY: u32 = 2;
/// Code entry answered.
const ACT_CODE: u32 = 3;
/// Find-me request received.
const ACT_REQUEST: u32 = 4;
/// Find-me request prompt answered.
const ACT_REQUEST_ANSWER: u32 = 5;
/// Stop prompt answered.
const ACT_STOP_ANSWER: u32 = 6;
/// No widget action on the canvas.
const NO_WIDGET_ACTION: u32 = 0;
/// `user_data` of a confirmed dialog.
const CONFIRMED: u32 = 1;

const KEY_Y: u32 = b'Y' as u32;
const KEY_N: u32 = b'N' as u32;
const KEY_0: u32 = b'0' as u32;
const KEY_1: u32 = b'1' as u32;
const KEY_2: u32 = b'2' as u32;
const KEY_5: u32 = b'5' as u32;
const KEY_8: u32 = b'8' as u32;
const KEY_9: u32 = b'9' as u32;

/// Spacing in ms of radio polls.
const POLL_MS: u64 = 200;
/// Shortest spacing in ms of tick-driven redraws.
const FRAME_MS: u64 = 1_000;
/// Partial refreshes before a full refresh clears the ghosting.
const FULL_REFRESH_EVERY: u32 = 180;
/// Spacing in ms of all-channel WiFi scans on the home screen.
const HOME_WIFI_EVERY_MS: u64 = 8_000;
/// Spacing in ms of BLE scans on the home screen and while findable.
const BLE_EVERY_MS: u64 = 4_000;
/// Length in ms of a duty-cycled BLE scan.
const BLE_SCAN_MS: u32 = 2_000;
/// Length in ms of one back-to-back BLE scan while seeking.
const SEEK_BLE_SCAN_MS: u32 = 1_500;
/// Spacing in ms of all-channel WiFi scans while waiting for an AP.
const WAIT_WIFI_EVERY_MS: u64 = 4_000;
/// Spacing in ms of all-channel scans for a lost AP by its code.
const REFIND_EVERY_MS: u64 = 10_000;
/// Spacing in ms of score history samples.
const SECOND_MS: u64 = 1_000;
/// Access points read from one WiFi scan.
const WIFI_RESULTS_MAX: usize = 32;
/// Devices read from one BLE scan.
const BLE_RESULTS_MAX: usize = 32;
/// RSSI samples read from the tracking per poll.
const TRACK_SAMPLES_MAX: usize = 32;
/// Characters of a sender name in the request prompt.
const SENDER_SHOWN_MAX: usize = 24;
/// Backlight blinks when the target is right here.
const WINK_COUNT: u8 = 3;
/// Phase length in ms of a backlight blink.
const WINK_PERIOD_MS: u16 = 200;
/// Duration in ms of a toast.
const TOAST_MS: u16 = 2_500;
/// Milliseconds per second.
const MS_PER_S: u64 = 1_000;

/// \brief Translations of the plugin from the host.
struct SdkTr;

impl Tr for SdkTr {
    fn tr<'a>(&'a self, key: &'a str) -> &'a str {
        i18n::tr_key(key)
    }
}

/// \brief Screen shown on the canvas.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    FindMe,
    Seek,
}

/// \brief Stage of a seek.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waits for the target's find-me AP until `until_ms`; `request` after a sent request.
    Waiting {
        until_ms: u64,
        request: bool,
    },
    Active,
}

/// \brief A running find-me session with its responder.
struct FindMeRun {
    model: FindMe,
    _responder: wifi::FtmResponder,
    light_off: Option<LightOff>,
}

/// \brief Backlight switched off; the level from before comes back on drop.
struct LightOff {
    saved: u16,
}

impl LightOff {
    fn switch_off() -> Result<Self> {
        let saved = display::backlight();
        display::set_backlight(0)?;
        Ok(Self { saved })
    }
}

impl Drop for LightOff {
    fn drop(&mut self) {
        log::if_err(TAG, display::set_backlight(self.saved));
    }
}

/// \brief A running seek.
struct SeekRun {
    target: Target,
    phase: Phase,
    signal: Signal,
    ftm: FtmSchedule,
    track: Option<ble::Track>,
    details: bool,
    bearing: Option<BearingRun>,
    there: bool,
    /// A sent request reached the other badge.
    delivered: bool,
    second: Every,
    refind: Every,
}

impl SeekRun {
    fn new(target: Target, phase: Phase, now: u64) -> Self {
        let track = target.peer.and_then(|p| match ble::Track::start(&p.addr) {
            Ok(t) => Some(t),
            Err(e) => {
                log::warn(TAG, &alloc::format!("track: {e:?}"));
                None
            }
        });
        Self {
            target,
            phase,
            signal: Signal::new(now),
            ftm: FtmSchedule::new(now),
            track,
            details: false,
            bearing: None,
            there: false,
            delivered: false,
            second: Every::new(SECOND_MS),
            refind: Every::new(REFIND_EVERY_MS),
        }
    }

    /// \brief Adds a raw RSSI sample to the signal and a running bearing.
    fn sample(&mut self, now: u64, dbm: i8, source: Source) {
        self.signal.on_rssi(now, dbm, source);
        if let Some(b) = &mut self.bearing {
            b.on_sample(dbm);
        }
    }

    /// \brief Switches to FTM on the found AP.
    fn activate_ap(&mut self, ap: Ap, now: u64) {
        self.target.ap = Some(ap);
        self.phase = Phase::Active;
        self.track = None;
        self.ftm = FtmSchedule::new(now);
    }
}

/// \brief Last drawn canvas frame and the refresh bookkeeping.
#[derive(Default)]
struct Frame {
    shown: Option<Recorder>,
    partials: u32,
    last_ms: u64,
    full_next: bool,
}

/// \brief Foreground state of the plugin.
struct App {
    radio: Option<wifi::RadioHold>,
    screen: Screen,
    nearby: Nearby,
    nav: HomeNav,
    findme: Option<FindMeRun>,
    seek: Option<SeekRun>,
    wifi_scanning: bool,
    ble_scanning: bool,
    /// A find-me request waits for the running BLE scan to end; the badge
    /// connects to the peer only without a scan.
    request_queued: bool,
    wifi_every: Every,
    ble_every: Every,
    poll: Every,
    frame: Frame,
    /// Another view covers the canvas; drawing waits.
    modal: bool,
    pending_nonce: Option<[u8; NONCE_LEN]>,
    /// Spelled code and alt text last committed for the canvas.
    described: describe::Committed<(Option<Code>, Option<String>)>,
}

static APP: PluginCell<Option<App>> = PluginCell::new(None);

fn now() -> u64 {
    time::uptime_ms()
}

fn toast(key: &str, icon: u8) {
    log::if_err(TAG, ui::push_toast(i18n::tr_key(key), icon, TOAST_MS));
}

fn random_bytes() -> Result<[u8; NONCE_LEN]> {
    let mut b = [0; NONCE_LEN];
    random::fill(&mut b)?;
    Ok(b)
}

/// \brief Clock readings for the age of a pending request.
fn clock_now() -> Now {
    Now {
        uptime_s: time::uptime_ms() / MS_PER_S,
        unix_s: time::is_time_set()
            .then(time::unix_time)
            .and_then(|t| u64::try_from(t).ok()),
    }
}

/// \brief Reads the received request message; touches neither radio nor UI,
/// so it also runs in the background.
fn receive_request() -> Option<PendingRequest> {
    let payload = match msg::consume(msg::PAYLOAD_MAX) {
        Ok(r) => r.data,
        Err(e) => {
            log::warn(TAG, &alloc::format!("consume: {e:?}"));
            return None;
        }
    };
    let nonce = match decode_request(&payload) {
        Ok(n) => n,
        Err(e) => {
            log::warn(TAG, &alloc::format!("request: {e:?}"));
            return None;
        }
    };
    let name = msg::sender()
        .map(|s| printable(s.name.trim()))
        .unwrap_or_default();
    Some(PendingRequest::new(nonce, &name, clock_now()))
}

fn save_pending(req: &PendingRequest) {
    log::if_err(TAG, nvs::set_blob(NVS_PENDING, &req.encode()));
}

fn erase_pending() {
    log::if_err(TAG, nvs::erase(NVS_PENDING));
}

/// \brief The stored request while it is fresh; an expired or unreadable
/// one is erased.
fn load_pending() -> Option<PendingRequest> {
    let blob = match nvs::get_blob(NVS_PENDING, STORED_MAX) {
        Ok(b) => b?,
        Err(e) => {
            log::warn(TAG, &alloc::format!("pending: {e:?}"));
            return None;
        }
    };
    let req = PendingRequest::decode(&blob).filter(|r| r.is_fresh(clock_now()));
    if req.is_none() {
        erase_pending();
    }
    req
}

/// \brief Sender name as the request prompt shows it.
fn shown_sender(name: &str) -> String {
    let name: String = name.chars().take(SENDER_SHOWN_MAX).collect();
    if name.is_empty() {
        String::from(i18n::tr_key("badge"))
    } else {
        name
    }
}

impl App {
    fn new() -> Self {
        let radio = wifi::RadioHold::request()
            .inspect_err(|e| log::warn(TAG, &alloc::format!("radio: {e:?}")))
            .ok();
        Self {
            radio,
            screen: Screen::Home,
            nearby: Nearby::default(),
            nav: HomeNav::default(),
            findme: None,
            seek: None,
            wifi_scanning: false,
            ble_scanning: false,
            request_queued: false,
            wifi_every: Every::new(HOME_WIFI_EVERY_MS),
            ble_every: Every::new(BLE_EVERY_MS),
            poll: Every::new(POLL_MS),
            frame: Frame::default(),
            modal: false,
            pending_nonce: None,
            described: describe::Committed::new(),
        }
    }

    // --- Home screen -----------------------------------------------------

    fn home_list(&self) -> HomeList {
        HomeList::new(&self.nearby, &SdkTr)
    }

    /// \brief Pushes the canvas that shows every screen, starting with home.
    fn open_home(&mut self, now: u64) {
        if let Err(e) = canvas::push("", ACT_KEY, NO_WIDGET_ACTION) {
            return log::warn(TAG, &alloc::format!("canvas: {e:?}"));
        }
        log::if_err(TAG, ui::set_view_lifecycle(ACT_HIDDEN, ACT_SHOWN));
        self.show(Screen::Home, now);
        if self.radio.is_none() {
            toast("wifi_off", ui::UI_ICON_ALERT);
        }
    }

    /// \brief Follows changed rows with the selection.
    fn refresh_home(&mut self) {
        self.nav.sync(&self.home_list());
    }

    fn on_home_key(&mut self, key: u32, now: u64) {
        match key {
            KEY_2 | KEY_8 => self.nav.step(&self.home_list(), key == KEY_8),
            KEY_Y => self.open_selected(now),
            KEY_0 => {
                let r =
                    ui::push_t9_input(i18n::tr_key("code_prompt"), None, CODE_LEN as u16, ACT_CODE);
                self.modal = r.is_ok();
                log::if_err(TAG, r);
            }
            KEY_9 => {
                let r = ui::push_info(i18n::tr_meta("name"), i18n::tr_key("help_body"));
                self.modal = r.is_ok();
                log::if_err(TAG, r);
            }
            KEY_N => {
                self.modal = true;
                log::if_err(TAG, ui::pop());
            }
            _ => {}
        }
    }

    fn open_selected(&mut self, now: u64) {
        match self.nav.selected() {
            Pick::FindMe => self.start_find_me(None, now),
            Pick::Ap(bssid) => {
                if let Some(a) = self.nearby.aps.iter().find(|a| a.ap.bssid == bssid) {
                    let target = Target {
                        code: Some(a.code),
                        name: a.name.clone(),
                        ap: Some(a.ap),
                        peer: None,
                    };
                    self.open_seek(target, Phase::Active, now);
                }
            }
            Pick::Badge(addr) => {
                if let Some(b) = self.nearby.badges.iter().find(|b| b.peer.addr == addr) {
                    let target = Target {
                        code: None,
                        name: Nearby::badge_name(b, &SdkTr),
                        ap: None,
                        peer: Some(b.peer),
                    };
                    self.open_seek(target, Phase::Active, now);
                }
            }
        }
    }

    fn on_code(&mut self) {
        let text = match ui::consume_input_text(CODE_LEN) {
            Ok(Some(t)) => t,
            Ok(None) => return,
            Err(e) => return log::warn(TAG, &alloc::format!("code: {e:?}")),
        };
        let Some(code) = parse_code(text.trim()) else {
            return toast("code_invalid", ui::UI_ICON_ERROR);
        };
        let now = now();
        let seen = self.nearby.aps.iter().find(|a| a.code == code);
        let (name, ap) = seen.map_or((String::new(), None), |a| (a.name.clone(), Some(a.ap)));
        let phase = if ap.is_some() {
            Phase::Active
        } else {
            Phase::Waiting {
                until_ms: now + WAIT_MS,
                request: false,
            }
        };
        let target = Target {
            code: Some(code),
            name,
            ap,
            peer: None,
        };
        self.open_seek(target, phase, now);
    }

    // --- Canvas screens --------------------------------------------------

    /// \brief Shows `screen` and draws it fully.
    fn show(&mut self, screen: Screen, now: u64) {
        self.screen = screen;
        self.frame = Frame::default();
        self.draw(now, true);
    }

    /// \brief Returns to the home screen; the next tick or key draws it fully.
    fn back_home(&mut self) {
        self.screen = Screen::Home;
        self.frame = Frame::default();
        self.frame.full_next = true;
        self.wifi_every.reset();
        self.ble_every.reset();
        self.refresh_home();
    }

    fn start_find_me(&mut self, code: Option<Code>, now: u64) {
        if self.findme.is_some() {
            return;
        }
        if self.screen == Screen::Seek {
            self.close_seek();
        }
        if self.radio.is_none() {
            self.radio = wifi::RadioHold::request().ok();
        }
        let code = match code
            .map(Ok)
            .unwrap_or_else(|| random_bytes().map(fresh_code))
        {
            Ok(c) => c,
            Err(e) => {
                log::warn(TAG, &alloc::format!("random: {e:?}"));
                return toast("findme_failed", ui::UI_ICON_ERROR);
            }
        };
        let model = FindMe::new(code, display_name(ble::device_name().ok().as_deref()));
        match wifi::FtmResponder::start(&model.ssid()) {
            Ok(responder) => {
                self.findme = Some(FindMeRun {
                    model,
                    _responder: responder,
                    light_off: None,
                });
                self.show(Screen::FindMe, now);
            }
            Err(e) => {
                log::warn(TAG, &alloc::format!("responder: {e:?}"));
                toast("findme_failed", ui::UI_ICON_ERROR);
            }
        }
    }

    fn stop_find_me(&mut self) {
        self.findme = None;
        if self.screen == Screen::FindMe {
            self.back_home();
        }
    }

    fn open_seek(&mut self, target: Target, phase: Phase, now: u64) {
        self.seek = Some(SeekRun::new(target, phase, now));
        self.wifi_every = Every::new(WAIT_WIFI_EVERY_MS);
        self.show(Screen::Seek, now);
    }

    fn close_seek(&mut self) {
        self.seek = None;
        self.request_queued = false;
        self.wifi_every = Every::new(HOME_WIFI_EVERY_MS);
        self.back_home();
    }

    fn send_request(&mut self, now: u64) {
        let Some(s) = &mut self.seek else { return };
        let Some(peer) = s.target.peer else { return };
        let sent = random_bytes().and_then(|nonce| {
            msg::send(
                peer.addr,
                peer.addr_type,
                REQUEST_MIME,
                &encode_request(nonce),
            )
            .map(|()| nonce)
        });
        match sent {
            Ok(nonce) => {
                s.target.code = Some(code_from_nonce(&nonce));
                s.delivered = false;
                s.phase = Phase::Waiting {
                    until_ms: now + WAIT_MS,
                    request: true,
                };
                self.wifi_every.reset();
                self.frame.full_next = true;
            }
            Err(e) => {
                log::warn(TAG, &alloc::format!("request: {e:?}"));
                toast("request_failed", ui::UI_ICON_ERROR);
            }
        }
    }

    fn on_key(&mut self, key: u32) {
        let now = now();
        match self.screen {
            Screen::Home => self.on_home_key(key, now),
            Screen::FindMe => {
                if key == KEY_0 {
                    if let Some(f) = &mut self.findme {
                        f.light_off = match f.light_off.take() {
                            Some(_) => None,
                            None => LightOff::switch_off()
                                .inspect_err(|e| log::warn(TAG, &alloc::format!("light: {e:?}")))
                                .ok(),
                        };
                    }
                } else if key == KEY_N {
                    let r = ui::push_confirm(
                        i18n::tr_key("stop_confirm"),
                        ui::UI_ICON_ALERT,
                        ACT_STOP_ANSWER,
                    );
                    self.modal = r.is_ok();
                    log::if_err(TAG, r);
                }
            }
            Screen::Seek => self.on_seek_key(key, now),
        }
        if !self.modal {
            let full = self.frame.full_next;
            self.draw(now, full);
        }
    }

    fn on_seek_key(&mut self, key: u32, now: u64) {
        let Some(s) = &mut self.seek else { return };
        if let Some(b) = &mut s.bearing {
            match key {
                KEY_Y if b.step() == Step::Done => {
                    *b = BearingRun::new();
                }
                KEY_Y => {
                    b.on_yes(now);
                }
                KEY_N => {
                    s.bearing = None;
                    self.frame.full_next = true;
                }
                _ => {}
            }
            return;
        }
        match (s.phase, key) {
            (_, KEY_N) => self.close_seek(),
            (Phase::Active, KEY_5) => {
                s.bearing = Some(BearingRun::new());
                self.frame.full_next = true;
            }
            (Phase::Active, KEY_1) => s.details = !s.details,
            (Phase::Active, KEY_0) if s.target.ap.is_none() && s.target.peer.is_some() => {
                self.request_queued = true;
            }
            _ => {}
        }
    }

    // --- Request message -------------------------------------------------

    /// \brief Asks whether to start Find me for `req`.
    /// \return Whether the prompt is shown.
    fn offer(&mut self, req: &PendingRequest) -> bool {
        let prompt = fill(i18n::tr_key("request_prompt"), &shown_sender(&req.name));
        match ui::push_confirm(prompt, ui::UI_ICON_INFO, ACT_REQUEST_ANSWER) {
            Ok(()) => {
                self.pending_nonce = Some(req.nonce);
                self.modal = true;
                true
            }
            Err(e) => {
                log::warn(TAG, &alloc::format!("prompt: {e:?}"));
                false
            }
        }
    }

    /// \brief Offers a request received while the plugin was not open;
    /// shown, it is consumed.
    fn offer_pending(&mut self) {
        if self.modal {
            return;
        }
        if let Some(req) = load_pending() {
            if self.offer(&req) {
                erase_pending();
            }
        }
    }

    /// \brief A request arrived while open: asks at once, or keeps it for
    /// later while another view covers the canvas.
    fn on_request(&mut self) {
        let Some(req) = receive_request() else { return };
        if self.modal || !self.offer(&req) {
            save_pending(&req);
        }
    }

    // --- Tick --------------------------------------------------------------

    fn tick(&mut self, now: u64) {
        if self.poll.due(now) {
            self.poll.mark(now);
            self.poll_scans(now);
            match self.screen {
                Screen::Home => self.home_scans(now),
                Screen::FindMe => {}
                Screen::Seek => self.seek_tick(now),
            }
        }
        if !self.modal && now.saturating_sub(self.frame.last_ms) >= FRAME_MS {
            let full = self.frame.full_next;
            self.draw(now, full);
        }
    }

    fn start_wifi_scan(&mut self, channel: Option<u8>) {
        if self.wifi_scanning || self.radio.is_none() {
            return;
        }
        let r = match channel {
            Some(ch) => wifi::start_scan_channel(ch),
            None => wifi::start_scan(),
        };
        match r {
            Ok(()) => self.wifi_scanning = true,
            Err(e) => log::warn(TAG, &alloc::format!("wifi scan: {e:?}")),
        }
    }

    fn start_ble_scan(&mut self, ms: u32) {
        if self.ble_scanning || !ble::is_enabled() {
            return;
        }
        match ble::scan_start(ms) {
            Ok(()) => self.ble_scanning = true,
            Err(e) => log::warn(TAG, &alloc::format!("ble scan: {e:?}")),
        }
    }

    /// \brief Collects finished scans and hands them to the current screen.
    fn poll_scans(&mut self, now: u64) {
        if self.wifi_scanning && wifi::scan_done() {
            self.wifi_scanning = false;
            match wifi::scan_results(WIFI_RESULTS_MAX) {
                Ok(results) => self.on_wifi(&results, now),
                Err(e) => log::warn(TAG, &alloc::format!("wifi results: {e:?}")),
            }
        }
        if self.ble_scanning && ble::scan_done() {
            self.ble_scanning = false;
            if self.screen == Screen::Home {
                match ble::scan_results(BLE_RESULTS_MAX) {
                    Ok(results) => self.on_ble(&results),
                    Err(e) => log::warn(TAG, &alloc::format!("ble results: {e:?}")),
                }
            }
        }
    }

    fn on_wifi(&mut self, results: &[wifi::ScanResult], now: u64) {
        match self.screen {
            Screen::Home => {
                let seen: Vec<ApSighting> = results
                    .iter()
                    .map(|r| ApSighting {
                        ssid: &r.ssid,
                        ap: Ap {
                            bssid: r.bssid,
                            channel: r.channel,
                        },
                        rssi: r.rssi,
                    })
                    .collect();
                self.nearby.merge_aps(&seen);
                self.refresh_home();
            }
            Screen::Seek => self.seek_wifi(results, now),
            Screen::FindMe => {}
        }
    }

    fn on_ble(&mut self, results: &[ble::ScanResult]) {
        let seen: Vec<BadgeSighting> = results
            .iter()
            .filter(|r| ble::scan_is_badge(&r.addr).unwrap_or(false))
            .map(|r| BadgeSighting {
                peer: Peer {
                    addr: r.addr,
                    addr_type: r.addr_type,
                },
                name: &r.name,
                rssi: r.rssi,
            })
            .collect();
        self.nearby.merge_badges(&seen);
        self.refresh_home();
    }

    fn home_scans(&mut self, now: u64) {
        if self.wifi_every.due(now) && !self.wifi_scanning && self.radio.is_some() {
            self.wifi_every.mark(now);
            self.start_wifi_scan(None);
        }
        if self.ble_every.due(now) && !self.ble_scanning {
            self.ble_every.mark(now);
            self.start_ble_scan(BLE_SCAN_MS);
        }
    }

    fn seek_wifi(&mut self, results: &[wifi::ScanResult], now: u64) {
        let Some(s) = &mut self.seek else { return };
        let by_code = |code: Code| {
            results
                .iter()
                .find(|r| parse_ssid(&r.ssid).is_some_and(|(c, _)| c == code))
        };
        let ap_of = |r: &wifi::ScanResult| Ap {
            bssid: r.bssid,
            channel: r.channel,
        };
        match (s.phase, s.target.code) {
            (Phase::Waiting { .. }, Some(code)) => {
                if let Some(r) = by_code(code) {
                    if s.target.name.is_empty() {
                        s.target.name =
                            parse_ssid(&r.ssid).map_or(String::new(), |(_, n)| printable(n));
                    }
                    s.activate_ap(ap_of(r), now);
                    s.sample(now, r.rssi, Source::Wifi);
                    self.frame.full_next = true;
                }
            }
            (Phase::Active, code) => match s.target.ap {
                Some(ap) => {
                    if let Some(r) = results.iter().find(|r| r.bssid == ap.bssid) {
                        s.sample(now, r.rssi, Source::Wifi);
                    } else if let Some(r) = code.and_then(by_code) {
                        s.target.ap = Some(ap_of(r));
                        s.sample(now, r.rssi, Source::Wifi);
                    }
                }
                None => {
                    // A Bluetooth target that starts Find me later switches to FTM.
                    let by_name = |r: &&wifi::ScanResult| {
                        !s.target.name.is_empty()
                            && parse_ssid(&r.ssid)
                                .is_some_and(|(_, n)| printable(n) == s.target.name)
                    };
                    let found = code
                        .and_then(by_code)
                        .or_else(|| results.iter().find(by_name));
                    if let Some(r) = found {
                        s.target.code = parse_ssid(&r.ssid).map(|(c, _)| c);
                        s.activate_ap(ap_of(r), now);
                        s.sample(now, r.rssi, Source::Wifi);
                        self.frame.full_next = true;
                    }
                }
            },
            _ => {}
        }
    }

    fn seek_tick(&mut self, now: u64) {
        let Some(s) = &mut self.seek else { return };
        if let Some(track) = &s.track {
            match track.samples(TRACK_SAMPLES_MAX) {
                Ok(samples) => {
                    for x in samples {
                        s.sample(now, x.rssi, Source::Ble);
                    }
                }
                Err(e) => log::warn(TAG, &alloc::format!("track: {e:?}")),
            }
        }
        if s.second.due(now) {
            s.second.mark(now);
            s.signal.tick_second(now);
        }
        if let Some(b) = &mut s.bearing {
            b.tick(now);
        }
        let there = level(s.signal.score(now)) == Level::RightHere;
        if there && !s.there {
            log::if_err(TAG, ui::wink(WINK_COUNT, WINK_PERIOD_MS));
        }
        s.there = there;

        match s.phase {
            Phase::Waiting { until_ms, request } => {
                if request && !s.delivered {
                    match msg::send_status() {
                        Ok(SendStatus::Delivered) => s.delivered = true,
                        Ok(SendStatus::Failed(f)) => {
                            log::warn(TAG, &alloc::format!("request failed: {f:?}"));
                            s.phase = Phase::Active;
                            self.frame.full_next = true;
                            return toast(failure_key(f), ui::UI_ICON_ALERT);
                        }
                        Ok(SendStatus::Pending | SendStatus::Idle) => {}
                        Err(e) => log::warn(TAG, &alloc::format!("send status: {e:?}")),
                    }
                }
                if now >= until_ms {
                    if request && s.target.peer.is_some() {
                        s.phase = Phase::Active;
                        self.frame.full_next = true;
                        toast("fallback_ble", ui::UI_ICON_INFO);
                    } else {
                        self.close_seek();
                        toast("code_not_found", ui::UI_ICON_ALERT);
                    }
                    return;
                }
                if s.track.is_some() && !request {
                    self.start_ble_scan(SEEK_BLE_SCAN_MS);
                }
                if self.wifi_every.due(now) && !self.wifi_scanning {
                    self.wifi_every.mark(now);
                    self.start_wifi_scan(None);
                }
            }
            Phase::Active => match s.target.ap {
                Some(ap) => self.ftm_step(ap, now),
                None if self.request_queued => {
                    if !self.ble_scanning {
                        self.request_queued = false;
                        self.send_request(now);
                    }
                }
                None => {
                    self.start_ble_scan(SEEK_BLE_SCAN_MS);
                    if self.wifi_every.due(now) && !self.wifi_scanning {
                        self.wifi_every.mark(now);
                        self.start_wifi_scan(None);
                    }
                }
            },
        }
    }

    /// \brief Runs the FTM schedule; a failure triggers a scan of the AP's
    /// channel for its RSSI, a lost AP an all-channel scan for its code.
    fn ftm_step(&mut self, ap: Ap, now: u64) {
        let Some(s) = &mut self.seek else { return };
        let mut scan_channel = false;
        if s.ftm.pending() {
            let outcome = match wifi::ftm_result() {
                Ok(r) if r.status == wifi::FtmStatus::Ok => {
                    let cm = i32::try_from(r.dist_cm).unwrap_or(i32::MAX);
                    Some(Some((cm, r.rssi)))
                }
                Ok(r) if r.status == wifi::FtmStatus::Pending && !s.ftm.timed_out(now) => None,
                Ok(_) => Some(None),
                Err(e) => {
                    log::warn(TAG, &alloc::format!("ftm result: {e:?}"));
                    Some(None)
                }
            };
            if let Some(result) = outcome {
                s.signal.on_ftm(now, result);
                if let (Some(b), Some((_, dbm))) = (&mut s.bearing, result) {
                    b.on_sample(dbm);
                }
                s.ftm.finished(now, result.is_some());
                scan_channel = result.is_none() && s.ftm.backing_off();
            }
        } else if s.ftm.due(now) && !self.wifi_scanning {
            let jitter = random::u32().unwrap_or(0);
            match wifi::ftm_start(&ap.bssid, ap.channel, FTM_FRAMES) {
                Ok(()) => s.ftm.started(now, jitter),
                Err(e) => {
                    log::warn(TAG, &alloc::format!("ftm start: {e:?}"));
                    s.ftm.started(now, jitter);
                    s.ftm.finished(now, false);
                }
            }
        }
        let refind = s.signal.source(now).is_none() && s.refind.due(now) && !s.ftm.pending();
        if refind {
            s.refind.mark(now);
            self.start_wifi_scan(None);
        } else if scan_channel {
            self.start_wifi_scan(Some(ap.channel));
        }
    }

    // --- Drawing -----------------------------------------------------------

    fn frame_of(&self, now: u64) -> Option<Recorder> {
        let mut r = Recorder::default();
        match self.screen {
            Screen::Home => {
                let list = self.home_list();
                let d = HomeData {
                    title: i18n::tr_meta("name"),
                    list: &list,
                    selected: self.nav.selected(),
                    top: self.nav.top(),
                };
                view_home::render(&d, &SdkTr, &mut r);
            }
            Screen::FindMe => {
                let f = &self.findme.as_ref()?.model;
                let d = FindMeData {
                    code: &f.code,
                    name: &f.name,
                };
                view_findme::render(&d, &SdkTr, &mut r);
            }
            Screen::Seek => {
                let s = self.seek.as_ref()?;
                let code = s.target.code.as_ref();
                match (s.phase, &s.bearing) {
                    (Phase::Waiting { until_ms, request }, _) => {
                        let d = WaitData {
                            code: code?,
                            name: &s.target.name,
                            request,
                            delivered: s.delivered,
                            seconds_left: (until_ms.saturating_sub(now) / SECOND_MS) as u32,
                            total_seconds: (WAIT_MS / SECOND_MS) as u32,
                        };
                        view_seek::render_wait(&d, &SdkTr, &mut r);
                    }
                    (Phase::Active, Some(b)) => {
                        let d = BearingData {
                            code,
                            name: &s.target.name,
                            step: b.step(),
                            measured: b.measured(),
                            elapsed_ms: b.elapsed_ms(now),
                            starved: b.starved(now),
                            result: b.result(),
                        };
                        view_bearing::render(&d, &SdkTr, &mut r);
                    }
                    (Phase::Active, None) => {
                        let history = s.signal.history();
                        let name = if s.target.name.is_empty() {
                            code.map_or("", code_str)
                        } else {
                            &s.target.name
                        };
                        let d = SeekData {
                            code,
                            name,
                            source: s.signal.source(now),
                            freshness: s.signal.freshness(now),
                            score: s.signal.score(now),
                            trend: s.signal.trend(now),
                            history: &history,
                            details: s.details.then(|| s.signal.stats()),
                            can_request: s.target.ap.is_none() && s.target.peer.is_some(),
                        };
                        view_seek::render(&d, &SdkTr, &mut r);
                    }
                }
            }
        }
        Some(r)
    }

    /// \brief Records the current screen and commits it when it changed;
    /// `full` or every `FULL_REFRESH_EVERY` partials refresh fully.
    fn draw(&mut self, now: u64, full: bool) {
        if self.modal {
            self.frame.full_next |= full;
            return;
        }
        self.frame.last_ms = now;
        let Some(frame) = self.frame_of(now) else {
            return;
        };
        if !full && self.frame.shown.as_ref() == Some(&frame) {
            return;
        }
        log::if_err(TAG, canvas::clear());
        let mut p = CanvasPainter::default();
        frame.replay(&mut p);
        if let Some(e) = p.error {
            log::warn(TAG, &alloc::format!("canvas: {e:?}"));
        }
        let full = full || self.frame.partials >= FULL_REFRESH_EVERY;
        log::if_err(TAG, canvas::commit(full));
        self.frame.partials = if full { 0 } else { self.frame.partials + 1 };
        self.frame.full_next = false;
        self.frame.shown = Some(frame);
        self.describe(now);
    }

    /// \brief Speech output for the screen just drawn: the code of the
    /// find-me and waiting screens is spelled, the seek screen reads its
    /// strength bar and trend icon as alt text, the bearing screen the
    /// sector its rose marks, the other screens their drawn text alone.
    fn describe(&mut self, now: u64) {
        let mut code = None;
        let mut alt = None;
        match self.screen {
            Screen::Home => {}
            Screen::FindMe => code = self.findme.as_ref().map(|f| f.model.code),
            Screen::Seek => match self.seek.as_ref() {
                Some(s) if matches!(s.phase, Phase::Waiting { .. }) => code = s.target.code,
                Some(s) if s.bearing.is_none() => {
                    alt = Some(seek_alt(s.signal.score(now), s.signal.trend(now), &SdkTr));
                }
                Some(s) => {
                    alt = s
                        .bearing
                        .as_ref()
                        .and_then(|b| b.step().marked_slot())
                        .map(|slot| sector_alt(slot, &SdkTr));
                }
                None => {}
            },
        }
        let amended = self.described.commit((code, alt), |(code, alt)| {
            describe::amend(|edit| {
                if let Some(code) = code {
                    let label = i18n::tr_key("a11y_code");
                    let chars = Some(code_str(code));
                    edit.spell(
                        describe::Part::Value,
                        chars,
                        label,
                        0,
                        describe::Spell::Text,
                    )?;
                }
                edit.alt(alt.as_deref())
            })
        });
        log::if_err(TAG, amended);
    }

    // --- Actions -----------------------------------------------------------

    fn on_action(&mut self, action_id: u32, user_data: u32) {
        match action_id {
            ACT_HIDDEN => self.modal = true,
            ACT_SHOWN => {
                self.modal = false;
                self.offer_pending();
            }
            ACT_KEY => self.on_key(user_data),
            ACT_CODE => {
                self.modal = false;
                if user_data == CONFIRMED {
                    self.on_code();
                }
            }
            ACT_REQUEST => self.on_request(),
            ACT_REQUEST_ANSWER => {
                self.modal = false;
                let nonce = self.pending_nonce.take();
                if let (CONFIRMED, Some(nonce)) = (user_data, nonce) {
                    self.start_find_me(Some(code_from_nonce(&nonce)), now());
                }
                self.frame.full_next = true;
            }
            ACT_STOP_ANSWER => {
                self.modal = false;
                if user_data == CONFIRMED {
                    self.stop_find_me();
                } else {
                    self.frame.full_next = true;
                }
            }
            _ => {}
        }
    }
}

/// \brief Lifecycle hook fired once when the plugin is loaded: registers the
/// find-me request handler.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    log::if_err(TAG, msg::register_handler(REQUEST_MIME, ACT_REQUEST));
    0
}

/// \brief Lifecycle hook fired once before the plugin is unloaded.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    log::if_err(TAG, msg::unregister_handler(REQUEST_MIME));
    0
}

/// \brief Lifecycle hook fired when the plugin comes to the foreground:
/// takes the radio, shows the home screen and offers a pending request.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    let mut app = App::new();
    app.open_home(now());
    app.offer_pending();
    *APP.borrow_mut() = Some(app);
    0
}

/// \brief Lifecycle hook fired when the plugin leaves the foreground: drops
/// the radio hold, a running find-me session and the tracking.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    *APP.borrow_mut() = None;
    0
}

/// \brief Periodic tick driving scans, FTM sessions and redraws.
/// \param uptime_ms Current uptime in milliseconds.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    if let Some(app) = APP.borrow_mut().as_mut() {
        app.tick(uptime_ms);
    }
    0
}

/// \brief Action dispatch of the canvas, dialogs and messages. Without an
/// `App` (loaded in the background for a message) only a request is
/// handled: it is stored for the next time the plugin is opened.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
    match APP.borrow_mut().as_mut() {
        Some(app) => app.on_action(action_id, user_data),
        None if action_id == ACT_REQUEST => {
            if let Some(req) = receive_request() {
                save_pending(&req);
            }
        }
        None => {}
    }
    0
}
