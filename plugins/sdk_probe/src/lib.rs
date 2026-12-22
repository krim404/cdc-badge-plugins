//! \file
//! \brief Serial SDK probe: exercises every SDK binding once and logs the
//!        result to the serial console.
//!
//! The web installer does not offer it: install it with `tools/upload.py`
//! of the firmware repo. On entry it pushes a status list and shows a
//! "running" toast; once the toast is gone it walks every SDK module, writing
//! one log line per function it calls, and finally shows a "done" toast. The
//! status list stays until the user leaves it with N, which stops the plugin;
//! all detail goes to the serial log.
//!
//! It is non-destructive by construction: the host sandboxes plugins
//! (per-namespace NVS, name-pooled rmem, capability-gated GPIO/I2C/SAO/
//! BLE/WiFi/display, a reserved plugin ECC slot). Calls that lack a
//! declared capability return an error, which the probe logs as a passing
//! "refused" result. Operations that mutate persistent state (NVS, rmem,
//! SAO EEPROM, ECC) are written as read/restore round-trips or guarded so
//! nothing is lost.
//!
//! ## How to read this file (for newcomers)
//!
//! This plugin is meant to be read, not just run. It calls almost every SDK
//! function once, and the code below is commented like a mini-tutorial so you
//! can copy the lines you need into your own plugin. A few ideas apply
//! everywhere:
//!
//! - Lifecycle: the badge calls the `plugin_*` functions for you (load, enter,
//!   tick, exit, unload). You never call them yourself; you just fill them in.
//! - `Result` / `Option`: most SDK calls return `Ok`/`Err` or `Some`/`None`.
//!   Always handle the failure case (`match`, `if let`, or `.is_ok()`).
//! - Capabilities: a plugin may only touch hardware it declared in its
//!   `meta.json` (WiFi, GPIO pins, BLE, ...). Asking for something undeclared
//!   just returns an error, which is why this probe treats many errors as
//!   "fine, not allowed here".
//! - Output: everything is printed with `line(...)` (a wrapper around
//!   `log::info`), so you read the results over the USB serial console, not on
//!   the badge screen.

#![no_std]

extern crate alloc;

// `format!` builds a String from a template, like printf. `String` is a
// growable, heap-allocated text buffer. `alloc` provides both because a
// `#![no_std]` plugin has no standard library, only the allocator.
use alloc::format;
use alloc::string::String;

// Pull in every SDK module this probe touches. Each name here is one area of
// the host API (`time`, `power`, `nvs`, ...). `plugin_main!` is a macro that
// wires up the boilerplate the firmware expects.
use cdc_badge_plugin::{
    ble, canvas, cmd, crypto, describe, display, event, feature, fs, gpio, http, i18n, i2c, image,
    key_access, keypad, lifecycle, lockscreen, log, net, nvs, pixel_strip, plugin_main, power, qr,
    random, rmem, sao, secure_element, socket, spi, surface, sysinfo, time, uart, ui, usb, vcard,
    wifi, Error, PluginCell,
};

plugin_main!();

/// Tag prefixed to every serial log line, so probe output is easy to filter.
const TAG: &str = "probe";

/// ECC key name declared in meta.json `capabilities.ecc`.
const ECC_KEY: &str = "probe";

/// SAO EEPROM bytes read before the write test and compared after it: the
/// window the firmware compares to detect the address width.
const SAO_WINDOW_LEN: usize = 16;
/// Size of the address space of an EEPROM with one address byte.
const SAO_ONE_BYTE_SPACE: u16 = 0x100;
/// Test pattern the SAO probe writes at offset 0 and reads back.
const SAO_PATTERN: [u8; 4] = [0xDE, 0xAD, 0xBE, 0xEF];

/// Action id echoed back when the user answers the lockscreen alert.
const ALERT_ACTION_ID: u32 = 4244;
/// Handler action for the `probe_echo` external feature (declared in
/// meta.json's `provides`).
const ECHO_ACTION_ID: u32 = 4500;
/// Action the GPIO watch on SAO GPIO 15 fires.
const WATCH_ACTION_ID: u32 = 4600;
/// Action the UART fires while received bytes wait.
const UART_RX_ACTION_ID: u32 = 4601;
/// Action of the TOTP requests of `PLUGIN CMD sdk_probe totp ...`.
const TOTP_ACTION_ID: u32 = 4602;

/// Test entry `PLUGIN CMD sdk_probe totp add` asks to add.
const TOTP_TEST_URI: &str =
    "otpauth://totp/SDK%20Probe:probe@badge?secret=JBSWY3DPEHPK3PXP&issuer=SDK%20Probe";
/// Label `PLUGIN CMD sdk_probe totp edit <id>` changes the entry to.
const TOTP_EDITED_NAME: &str = "probe-edited@badge";

/// Pin of the single-wire UART loopback: TX and RX on SAO GPIO 2.
const UART_PIN: u8 = gpio::pins::SAO_GPIO2;
/// Line the UART probes send and expect back.
const UART_PATTERN: &[u8] = b"probe-uart";
/// UART baud rate of the loopback.
const UART_BAUD: u32 = 115_200;
/// Longest wait of one UART call, in milliseconds.
const UART_WAIT_MS: u32 = 100;

/// SPI clock of the bus probe, in Hz.
const SPI_FREQ_HZ: u32 = 1_000_000;
/// JEDEC "read ID" command the SPI probe sends; nothing answers, so MISO
/// shows the level of its pull resistor.
const SPI_PROBE_TX: [u8; 4] = [0x9F, 0x00, 0x00, 0x00];

/// How long the "running" toast stays on screen, in milliseconds.
const RUNNING_TOAST_MS: u16 = 1500;
/// Time from showing a toast to its first render, in milliseconds (an upper
/// bound); the toast's time starts at that render.
const TOAST_RENDER_MARGIN_MS: u64 = 1000;
/// Delay from the "running" toast to the probe run, in milliseconds, so the
/// probe's own `ui::pop()` calls never meet that toast.
const PROBE_DELAY_MS: u64 = RUNNING_TOAST_MS as u64 + TOAST_RENDER_MARGIN_MS;

// A tiny state machine for the startup sequence. `plugin_on_tick` runs many
// times per second; these values track where we are in the
// "show toast -> wait until it is gone -> run once" flow.
const PHASE_INIT: u8 = 0;
const PHASE_WAIT: u8 = 1;
const PHASE_DONE: u8 = 2;
const PHASE_ALERT: u8 = 3;

// State that must survive between tick calls lives in `PluginCell` statics
// from the SDK: `get` reads a copy, `set` replaces the value.
static PHASE: PluginCell<u8> = PluginCell::new(PHASE_INIT);
static START_MS: PluginCell<u64> = PluginCell::new(0);

/// Print one line to the serial log. Every probe uses this so the tag is not
/// repeated everywhere. In your own plugin you can just call
/// `log::info("mytag", "message")` directly.
fn line(msg: &str) {
    log::info(TAG, msg);
}

// --- Plugin lifecycle hooks ------------------------------------------------
// The badge calls these automatically. Return 0 for "OK" (any other value
// signals an error to the firmware). A real plugin sets up its state in
// `plugin_init` and draws its first screen in `plugin_on_enter`; this probe
// only logs that each hook ran.

/// Runs once when the plugin is loaded into memory.
#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    line("loaded");
    // Provider duty for `provides: ["probe_echo"]`: the handler must be
    // registered in plugin_init, or a caller's use_ext_feature() would start
    // this plugin and then hang with no one consuming the job.
    log::if_err(
        TAG,
        feature::register_provider("probe_echo", ECHO_ACTION_ID),
    );
    0
}

/// Runs once when the plugin is unloaded.
#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    line("deinit");
    0
}

/// Runs when the plugin comes to the foreground (the user opened it). Pushes
/// the plugin's first view, a one-line status list. The badge stops a
/// foreground plugin once its last view is gone, so this list keeps the probe
/// running until the user leaves it with N. The probe's own views stack above
/// it and `ui::pop_to_plugin()` returns to it.
#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    line("enter");
    log::if_err(
        TAG,
        ui::ListBuilder::new(i18n::tr_meta("name"))
            .item(i18n::tr_key("status"), 0, ui::UI_ICON_INFO)
            .push(),
    );
    0
}

/// Runs when the plugin leaves the foreground.
#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    0
}

/// Answers `PLUGIN CMD sdk_probe <text>`: exercises the command channel inside
/// a dispatch. Each `cmd::reply_line` becomes one `| ` line on the serial
/// console, followed by `OK` (the closure returned `Ok`).
///
/// `totp add`, `totp list`, `totp edit <id>` and `totp del <id>` run the
/// key_access TOTP round trip on a test entry. Add, edit and delete ask the
/// user on the badge (Y, then the badge PIN); the outcome is logged by
/// plugin_on_action.
#[no_mangle]
pub extern "C" fn plugin_on_cmd(len: u32) -> i32 {
    cmd::handle(len, |command| {
        if let Some(args) = command.strip_prefix("totp ") {
            return totp_cmd(args.trim());
        }
        cmd::reply_line(&format!("command = {:?}", command))?;
        cmd::reply_line(&format!("cmd::REPLY_MAX = {}", cmd::REPLY_MAX))
    })
}

