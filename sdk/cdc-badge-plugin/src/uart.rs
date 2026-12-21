//! \file
//! \brief The plugin UART: one hardware UART on pins the manifest grants.
//!
//! The host has one UART for plugins. It belongs to the plugin that opened
//! it until that plugin closes it or unloads; another plugin's `open` gets
//! `Err(Error::Busy)`. TX and RX must be granted by the manifest
//! (`gpio_pins`, or the Grove/SAO pins with `grove`/`sao`), and the manifest
//! must declare `capabilities.uart = true`. TX and RX may be the same pin for
//! a single-wire bus: the pin is then open drain with the internal pull-up,
//! and the plugin reads its own bytes back. The receive
//! buffer holds `ffi::HOST_UART_RX_BUFFER` bytes; bytes arriving while it is
//! full are lost.

use crate::{check, ffi, Error, Result};

/// \brief Parity bit setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parity {
    None,
    Even,
    Odd,
}

impl Parity {
    fn as_u8(self) -> u8 {
        match self {
            Parity::None => ffi::HOST_UART_PARITY_NONE as u8,
            Parity::Even => ffi::HOST_UART_PARITY_EVEN as u8,
            Parity::Odd => ffi::HOST_UART_PARITY_ODD as u8,
        }
    }
}

/// \brief Line settings for [`open`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// Baud rate, `HOST_UART_BAUD_MIN..=HOST_UART_BAUD_MAX`.
    pub baud: u32,
    /// Data bits, 5..=8.
    pub data_bits: u8,
    pub parity: Parity,
    /// Stop bits, 1 or 2.
    pub stop_bits: u8,
}

impl Config {
    /// \brief 8 data bits, no parity, 1 stop bit at `baud`.
    pub const fn n81(baud: u32) -> Self {
        Self {
            baud,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1,
        }
    }
}

/// \brief Open the UART, or reconfigure it when this plugin already owns it.
/// \param tx           Transmit pin, `None` for receive only.
/// \param rx           Receive pin, `None` for transmit only.
/// \param config       Line settings.
/// \param rx_action_id While received bytes wait, every plugin tick fires
///                     `plugin_on_action(rx_action_id, 0, count)`; `0` fires
///                     nothing and the plugin polls [`read`].
/// \return `Ok(())`, `Err(Error::Busy)` when another plugin owns the UART or
///         a pin, `Err(Error::NoCapability)` for an ungranted pin.
pub fn open(tx: Option<u8>, rx: Option<u8>, config: Config, rx_action_id: u32) -> Result<()> {
    let pin = |p: Option<u8>| p.unwrap_or(ffi::HOST_PIN_NONE as u8);
    check(unsafe {
        ffi::host_uart_open(
            pin(tx),
            pin(rx),
            config.baud,
            config.data_bits,
            config.parity.as_u8(),
            config.stop_bits,
            rx_action_id,
        )
    })
}

/// \brief Send bytes, waiting up to `timeout_ms` (at most
///        `HOST_UART_TIMEOUT_MAX_MS`) for the line to take them.
/// \return The number of bytes sent; fewer than `data.len()` when the wait ran out.
pub fn write(data: &[u8], timeout_ms: u32) -> Result<usize> {
    count(unsafe { ffi::host_uart_write(crate::slice_ptr(data), data.len(), timeout_ms) })
}

/// \brief Take received bytes into `buf`, waiting up to `timeout_ms` (at most
///        `HOST_UART_TIMEOUT_MAX_MS`) for it to fill; `0` returns at once.
/// \return The number of bytes copied.
pub fn read(buf: &mut [u8], timeout_ms: u32) -> Result<usize> {
    count(unsafe { ffi::host_uart_read(buf.as_mut_ptr(), buf.len(), timeout_ms) })
}

/// \brief Close the UART and release its pins.
pub fn close() -> Result<()> {
    check(unsafe { ffi::host_uart_close() })
}

fn count(rc: i32) -> Result<usize> {
    if rc < 0 {
        Err(Error::from_code(rc))
    } else {
        Ok(rc as usize)
    }
}
