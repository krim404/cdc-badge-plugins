//! \file
//! \brief Congress schedule plugin for the CDC Badge.

// no_std only on the badge; host-side `cargo test` builds against std.
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

pub mod agent;
pub mod app;
pub mod cache;
pub mod consts;
pub mod core;
pub mod friends;
pub mod gfx;
pub mod i18n;
pub mod info;
pub mod mine;
pub mod model;
pub mod net;
pub mod prefs;
pub mod schedule;
pub mod sync;
pub mod views;