/// One `totp ...` command; see plugin_on_cmd.
fn totp_cmd(args: &str) -> cdc_badge_plugin::Result<()> {
    let (verb, rest) = args.split_once(' ').unwrap_or((args, ""));
    let id = || rest.trim().parse::<u32>().map_err(|_| Error::InvalidArg);
    match verb {
        "add" => {
            let entry = key_access::TotpEntry::from_otpauth(TOTP_TEST_URI)?;
            key_access::totp_add(&entry, TOTP_ACTION_ID)?;
            cmd::reply_line("queued: confirm on the badge")
        }
        "list" => {
            for e in key_access::totp_list()? {
                cmd::reply_line(&format!(
                    "{} {}:{} {} digits {} s {:?}",
                    e.id, e.issuer, e.name, e.digits, e.period, e.algorithm
                ))?;
            }
            Ok(())
        }
        "edit" => {
            let mut entry = key_access::TotpEntry::from_otpauth(TOTP_TEST_URI)?;
            entry.name = String::from(TOTP_EDITED_NAME);
            entry.secret = String::new(); // keeps the stored secret
            key_access::totp_edit(id()?, &entry, TOTP_ACTION_ID)?;
            cmd::reply_line("queued: confirm on the badge")
        }
        "del" => {
            key_access::totp_delete(id()?, TOTP_ACTION_ID)?;
            cmd::reply_line("queued: confirm on the badge")
        }
        _ => cmd::reply_line("usage: totp add | list | edit <id> | del <id>"),
    }
}

/// Receives the answer to the deferred lockscreen alert: `user_data` is 1 for Y
/// (confirm) or 0 for N (cancel).
#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
    if action_id == ALERT_ACTION_ID {
        line(if user_data == 1 {
            "lockscreen::alert answered YES"
        } else {
            "lockscreen::alert answered NO"
        });
    }
    if action_id == WATCH_ACTION_ID {
        // gpio::watch: `idx` is the pin, `user_data` its level at delivery.
        line(&format!(
            "gpio::watch fired: pin {} level {} [ok]",
            _idx, user_data
        ));
        log::if_err(TAG, gpio::watch(_idx as u8, None, 0));
        log::if_err(TAG, gpio::release(_idx as u8));
    }
    if action_id == TOTP_ACTION_ID {
        line(&format!(
            "key_access totp outcome = {:?}",
            key_access::Outcome::from_status(user_data)
        ));
    }
    if action_id == UART_RX_ACTION_ID {
        // uart rx action: `user_data` is the number of bytes waiting.
        let mut buf = [0u8; 32];
        let got = uart::read(&mut buf, 0);
        let ok = got.map(|n| &buf[..n]) == Ok(UART_PATTERN);
        line(&format!(
            "uart rx action: {} byte(s) waiting, read {:?} [{}]",
            user_data,
            got,
            pass(ok)
        ));
        log::if_err(TAG, uart::close());
    }
    if action_id == ECHO_ACTION_ID {
        // probe_echo job: consume the payload, log it, report success -
        // the minimal well-behaved provider round-trip.
        match feature::consume_job(feature::PAYLOAD_MAX) {
            Ok(Some(job)) => {
                line(&format!("probe_echo job: {} byte(s)", job.data.len()));
                log::if_err(TAG, feature::report_result(feature::STATUS_DONE));
            }
            Ok(None) => log::if_err(TAG, feature::report_result(feature::STATUS_ERROR)),
            Err(e) => {
                line(&format!("feature::consume_job -> {:?}", e));
                log::if_err(TAG, feature::report_result(feature::STATUS_ERROR));
            }
        }
    }
    0
}

/// Runs once per frame while the plugin is open; `uptime_ms` is the current
/// time in milliseconds. This uses the PHASE_* state machine to show a
/// "running" toast on the first tick, then, once that toast is gone, run the
/// probe once and show a "done" toast. Deferring the heavy work keeps the first
/// frame responsive, a good habit for any tick handler.
#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    let phase = PHASE.get();
    if phase == PHASE_INIT {
        // First tick: remember when we started and move to the waiting phase.
        START_MS.set(uptime_ms);
        PHASE.set(PHASE_WAIT);
        // Pop up a short on-screen message. `tr_key` resolves the translated
        // text for the key "running" (see the plugin's i18n strings).
        log::if_err(
            TAG,
            ui::push_toast(i18n::tr_key("running"), ui::UI_ICON_PLAY, RUNNING_TOAST_MS),
        );
        line(&format!("probe armed; starting in {} ms", PROBE_DELAY_MS));
    } else if phase == PHASE_WAIT && uptime_ms.saturating_sub(START_MS.get()) >= PROBE_DELAY_MS {
        // The "running" toast is gone. `saturating_sub` avoids underflow if the
        // clock ever goes backwards. Run everything once, then defer the alert
        // demo.
        PHASE.set(PHASE_DONE);
        START_MS.set(uptime_ms);
        run_probe();
        log::if_err(
            TAG,
            ui::push_toast(i18n::tr_key("done"), ui::UI_ICON_SUCCESS, 3000),
        );
        line("probe complete");
    } else if phase == PHASE_DONE && uptime_ms.saturating_sub(START_MS.get()) >= 3500 {
        // Once the "done" toast has cleared, raise the persistent Y/N alert a
        // background plugin would use to reach the user while the badge is
        // unlocked. The umlauts double as a UTF-8 round-trip check; the answer
        // arrives in plugin_on_action.
        PHASE.set(PHASE_ALERT);
        let rc = lockscreen::alert(
            "SDK probe alert: OK? äöü",
            ui::UI_ICON_ALERT,
            ALERT_ACTION_ID,
        );
        line(&format!("lockscreen::alert raised = {:?}", rc));
    }
    0
}

/// Calls every `probe_*` function in turn. Each one demonstrates a different
/// SDK module. The "==== ... ====" markers make the run easy to spot in the
/// serial log.
fn run_probe() {
    line("==== SDK probe start ====");
    probe_time();
    probe_power();
    probe_sysinfo();
    probe_random();
    probe_crypto();
    probe_nvs();
    probe_fs();
    probe_rmem();
    probe_secure_element();
    probe_keypad();
    probe_gpio();
    probe_spi();
    probe_uart();
    probe_gpio_watch(); // after spi: opening a bus on a watched pin ends the watch
    probe_key_access();
    probe_i2c();
    probe_sao();
    probe_http(); // before WiFi: WiFi probing may drop the connection
    probe_socket();
    probe_wifi();
    probe_ble();
    probe_display();
    probe_canvas();
    probe_pixel_strip();
    probe_usb();
    probe_event();
    probe_lockscreen();
    probe_i18n();
    probe_cmd();
    probe_feature();
    probe_vcard();
    probe_qr();
    probe_image();
    probe_surface();
    probe_net();
    probe_lifecycle();
    probe_ui();
    line("==== SDK probe end ====");
}

// time: read the clock and date. These need no capability and no setup, so
// they are the simplest possible SDK calls: just call and use the value.
// `{}` in format! prints a plain value; `{:?}` prints the debug form, used
// here for the `Option`/struct returns. Example:
//   if time::is_time_set() { let now = time::local_time(); }
fn probe_time() {
    line("-- time --");
    line(&format!("time::uptime_ms = {}", time::uptime_ms()));
    line(&format!("time::unix_time = {}", time::unix_time()));
    line(&format!("time::is_time_set = {}", time::is_time_set()));
    line(&format!(
        "time::timezone_offset = {}",
        time::timezone_offset()
    ));
    line(&format!("time::local_time = {:?}", time::local_time()));
}

// power: read battery and charger state. All read-only, all instant. Handy for
// a battery widget or for pausing heavy work when `battery_low()` is true.
fn probe_power() {
    line("-- power --");
    line(&format!("power::battery_mv = {}", power::battery_mv()));
    line(&format!("power::battery_pct = {}", power::battery_pct()));
    line(&format!(
        "power::usb_connected = {}",
        power::usb_connected()
    ));
    line(&format!(
        "power::power_source = {:?}",
        power::power_source()
    ));
    line(&format!(
        "power::charge_status = {:?}",
        power::charge_status()
    ));
    line(&format!("power::battery_low = {}", power::battery_low()));
    line(&format!(
        "power::battery_critical = {}",
        power::battery_critical()
    ));
}

// sysinfo: ask which firmware this is. Useful to enable features only when the
// firmware supports them, or to show a version string.
fn probe_sysinfo() {
    line("-- sysinfo --");
    line(&format!(
        "sysinfo::feature_enabled(0) = {}",
        sysinfo::feature_enabled(0)
    ));
    line(&format!(
        "sysinfo::firmware_version = {:?}",
        sysinfo::firmware_version()
    ));
    line(&format!(
        "sysinfo::build_profile = {:?}",
        sysinfo::build_profile()
    ));
}

// random: get random bytes. You create a buffer and pass it by reference
// (`&mut`); the call fills it in place. Example:
//   let mut key = [0u8; 16];
//   random::fill(&mut key)?;        // now `key` holds 16 random bytes
fn probe_random() {
    line("-- random --");
    let mut buf = [0u8; 16];
    line(&format!("random::fill(16) = {:?}", random::fill(&mut buf)));
    let mut buf2 = [0u8; 8];
    line(&format!(
        "random::fill_strict(8) = {:?}",
        random::fill_strict(&mut buf2)
    ));
    line(&format!("random::u32 = {:?}", random::u32()));
}

