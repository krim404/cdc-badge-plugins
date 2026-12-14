//! \file
//! \brief Animated one-line name badge.
//!
//! Shows a single line of text (the wearer's name, T9-entered, NVS-stored)
//! and rotates through eight e-paper animation effects that mix the host
//! animation framework (element tweens, sprite playback, marquee) with
//! hand-rolled per-tick effects (Bayer dissolves, glitch bursts, orbits).
//!
//! The whole crate also builds on the host for `cargo test -p name_badge`,
//! which tests the pure helper modules (`rng`, `dither`, `textmath`, `gfx`).

#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

pub mod dither;
pub mod gfx;
pub mod rng;
pub mod textmath;

mod engine;
mod fx;
mod namefit;
mod plugin;
