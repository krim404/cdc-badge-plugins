//! \file
//! \brief Badge finder: locates a "Find me" badge by WiFi FTM distance and
//! BLE RSSI.
//!
//! Estimation, models and views are host-testable; `app` holds the radio and
//! UI glue and the lifecycle exports, built for the badge only.

// no_std only on the badge; host-side `cargo test` builds against std.
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

#[cfg(target_arch = "wasm32")]
mod app;
pub mod bearing;
pub mod estimate;
pub mod findme;
pub mod gfx;
pub mod home;
pub mod pending;
pub mod scan;
pub mod sched;
pub mod seek;
pub mod strings;
pub mod view_bearing;
pub mod view_findme;
pub mod view_home;
pub mod view_seek;
pub mod widgets;

#[cfg(all(test, feature = "preview"))]
mod preview;
