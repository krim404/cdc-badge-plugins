//! \file
//! \brief TROPIC01 R-Memory access addressed by name.
//!
//! Only names listed in the plugin's manifest `capabilities.rmem` are
//! reachable; the host injects the capability check on every call.
//! A slot belongs to the plugin that wrote it: names are scoped per plugin,
//! two plugins declaring the same name get separate slots. Uninstalling the
//! plugin erases its slots.

use crate::{check, ffi, Error, Result};
use alloc::vec::Vec;

/// \brief Maximum number of bytes a slot name may carry, excluding the
///        trailing NUL.
pub const RMEM_NAME_MAX: usize = ffi::HOST_RMEM_NAME_MAX as usize;

fn cstr(name: &str) -> Result<[u8; RMEM_NAME_MAX + 1]> {
    if name.is_empty() || name.len() > RMEM_NAME_MAX {
        return Err(Error::InvalidArg);
    }
    let mut buf = [0u8; RMEM_NAME_MAX + 1];
    buf[..name.len()].copy_from_slice(name.as_bytes());
    Ok(buf)
}

/// \brief Read the contents of a named rmem slot.
///
/// The returned bytes stay in the plugin heap until the plugin overwrites
/// them; the firmware zeroes the plugin's whole linear memory when it unloads
/// the plugin.
/// \param name    Slot name declared in `capabilities.rmem`, 1-15 chars.
/// \param max_len Maximum number of payload bytes to read.
/// \return The payload bytes, or `Err` if the slot is unknown, empty, or
///         capability-denied.
pub fn read(name: &str, max_len: usize) -> Result<Vec<u8>> {
    let n = cstr(name)?;
    crate::host_read(max_len, |buf, cap| unsafe {
        ffi::host_rmem_read_named(n.as_ptr().cast(), buf, cap)
    })
}

/// \brief Write a payload to a named rmem slot.
///
/// On first write the host allocates a physical slot from the plugin
/// pool; subsequent writes overwrite that same slot.
/// \param name Slot name declared in `capabilities.rmem`, 1-15 chars.
/// \param data Payload bytes, at most [`slot_size`].
/// \return `Ok(())` on success; `Err(Error::InvalidArg)` when `data` is
///         longer than [`slot_size`], nothing is written then; another `Err` on
///         capability denial or a full plugin pool.
pub fn write(name: &str, data: &[u8]) -> Result<()> {
    let n = cstr(name)?;
    if data.len() > usize::from(slot_size()) {
        return Err(Error::InvalidArg);
    }
    check(unsafe { ffi::host_rmem_write_named(n.as_ptr().cast(), data.as_ptr(), data.len()) })
}

/// \brief Erase the contents of a named rmem slot.
/// \param name Slot name declared in `capabilities.rmem`.
/// \return `Ok(())` on success, `Err` if the slot does not exist or is
///         capability-denied.
pub fn erase(name: &str) -> Result<()> {
    let n = cstr(name)?;
    check(unsafe { ffi::host_rmem_erase_named(n.as_ptr().cast()) })
}

/// \brief Whether a named slot currently holds a value.
/// \param name Slot name declared in `capabilities.rmem`.
/// \return `true` if the slot has been written to since allocation,
///         `Err(Error::InvalidArg)` for a name outside 1-15 bytes.
pub fn is_used(name: &str) -> Result<bool> {
    let n = cstr(name)?;
    Ok(unsafe { ffi::host_rmem_name_used(n.as_ptr().cast()) })
}

/// \brief Largest payload one rmem slot holds.
/// \return Payload bytes per slot (the slot minus the record header and the
///         owner id).
pub fn slot_size() -> u16 {
    unsafe { ffi::host_rmem_slot_size() }
}