// crypto: hashing, encryption, and text encodings. This probe is
// "self-verifying": instead of just calling each function it checks the result
// against a known answer or does a round-trip (encode then decode and confirm
// you got the original back), printing PASS or FAIL.
fn probe_crypto() {
    line("-- crypto (self-verifying) --");

    // A hash is a fixed-size fingerprint of data. The SHA-256 of the text
    // "abc" is publicly known, so we compare against it to prove the call works.
    // SHA-256("abc") known answer.
    const SHA_ABC: [u8; 32] = [
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22,
        0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00,
        0x15, 0xad,
    ];
    match crypto::sha256(b"abc") {
        Ok(h) => line(&format!("crypto::sha256(\"abc\") {}", pass(h == SHA_ABC))),
        Err(_) => line("crypto::sha256 ERR"),
    }

    // HMAC is a hash that also depends on a secret key, used to prove a message
    // was not tampered with. Here we only check that the call succeeds.
    line(&format!(
        "crypto::hmac_sha256 = {}",
        pass(crypto::hmac_sha256(b"key", b"msg").is_ok())
    ));

    // AES-256-GCM locks data with a 32-byte key and a 12-byte nonce (iv), and
    // returns ciphertext plus a tag that detects tampering. We encrypt then
    // decrypt and confirm the text survived the trip.
    let pt = b"probe-plaintext-123";
    let key = [0x11u8; 32];
    let iv = [0x22u8; 12];
    match crypto::aes_gcm_encrypt(&key, &iv, b"aad", pt) {
        Ok(sealed) => {
            match crypto::aes_gcm_decrypt(&key, &iv, b"aad", &sealed.ciphertext, &sealed.tag) {
                Ok(round) => line(&format!("crypto::aes_gcm round-trip {}", pass(round == pt))),
                Err(_) => line("crypto::aes_gcm_decrypt ERR"),
            }
        }
        Err(_) => line("crypto::aes_gcm_encrypt ERR"),
    }

    // base64 / base32 / hex turn raw bytes into printable text (and back), e.g.
    // to embed binary data in a string or URL. Each is checked with a round-trip.
    let data: &[u8] = &[
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 250, 251, 252, 253, 254, 255,
    ];
    roundtrip(
        "base64",
        crypto::base64_encode(data).ok(),
        |s| crypto::base64_decode(&s).ok(),
        data,
    );
    roundtrip(
        "base32",
        crypto::base32_encode(data).ok(),
        |s| crypto::base32_decode(&s).ok(),
        data,
    );
    roundtrip(
        "hex",
        crypto::hex_encode(data).ok(),
        |s| crypto::hex_decode(&s).ok(),
        data,
    );
}

/// Test helper (not an SDK call): encode some data, decode it back with the
/// given closure, and log PASS if the result matches the original.
fn roundtrip(
    name: &str,
    encoded: Option<String>,
    decode: impl FnOnce(String) -> Option<alloc::vec::Vec<u8>>,
    original: &[u8],
) {
    let ok = match encoded {
        Some(s) => decode(s).map(|d| d == original).unwrap_or(false),
        None => false,
    };
    line(&format!("crypto::{} round-trip {}", name, pass(ok)));
}

/// Test helper: turn a true/false check into the text "PASS" or "FAIL".
fn pass(ok: bool) -> &'static str {
    if ok {
        "PASS"
    } else {
        "FAIL"
    }
}

// nvs: a small key/value store that survives a reboot, perfect for settings.
// Pattern: `set_*(key, value)` to save, `get_*(key)` to load. Each plugin gets
// its own private namespace, so your keys never clash with anyone else's.
// This probe writes, reads back, then erases, so it leaves nothing behind.
// Example: nvs::set_u32("brightness", 80)?; let b = nvs::get_u32("brightness");
fn probe_nvs() {
    line("-- nvs (own namespace round-trip) --");
    // Save a number, read it back, and confirm we got the same value.
    let set = nvs::set_u32("__probe_u32", 0xCAFE_F00D);
    let got = nvs::get_u32("__probe_u32");
    line(&format!(
        "nvs::set_u32/get_u32 {}",
        pass(set.is_ok() && got == Ok(Some(0xCAFE_F00D)))
    ));

    // The same round-trip for a binary blob...
    let blob_set = nvs::set_blob("__probe_blob", &[1, 2, 3, 4]);
    let blob_get = nvs::get_blob("__probe_blob", 32);
    line(&format!(
        "nvs::set_blob/get_blob {}",
        pass(blob_set.is_ok() && blob_get == Ok(Some([1, 2, 3, 4].to_vec())))
    ));

    // ...and for a text string.
    let str_set = nvs::set_str("__probe_str", "hello");
    let str_get = nvs::get_str("__probe_str", 32);
    line(&format!(
        "nvs::set_str/get_str {}",
        pass(str_set.is_ok() && str_get == Ok(Some(String::from("hello"))))
    ));

    // List our keys, then clean everything up so the probe is non-destructive.
    line(&format!("nvs::list_keys = {:?}", nvs::list_keys(256)));
    line(&format!(
        "nvs::erase(__probe_u32) = {:?}",
        nvs::erase("__probe_u32")
    ));
    line(&format!(
        "nvs::erase(__probe_blob) = {:?}",
        nvs::erase("__probe_blob")
    ));
    line(&format!(
        "nvs::erase(__probe_str) = {:?}",
        nvs::erase("__probe_str")
    ));
    // Namespace-scoped: only this plugin's own keys.
    line(&format!("nvs::erase_all = {:?}", nvs::erase_all()));
}

// fs: store whole files in the plugin's private folder (also kept across
// reboots). Use it for bigger data than nvs, like logs or downloaded content.
// Needs the `vfat` capability. Example:
//   fs::write_str("notes.txt", "hello")?;
//   let s = fs::read_str("notes.txt", 256);
fn probe_fs() {
    line("-- fs (own vFAT folder round-trip) --");
    // Write a file, read it back, and confirm the contents match.
    let write = fs::write_str("__probe.txt", "hello\nworld");
    let read = fs::read_str("__probe.txt", 64);
    line(&format!(
        "fs::write_str/read_str {}",
        pass(write.is_ok() && read == Ok(Some(String::from("hello\nworld"))))
    ));
    line(&format!("fs::size = {:?}", fs::size("__probe.txt")));
    line(&format!("fs::list = {:?}", fs::list(256)));
    line(&format!("fs::remove = {:?}", fs::remove("__probe.txt"))); // tidy up
}

// rmem: a few bytes of named storage inside the TROPIC01 security chip. The
// slot name must be declared in `capabilities.rmem`. If the chip is missing or
// the capability is not granted, `write` returns Err, which is fine here.
fn probe_rmem() {
    line("-- rmem (own pool slot 'probe') --");
    line(&format!("rmem::slot_size = {}", rmem::slot_size()));
    // Only continue the round-trip if the first write actually worked.
    match rmem::write("probe", &[0xAA, 0xBB, 0xCC]) {
        Ok(()) => {
            let rd = rmem::read("probe", 8);
            line(&format!(
                "rmem::write/read {}",
                pass(rd.map(|v| v == [0xAA, 0xBB, 0xCC]).unwrap_or(false))
            ));
            line(&format!("rmem::is_used = {:?}", rmem::is_used("probe")));
            line(&format!("rmem::erase = {:?}", rmem::erase("probe")));
        }
        Err(_) => line("rmem::write -> Err (SE absent or no capability) [ok]"),
    }
}

// secure_element: signing keys that live inside the security chip. The private
// key can never be read out; you can only ask the chip to sign with it. Typical
// flow: generate a key, export its public key, sign messages, verify elsewhere.
// This probe generates a throwaway key and deletes it again at the end.
fn probe_secure_element() {
    line("-- secure_element (reserved plugin slot) --");
    line(&format!(
        "secure_element::chip_id = {:?}",
        secure_element::chip_id(32)
    ));
    line(&format!(
        "secure_element::fw_version = {:?}",
        secure_element::fw_version()
    ));
    // Is a key with our name already stored?
    let used = secure_element::exists(ECC_KEY);
    line(&format!("secure_element::exists({}) = {:?}", ECC_KEY, used));
    if used != Ok(false) {
        // A key is already present (e.g. left by another plugin) or its
        // presence is unknown: do not touch it, just read the public part and
        // stop.
        line("secure_element: key present or unknown, skipping generate/sign/delete");
        line(&format!(
            "secure_element::pubkey = {:?}",
            secure_element::pubkey(ECC_KEY, secure_element::Curve::P256).map(|k| k.len())
        ));
        return;
    }
    // Create a fresh P-256 key, use it, then clean it up.
    match secure_element::generate(ECC_KEY, secure_element::Curve::P256) {
        Ok(()) => {
            // Prove exists() flips to true for a present key (was false above
            // because the probe deletes the key at the end of every run).
            line(&format!(
                "secure_element::exists after generate = {:?} (expect Ok(true))",
                secure_element::exists(ECC_KEY)
            ));
            line(&format!(
                "secure_element::pubkey len = {:?}",
                secure_element::pubkey(ECC_KEY, secure_element::Curve::P256).map(|k| k.len())
            ));
            line(&format!(
                "secure_element::ecdsa_sign = {:?}",
                secure_element::ecdsa_sign(ECC_KEY, b"probe").map(|_| ())
            ));
            line(&format!(
                "secure_element::delete = {:?}",
                secure_element::delete(ECC_KEY)
            ));
            line(&format!(
                "secure_element::exists after delete = {:?} (expect Ok(false))",
                secure_element::exists(ECC_KEY)
            ));
        }
        Err(_) => line("secure_element::generate -> Err (SE absent or no capability) [ok]"),
    }
}

// keypad: read the buttons directly. `is_pressed` tells you if a key is held
// right now; `consume_next` pops the next press from a queue (None if empty).
// Most plugins instead react to key events via the view callbacks; polling like
// this is for games or custom screens.
fn probe_keypad() {
    line("-- keypad --");
    line(&format!(
        "keypad::is_pressed(KEY_0) = {}",
        keypad::is_pressed(keypad::KEY_0)
    ));
    line(&format!(
        "keypad::consume_next = {:?}",
        keypad::consume_next()
    ));
}

