//! \file
//! \brief Print Counter - a demo tying together NVS persistence, a T9-edited
//!        setting, an HTTP GET and the `thermo_print` external feature.
//!
//! The single view offers "Print #<n>". Selecting it brings WiFi up if needed,
//! fetches the configured URL with `;N` replaced by the current number, and
//! hands the response text to the printer plugin. The counter advances once
//! that plugin reports the print as done. A job without a status after
//! `JOB_TIMEOUT_MS` (120 s) counts as failed.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::{
    feature, http, i18n, lifecycle, log, nvs, plugin_main, time, ui, wifi, Error, PluginCell,
    Result,
};

plugin_main!();

const TAG: &str = "print_counter";

const NVS_URL: &str = "url";
const NVS_NUM: &str = "num";

/// Replaced by the current counter value in the configured URL.
const PLACEHOLDER: &str = ";N";
const URL_MAX: u16 = 256;
const WIFI_TIMEOUT_MS: u32 = 15_000;
const HTTP_TIMEOUT_MS: u32 = 10_000;
/// Lines of the response that are printed; the rest is dropped.
const PRINT_LINES_MAX: usize = 40;
/// Longest wait for the printer's status of a job, in milliseconds.
const JOB_TIMEOUT_MS: u64 = 120_000;

const ACT_SELECT: u32 = 1;
const ACT_URL_DONE: u32 = 2;
const ACT_STATUS: u32 = 3;

const ITEM_PRINT: u32 = 0;
const ITEM_URL: u32 = 1;

struct State {
    num: u32,
    url: String,
    /// A job was handed to the printer and its status is still pending.
    job_pending: bool,
    /// Uptime in milliseconds when the pending job was handed over.
    job_started_ms: u64,
}

static STATE: PluginCell<State> = PluginCell::new(State {
    num: 0,
    url: String::new(),
    job_pending: false,
    job_started_ms: 0,
});

#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    // A failed NVS read is not "no value yet": counting on from 0 would
    // overwrite the stored counter, so the plugin shows the error instead.
    if let Err(e) = load() {
        log::if_err(
            TAG,
            ui::push_info(i18n::tr_meta("name"), format!("NVS: {:?}", e)),
        );
        return 0;
    }
    log::if_err(TAG, render());
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    log::if_err(TAG, expire_job(uptime_ms));
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
    log::if_err(TAG, on_action(action_id, user_data));
    0
}

/// Read the counter and the URL; a missing key starts empty.
fn load() -> Result<()> {
    let num = nvs::get_u32(NVS_NUM)?.unwrap_or(0);
    let url = nvs::get_str(NVS_URL, URL_MAX as usize)?.unwrap_or_default();
    let mut st = STATE.borrow_mut();
    st.num = num;
    st.url = url;
    Ok(())
}

