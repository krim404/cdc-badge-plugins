//! \file
//! \brief Badge side of the QR TOTP import: UART, view and the key_access
//!        consent flow. Built for the badge only.

use crate::repeat::RepeatGuard;
use crate::scan::{self, wipe, wipe_string, Scan};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::key_access::{self, Outcome, TotpEntry};
use cdc_badge_plugin::{
    gpio, i18n::tr_key, i18n::tr_meta, log, plugin_main, time, uart, ui, Error, PluginCell,
};

plugin_main!();

const TAG: &str = "qr_totp";

const TX_PIN: u8 = gpio::pins::GROVE_0; // GPIO 2 -> GM60 RXD
const RX_PIN: u8 = gpio::pins::GROVE_1; // GPIO 3 <- GM60 TXD
const BAUD: u32 = 9600;

const ACTION_RX: u32 = 1;
const ACTION_TOTP: u32 = 2;

/// Longest scan kept; otpauth URIs are far shorter.
const MAX_SCAN: usize = 640;
/// A scan without CR/LF ends after this much silence. The GM60 ends every
/// scan with CR by default, so this is only a fallback; it must be longer
/// than the gap between two plugin ticks, or a long scan gets split.
const IDLE_MS: u64 = 500;

struct State {
    buf: Vec<u8>,
    last_rx_ms: u64,
    rx_total: u32,
    overflow: bool,
    uart_open: bool,
    pending: bool,
    repeat: RepeatGuard,
    status: &'static str,
    detail: String,
    view_pushed: bool,
}

static STATE: PluginCell<State> = PluginCell::new(State {
    buf: Vec::new(),
    last_rx_ms: 0,
    rx_total: 0,
    overflow: false,
    uart_open: false,
    pending: false,
    repeat: RepeatGuard::new(),
    status: "",
    detail: String::new(),
    view_pushed: false,
});

fn render() {
    let (status, detail, rx_total, pushed) = {
        let st = STATE.borrow();
        (st.status, st.detail.clone(), st.rx_total, st.view_pushed)
    };
    let rx_line = format!("{}: {}", tr_key("rx"), rx_total);
    let mut list = ui::ListBuilder::new(tr_meta("name"))
        .item(status, 0, ui::UI_ICON_INFO)
        .item(rx_line.as_str(), 1, ui::UI_ICON_BULLET);
    if !detail.is_empty() {
        list = list.item(detail.as_str(), 2, ui::UI_ICON_BULLET);
    }
    let rc = if pushed { list.replace() } else { list.push() };
    match rc {
        Ok(()) => STATE.borrow_mut().view_pushed = true,
        Err(e) => log::error(TAG, &format!("view failed: {:?}", e)),
    }
}

fn set_status(status: &'static str, detail: String) {
    {
        let mut st = STATE.borrow_mut();
        st.status = status;
        st.detail = detail;
    }
    render();
}

fn open_uart() {
    let ok = uart::open(
        Some(TX_PIN),
        Some(RX_PIN),
        uart::Config::n81(BAUD),
        ACTION_RX,
    )
    .is_ok();
    let mut st = STATE.borrow_mut();
    st.uart_open = ok;
    st.status = if ok {
        tr_key("ready")
    } else {
        tr_key("no_uart")
    };
    if !ok {
        log::error(
            TAG,
            "uart open failed (capability, pins busy or another plugin owns the UART)",
        );
    }
}

fn close_uart() {
    let mut st = STATE.borrow_mut();
    if st.uart_open {
        log::if_err(TAG, uart::close());
        st.uart_open = false;
    }
    let mut buf = core::mem::take(&mut st.buf);
    wipe(&mut buf);
}

/// Reads everything waiting and handles each complete scan.
fn drain(now_ms: u64) {
    let mut chunk = [0u8; 128];
    while let Ok(n) = uart::read(&mut chunk, 0) {
        if n == 0 {
            break;
        }
        for &c in &chunk[..n] {
            if c == b'\r' || c == b'\n' {
                let has_data = !STATE.borrow().buf.is_empty();
                if has_data {
                    finish_scan();
                }
                continue;
            }
            let mut st = STATE.borrow_mut();
            st.rx_total = st.rx_total.wrapping_add(1);
            st.last_rx_ms = now_ms;
            if st.buf.len() >= MAX_SCAN {
                let mut old = core::mem::take(&mut st.buf);
                wipe(&mut old);
                st.overflow = true;
                continue;
            }
            if !st.overflow {
                st.buf.push(c);
            }
        }
    }
    wipe(&mut chunk);
}