// gpio: the expansion-port pins, plus PWM (square-wave output, e.g. to dim an
// LED) and ADC (read an analog voltage). Each pin must be declared in the
// manifest. Typical flow: set_direction -> write/read -> release when done.
// Example (blink): set_direction(pin, Output)?; write(pin, true)?; ... write(pin, false)?;
fn probe_gpio() {
    line("-- gpio / pwm / adc (SAO GPIO 15) --");
    let pin = gpio::pins::SAO_GPIO1; // friendly name instead of a raw number
    line(&format!(
        "gpio::set_direction = {:?}",
        gpio::set_direction(pin, gpio::Direction::Output)
    ));
    line(&format!("gpio::write(high) = {:?}", gpio::write(pin, true)));
    line(&format!("gpio::write(low) = {:?}", gpio::write(pin, false)));
    line(&format!(
        "gpio::set_pull = {:?}",
        gpio::set_pull(pin, gpio::Pull::Up)
    ));
    line(&format!("gpio::read = {:?}", gpio::read(pin)));
    // PWM duty is in per-mille (tenths of a percent): 500 = 50%, 250 = 25%.
    line(&format!(
        "gpio::pwm_start = {:?}",
        gpio::pwm_start(pin, 1000, 500)
    ));
    line(&format!(
        "gpio::pwm_set_duty = {:?}",
        gpio::pwm_set_duty(pin, 250)
    ));
    line(&format!("gpio::pwm_stop = {:?}", gpio::pwm_stop(pin)));
    line(&format!("gpio::adc_read(4) = {:?}", gpio::adc_read(4)));
    // Hand the pin back so other features can use it.
    line(&format!("gpio::release = {:?}", gpio::release(pin)));

    // Negative test: try to grab a hardware-reserved pin. GPIO 33 is an octal
    // PSRAM data line (SPIIO4); driving it corrupts the PSRAM bus and crashes
    // the device. The host must reject every operation on a blocked pin even
    // when a plugin asks for it directly. An Ok(()) here would be a security
    // bug; the manifest also cannot declare a blocked pin (load is rejected).
    const BLOCKED_PIN: u8 = 33;
    line(&format!(
        "gpio::set_direction(blocked {}) = {:?} (expect Err)",
        BLOCKED_PIN,
        gpio::set_direction(BLOCKED_PIN, gpio::Direction::Input)
    ));
    line(&format!(
        "gpio::read(blocked {}) = {:?} (expect Err)",
        BLOCKED_PIN,
        gpio::read(BLOCKED_PIN)
    ));
}

// gpio::watch: get an action when a pin changes level instead of polling it.
// The pin's input stays enabled next to the output, so writing the pin is
// enough to trigger it. The action arrives on a later tick in
// plugin_on_action, which stops the watch and releases the pin.
fn probe_gpio_watch() {
    line("-- gpio::watch (SAO GPIO 15, self-triggered) --");
    let pin = gpio::pins::SAO_GPIO1;
    line(&format!(
        "gpio::set_direction = {:?}",
        gpio::set_direction(pin, gpio::Direction::Output)
    ));
    line(&format!("gpio::write(low) = {:?}", gpio::write(pin, false)));
    line(&format!(
        "gpio::watch(rising) = {:?}",
        gpio::watch(pin, Some(gpio::Edge::Rising), WATCH_ACTION_ID)
    ));
    line(&format!("gpio::write(high) = {:?}", gpio::write(pin, true)));
    line("gpio::watch: action expected on the next tick");
}

// key_access: use the badge's secrets with the user's consent. Every request
// that changes something asks the user on the badge, so the probe run only
// checks what needs no answer: the otpauth parser, the list of this plugin's
// TOTP entries and the refusals at the call. `PLUGIN CMD sdk_probe totp ...`
// runs the real round trip.
fn probe_key_access() {
    line("-- key_access (TOTP, no request needing an answer) --");
    let entry = key_access::TotpEntry::from_otpauth(TOTP_TEST_URI);
    line(&format!(
        "key_access::TotpEntry::from_otpauth = {:?}",
        entry
    ));
    line(&format!(
        "key_access::totp_list = {:?}",
        key_access::totp_list()
    ));
    if let Ok(mut bad) = entry {
        bad.secret = String::from("not base32!");
        line(&format!(
            "key_access::totp_add(bad secret) = {:?} (expect InvalidArg)",
            key_access::totp_add(&bad, TOTP_ACTION_ID)
        ));
    }
    line(&format!(
        "key_access::totp_delete(foreign id) = {:?} (expect NotFound)",
        key_access::totp_delete(u32::from(u16::MAX), TOTP_ACTION_ID)
    ));
}

// spi: a full-duplex bus to sensors, displays, flash chips. Open it on
// granted pins, then every transfer sends bytes and reads the same number
// back. No device is attached here, so MISO shows the level of its pull
// resistor: all 0xFF with pull-up, all 0x00 with pull-down.
fn probe_spi() {
    line("-- spi (SCLK Grove SIG1, MOSI SAO 15, MISO SAO 16, no device) --");
    let pins = spi::Pins {
        sclk: gpio::pins::GROVE_1,
        mosi: Some(gpio::pins::SAO_GPIO1),
        miso: Some(gpio::pins::SAO_GPIO2),
        cs: None,
    };
    let opened = spi::open(pins, 0, SPI_FREQ_HZ);
    line(&format!("spi::open = {:?}", opened));
    if opened.is_err() {
        return;
    }
    for (pull, expect) in [(gpio::Pull::Up, 0xFF), (gpio::Pull::Down, 0x00)] {
        log::if_err(TAG, gpio::set_pull(gpio::pins::SAO_GPIO2, pull));
        let rx = spi::transfer(&SPI_PROBE_TX);
        let ok = rx
            .as_ref()
            .is_ok_and(|bytes| bytes.iter().all(|&b| b == expect));
        line(&format!(
            "spi::transfer (MISO {:?}) = {:02X?} [{}]",
            pull,
            rx,
            pass(ok)
        ));
    }
    line(&format!("spi::write = {:?}", spi::write(&SPI_PROBE_TX)));
    line(&format!("spi::read(2) = {:02X?}", spi::read(2)));
    line(&format!(
        "spi::write_read = {:02X?}",
        spi::write_read(&[0x9F], 3)
    ));
    line(&format!("spi::close = {:?}", spi::close()));
    line(&format!(
        "spi::transfer (closed) = {:?} (expect NotFound)",
        spi::transfer(&SPI_PROBE_TX)
    ));
}

// uart: a serial line to GPS modules, other microcontrollers, sensors. TX and
// RX on the same pin make a single-wire bus that hears its own bytes, a
// loopback without a cable. The first round polls with `read`; the second
// opens with a receive action, which fires on a later tick and closes the
// UART in plugin_on_action.
fn probe_uart() {
    line("-- uart (single-wire loopback on SAO 16) --");
    let config = uart::Config::n81(UART_BAUD);
    let opened = uart::open(Some(UART_PIN), Some(UART_PIN), config, 0);
    line(&format!("uart::open = {:?}", opened));
    if opened.is_err() {
        return;
    }
    line(&format!(
        "uart::write = {:?}",
        uart::write(UART_PATTERN, UART_WAIT_MS)
    ));
    let mut buf = [0u8; 32];
    let got = uart::read(&mut buf[..UART_PATTERN.len()], UART_WAIT_MS);
    let ok = got.map(|n| &buf[..n]) == Ok(UART_PATTERN);
    line(&format!("uart::read = {:?} [{}]", got, pass(ok)));
    line(&format!(
        "uart::read (empty) = {:?}",
        uart::read(&mut buf, 0)
    ));
    line(&format!(
        "uart::open (rx action) = {:?}",
        uart::open(Some(UART_PIN), Some(UART_PIN), config, UART_RX_ACTION_ID)
    ));
    line(&format!(
        "uart::write = {:?}",
        uart::write(UART_PATTERN, UART_WAIT_MS)
    ));
    line("uart: rx action expected on the next tick");
}

// i2c: talk to add-on chips over the two-wire bus. `scan` finds which 7-bit
// addresses answer; then you read/write to a specific address. Bus 1 is the
// expansion bus; bus 0 is internal and off-limits to plugins.
fn probe_i2c() {
    line("-- i2c (expansion bus 1) --");
    line(&format!("i2c::scan = {:?}", i2c::scan(1)));
    line(&format!("i2c::write = {:?}", i2c::write(1, 0x7F, &[0])));
    line(&format!("i2c::read = {:?}", i2c::read(1, 0x7F, 1)));
    // write_read does a write then an immediate read in one transaction, the
    // usual way to read a register: send the register number, read its value.
    line(&format!(
        "i2c::write_read = {:?}",
        i2c::write_read(1, 0x7F, &[0], 1)
    ));
}

// sao: the small EEPROM memory on an attached "Shitty Add-On" board. The
// firmware detects whether the EEPROM takes one or two address bytes; a read
// past the one-byte address space shows which width it uses. The detection
// compares the first bytes, so on an EEPROM whose first bytes are all equal
// (a blank one, for example) the width is not settled and the probe does not
// write. Otherwise it reads the original bytes, writes and verifies a test
// pattern, writes the originals back and checks the whole window again.
fn probe_sao() {
    line("-- sao eeprom (read/verify/restore) --");
    let orig = match sao::eeprom_read(0, SAO_WINDOW_LEN) {
        Ok(orig) => orig,
        Err(e) => return line(&format!("sao::eeprom_read -> {:?} (no SAO) [ok]", e)),
    };
    line(&format!("sao::eeprom_read = {:02X?}", orig));
    let width = match sao::eeprom_read(SAO_ONE_BYTE_SPACE, 1) {
        Ok(_) => 2,
        Err(Error::InvalidArg) => 1,
        Err(e) => {
            return line(&format!(
                "sao: address width check -> {:?}, write test skipped",
                e
            ))
        }
    };
    line(&format!("sao: address width = {} byte(s)", width));
    if orig.iter().all(|&b| b == orig[0]) {
        return line("sao: first bytes all equal, address width not settled, write test skipped");
    }
    let test =
        sao::eeprom_write(0, &SAO_PATTERN).and_then(|()| sao::eeprom_read(0, SAO_PATTERN.len()));
    line(&format!(
        "sao::eeprom_write + read back = {:02X?} (match: {})",
        test,
        test.as_deref() == Ok(&SAO_PATTERN[..])
    ));
    // The originals go back after every write attempt, a failed one included.
    let after = sao::eeprom_write(0, &orig[..SAO_PATTERN.len()])
        .and_then(|()| sao::eeprom_read(0, SAO_WINDOW_LEN));
    match after {
        Ok(now) if now == orig => line("sao: original bytes restored [ok]"),
        other => line(&format!(
            "sao: RESTORE FAILED, first bytes now {:02X?}, were {:02X?}",
            other, orig
        )),
    }
}

