//! \file
//! \brief Plugin command channel.
//!
//! The host forwards a command string (e.g. from the `PLUGIN CMD <id> <args>`
//! serial subcommand) by firing the optional `plugin_on_cmd(len)` export. The
//! plugin pulls the bytes with [`consume`] inside that handler and returns text
//! to the caller with [`reply`] / [`reply_line`]. The export's return value is
//! the result the caller sees: `0` is success, a negative `HOST_ERR_*` code is
//! a failure reported with that code. [`handle`] wires all of this up:
//!
//! ```ignore
//! #[no_mangle]
//! pub extern "C" fn plugin_on_cmd(len: u32) -> i32 {
//!     cmd::handle(len, |command| {
//!         for word in command.split_whitespace() {
//!             cmd::reply_line(word)?;
//!         }
//!         Ok(())
//!     })
//! }
//! ```

use crate::{check, ffi, Error, Result};
use alloc::string::String;

/// \brief Bytes one command reply holds; text beyond is dropped and the caller
///        sees the reply as truncated.
pub const REPLY_MAX: usize = ffi::HOST_CMD_REPLY_MAX as usize;

/// \brief Read the command string buffered by the host for this plugin.
///        Valid only inside `plugin_on_cmd`.
/// \param max_len Buffer capacity; allocates `max_len + 1` bytes.
/// \return The command, `Ok(None)` for an empty or already consumed command,
///         `Err(Error::Busy)` outside `plugin_on_cmd`,
///         `Err(Error::InvalidArg)` for text that is not UTF-8.
pub fn consume(max_len: usize) -> Result<Option<String>> {
    let bytes = crate::host_read(max_len.saturating_add(1), |buf, cap| unsafe {
        ffi::host_cmd_consume(buf.cast(), cap)
    })?;
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    if end == 0 {
        return Ok(None);
    }
    core::str::from_utf8(&bytes[..end])
        .map(|text| Some(String::from(text)))
        .map_err(|_| Error::InvalidArg)
}

/// \brief Append `text` to the reply of the running command. Valid only inside
///        `plugin_on_cmd`; call it as often as needed, `\n` separates lines.
///        Control characters other than TAB and LF reach the caller as `?`.
/// \return `Err(Error::Busy)` outside `plugin_on_cmd`, `Err(Error::NoMemory)`
///         when the reply is full ([`REPLY_MAX`]; the part that fits is kept).
pub fn reply(text: &str) -> Result<()> {
    let data = crate::slice_ptr(text.as_bytes()) as *const core::ffi::c_char;
    check(unsafe { ffi::host_cmd_reply(data, text.len()) })
}

/// \brief Append `text` and a line break to the reply, see [`reply`].
pub fn reply_line(text: &str) -> Result<()> {
    reply(text)?;
    reply("\n")
}

/// \brief Run a `plugin_on_cmd` handler and map its result to the export's
///        return value.
/// \param len The `len` argument of `plugin_on_cmd`.
/// \param f Receives the command string; an empty command arrives as `""`.
/// \return `0` when `f` returns `Ok`, else the error's `HOST_ERR_*` code. A
///         command that is not valid UTF-8 returns `HOST_ERR_INVALID_ARG`, a
///         failed read its own code, both without calling `f`.
pub fn handle<F>(len: u32, f: F) -> i32
where
    F: FnOnce(&str) -> Result<()>,
{
    let result = consume(len as usize).and_then(|command| f(command.as_deref().unwrap_or("")));
    match result {
        Ok(()) => ffi::HOST_OK,
        Err(e) => e.code(),
    }
}
