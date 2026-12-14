//! \file
//! \brief Lockscreen quick-action slot for background plugins.
//!
//! When the user opens the lockscreen context menu (KEY_MENU) and selects
//! the registered item, the plugin's `plugin_on_action(action_id, 0, 0)`
//! fires.

use crate::{check, cstring, ffi, Result};

/// \brief Register an i18n key as the lockscreen quick-action label.
/// \param label_key i18n string key resolved on each render.
/// \param action_id Action id dispatched when the user picks the item.
/// \return `Ok(())` on success, `Err` if the label key cannot be encoded or
///         the host refused the call.
pub fn register(label_key: &str, action_id: u32) -> Result<()> {
    let k = cstring(label_key)?;
    check(unsafe { ffi::host_lockscreen_register_action(k.as_ptr(), action_id) })
}

/// \brief Drop a previously registered lockscreen quick-action.
pub fn unregister() -> Result<()> {
    check(unsafe { ffi::host_lockscreen_unregister_action() })
}

/// \brief Raise a persistent Y/N alert over the current screen of the unlocked
///        badge, that stays until the user answers or the badge locks.
///
/// Works from a background plugin: the answer is routed back even while the
/// plugin's own view is not in front. On confirm the plugin's
/// `plugin_on_action(action_id, 0, 1)` fires; on cancel `(action_id, 0, 0)`.
/// Locking the badge closes the alert and answers with `(action_id, 0, 0)`.
/// The alert never shows on the locked badge. Only one alert can be pending
/// at a time.
/// \param text      Message to show (UTF-8; HTML entities are decoded).
/// \param icon      One of the `crate::ui::UI_ICON_*` glyph ids.
/// \param action_id Action id dispatched with the answer (`user_data` = 1 yes / 0 no).
/// \return `Ok(())` on success, `Err(Error::Busy)` on the locked badge or while
///         an exclusive prompt is on screen, another `Err` if the text cannot
///         be encoded or the host refused the call.
pub fn alert(text: &str, icon: u8, action_id: u32) -> Result<()> {
    let t = cstring(text)?;
    check(unsafe { ffi::host_lockscreen_alert(t.as_ptr(), icon, action_id) })
}