// wifi: read-only status here (are we online, SSID, IP, signal) plus an async
// scan for nearby networks. Most plugins do not connect by hand; they list
// `wifi_connected` in the manifest prerequisites and the host connects first.
fn probe_wifi() {
    line("-- wifi (read-only) --");
    line(&format!("wifi::is_connected = {}", wifi::is_connected()));
    line(&format!("wifi::ssid = {:?}", wifi::ssid()));
    line(&format!("wifi::ip = {:?}", wifi::ip()));
    line(&format!("wifi::rssi = {}", wifi::rssi()));
    line(&format!("wifi::mac = {:?}", wifi::mac()));
    // Scanning is asynchronous: start it, later check scan_done, then read the
    // results. The probe just fires each call once to show the shape.
    line(&format!("wifi::start_scan = {:?}", wifi::start_scan()));
    line(&format!("wifi::scan_done = {}", wifi::scan_done()));
    line(&format!(
        "wifi::scan_results = {:?}",
        wifi::scan_results(4).map(|v| v.len())
    ));
}

// ble: Bluetooth Low Energy. As a "peripheral" the badge offers a service that
// a phone connects to; as a "central" it scans for and reads other devices.
// Inbound data arrives asynchronously: you pass an `action_id`, the host later
// calls your `plugin_on_action`, and you pull the bytes with a `consume_*` call.
// This probe registers a throwaway service and immediately unregisters it.
fn probe_ble() {
    line("-- ble (read-only + register round-trip) --");
    line(&format!("ble::is_enabled = {}", ble::is_enabled()));
    line(&format!("ble::mac = {:?}", ble::mac()));
    line(&format!("ble::device_name = {:?}", ble::device_name()));
    line(&format!("ble::rssi = {}", ble::rssi()));
    line(&format!("ble::scan_start = {:?}", ble::scan_start(2000)));
    line(&format!("ble::scan_done = {}", ble::scan_done()));
    line(&format!(
        "ble::scan_results = {:?}",
        ble::scan_results(4).map(|v| v.len())
    ));
    line(&format!("ble::conn_handle = {}", ble::conn_handle()));

    // Peripheral round-trip: register a throwaway service on the reserved slot,
    // then unregister it. The host accepts only a service UUID the manifest
    // lists in `ble_service_uuids`; the bytes are little-endian, so this one is
    // "0ff0eedd-ccbb-aa99-8877-665544332211" there.
    let svc_uuid = [
        0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xF0,
        0x0F,
    ];
    let char_uuid = [
        0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xF1,
        0x0F,
    ];
    // A "characteristic" is one value the service exposes. The property flags
    // say it can be read, subscribed to (notify) and written; 4250 is the
    // action id fired when a phone writes to it.
    let mut chars = [ble::CharDef::new(
        char_uuid,
        ble::PROP_READ | ble::PROP_NOTIFY | ble::PROP_WRITE,
        4250,
    )];
    match ble::register_service(svc_uuid, &mut chars) {
        Ok(h) => {
            // On success the host fills in `chars[0].char_handle` for us.
            line(&format!(
                "ble::register_service = svc {}, char {}",
                h, chars[0].char_handle
            ));
            line(&format!(
                "ble::notify (no peer) = {:?}",
                ble::notify(chars[0].char_handle, b"hi")
            ));
            let mut wbuf = [0u8; 16];
            line(&format!(
                "ble::consume_write (empty) = {:?}",
                ble::consume_write(chars[0].char_handle, &mut wbuf)
            ));
            line(&format!(
                "ble::unregister_service = {:?}",
                ble::unregister_service(h)
            ));
        }
        Err(e) => line(&format!("ble::register_service -> {:?} [ok if BLE off]", e)),
    }
    let mut nbuf = [0u8; 32];
    line(&format!(
        "ble::consume_notification (empty) = {:?}",
        ble::consume_notification(&mut nbuf)
    ));
}

// display: draw pixels straight onto the screen (advanced; needs the
// `display_lowlevel` capability). You draw into an off-screen buffer, then
// `flush` shows it. For normal UIs the `canvas` module below is much easier.
fn probe_display() {
    line("-- display (lowlevel; screen effects expected) --");
    let (w, h) = (display::width(), display::height());
    line(&format!("display::width/height = {}x{}", w, h));
    line(&format!("display::is_busy = {}", display::is_busy()));
    line(&format!("display::clear = {:?}", display::clear()));
    line(&format!(
        "display::draw_pixel = {:?}",
        display::draw_pixel(1, 1, 1)
    ));
    line(&format!(
        "display::draw_line = {:?}",
        display::draw_line(0, 0, 10, 10, 1)
    ));
    line(&format!(
        "display::draw_rect = {:?}",
        display::draw_rect(2, 2, 8, 8, 1)
    ));
    line(&format!(
        "display::fill_rect = {:?}",
        display::fill_rect(4, 4, 4, 4, 1)
    ));
    line(&format!(
        "display::draw_text = {:?}",
        display::draw_text(0, 20, "probe", 1, 1)
    ));
    line(&format!("display::flush = {:?}", display::flush(0))); // nothing shows until this
}

// canvas: a managed drawing screen with built-in widgets (sliders, text fields,
// buttons). The usual flow is: push a canvas, draw text/shapes, add widgets,
// `commit` to show it, and `pop` to close it. The host handles key input for
// the focused widget; you handle the drawing. Widget ids (1, 2, 3 here) are
// your own labels for reading values back later.
fn probe_canvas() {
    line("-- canvas (push, draw everything, widgets, then pop) --");
    // push(title, key_action_id, widget_action_id): the two ids are fired back
    // to plugin_on_action for key presses and widget changes.
    let pushed = canvas::push("Probe canvas", 4400, 4401);
    line(&format!("canvas::push = {:?}", pushed));
    if pushed.is_err() {
        return; // nothing shown, so nothing to draw on or pop
    }
    let size = canvas::body_size(); // drawable area in pixels
    line(&format!("canvas::body_size = {:?}", size));
    let (w, _) = size.unwrap_or((0, 0));
    line(&format!(
        "canvas::set_footer = {:?}",
        canvas::set_footer("canvas footer")
    ));
    line(&format!("canvas::clear = {:?}", canvas::clear()));
    line(&format!(
        "canvas::set_text_size = {:?}",
        canvas::set_text_size(2)
    ));
    line(&format!(
        "canvas::set_font = {:?}",
        canvas::set_font(canvas::FONT_BOLD_9PT)
    ));
    // pick_font_that_fits just measures: it returns the biggest listed font
    // whose text fits in the width, so you can avoid clipping long strings.
    line(&format!(
        "canvas::pick_font_that_fits = {:?}",
        canvas::pick_font_that_fits(
            "Probe",
            120,
            &[
                canvas::FONT_BOLD_12PT,
                canvas::FONT_BOLD_9PT,
                canvas::FONT_BUILTIN
            ]
        )
    ));
    line(&format!(
        "canvas::set_text_inverted = {:?}",
        canvas::set_text_inverted(false)
    ));
    // Drawing primitives: text, aligned text, rectangles, lines, pixel, circle,
    // triangle, rounded rectangle, and a 1-bpp bitmap.
    line(&format!(
        "canvas::draw_text = {:?}",
        canvas::draw_text(0, 10, "probe")
    ));
    line(&format!(
        "canvas::draw_text_aligned = {:?}",
        canvas::draw_text_aligned(0, 24, w as i16, "centered", canvas::ALIGN_CENTER)
    ));
    line(&format!(
        "canvas::draw_rect (outline) = {:?}",
        canvas::draw_rect(2, 40, 20, 12, false)
    ));
    line(&format!(
        "canvas::draw_rect (filled) = {:?}",
        canvas::draw_rect(26, 40, 20, 12, true)
    ));
    line(&format!("canvas::hline = {:?}", canvas::hline(0, 60, 80)));
    line(&format!("canvas::vline = {:?}", canvas::vline(0, 0, 60)));
    line(&format!(
        "canvas::draw_pixel = {:?}",
        canvas::draw_pixel(54, 42)
    ));
    line(&format!(
        "canvas::draw_line (diagonal) = {:?}",
        canvas::draw_line(52, 54, 78, 40)
    ));
    line(&format!(
        "canvas::draw_circle (outline) = {:?}",
        canvas::draw_circle(96, 46, 8, false)
    ));
    line(&format!(
        "canvas::draw_circle (filled) = {:?}",
        canvas::draw_circle(120, 46, 8, true)
    ));
    line(&format!(
        "canvas::draw_triangle = {:?}",
        canvas::draw_triangle(140, 54, 156, 38, 172, 54, false)
    ));
    line(&format!(
        "canvas::draw_round_rect = {:?}",
        canvas::draw_round_rect(180, 38, 28, 16, 4, false)
    ));
    // 8x8 checkerboard bitmap (1 bpp, MSB first, one byte per row).
    let checker: [u8; 8] = [0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55];
    line(&format!(
        "canvas::draw_bitmap = {:?}",
        canvas::draw_bitmap(214, 38, 8, 8, &checker)
    ));
    line("canvas: draw primitives done");
    // Add interactive widgets, each with a unique id you choose.
    // id 1: min, max, initial, step
    line(&format!(
        "canvas::add_slider(1) = {:?}",
        canvas::add_slider(1, 0, 100, 50, 5)
    ));
    // id 2: max length, initial text
    line(&format!(
        "canvas::add_text(2) = {:?}",
        canvas::add_text(2, 16, Some("hi"))
    ));
    line(&format!(
        "canvas::add_button(3) = {:?}",
        canvas::add_button(3)
    ));
    // Change the slider from code.
    line(&format!(
        "canvas::set_value(1) = {:?}",
        canvas::set_value(1, 42)
    ));
    line(&format!(
        "canvas::get_value(1) = {:?}",
        canvas::get_value(1)
    ));
    // Change the text field from code.
    line(&format!(
        "canvas::set_text(2) = {:?}",
        canvas::set_text(2, "edited")
    ));
    line(&format!(
        "canvas::get_text(2) = {:?}",
        canvas::get_text(2, 16)
    ));
    // Send key input to the slider.
    line(&format!(
        "canvas::set_focus(1) = {:?}",
        canvas::set_focus(1)
    ));
    line(&format!("canvas::get_focus = {:?}", canvas::get_focus()));
    line(&format!(
        "canvas::set_key_repeat = {:?}",
        canvas::set_key_repeat(400, 120)
    ));
    line(&format!(
        "canvas::remove_widget(3) = {:?}",
        canvas::remove_widget(3)
    ));
    // false = fast partial refresh; show what we drew
    line(&format!("canvas::commit = {:?}", canvas::commit(false)));
    line("canvas: widgets + commit done");
    line(&format!("ui::pop (canvas) = {:?}", ui::pop())); // close the canvas view
}

