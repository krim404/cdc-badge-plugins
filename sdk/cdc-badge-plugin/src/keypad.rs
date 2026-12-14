//! \file
//! \brief Direct polling of the 12-button keypad.
//!
//! Most plugins receive key input through view callbacks or the event bus;
//! these helpers are for plugins that poll the pad directly (games, custom
//! canvases).

use crate::{check, ffi, optional, Result};

pub const KEY_0: u8 = ffi::KEY_0 as u8;
pub const KEY_1: u8 = ffi::KEY_1 as u8;
pub const KEY_2: u8 = ffi::KEY_2 as u8;
pub const KEY_3: u8 = ffi::KEY_3 as u8;
pub const KEY_4: u8 = ffi::KEY_4 as u8;
pub const KEY_5: u8 = ffi::KEY_5 as u8;
pub const KEY_6: u8 = ffi::KEY_6 as u8;
pub const KEY_7: u8 = ffi::KEY_7 as u8;
pub const KEY_8: u8 = ffi::KEY_8 as u8;
pub const KEY_9: u8 = ffi::KEY_9 as u8;
pub const KEY_Y: u8 = ffi::KEY_Y as u8;
pub const KEY_N: u8 = ffi::KEY_N as u8;

/// \brief Whether `key` (one of the `KEY_*` constants) is currently held.
pub fn is_pressed(key: u8) -> bool {
    unsafe { ffi::host_key_pressed(key) }
}

/// \brief Pop the next queued key press, if any.
/// \return The `KEY_*` code, `Ok(None)` when the queue is empty or its next
///         entry is a long press, `Err` on failure.
pub fn consume_next() -> Result<Option<u8>> {
    let mut out: u8 = 0;
    optional(check(unsafe { ffi::host_key_consume_next(&mut out) }).map(|()| out))
}
