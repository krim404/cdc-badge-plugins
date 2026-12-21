//! \file
//! \brief QR TOTP import: reads otpauth:// QR codes from a GM60 scanner on
//!        the Grove pins and adds them to the badge's 2FA store.
//!
//! Wiring (Raspberry Pi header labels): GM60 TXD -> GV1 (GPIO 3, our RX),
//! GM60 RXD -> GV0 (GPIO 2, our TX), GND -> GND, VCC -> 3V3. The GM60 sends
//! each decoded code as plain text at 9600 8N1, followed by CR by default.
//!
//! Every add goes through the firmware's key_access consent flow: the badge
//! shows account and issuer, asks for Y and the badge PIN, and reports the
//! outcome back to `plugin_on_action`. The plugin never sees a stored
//! secret or a code.

// no_std only on the badge; host-side `cargo test` builds against std.
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

#[cfg(target_arch = "wasm32")]
mod app;
pub mod repeat;
pub mod scan;
