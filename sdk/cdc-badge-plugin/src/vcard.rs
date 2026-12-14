//! \file
//! \brief vCard store access: read and manage the badge's own vCard and the
//!        received-card store.
//!
//! Requires the manifest capability `vcard: true`. All strings are vCard 4.0
//! UTF-8 text as stored; display strings are the parsed formatted names the
//! firmware's own contact list shows. Received cards are addressed by their
//! sorted position (the firmware's list order), 0-based. Write operations
//! re-sort the store, so re-read positions after any mutation.

use crate::{check, ffi, optional, Error, Result};
use alloc::string::String;
use core::ffi::{c_char, c_int};

/// Maximum vCard text length including the NUL (`HOST_VCARD_MAX_LEN`,
/// generated from the header by build.rs so it cannot drift).
pub const VCARD_MAX_LEN: usize = crate::ffi::HOST_VCARD_MAX_LEN as usize;

/// The vCard text a host call writes into a buffer of
/// `VCARD_MAX_LEN + 1` bytes.
fn read_string(f: impl FnOnce(*mut c_char, usize) -> c_int) -> Result<String> {
    let bytes = crate::host_read(VCARD_MAX_LEN + 1, |buf, cap| f(buf.cast(), cap))?;
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    Ok(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

/// \brief The badge's own vCard text.
/// \return The text, `Ok(None)` when no own card is set, `Err` on failure.
pub fn own() -> Result<Option<String>> {
    optional(read_string(|buf, size| unsafe {
        ffi::host_vcard_get_own(buf, size)
    }))
}

/// \brief Set / replace the badge's own vCard (vCard 4.0 UTF-8 text).
pub fn set_own(vcard: &str) -> Result<()> {
    if vcard.is_empty() || vcard.len() >= VCARD_MAX_LEN {
        return Err(Error::InvalidArg);
    }
    check(unsafe { ffi::host_vcard_set_own(vcard.as_ptr() as *const c_char, vcard.len()) })
}

/// \brief Number of received vCards in the store.
pub fn received_count() -> Result<u16> {
    let n = unsafe { ffi::host_vcard_received_count() };
    if n < 0 {
        return Err(Error::from_code(n));
    }
    u16::try_from(n).map_err(|_| Error::Generic)
}

/// \brief The received vCard text at sorted position `index`.
/// \return The text, `Err(Error::NotFound)` for a bad index.
pub fn received(index: u16) -> Result<String> {
    read_string(|buf, size| unsafe { ffi::host_vcard_received_get(index, buf, size) })
}

/// \brief The display name of the received vCard at sorted position `index`.
/// \return The name, `Err(Error::NotFound)` for a bad index.
pub fn received_display(index: u16) -> Result<String> {
    read_string(|buf, size| unsafe { ffi::host_vcard_received_display(index, buf, size) })
}

/// \brief Store a new received vCard.
///
/// Fails with [`Error::Busy`] on an exact duplicate and [`Error::NoMemory`]
/// when the store is full.
pub fn received_add(vcard: &str) -> Result<()> {
    if vcard.is_empty() || vcard.len() >= VCARD_MAX_LEN {
        return Err(Error::InvalidArg);
    }
    check(unsafe { ffi::host_vcard_received_add(vcard.as_ptr() as *const c_char, vcard.len()) })
}

/// \brief Overwrite the received vCard at sorted position `index`.
pub fn received_update(index: u16, vcard: &str) -> Result<()> {
    if vcard.is_empty() || vcard.len() >= VCARD_MAX_LEN {
        return Err(Error::InvalidArg);
    }
    check(unsafe {
        ffi::host_vcard_received_update(index, vcard.as_ptr() as *const c_char, vcard.len())
    })
}

/// \brief Delete the received vCard at sorted position `index`.
pub fn received_delete(index: u16) -> Result<()> {
    check(unsafe { ffi::host_vcard_received_delete(index) })
}
