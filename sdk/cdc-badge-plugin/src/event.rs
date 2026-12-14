//! \file
//! \brief EventBus subscription and publishing.
//!
//! Plugins subscribe to one or more event types from the bitmask constants
//! below. When a subscribed event fires, the host invokes the plugin's
//! `plugin_on_action(action_id, idx, user_data)` callback, where `idx` is the
//! event-type ordinal (the bit position of the matching constant: `KEY_PRESSED`
//! -> 0, `KEY_RELEASED` -> 1, ...) and `user_data` is the event payload. Note
//! the asymmetry: you subscribe with the mask bit (`1 << ordinal`) but receive
//! the bare ordinal in `idx`. For key events (`KEY_PRESSED` / `KEY_RELEASED` /
//! `KEY_LONG_PRESS`) the payload is the ASCII key code: `b'0'..=b'9'`,
//! `b'Y'` (89), `b'N'` (78). For [`MODULE_EVENT`] the payload packs the
//! arguments of [`publish_module_event`] as `user_data = subtype | value << 8`:
//! `user_data & 0xFF` is the sub-type and `user_data >> 8` the value.

use crate::{check, ffi, Error, Result};

pub const KEY_PRESSED: u32 = ffi::EVENT_KEY_PRESSED;
pub const KEY_RELEASED: u32 = ffi::EVENT_KEY_RELEASED;
pub const KEY_LONG_PRESS: u32 = ffi::EVENT_KEY_LONG_PRESS;
pub const POWER_USB_CONN: u32 = ffi::EVENT_POWER_USB_CONN;
pub const POWER_USB_DISCONN: u32 = ffi::EVENT_POWER_USB_DISCONN;
pub const POWER_CHARGING: u32 = ffi::EVENT_POWER_CHARGING;
pub const POWER_BATT_LOW: u32 = ffi::EVENT_POWER_BATT_LOW;
pub const POWER_BATT_CRIT: u32 = ffi::EVENT_POWER_BATT_CRIT;
pub const SYSTEM_UNLOCK: u32 = ffi::EVENT_SYSTEM_UNLOCK;
pub const SYSTEM_LOCK: u32 = ffi::EVENT_SYSTEM_LOCK;
pub const SYSTEM_SLEEP: u32 = ffi::EVENT_SYSTEM_SLEEP;
pub const SYSTEM_WAKE: u32 = ffi::EVENT_SYSTEM_WAKE;
pub const BLE_CONNECTED: u32 = ffi::EVENT_BLE_CONNECTED;
pub const BLE_DISCONNECTED: u32 = ffi::EVENT_BLE_DISCONNECTED;
pub const TIMER_TICK: u32 = ffi::EVENT_TIMER_TICK;
pub const MODULE_EVENT: u32 = ffi::EVENT_MODULE_EVENT;
/// A FAST or FULL e-paper refresh is in progress: `plugin_on_action`'s
/// `user_data` is 1 at begin and 0 at end. Subscribe to pause animation/game
/// logic while the panel is unreadable.
pub const DISPLAY_REFRESH: u32 = ffi::EVENT_DISPLAY_REFRESH;
/// A frame sequence of the plugin's canvas ([`crate::canvas::frames_play`])
/// ended at its final frame: `user_data` is 1 when it was skipped (a key, a
/// covering view or [`crate::canvas::frames_skip`]) and 0 when it played out.
/// Reaches the foreground plugin only.
pub const FRAMES_DONE: u32 = ffi::EVENT_FRAMES_DONE;

/// \brief Subscribe to one or more event types.
/// \param event_mask Bitwise-OR of the event constants in this module.
/// \param action_id  Action id passed back via `plugin_on_action` when an
///                   event fires.
/// \return Subscription id used with [`unsubscribe`], or `Err` on error.
pub fn subscribe(event_mask: u32, action_id: u32) -> Result<u32> {
    let rc = unsafe { ffi::host_event_subscribe(event_mask, action_id) };
    if rc >= 0 {
        Ok(rc as u32)
    } else {
        Err(Error::from_code(rc))
    }
}

/// \brief Drop a previous subscription. Unloading the plugin cancels all its
///        subscriptions.
/// \param subscription_id Id returned by [`subscribe`].
/// \return `Err(Error::NotFound)` for an id this plugin does not hold.
pub fn unsubscribe(subscription_id: u32) -> Result<()> {
    check(unsafe { ffi::host_event_unsubscribe(subscription_id) })
}

/// \brief A subscription that is cancelled when the guard is dropped.
#[must_use = "dropping the guard cancels the subscription"]
pub struct Subscription(u32);

impl Subscription {
    /// \brief [`subscribe`] and keep the subscription until the guard is
    ///        dropped.
    pub fn new(event_mask: u32, action_id: u32) -> Result<Self> {
        subscribe(event_mask, action_id).map(Self)
    }

    /// \brief The id [`subscribe`] returned.
    pub fn id(&self) -> u32 {
        self.0
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        crate::log::if_err("event", unsubscribe(self.0));
    }
}

/// \brief Publish a [`MODULE_EVENT`] to other plugins and native modules.
///
/// Subscribers receive `user_data = subtype | value << 8`.
/// \param subtype Plugin-defined event sub-type, 0 to 0xFF.
/// \param value   Plugin-defined payload value, 0 to 0xFF_FFFF.
/// \return `Err(Error::InvalidArg)` when `subtype` or `value` is out of range,
///         `Err(Error::Busy)` when the host event queue is full. In both cases
///         nothing is delivered.
pub fn publish_module_event(subtype: u32, value: u32) -> Result<()> {
    check(unsafe { ffi::host_event_publish(subtype, value) })
}
