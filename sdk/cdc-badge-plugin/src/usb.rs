//! \file
//! \brief Raw writes to the USB-CDC serial endpoint.

use crate::{check, ffi, Result};

/// \brief Write raw bytes to the USB-CDC TX stream.
/// \param data Bytes to transmit.
/// \return `Ok(())` on success, `Err` on failure.
pub fn cdc_write(data: &[u8]) -> Result<()> {
    check(unsafe { ffi::host_usb_cdc_write(crate::slice_ptr(data), data.len()) })
}