/// Handles the bytes collected so far as one scan.
fn finish_scan() {
    let (mut scan, overflow, pending) = {
        let mut st = STATE.borrow_mut();
        let overflow = core::mem::replace(&mut st.overflow, false);
        (core::mem::take(&mut st.buf), overflow, st.pending)
    };
    if overflow {
        wipe(&mut scan);
        set_status(tr_key("too_long"), String::new());
        return;
    }
    if pending {
        // A consent screen is open; ignore further scans until it ends.
        wipe(&mut scan);
        return;
    }
    handle_scan(&scan);
    wipe(&mut scan);
}

fn handle_scan(raw: &[u8]) {
    let mut text = match scan::classify(raw) {
        Scan::Uri(t) => t,
        Scan::Migration => return set_status(tr_key("migration"), String::new()),
        Scan::Hotp => return set_status(tr_key("hotp"), String::new()),
        Scan::NotOtp(d) => return set_status(tr_key("not_otp"), d),
        Scan::Encoding { len, at, hex } => {
            return set_status(
                tr_key("encoding"),
                format!("{} B, byte {}: [{}]", len, at, hex),
            )
        }
    };
    let parsed = TotpEntry::from_otpauth(&text);
    let mut entry = match parsed {
        Ok(e) => e,
        Err(_) => {
            // Name the fields, never a value.
            let d = format!("{} B, fields: {}", text.len(), scan::param_names(&text));
            wipe_string(&mut text);
            return set_status(tr_key("invalid"), d);
        }
    };
    wipe_string(&mut text);
    let label = if entry.issuer.is_empty() {
        entry.name.clone()
    } else {
        format!("{}: {}", entry.issuer, entry.name)
    };
    let now = time::uptime_ms();
    if STATE.borrow_mut().repeat.is_repeat(&label, now) {
        // The code handled last is still in front of the scanner.
        wipe_string(&mut entry.secret);
        return;
    }
    let rc = key_access::totp_add(&entry, ACTION_TOTP);
    wipe_string(&mut entry.secret);
    match rc {
        Ok(()) => {
            {
                let mut st = STATE.borrow_mut();
                st.pending = true;
                st.repeat.arm(&label, now);
            }
            set_status(tr_key("confirm"), label);
        }
        Err(Error::Busy) => set_status(tr_key("busy"), label),
        Err(Error::Cooldown) => set_status(tr_key("cooldown"), label),
        Err(e) => {
            log::error(TAG, &format!("totp_add: {:?}", e));
            set_status(tr_key("invalid"), label);
        }
    }
}

#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    log::info(TAG, "init");
    0
}

#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    close_uart();
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    {
        let mut st = STATE.borrow_mut();
        st.view_pushed = false;
        st.pending = false;
        st.repeat.clear();
        st.rx_total = 0;
        st.detail = String::new();
    }
    open_uart();
    render();
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    close_uart();
    STATE.borrow_mut().view_pushed = false;
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    if !STATE.borrow().uart_open {
        return 0;
    }
    drain(uptime_ms);
    // Check the silence only after reading: the bytes taken just now count.
    let (waiting, last) = {
        let st = STATE.borrow();
        (!st.buf.is_empty() || st.overflow, st.last_rx_ms)
    };
    if waiting && uptime_ms.saturating_sub(last) >= IDLE_MS {
        // Scanner configured without a terminator: end the scan on silence.
        finish_scan();
    }
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
    match action_id {
        ACTION_RX => {
            let before = STATE.borrow().rx_total;
            drain(time::uptime_ms());
            let after = STATE.borrow().rx_total;
            // Refresh the byte counter only now and then: e-paper redraws are slow.
            if before == 0 && after > 0 {
                render();
            }
        }
        ACTION_TOTP => {
            {
                let mut st = STATE.borrow_mut();
                st.pending = false;
                st.repeat.touch(time::uptime_ms());
            }
            let label = core::mem::take(&mut STATE.borrow_mut().detail);
            let status = match Outcome::from_status(user_data) {
                Some(Outcome::Done) => tr_key("added"),
                Some(Outcome::Declined) | Some(Outcome::Cancelled) | Some(Outcome::Timeout) => {
                    tr_key("declined")
                }
                Some(Outcome::PinBlocked) => tr_key("pin_blocked"),
                Some(Outcome::Failed) | None => tr_key("failed"),
            };
            if matches!(Outcome::from_status(user_data), Some(Outcome::Done)) {
                log::if_err(TAG, ui::push_toast(status, ui::UI_ICON_SUCCESS, 1500));
            }
            set_status(status, label);
        }
        _ => {}
    }
    0
}
