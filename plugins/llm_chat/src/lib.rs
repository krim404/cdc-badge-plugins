//! \file
//! \brief Chat client for OpenAI-compatible chat completion endpoints.
//!
//! Request building, response parsing and the chat model are host-testable;
//! `app` holds the HTTP, storage and UI glue and the lifecycle exports,
//! built for the badge only.

// no_std only on the badge; host-side `cargo test` builds against std.
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

#[cfg(target_arch = "wasm32")]
mod actions;
#[cfg(target_arch = "wasm32")]
mod app;

pub mod agent;
pub mod api;
pub mod chat;
pub mod config;
pub mod index;