fn on_action(action_id: u32, user_data: u32) -> Result<()> {
    match action_id {
        ACT_SELECT => match user_data {
            ITEM_PRINT => do_print(),
            ITEM_URL => edit_url(),
            _ => Ok(()),
        },
        ACT_URL_DONE => {
            // The T9 view pops itself; user_data 1 = confirmed (cancel fires
            // no action).
            if user_data == 1 {
                if let Some(text) = ui::consume_input_text(URL_MAX as usize)? {
                    let url: String = text.trim().into();
                    nvs::set_str(NVS_URL, &url)?;
                    STATE.borrow_mut().url = url;
                }
            }
            render()
        }
        ACT_STATUS => {
            // Fired while the printer plugin is in the foreground, so this only
            // persists; plugin_on_enter redraws the list on the way back.
            if !STATE.borrow().job_pending {
                return Ok(());
            }
            job_finished()?;
            if user_data == feature::STATUS_DONE as u32 {
                let num = STATE.borrow().num.wrapping_add(1);
                nvs::set_u32(NVS_NUM, num)?;
                STATE.borrow_mut().num = num;
            } else {
                log::warn(TAG, &format!("print job failed with status {}", user_data));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn render() -> Result<()> {
    let num = STATE.borrow().num;
    ui::ListBuilder::new(i18n::tr_meta("name"))
        .on_select(ACT_SELECT)
        .item(
            format!("{}{}", i18n::tr_key("print_label"), num),
            ITEM_PRINT,
            ui::UI_ICON_PLAY,
        )
        .item(i18n::tr_key("menu_url"), ITEM_URL, ui::UI_ICON_PARAGRAPH)
        .replace()
}

fn edit_url() -> Result<()> {
    let st = STATE.borrow();
    let initial = if st.url.is_empty() {
        None
    } else {
        Some(st.url.as_str())
    };
    ui::push_t9_input(i18n::tr_key("url_title"), initial, URL_MAX, ACT_URL_DONE)
}

/// Release the WiFi reservation and the residency held for a print job.
fn job_finished() -> Result<()> {
    STATE.borrow_mut().job_pending = false;
    let released = wifi::release();
    let resident = lifecycle::set_resident(false);
    released.and(resident)
}

/// Give up on a job whose status has not arrived within [`JOB_TIMEOUT_MS`]:
/// release it like a failed job and tell the user.
fn expire_job(uptime_ms: u64) -> Result<()> {
    {
        let st = STATE.borrow();
        if !st.job_pending || uptime_ms.saturating_sub(st.job_started_ms) < JOB_TIMEOUT_MS {
            return Ok(());
        }
    }
    log::warn(TAG, "no status from the printer, job given up");
    let finished = job_finished();
    let shown = ui::push_message(i18n::tr_key("print_timeout"), ui::UI_ICON_ERROR, 2500);
    finished.and(shown)
}

/// Release WiFi and show `key`'s text as an error message.
fn fail_with(key: &str) -> Result<()> {
    log::if_err(TAG, wifi::release());
    ui::push_message(i18n::tr_key(key), ui::UI_ICON_ERROR, 2500)
}

fn do_print() -> Result<()> {
    let (pending, url, num) = {
        let st = STATE.borrow();
        (st.job_pending, st.url.clone(), st.num)
    };
    if pending {
        return Ok(());
    }
    if url.is_empty() {
        ui::push_message(i18n::tr_key("need_url"), ui::UI_ICON_ALERT, 2000)?;
        return edit_url();
    }
    if wifi::request(WIFI_TIMEOUT_MS).is_err() {
        return fail_with("no_wifi");
    }
    let target = url.replace(PLACEHOLDER, &format!("{}", num));
    let Some(body) = fetch(&target) else {
        return fail_with("http_failed");
    };
    let text = first_lines(body.trim(), PRINT_LINES_MAX);
    if text.is_empty() {
        return fail_with("empty_text");
    }
    // The `background` capability only permits residency; claiming it keeps
    // this plugin loaded while the printer plugin takes the foreground, so the
    // status action still arrives.
    lifecycle::set_resident(true)?;
    {
        let mut st = STATE.borrow_mut();
        st.job_pending = true;
        st.job_started_ms = time::uptime_ms();
    }
    if let Err(e) = feature::use_ext_feature("thermo_print", &text_job(text), ACT_STATUS) {
        log::warn(TAG, &format!("thermo_print rejected: {:?}", e));
        job_finished()?;
        // NotFound already raised the host's "no plugin provides this feature" modal.
        if e != Error::NotFound {
            ui::push_message(i18n::tr_key("print_failed"), ui::UI_ICON_ERROR, 2500)?;
        }
    }
    Ok(())
}

/// GET `url` and return at most [`feature::PAYLOAD_MAX`] bytes of the body as
/// text (invalid UTF-8 is replaced, not rejected).
fn fetch(url: &str) -> Option<String> {
    log::info(TAG, &format!("GET {}", url));
    let req = http::Request::open(http::GET, url, HTTP_TIMEOUT_MS).ok()?;
    req.header("Accept", "text/plain").ok()?;
    let status = req.perform().ok()?;
    if status / 100 != 2 {
        log::warn(TAG, &format!("HTTP {}", status));
        return None;
    }
    let body = req.read_to_vec_max(feature::PAYLOAD_MAX).ok()?;
    Some(String::from_utf8_lossy(&body).into_owned())
}

/// The first `max` lines of `text`.
fn first_lines(text: &str, max: usize) -> &str {
    match text.match_indices('\n').nth(max.saturating_sub(1)) {
        Some((end, _)) => text[..end].trim_end(),
        None => text,
    }
}

/// Wrap `text` in a `thermo_print` text job (see
/// `plugins/thermo_printer/README.md`): magic "TX", version 1, reserved 0,
/// then UTF-8. The printer plugin does the word wrapping and pagination.
fn text_job(text: &str) -> Vec<u8> {
    const HEADER: [u8; 4] = [0x54, 0x58, 1, 0];
    let mut end = text.len().min(feature::PAYLOAD_MAX - HEADER.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = Vec::with_capacity(HEADER.len() + end);
    out.extend_from_slice(&HEADER);
    out.extend_from_slice(&text.as_bytes()[..end]);
    out
}

/// Host tests of the job deadline against stubs of the host functions it calls.
#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use core::cell::Cell;
    use core::ffi::{c_char, c_int};

    std::thread_local! {
        /// `host_wifi_release` calls.
        static WIFI_RELEASES: Cell<u32> = const { Cell::new(0) };
        /// Last value `host_set_resident` received.
        static RESIDENT: Cell<bool> = const { Cell::new(true) };
        /// `host_ui_push_message` calls.
        static MESSAGES: Cell<u32> = const { Cell::new(0) };
    }

    #[no_mangle]
    extern "C" fn host_log(_level: u8, _tag: *const c_char, _msg: *const c_char) {}

    #[no_mangle]
    extern "C" fn host_wifi_release() -> c_int {
        WIFI_RELEASES.set(WIFI_RELEASES.get() + 1);
        0
    }

    #[no_mangle]
    extern "C" fn host_set_resident(resident: bool) -> c_int {
        RESIDENT.set(resident);
        0
    }

    #[no_mangle]
    extern "C" fn host_ui_push_message(_text: *const c_char, _icon: u8, _ms: u32) -> c_int {
        MESSAGES.set(MESSAGES.get() + 1);
        0
    }

    #[no_mangle]
    extern "C" fn host_i18n_current_language() -> u8 {
        0
    }

    /// Every lookup gives the empty text.
    #[no_mangle]
    extern "C" fn host_i18n_tr_key(_key: *const c_char, out: *mut c_char, _cap: u32) -> c_int {
        unsafe { *out = 0 };
        0
    }

    #[no_mangle]
    extern "C" fn host_i18n_tr_meta(_field: *const c_char, out: *mut c_char, _cap: u32) -> c_int {
        unsafe { *out = 0 };
        0
    }

    #[no_mangle]
    extern "C" fn host_i18n_tr_core(_key: *const c_char, out: *mut c_char, _cap: u32) -> c_int {
        unsafe { *out = 0 };
        0
    }

    #[test]
    fn a_job_without_status_is_given_up_after_the_deadline() {
        const STARTED_MS: u64 = 5_000;
        {
            let mut st = STATE.borrow_mut();
            st.job_pending = true;
            st.job_started_ms = STARTED_MS;
        }

        plugin_on_tick(STARTED_MS + JOB_TIMEOUT_MS - 1);
        assert!(STATE.borrow().job_pending);
        assert_eq!(WIFI_RELEASES.get(), 0);

        plugin_on_tick(STARTED_MS + JOB_TIMEOUT_MS);
        assert!(!STATE.borrow().job_pending);
        assert_eq!(WIFI_RELEASES.get(), 1);
        assert!(!RESIDENT.get());
        assert_eq!(MESSAGES.get(), 1);

        // The given-up job is not released a second time.
        plugin_on_tick(STARTED_MS + 2 * JOB_TIMEOUT_MS);
        assert_eq!(WIFI_RELEASES.get(), 1);
        assert_eq!(MESSAGES.get(), 1);
    }
}