// pixel_strip: drive an addressable LED strip (WS2812 and similar). Flow:
// init the strip on a pin, set pixel colors into a buffer, then `refresh` to
// actually light them up, and `deinit` when finished. Colors only appear after
// refresh. Example: init(pin, 8, Grb)?; fill(0,0,40)?; refresh()?;
fn probe_pixel_strip() {
    line("-- pixel_strip (Grove SIG0, 1 LED round-trip) --");
    line(&format!(
        "pixel_strip::is_ready (pre) = {}",
        pixel_strip::is_ready()
    ));
    // Init may fail if the capability is missing or the pin is busy; only use
    // the strip if it succeeded.
    match pixel_strip::init(gpio::pins::GROVE_0, 1, pixel_strip::Format::Grb) {
        Ok(()) => {
            line(&format!("pixel_strip::length = {}", pixel_strip::length()));
            line(&format!(
                "pixel_strip::fill = {:?}",
                pixel_strip::fill(0, 0, 0)
            ));
            line(&format!(
                "pixel_strip::set = {:?}",
                pixel_strip::set(0, 0, 0, 0)
            ));
            line(&format!(
                "pixel_strip::refresh = {:?}",
                pixel_strip::refresh()
            ));
            line(&format!("pixel_strip::clear = {:?}", pixel_strip::clear()));
            // Push the cleared buffer (LED off).
            line(&format!(
                "pixel_strip::refresh (cleared) = {:?}",
                pixel_strip::refresh()
            ));
            line(&format!(
                "pixel_strip::deinit = {:?}",
                pixel_strip::deinit()
            ));
        }
        Err(_) => line("pixel_strip::init -> Err (no capability / pin busy) [ok]"),
    }
}

// usb: write raw bytes straight to the USB serial port. The `b"..."` prefix
// makes a byte string. Useful for talking to a script on the host computer.
fn probe_usb() {
    line("-- usb cdc --");
    line(&format!(
        "usb::cdc_write = {:?}",
        usb::cdc_write(b"[probe] usb_cdc_write\n")
    ));
}

// event: ask to be notified when something happens (a key press, charging
// starts, the badge unlocks, ...). You subscribe with a bitmask of event types
// and an action id; when an event fires the host calls your plugin_on_action.
// Remember to unsubscribe when you no longer need it.
fn probe_event() {
    line("-- event bus (subscribe/unsubscribe) --");
    match event::subscribe(event::KEY_PRESSED, 4242) {
        Ok(id) => {
            line(&format!("event::subscribe = {}", id));
            // `id` is the handle returned by subscribe.
            line(&format!(
                "event::unsubscribe = {:?}",
                event::unsubscribe(id)
            ));
        }
        Err(e) => line(&format!("event::subscribe -> {:?}", e)),
    }
    // Plugins can also broadcast their own events to other plugins/modules.
    line(&format!(
        "event::publish_module_event = {:?}",
        event::publish_module_event(1, 0)
    ));
}

// lockscreen: add one quick-action entry to the lock-screen menu. When the user
// picks it, the host calls your plugin_on_action with the given action id.
fn probe_lockscreen() {
    line("-- lockscreen quick action --");
    line(&format!(
        "lockscreen::register = {:?}",
        lockscreen::register("running", 4243)
    ));
    line(&format!(
        "lockscreen::unregister = {:?}",
        lockscreen::unregister()
    ));
    // lockscreen::alert (persistent Y/N while the badge is unlocked) is exercised
    // after the probe finishes, in plugin_on_tick -> PHASE_ALERT, so it does not
    // get clobbered by the other modal pushes below.
    line("lockscreen::alert deferred to end of probe");
}

// i18n: look up translated text. `tr_key` reads your plugin's strings,
// `tr_meta` your manifest fields (name, description), `tr_core` the OS strings.
// The badge picks the language; you always ask by key and get the right text.
fn probe_i18n() {
    line("-- i18n --");
    line(&format!(
        "i18n::current_language = {:?}",
        i18n::current_language()
    ));
    line(&format!(
        "i18n::tr_key(running) = {:?}",
        i18n::tr_key("running")
    ));
    line(&format!(
        "i18n::tr_meta(name) = {:?}",
        i18n::tr_meta("name")
    ));
    line(&format!(
        "i18n::tr_core(core.ok) = {:?}",
        i18n::tr_core("core.ok")
    ));
}

// cmd: read a command someone sent to this plugin over serial
// (`PLUGIN CMD <id> <args>`) and answer it. Normally you call `consume` and
// `reply` inside the optional `plugin_on_cmd` export (see `plugin_on_cmd`
// above); here no command is being dispatched.
fn probe_cmd() {
    line("-- cmd (plugin command channel) --");
    // Read outside plugin_on_cmd is refused -> Err(Busy).
    line(&format!("cmd::consume = {:?}", cmd::consume(64)));
    // A reply outside plugin_on_cmd is refused -> Err(Busy).
    line(&format!("cmd::reply = {:?}", cmd::reply("probe")));
}

// http: fetch data from the internet. Needs WiFi, so the probe skips the live
// request when offline. Flow: open(method, url, timeout) -> optionally set
// headers/body -> perform() returns the status code -> read_to_string() reads
// the body. The request closes itself when `req` goes out of scope.
fn probe_http() {
    line("-- http (live request, only when WiFi is connected) --");
    if !wifi::is_connected() {
        line("http: WiFi not connected, skipping live request");
        return;
    }
    match http::Request::open(http::GET, "http://example.com/", 8000) {
        Ok(req) => {
            let _ = req.header("Accept", "text/plain");
            match req.perform() {
                Ok(status) => {
                    line(&format!("http::perform status = {}", status)); // e.g. 200
                    line(&format!("http::content_length = {}", req.content_length()));
                    match req.read_to_string() {
                        Ok(body) => line(&format!("http::read_to_string = {} bytes", body.len())),
                        Err(e) => line(&format!("http::read_to_string -> {:?}", e)),
                    }
                }
                Err(e) => line(&format!("http::perform -> {:?}", e)),
            }
        }
        Err(e) => line(&format!("http::open -> {:?}", e)),
    }
}

// socket: the low-level transport under http. Open a connected TCP stream or
// UDP socket to one remote endpoint, then write/read raw bytes; build your own
// protocol (MQTT, DNS, ...) on top. Needs WiFi and the "socket" capability.
// Both probes are real round-trips: TCP speaks a bare HTTP request, UDP sends a
// DNS query to a public resolver and checks the reply echoes the same id.
fn probe_socket() {
    line("-- socket (TCP + UDP client, only when WiFi is connected) --");
    if !wifi::is_connected() {
        line("socket: WiFi not connected, skipping");
        return;
    }

    // TCP: connect -> write a minimal HTTP/1.0 request -> read the status line.
    match socket::TcpStream::connect("example.com", 80, 5000) {
        Ok(stream) => {
            let request = b"GET / HTTP/1.0\r\nHost: example.com\r\n\r\n";
            match stream.write(request, 5000) {
                Ok(n) => line(&format!("socket::tcp write = {} bytes", n)),
                Err(e) => line(&format!("socket::tcp write -> {:?}", e)),
            }
            let mut buf = [0u8; 64];
            match stream.read(&mut buf, 5000) {
                Ok(n) => line(&format!(
                    "socket::tcp read = {} bytes, HTTP reply = {}",
                    n,
                    buf.starts_with(b"HTTP")
                )),
                Err(e) => line(&format!("socket::tcp read -> {:?}", e)),
            }
            // stream closes itself when `stream` goes out of scope.
        }
        Err(e) => line(&format!("socket::tcp connect -> {:?}", e)),
    }

    // UDP: a connected socket fixes the peer, so write/read need no address.
    // Query the A record for example.com from a public DNS resolver.
    match socket::UdpSocket::connect("8.8.8.8", 53, 5000) {
        Ok(sock) => {
            let query: [u8; 29] = [
                0x12, 0x34, // transaction id
                0x01, 0x00, // flags: standard query, recursion desired
                0x00, 0x01, // QDCOUNT = 1
                0x00, 0x00, // ANCOUNT
                0x00, 0x00, // NSCOUNT
                0x00, 0x00, // ARCOUNT
                0x07, b'e', b'x', b'a', b'm', b'p', b'l', b'e', // "example"
                0x03, b'c', b'o', b'm', // "com"
                0x00, // root label
                0x00, 0x01, // QTYPE = A
                0x00, 0x01, // QCLASS = IN
            ];
            match sock.write(&query, 5000) {
                Ok(n) => line(&format!("socket::udp write = {} bytes", n)),
                Err(e) => line(&format!("socket::udp write -> {:?}", e)),
            }
            let mut buf = [0u8; 64];
            match sock.read(&mut buf, 5000) {
                Ok(n) => line(&format!(
                    "socket::udp read = {} bytes, id echoed = {}",
                    n,
                    n >= 2 && buf[0] == 0x12 && buf[1] == 0x34
                )),
                Err(e) => line(&format!("socket::udp read -> {:?}", e)),
            }
            // sock closes itself when `sock` goes out of scope.
        }
        Err(e) => line(&format!("socket::udp connect -> {:?}", e)),
    }
}

