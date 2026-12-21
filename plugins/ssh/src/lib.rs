//! \file
//! \brief SSH client plugin: profiles, password or badge key login, host key
//! check, a line terminal on the e-paper canvas and a command line gateway.
//!
//! Protocol, terminal and storage logic are host-testable; `app` holds the
//! socket, NVS and UI glue and the lifecycle exports, built for the badge only.

// no_std only on the badge; host-side `cargo test` builds against std.
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(target_arch = "wasm32")]
mod getrandom_shim;

pub mod actions;
pub mod ansi;
pub mod authkeys;
pub mod cli;
pub mod keys;
pub mod known_hosts;
pub mod profile;
pub mod screen;
pub mod session;
pub mod store;
