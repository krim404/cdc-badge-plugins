//! \file
//! \brief C3 Countdown: big day countdown for the next or running events
//!        of the CCC calendar.
//!
//! Shows the countdown on a canvas, keeps the parsed events in NVS so it
//! works offline, refreshes over WiFi in the background and answers the
//! serial diagnostic commands `status` and `refresh`.
//!
//! The pure modules (`date`, `text`, `ics`, `cache`, `select`, `refresh`)
//! also build on the host, where `cargo test -p c3_countdown` tests them.

// no_std only on the badge; host-side `cargo test` builds against std.
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

pub mod app;
pub mod cache;
pub mod date;
pub mod ics;
pub mod refresh;
pub mod remind;
pub mod select;
pub mod text;
#[cfg(target_arch = "wasm32")]
mod views;

use cdc_badge_plugin::plugin_main;

plugin_main!();

/// \brief Lifecycle hook fired once when the plugin is loaded.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    app::plugin_init()
}

/// \brief Lifecycle hook fired once when the plugin is unloaded.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    app::plugin_deinit()
}

/// \brief Lifecycle hook fired every time the user opens the plugin.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    app::plugin_on_enter()
}

/// \brief Lifecycle hook fired when the user leaves the plugin view.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    app::plugin_on_exit()
}

/// \brief Lifecycle hook fired periodically by the host tick task.
/// \param uptime_ms Milliseconds since boot.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    app::plugin_on_tick(uptime_ms)
}

/// \brief Lifecycle hook fired when one of the plugin's views fires an action.
/// \param action_id Action id registered with the view.
/// \param idx Row/item/widget index, depending on the action.
/// \param user_data Action payload (canvas key code for key actions).
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, idx: u32, user_data: u32) -> i32 {
    app::plugin_on_action(action_id, idx, user_data)
}

/// \brief Serial command hook; forwards `status` and `refresh` diagnostics.
/// \param len Length of the command string pulled via `cmd::consume`.
/// \return `0` on success, or a negative `HOST_ERR_*` code.
#[no_mangle]
pub extern "C" fn plugin_on_cmd(len: u32) -> i32 {
    app::plugin_on_cmd(len)
}