// ui: the easy, high-level way to show screens and ask the user for input.
// `push_*` puts a view on a stack; `pop` removes the top one. Input views
// (confirm, list, slider, text, ...) fire an action id into plugin_on_action,
// and you read the entered value with `consume_input_int`/`consume_input_text`.
// This probe pushes one of each kind and immediately pops it so nothing sticks.

// feature: the external-feature mechanism (host API 0.8). This probe provides
// "probe_echo" (declared in meta.json), so availability checks see a live
// provider; calling a feature on yourself is rejected by design.
fn probe_feature() {
    line("-- feature (external features) --");
    line(&format!(
        "feature::register_provider(probe_echo) = {:?}",
        feature::register_provider("probe_echo", 4500)
    ));
    line(&format!(
        "feature::feature_available(probe_echo) = {:?}",
        feature::feature_available("probe_echo")
    ));
    line(&format!(
        "feature::feature_available(no_such_feature) = {:?}",
        feature::feature_available("no_such_feature_xyz")
    ));
    // Self-calls are refused (InvalidArg) - a provider cannot be its own caller.
    line(&format!(
        "feature::use_ext_feature(probe_echo, self) -> {:?} [refusal expected]",
        feature::use_ext_feature("probe_echo", b"ping", 0)
    ));
    line(&format!(
        "feature::consume_job (none pending) = {:?}",
        feature::consume_job(64).map(|job| job.is_some())
    ));
    line(&format!(
        "feature::report_result (no job) -> {:?} [refusal expected]",
        feature::report_result(feature::STATUS_DONE)
    ));
}

// vcard: read the own card and walk the received store; then a full
// add -> update -> delete round-trip so nothing persists.
fn probe_vcard() {
    line("-- vcard (read + add/update/delete round-trip) --");
    line(&format!(
        "vcard::own = {:?}",
        vcard::own().map(|v| v.map(|card| card.len()))
    ));
    let count = vcard::received_count();
    line(&format!("vcard::received_count = {:?}", count));
    if matches!(count, Ok(n) if n > 0) {
        line(&format!(
            "vcard::received_display(0) = {:?}",
            vcard::received_display(0)
        ));
        line(&format!(
            "vcard::received(0) = {:?}",
            vcard::received(0).map(|v| v.len())
        ));
    }
    let probe_card = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:SDK Probe\r\nEND:VCARD\r\n";
    match vcard::received_add(probe_card) {
        Ok(()) => {
            // The store re-sorts on writes: find our card again by display name.
            match find_probe_card() {
                Ok(Some(i)) => {
                    let updated =
                        "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:SDK Probe\r\nORG:Probe\r\nEND:VCARD\r\n";
                    line(&format!(
                        "vcard::received_update = {:?}",
                        vcard::received_update(i, updated)
                    ));
                    // Re-locate after the update re-sort, then clean up.
                    match find_probe_card() {
                        Ok(Some(j)) => line(&format!(
                            "vcard::received_delete = {:?}",
                            vcard::received_delete(j)
                        )),
                        other => line(&format!("vcard: probe card after update = {:?}", other)),
                    }
                }
                Ok(None) => line("vcard: probe card not found after add (unexpected)"),
                Err(e) => line(&format!("vcard: locating probe card -> {:?}", e)),
            }
        }
        Err(e) => line(&format!(
            "vcard::received_add -> {:?} [ok if store full / no capability]",
            e
        )),
    }
}

