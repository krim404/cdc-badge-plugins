//! \file
//! \brief The plugin SPI bus: one SPI master with one device on pins the
//!        manifest grants.
//!
//! The host has one SPI bus for plugins, separate from the bus of the display
//! and the secure element. It belongs to the plugin that opened it until that
//! plugin closes it or unloads; another plugin's `open` gets
//! `Err(Error::Busy)`. Every pin must be granted by the manifest (`gpio_pins`,
//! or the Grove/SAO pins with `grove`/`sao`), and the manifest must declare
//! `capabilities.spi = true`. With a chip select pin the host drives it
//! around each transfer; without one the plugin drives its own through
//! [`crate::gpio::write`], which lets one transaction span several transfers.

use crate::{check, ffi, Result};
use alloc::vec;
use alloc::vec::Vec;

/// \brief Pins of the bus; `None` leaves a line unused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pins {
    pub sclk: u8,
    /// Data out; `None` for a receive-only device.
    pub mosi: Option<u8>,
    /// Data in; `None` for a transmit-only device.
    pub miso: Option<u8>,
    /// Chip select (active low); `None` when the plugin drives it.
    pub cs: Option<u8>,
}

/// \brief Open the bus, or reconfigure it when this plugin already owns it.
/// \param pins    Bus pins, each used once.
/// \param mode    SPI mode 0..=3 (clock polarity and phase).
/// \param freq_hz `HOST_SPI_FREQ_MIN..=HOST_SPI_FREQ_MAX`.
/// \return `Ok(())`, `Err(Error::Busy)` when another plugin owns the bus or a
///         pin, `Err(Error::NoCapability)` for an ungranted pin.
pub fn open(pins: Pins, mode: u8, freq_hz: u32) -> Result<()> {
    let pin = |p: Option<u8>| p.unwrap_or(ffi::HOST_PIN_NONE as u8);
    check(unsafe {
        ffi::host_spi_open(
            pins.sclk,
            pin(pins.mosi),
            pin(pins.miso),
            pin(pins.cs),
            mode,
            freq_hz,
        )
    })
}

/// \brief Full-duplex transfer: send `tx` and return the bytes read at the
///        same time (`tx.len()` of them, at most `HOST_SPI_TRANSFER_MAX`).
pub fn transfer(tx: &[u8]) -> Result<Vec<u8>> {
    let mut rx = vec![0u8; tx.len()];
    check(unsafe {
        ffi::host_spi_transfer(crate::slice_ptr(tx), tx.len(), rx.as_mut_ptr(), rx.len())
    })?;
    Ok(rx)
}

/// \brief Send `tx` and drop the bytes read.
pub fn write(tx: &[u8]) -> Result<()> {
    check(unsafe {
        ffi::host_spi_transfer(crate::slice_ptr(tx), tx.len(), core::ptr::null_mut(), 0)
    })
}

/// \brief Clock `len` bytes in with MOSI idle.
pub fn read(len: usize) -> Result<Vec<u8>> {
    let mut rx = vec![0u8; len];
    check(unsafe { ffi::host_spi_transfer(core::ptr::null(), 0, rx.as_mut_ptr(), rx.len()) })?;
    Ok(rx)
}

/// \brief Send `cmd`, then read `len` bytes in the same transfer, the usual
///        register read of sensors and flash chips.
/// \return The `len` bytes after the command.
pub fn write_read(cmd: &[u8], len: usize) -> Result<Vec<u8>> {
    let mut tx = Vec::with_capacity(cmd.len() + len);
    tx.extend_from_slice(cmd);
    tx.resize(cmd.len() + len, 0);
    let mut rx = transfer(&tx)?;
    Ok(rx.split_off(cmd.len()))
}

/// \brief Close the bus and release its pins.
pub fn close() -> Result<()> {
    check(unsafe { ffi::host_spi_close() })
}
