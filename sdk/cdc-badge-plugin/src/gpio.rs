//! \file
//! \brief GPIO / PWM / ADC access via the badge's expansion ports.
//!
//! Only pins exposed on the RPi-style header, the SAO port, or the Grove
//! port can be used. The plugin manifest declares each pin it wants in
//! `capabilities.gpio_pins`, `pwm_pins` or `adc_pins`, or the convenience
//! shortcuts `grove` / `sao`; a pin in any of these grants every GPIO, PWM
//! and ADC call on it. Host calls for undeclared pins return
//! `HOST_ERR_NO_CAPABILITY`, a pin held by another plugin `HOST_ERR_BUSY`.

use crate::{check, ffi, Result};

/// \brief GPIO direction modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
    OutputOpenDrain,
}

impl Direction {
    fn as_u8(self) -> u8 {
        match self {
            Direction::Input => ffi::GPIO_DIR_IN as u8,
            Direction::Output => ffi::GPIO_DIR_OUT as u8,
            Direction::OutputOpenDrain => ffi::GPIO_DIR_OUT_OD as u8,
        }
    }
}

/// \brief Internal pull resistor configuration for input pins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pull {
    None,
    Up,
    Down,
}

impl Pull {
    fn as_u8(self) -> u8 {
        match self {
            Pull::None => ffi::GPIO_PULL_NONE as u8,
            Pull::Up => ffi::GPIO_PULL_UP as u8,
            Pull::Down => ffi::GPIO_PULL_DOWN as u8,
        }
    }
}

/// \brief Configure a pin's direction (input / push-pull / open-drain).
/// \param pin Pin number from the manifest's `gpio_pins`.
/// \param dir Desired direction.
/// \return `Ok(())` on success, `Err` on denial / hw failure.
pub fn set_direction(pin: u8, dir: Direction) -> Result<()> {
    check(unsafe { ffi::host_gpio_set_direction(pin, dir.as_u8()) })
}

/// \brief Configure the internal pull resistor on a pin.
/// \param pin  Pin number from the manifest's `gpio_pins`.
/// \param pull Pull mode to apply.
/// \return `Ok(())` on success, `Err` on failure.
pub fn set_pull(pin: u8, pull: Pull) -> Result<()> {
    check(unsafe { ffi::host_gpio_set_pull(pin, pull.as_u8()) })
}

/// \brief Drive an output pin high or low.
/// \param pin   Pin number from the manifest's `gpio_pins`.
/// \param level `true` = high, `false` = low.
/// \return `Ok(())` on success, `Err` on failure.
pub fn write(pin: u8, level: bool) -> Result<()> {
    check(unsafe { ffi::host_gpio_write(pin, level) })
}

/// \brief Sample an input pin.
/// \param pin Pin number from the manifest's `gpio_pins`.
/// \return `Ok(true)` if the pin reads high, `Ok(false)` if low,
///         `Err` on failure.
pub fn read(pin: u8) -> Result<bool> {
    let mut level: i32 = 0;
    check(unsafe { ffi::host_gpio_read(pin, &mut level) })?;
    Ok(level != 0)
}

/// \brief Release the pin so other capabilities (e.g. SAO, Grove) can
///        claim it again. A watch on it ends. `Err(Error::Busy)` while this
///        plugin's UART, SPI bus or pixel strip holds the pin.
/// \param pin Pin number to release.
pub fn release(pin: u8) -> Result<()> {
    check(unsafe { ffi::host_gpio_release(pin) })
}

/// \brief Edge a [`watch`] reacts to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Rising,
    Falling,
    Any,
}

impl Edge {
    fn as_u8(self) -> u8 {
        match self {
            Edge::Rising => ffi::HOST_GPIO_EDGE_RISING as u8,
            Edge::Falling => ffi::HOST_GPIO_EDGE_FALLING as u8,
            Edge::Any => ffi::HOST_GPIO_EDGE_ANY as u8,
        }
    }
}

/// \brief Fire `plugin_on_action(action_id, pin, level)` after an edge on
///        `pin`, or stop watching with `edge = None`.
///
/// The pin's input is enabled; direction and pull stay as set, so an output
/// sees its own writes. All edges until the next plugin tick (50 ms) merge
/// into one action with the level at delivery. The watch ends with
/// [`release`] or the plugin's unload.
/// \param pin       Pin number from the manifest.
/// \param edge      Edge to react to, `None` to stop.
/// \param action_id Action fired on an edge.
pub fn watch(pin: u8, edge: Option<Edge>, action_id: u32) -> Result<()> {
    let edge = edge.map_or(ffi::HOST_GPIO_EDGE_NONE as u8, Edge::as_u8);
    check(unsafe { ffi::host_gpio_watch(pin, edge, action_id) })
}

/// \brief Start a PWM signal on a pin.
/// \param pin            Pin number from the manifest's `pwm_pins`.
/// \param freq_hz        Output frequency in Hz.
/// \param duty_per_mille Duty cycle in tenths of a percent (`0..=1000`).
/// \return `Ok(())` on success, `Err` on failure.
pub fn pwm_start(pin: u8, freq_hz: u32, duty_per_mille: u16) -> Result<()> {
    check(unsafe { ffi::host_gpio_pwm_start(pin, freq_hz, duty_per_mille) })
}

/// \brief Adjust the duty cycle of an active PWM channel.
/// \param pin            Pin number with an active PWM channel.
/// \param duty_per_mille New duty cycle (`0..=1000`).
/// \return `Ok(())` on success, `Err` on failure.
pub fn pwm_set_duty(pin: u8, duty_per_mille: u16) -> Result<()> {
    check(unsafe { ffi::host_gpio_pwm_set_duty(pin, duty_per_mille) })
}

/// \brief Stop PWM output and free the channel.
/// \param pin Pin number to stop.
pub fn pwm_stop(pin: u8) -> Result<()> {
    check(unsafe { ffi::host_gpio_pwm_stop(pin) })
}

/// \brief Single ADC sample, returned both as the raw ADC reading and as
///        a calibrated millivolt value.
#[derive(Debug, Clone, Copy)]
pub struct AdcReading {
    pub raw: u16,
    pub millivolt: u16,
}

/// \brief Sample an ADC pin.
/// \param pin Pin number from the manifest's `adc_pins`.
/// \return The reading on success, `Err` on failure.
pub fn adc_read(pin: u8) -> Result<AdcReading> {
    let mut raw: u16 = 0;
    let mut mv: u16 = 0;
    check(unsafe { ffi::host_adc_read(pin, &mut raw, &mut mv) })?;
    Ok(AdcReading { raw, millivolt: mv })
}

/// \brief Convenience pin numbers for the on-badge expansion ports.
pub mod pins {
    /// \brief Grove SIG0 pin.
    pub const GROVE_0: u8 = 2;
    /// \brief Grove SIG1 pin.
    pub const GROVE_1: u8 = 3;
    /// \brief SAO GPIO1 pin.
    pub const SAO_GPIO1: u8 = 15;
    /// \brief SAO GPIO2 pin.
    pub const SAO_GPIO2: u8 = 16;
}