/// Index of the probe's own card in the received store, if present.
fn find_probe_card() -> cdc_badge_plugin::Result<Option<u16>> {
    for i in 0..vcard::received_count()? {
        if vcard::received_display(i).as_deref() == Ok("SDK Probe") {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

// qr: pure compute - measure then render a small code and sanity-check the
// raster geometry (packed rows, MSB-first, set bit = black).
fn probe_qr() {
    line("-- qr (measure + render) --");
    let data = "https://example.org";
    line(&format!(
        "qr::measure = {:?}",
        qr::measure(data, 20, qr::Ecc::Low)
    ));
    match qr::render_bitmap(data, 20, qr::Ecc::Low, 2, 2) {
        Ok(bmp) => line(&format!(
            "qr::render_bitmap = {} px side, stride {}, {} bytes",
            bmp.side_px,
            bmp.stride_bytes,
            bmp.data.len()
        )),
        Err(e) => line(&format!("qr::render_bitmap -> {:?}", e)),
    }
}

// image: decode an embedded 1x1 PNG and render it scaled + dithered to 1-bpp.
fn probe_image() {
    line("-- image (decode embedded PNG fixture) --");
    const PNG_1X1: [u8; 70] = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0x64,
        0xF8, 0xCF, 0x50, 0x0F, 0x00, 0x03, 0x86, 0x01, 0x80, 0x5A, 0x34, 0x7D, 0x6B, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    line(&format!("image::info = {:?}", image::info(&PNG_1X1)));
    match image::render(&PNG_1X1, 32) {
        Ok(img) => line(&format!(
            "image::render = {}x{}, stride {}, {} bytes",
            img.width_px,
            img.height_px,
            img.stride_bytes,
            img.data.len()
        )),
        Err(e) => line(&format!("image::render -> {:?}", e)),
    }
}

// surface: create an offscreen render target, draw with every primitive,
// measure text, then export the packed raster and a JPEG.
fn probe_surface() {
    line("-- surface (create, draw everything, export raster + jpg) --");
    let surf = match surface::Surface::create(128, 64) {
        Ok(s) => s,
        Err(e) => {
            line(&format!("surface::create -> {:?}", e));
            return;
        }
    };
    line(&format!(
        "surface = {}x{}, stride {}",
        surf.width(),
        surf.height(),
        surf.stride_bytes()
    ));
    line(&format!("surface.set_font = {:?}", surf.set_font(1)));
    line(&format!(
        "surface.set_text_size = {:?}",
        surf.set_text_size(1)
    ));
    line(&format!(
        "surface.measure_text = {:?}",
        surf.measure_text("probe")
    ));
    line(&format!(
        "surface.draw_text = {:?}",
        surf.draw_text(2, 16, "probe")
    ));
    line(&format!(
        "surface.draw_text_aligned = {:?}",
        surf.draw_text_aligned(0, 32, 128, "mid", surface::Align::Center)
    ));
    line(&format!("surface.set_shade = {:?}", surf.set_shade(128)));
    line(&format!(
        "surface.draw_rect = {:?}",
        surf.draw_rect(0, 40, 20, 10, true)
    ));
    line(&format!(
        "surface.draw_circle = {:?}",
        surf.draw_circle(40, 45, 8, false)
    ));
    line(&format!(
        "surface.draw_triangle = {:?}",
        surf.draw_triangle(60, 40, 70, 55, 50, 55, true)
    ));
    line(&format!(
        "surface.draw_round_rect = {:?}",
        surf.draw_round_rect(80, 40, 20, 12, 3, false)
    ));
    line(&format!(
        "surface.draw_line = {:?}",
        surf.draw_line(0, 0, 127, 63)
    ));
    line(&format!("surface.hline = {:?}", surf.hline(0, 62, 128)));
    line(&format!("surface.vline = {:?}", surf.vline(126, 0, 64)));
    line(&format!("surface.draw_pixel = {:?}", surf.draw_pixel(1, 1)));
    let bmp = [0xF0u8, 0x0F];
    line(&format!(
        "surface.draw_bitmap = {:?}",
        surf.draw_bitmap(100, 2, 16, 1, &bmp)
    ));
    match surf.export() {
        Ok(r) => line(&format!(
            "surface.export = {} bytes, stride {}",
            r.data.len(),
            r.stride_bytes
        )),
        Err(e) => line(&format!("surface.export -> {:?}", e)),
    }
    match surf.export_jpg(80) {
        Ok(j) => line(&format!("surface.export_jpg = {} bytes", j.len())),
        Err(e) => line(&format!("surface.export_jpg -> {:?}", e)),
    }
    line(&format!("surface.clear = {:?}", surf.clear()));
    // Dropping the handle destroys the surface host-side.
}

// net: the inbound TCP listener. sdk_probe lacks the net_listen capability, so
// listen is refused (logged as a passing "refused"); accept returns nothing.
fn probe_net() {
    line("-- net (inbound listener; refused without net_listen) --");
    line(&format!(
        "net::listen(0 invalid) = {:?}",
        net::listen(0, 9000)
    ));
    line(&format!(
        "net::listen(8080) -> {:?} [refusal expected]",
        net::listen(8080, 9000)
    ));
    line(&format!(
        "net::accept pending = {:?}",
        net::accept().map(|stream| stream.is_some())
    ));
    line(&format!("net::close(8080) = {:?}", net::close(8080)));
}

// lifecycle: opt-in residency. Setting it is harmless here (no background cap
// means it has no lasting effect); we set it back to false to leave no trace.
fn probe_lifecycle() {
    line("-- lifecycle (opt-in residency) --");
    line(&format!(
        "lifecycle::set_resident(true) = {:?}",
        lifecycle::set_resident(true)
    ));
    line(&format!(
        "lifecycle::set_resident(false) = {:?}",
        lifecycle::set_resident(false)
    ));
}

fn probe_ui() {
    line("-- ui (push every view type, then pop) --");

    // The host API speaks UTF-8: text (HTML entities, umlauts and all) is passed
    // straight to the UI functions, which convert it for the display.

    // Toasts and messages disappear on their own; info and confirm stay until
    // dismissed. The last argument of push_confirm is the action id fired with
    // idx=1 (yes) or idx=0 (no).
    // Transient / modal pushes.
    line(&format!(
        "ui::push_toast = {:?}",
        ui::push_toast("probe toast", ui::UI_ICON_INFO, 300)
    ));
    // The message replaces the toast and stays on screen for at least a
    // second. `ui::pop()` closes the plugin's modal before its view, so it is
    // closed here; otherwise the next pop below would take it instead of its
    // view.
    push_and_pop(
        "ui::push_message",
        ui::push_message("probe message", ui::UI_ICON_INFO, 300),
    );
    push_and_pop("ui::push_info", ui::push_info("Probe", "info body"));
    push_and_pop(
        "ui::push_confirm",
        ui::push_confirm("confirm?", ui::UI_ICON_INFO, 4300),
    );

    // A scrollable list is built with a builder: set the title, the actions for
    // select/menu, add items (label, your id, icon), then push().
    // List view + list mutators.
    let list = ui::ListBuilder::new("Probe list")
        .on_select(4301)
        .on_menu(4302)
        .item("Item A", 1, ui::UI_ICON_BULLET)
        .item("Item B", 2, ui::UI_ICON_BULLET)
        .alt("probe item alt")
        .push();
    line(&format!("ui::ListBuilder::push = {:?}", list));
    if list.is_ok() {
        // The list can then be edited in place without rebuilding the whole thing.
        line(&format!(
            "ui::set_footer = {:?}",
            ui::set_footer("footer hint")
        ));
        line(&format!(
            "ui::set_list_empty = {:?}",
            ui::set_list_empty("empty text")
        ));
        line(&format!(
            "ui::update_list_item = {:?}",
            ui::update_list_item(0, "Item A*", 1, ui::UI_ICON_CIRCLE)
        ));
        line(&format!(
            "ui::insert_list_item = {:?}",
            ui::insert_list_item(1, "Item Ins", 3, ui::UI_ICON_BULLET)
        ));
        line(&format!(
            "describe::item_alt = {:?}",
            describe::item_alt(0, "probe alt")
        ));
        line(&format!(
            "ui::remove_list_item = {:?}",
            ui::remove_list_item(2)
        ));
        // `replace` swaps the current list for a new one in place (the common
        // "refresh after an action" pattern) instead of stacking another view.
        line(&format!(
            "ui::ListBuilder::replace = {:?}",
            ui::ListBuilder::new("Probe list 2")
                .on_select(4301)
                .item("X", 9, ui::UI_ICON_BULLET)
                .replace()
        ));
        line(&format!("ui::pop (list) = {:?}", ui::pop()));
    }

    // A context menu is a small popup, built the same way as a list.
    // Context menu.
    push_and_pop(
        "ui::ContextMenuBuilder::push",
        ui::ContextMenuBuilder::new("Ctx")
            .on_select(4303)
            .item("C1", 1, ui::UI_ICON_BULLET)
            .push(),
    );

    // A slider asks for a number; read it later via consume_input_int.
    // Slider.
    push_and_pop(
        "ui::SliderBuilder::push",
        ui::SliderBuilder::new("Slider")
            .range(0, 100)
            .initial(50)
            .step(5)
            .unit("%")
            .on_save(4304)
            .push(),
    );

    // Color picker.
    push_and_pop(
        "ui::push_color_picker",
        ui::push_color_picker(10, 20, 30, 4305),
    );

    // Text entry: T9 for normal text, password for masked input. Read the
    // result later via consume_input_text.
    // Text inputs.
    push_and_pop(
        "ui::push_t9_input",
        ui::push_t9_input("T9", Some("hi"), 16, 4306),
    );
    push_and_pop("ui::push_password", ui::push_password("PW", None, 16, 4307));

    // Specialised pickers for a date, a time, and a numeric PIN.
    // Date / time / PIN entry.
    push_and_pop("ui::push_date", ui::push_date("Date", 30, 5, 2026, 4308));
    push_and_pop("ui::push_time", ui::push_time("Time", 12, 34, 4309));
    push_and_pop("ui::push_pin_entry", ui::push_pin_entry("PIN", 6, 3, 4310));
    // After a confirm the PIN view waits for the plugin's verdict. The view
    // above was popped unconfirmed, so nothing waits: Err(NotFound).
    line(&format!(
        "ui::pin_entry_result = {:?}",
        ui::pin_entry_result(false)
    ));

    // These read the value the user confirmed in the views above. Here nothing
    // is pending (we popped everything), so both return Ok(None).
    // Input consumers (no pending input -> Ok(None)).
    line(&format!(
        "ui::consume_input_int = {:?}",
        ui::consume_input_int()
    ));
    line(&format!(
        "ui::consume_input_text = {:?}",
        ui::consume_input_text(32)
    ));

    // acquire_exclusive takes over the whole screen; set_inactivity fires an
    // action after the user is idle; wink blinks the backlight; repaint forces
    // a redraw.
    // Exclusive lock / inactivity / wink / repaint.
    line(&format!(
        "ui::acquire_exclusive = {:?}",
        ui::acquire_exclusive()
    ));
    line(&format!(
        "ui::release_exclusive = {:?}",
        ui::release_exclusive()
    ));
    line(&format!(
        "ui::set_inactivity = {:?}",
        ui::set_inactivity(600_000, 4311)
    ));
    line(&format!("ui::wink = {:?}", ui::wink(1, 60)));
    line(&format!("ui::repaint = {:?}", ui::repaint()));

    // Speech output description of the plugin's top view, and an announcement.
    let amended = describe::amend(|edit| {
        line(&format!("describe::lines = {}", edit.lines()));
        line(&format!(
            "describe::get = {:?}",
            edit.get(describe::Part::Text)
        ));
        line(&format!(
            "describe::get keys = {:?}",
            edit.get(describe::Part::Keys)
        ));
        edit.alt("SDK probe")
    });
    line(&format!("describe::amend = {:?}", amended));
    line(&format!(
        "describe::announce = {:?}",
        describe::announce("SDK probe")
    ));

    // Return to the plugin's root view.
    line(&format!("ui::pop_to_plugin = {:?}", ui::pop_to_plugin()));
}

/// Test helper: log the outcome of a view push and pop the view again only
/// when the push showed it, so a failed push never pops a foreign view.
fn push_and_pop(name: &str, pushed: cdc_badge_plugin::Result<()>) {
    line(&format!("{} = {:?}", name, pushed));
    if pushed.is_ok() {
        line(&format!("ui::pop = {:?}", ui::pop()));
    }
}

/// Host test of the SAO probe against a stub EEPROM behind the host API.
#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use core::cell::{Cell, RefCell};
    use core::ffi::{c_char, c_int};
    use std::vec::Vec;

    /// Bytes of the stub EEPROMs: the one-byte part holds 256, the other more.
    const ONE_BYTE_SIZE: usize = 0x100;
    const TWO_BYTE_SIZE: usize = 0x1000;

    std::thread_local! {
        /// Content of the stub EEPROM.
        static EEPROM: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
        /// `host_sao_eeprom_write` calls.
        static WRITES: Cell<u32> = const { Cell::new(0) };
    }

    /// `HOST_ERR_INVALID_ARG` past the address space, as the host reports it.
    fn access(offset: u16, len: usize, op: impl FnOnce(&mut [u8])) -> c_int {
        EEPROM.with_borrow_mut(|mem| {
            let start = usize::from(offset);
            match mem.get_mut(start..start + len) {
                Some(range) => {
                    op(range);
                    cdc_badge_plugin::ffi::HOST_OK
                }
                None => cdc_badge_plugin::ffi::HOST_ERR_INVALID_ARG,
            }
        })
    }

    #[no_mangle]
    extern "C" fn host_log(_level: u8, _tag: *const c_char, _msg: *const c_char) {}

    #[no_mangle]
    extern "C" fn host_sao_eeprom_read(offset: u16, buf: *mut u8, len: usize) -> c_int {
        access(offset, len, |range| unsafe {
            core::ptr::copy_nonoverlapping(range.as_ptr(), buf, len)
        })
    }

    #[no_mangle]
    extern "C" fn host_sao_eeprom_write(offset: u16, buf: *const u8, len: usize) -> c_int {
        WRITES.set(WRITES.get() + 1);
        access(offset, len, |range| unsafe {
            core::ptr::copy_nonoverlapping(buf, range.as_mut_ptr(), len)
        })
    }

    /// Run the probe on an EEPROM of `size` bytes holding `content`; return
    /// the content afterwards and the number of writes.
    fn probe(size: usize, content: impl Fn(usize) -> u8) -> (Vec<u8>, Vec<u8>, u32) {
        let before: Vec<u8> = (0..size).map(content).collect();
        EEPROM.set(before.clone());
        WRITES.set(0);
        probe_sao();
        (before, EEPROM.take(), WRITES.get())
    }

    #[test]
    fn the_sao_probe_leaves_the_eeprom_as_it_found_it() {
        for size in [ONE_BYTE_SIZE, TWO_BYTE_SIZE] {
            let (before, after, writes) = probe(size, |i| i as u8);
            assert_eq!(after, before, "{size} bytes");
            assert!(writes > 0, "{size} bytes");
        }
    }

    #[test]
    fn the_sao_probe_does_not_write_a_blank_eeprom() {
        let (before, after, writes) = probe(ONE_BYTE_SIZE, |_| 0xFF);
        assert_eq!(after, before);
        assert_eq!(writes, 0);
    }
}
