//! \file
//! \brief Plugin-side UI view helpers.
//!
//! All push helpers return immediately; the actual view is rendered by the
//! host on the next frame. Views that produce user input (lists, confirms,
//! T9, slider) fire the plugin's `plugin_on_action` callback when the user
//! confirms or cancels. The accompanying payload is then read via
//! `consume_input_int` or `consume_input_text`.
//!
//! Every call returns the host's verdict. A push that fails shows nothing and
//! never fires its action, so check the result instead of waiting for one.
//! Only the foreground plugin of an unlocked badge uses the UI: for any other
//! caller every host call of this module returns `Err(Error::Busy)` and
//! changes nothing, except [`push_toast`] and [`push_message`]. Text with a
//! NUL byte is rejected with `Err(Error::InvalidArg)`, except list and
//! context-menu item labels, which are cut before it.

use crate::ffi::{self, UiItem};
use crate::{check, cstring, describe, optional, Error, Result};
use alloc::ffi::CString;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::{c_char, c_int};

/// \brief Target codepage for `to_display_with()`: the builtin CP437 font.
pub const HOST_STR_TARGET_CP437: u32 = ffi::HOST_STR_TARGET_CP437 as u32;
/// \brief Target codepage for `to_display_with()`: the Latin-1 indexed fonts.
pub const HOST_STR_TARGET_LATIN1: u32 = ffi::HOST_STR_TARGET_LATIN1 as u32;

/// \brief Convert a UTF-8/HTML web string into single-byte display
///        characters in the codepage of the \p target font.
///
/// No longer needed in the normal flow: every UI / canvas / display function
/// takes UTF-8 and converts internally. Pass `&str` straight to them. Kept for
/// advanced cases; do not feed its output back into those functions or the
/// text is encoded twice.
/// \param input  Source string from the web (RSS, JSON, HA API, ...).
/// \param target One of `HOST_STR_TARGET_CP437` or `HOST_STR_TARGET_LATIN1`.
/// \return The display bytes, or `Err` on failure.
pub fn to_display_with(input: &str, target: u32) -> Result<Vec<u8>> {
    let in_c = cstring(input)?;
    crate::host_read_cstr(input.len() + 32, |buf, cap| unsafe {
        ffi::host_str_to_display(in_c.as_ptr(), buf, cap, target)
    })
}

/// \brief Convenience wrapper: `to_display_with(input, HOST_STR_TARGET_CP437)`.
///
/// No longer needed: hand `&str` directly to the push helpers, which convert
/// UTF-8 internally.
pub fn to_display(input: &str) -> Result<Vec<u8>> {
    to_display_with(input, HOST_STR_TARGET_CP437)
}

/// \brief Convert CP437 display bytes back to a UTF-8 String.
///
/// No longer needed: `consume_input_text` and `canvas::get_text` already
/// return UTF-8.
/// \return The text, or `Err` on failure.
pub fn from_display(input: &[u8]) -> Result<String> {
    let in_c = cstring(input)?;
    crate::host_read_str(input.len() * 3 + 4, |buf, cap| unsafe {
        ffi::host_str_to_utf8(in_c.as_ptr(), buf, cap)
    })
}

pub use ffi::{
    UI_ICON_ALERT, UI_ICON_ANGLE, UI_ICON_ARROW_DOWN, UI_ICON_ARROW_LEFT, UI_ICON_ARROW_RIGHT,
    UI_ICON_ARROW_UP, UI_ICON_BACK, UI_ICON_BAR, UI_ICON_BULLET, UI_ICON_CIRCLE, UI_ICON_CLUB,
    UI_ICON_COVER, UI_ICON_DIAMOND, UI_ICON_ERROR, UI_ICON_FEMALE, UI_ICON_HEART, UI_ICON_INFO,
    UI_ICON_INVERSE_BULLET, UI_ICON_INVERSE_CIRCLE, UI_ICON_LEFTRIGHT, UI_ICON_LIGHT, UI_ICON_MALE,
    UI_ICON_MUSIC, UI_ICON_NONE, UI_ICON_NOTES, UI_ICON_PARAGRAPH, UI_ICON_PLAY, UI_ICON_REMOVE,
    UI_ICON_REVERSE_PLAY, UI_ICON_SCENE, UI_ICON_SECTION, UI_ICON_SENSOR, UI_ICON_SPADE,
    UI_ICON_SUCCESS, UI_ICON_SUN, UI_ICON_SWITCH, UI_ICON_TASK, UI_ICON_TRIANGLE_DOWN,
    UI_ICON_TRIANGLE_UP, UI_ICON_UPDOWN, UI_ICON_UPDOWN_BAR,
};

/// \brief Show a short auto-dismissing toast over the current view.
///
/// Also works from a background plugin while the badge is unlocked; the host
/// then prefixes the text with `"<plugin name>: "`. Nothing shows on the locked
/// badge.
/// \param text     Toast body text.
/// \param icon     One of the `UI_ICON_*` constants.
/// \param duration_ms How long the toast stays on screen.
pub fn push_toast<T: AsRef<[u8]>>(text: T, icon: u8, duration_ms: u16) -> Result<()> {
    let c = cstring(text)?;
    check(unsafe { ffi::host_ui_push_toast(c.as_ptr(), icon, duration_ms) })
}

/// \brief Show a longer auto-dismissing message view.
///
/// Same rules as [`push_toast`].
/// \param text     Message body, may contain newlines.
/// \param icon     One of the `UI_ICON_*` constants.
/// \param duration_ms How long the view stays on screen.
pub fn push_message<T: AsRef<[u8]>>(text: T, icon: u8, duration_ms: u32) -> Result<()> {
    let c = cstring(text)?;
    check(unsafe { ffi::host_ui_push_message(c.as_ptr(), icon, duration_ms) })
}

/// \brief Show a Y/N confirmation dialog.
///
/// Fires `action_id` in `plugin_on_action` with `user_data=1` on confirm (Y),
/// `user_data=0` on cancel (N).
/// \param text     Prompt text.
/// \param icon     One of the `UI_ICON_*` constants.
/// \param action_id Action id echoed back to the plugin on user response.
pub fn push_confirm<T: AsRef<[u8]>>(text: T, icon: u8, action_id: u32) -> Result<()> {
    let c = cstring(text)?;
    check(unsafe { ffi::host_ui_push_confirm(c.as_ptr(), icon, action_id) })
}

/// \brief Show a modal info screen with title and multi-line body.
/// \param title    Header text shown at the top of the view.
/// \param body     Body text, may contain newlines.
pub fn push_info<T: AsRef<[u8]>, B: AsRef<[u8]>>(title: T, body: B) -> Result<()> {
    let t = cstring(title)?;
    let b = cstring(body)?;
    check(unsafe { ffi::host_ui_push_info(t.as_ptr(), b.as_ptr()) })
}

/// Largest encoded image [`view_image`] and [`crate::fs::view_image`] accept.
pub const VIEW_IMAGE_MAX_BYTES: usize = 512 * 1024;
/// Part of a Markdown text [`view_markdown`] and [`crate::fs::view_markdown`]
/// show; the rest is cut.
pub const VIEW_MARKDOWN_MAX_BYTES: usize = 64 * 1024;

/// \brief Show a PNG or JPEG image from memory in the image viewer, dithered
///        and scaled to fit. Needs no capability. The view closes on
///        [`pop`], when the plugin stops and when the badge locks.
/// \param data Encoded image, 1 to [`VIEW_IMAGE_MAX_BYTES`] bytes.
/// \return `Ok(())` once the view is shown; an image the decoder refuses
///         (above about 1 megapixel, corrupt) shows an error in the viewer
///         and still returns `Ok(())`. `Err(Error::InvalidArg)` for empty
///         data or data above [`VIEW_IMAGE_MAX_BYTES`].
pub fn view_image(data: &[u8]) -> Result<()> {
    let len = crate::len_u32(data.len())?;
    check(unsafe { ffi::host_ui_view_image(crate::slice_ptr(data), len) })
}

/// \brief Render UTF-8 Markdown from memory in the scrollable Markdown viewer.
///        Needs no capability. The view closes on [`pop`], when the plugin
///        stops and when the badge locks.
///
/// Links follow the plugin's capabilities. A URL link is selectable and opens
/// the badge browser only with the `http` capability. An image link is
/// selectable only with the `vfat` capability and a bare file name of the
/// plugin's own folder (`![logo](logo.png)`); it opens that file in the image
/// viewer. Every other link shows as plain text and cannot be selected.
/// \param text Markdown source; only the first [`VIEW_MARKDOWN_MAX_BYTES`]
///             bytes are shown.
/// \return `Ok(())` once the view is shown, `Err(Error::InvalidArg)` for an
///         empty text.
pub fn view_markdown(text: &str) -> Result<()> {
    let len = crate::len_u32(text.len())?;
    check(unsafe { ffi::host_ui_view_markdown(crate::slice_ptr(text.as_bytes()), len) })
}

/// \brief Labels and their host items, shared by the list builders.
///
/// `items` point into the heap buffers of `labels`, which keep their address
/// while the vector grows or the builder moves.
#[derive(Default)]
struct Items {
    labels: Vec<CString>,
    items: Vec<UiItem>,
}

impl Items {
    /// Add an item; a label with a NUL byte is cut before it.
    fn add<L: AsRef<[u8]>>(&mut self, label: L, item_id: u32, icon: u8) {
        let label = label.as_ref();
        let end = label.iter().position(|&b| b == 0).unwrap_or(label.len());
        let c = CString::new(&label[..end]).unwrap_or_default();
        self.items.push(row(&c, item_id, icon));
        self.labels.push(c);
    }

    /// Title, items and count for the host; `Err(Error::InvalidArg)` for a
    /// rejected title or beyond `u16::MAX` items.
    fn raw(&self, title: &Result<CString>) -> Result<(*const c_char, *const UiItem, u16)> {
        let title = title.as_ref().map_err(|e| *e)?;
        let count = u16::try_from(self.items.len()).map_err(|_| Error::InvalidArg)?;
        Ok((title.as_ptr(), crate::slice_ptr(&self.items), count))
    }
}

/// \brief Speech output texts of list rows, set once the list is shown.
///
/// `set` is set by the first text only, so a plugin without such texts
/// does not import `host_ui_set_list_item_alt`.
#[derive(Default)]
struct ItemAlts {
    /// (row, text)
    texts: Vec<(usize, String)>,
    set: Option<fn(&ItemAlts) -> Result<()>>,
}

impl ItemAlts {
    /// Set the texts on the plugin's top list.
    fn apply(&self) -> Result<()> {
        self.set.map_or(Ok(()), |set| set(self))
    }
}

/// \brief [`describe::item_alt`] for each text of `alts`.
fn set_item_alts(alts: &ItemAlts) -> Result<()> {
    for (row, text) in &alts.texts {
        let row = u16::try_from(*row).map_err(|_| Error::InvalidArg)?;
        describe::item_alt(row, text)?;
    }
    Ok(())
}

/// \brief Builder for a scrollable list view.
///
/// Items are added with `item()` and the list is pushed with `push()`.
/// At least one of `on_select` or `on_menu` must be configured for the
/// list to react to user input. A title with a NUL byte makes `push()` and
/// `replace()` fail with `Err(Error::InvalidArg)`; a label is cut before
/// its first NUL byte.
pub struct ListBuilder {
    title: Result<CString>,
    items: Items,
    alts: ItemAlts,
    select_action: u32,
    menu_action: u32,
}

impl ListBuilder {
    /// \brief Start a new list with the given title.
    /// \param title List header text.
    pub fn new<T: AsRef<[u8]>>(title: T) -> Self {
        Self {
            title: cstring(title),
            items: Items::default(),
            alts: ItemAlts::default(),
            select_action: 0,
            menu_action: 0,
        }
    }

    /// \brief Set the action fired when the user picks an item with Y.
    ///
    /// In `plugin_on_action` the `idx` argument carries the picked item's
    /// list index.
    /// \param action_id Action id echoed back to the plugin.
    pub fn on_select(mut self, action_id: u32) -> Self {
        self.select_action = action_id;
        self
    }

    /// \brief Set the action fired when the user presses the menu key on
    ///        the list.
    /// \param action_id Action id echoed back to the plugin.
    pub fn on_menu(mut self, action_id: u32) -> Self {
        self.menu_action = action_id;
        self
    }

    /// \brief Append an item to the list.
    /// \param label   Display label.
    /// \param item_id Plugin-defined id echoed back via `_user_data`.
    /// \param icon    One of the `UI_ICON_*` constants.
    pub fn item<L: AsRef<[u8]>>(mut self, label: L, item_id: u32, icon: u8) -> Self {
        self.items.add(label, item_id, icon);
        self
    }

    /// \brief Set what speech output says for the icon of the item added
    ///        last, e.g. "unread", in place of the firmware's text for that
    ///        icon; `""` says nothing for it. `push()` and `replace()` set it
    ///        with [`describe::item_alt`] once the list is shown, so they
    ///        need host API level 0.9.3 then.
    /// \param text Text already translated ([`crate::i18n::tr_key`]).
    pub fn alt(mut self, text: &str) -> Self {
        if let Some(row) = self.items.items.len().checked_sub(1) {
            self.alts.texts.push((row, String::from(text)));
            self.alts.set = Some(set_item_alts);
        }
        self
    }

    /// \brief Hand the list to the host. Consumes the builder.
    pub fn push(self) -> Result<()> {
        let (title, items, count) = self.items.raw(&self.title)?;
        check(unsafe {
            ffi::host_ui_push_list(title, items, count, self.select_action, self.menu_action)
        })?;
        self.alts.apply()
    }

    /// \brief Replace the plugin's currently-top list (if any) with this one.
    ///
    /// Use this for the "refresh after an action" pattern - the view stack
    /// stays at the same depth instead of growing on every redraw. Falls
    /// back to a plain push when there is no plugin list on top yet.
    pub fn replace(self) -> Result<()> {
        let (title, items, count) = self.items.raw(&self.title)?;
        check(unsafe {
            ffi::host_ui_replace_list(title, items, count, self.select_action, self.menu_action)
        })?;
        self.alts.apply()
    }
}

/// \brief Pop the top-most view from the badge's view stack.
pub fn pop() -> Result<()> {
    check(unsafe { ffi::host_ui_pop() })
}

/// \brief Override the footer hint of the currently-top view.
///
/// Works for any plugin-pushed view (list, confirm, t9, pin, slider, date,
/// time). Pass an empty string to fall back to the view's default hint.
pub fn set_footer<T: AsRef<[u8]>>(text: T) -> Result<()> {
    let c = cstring(text)?;
    check(unsafe { ffi::host_ui_set_view_footer(c.as_ptr()) })
}

/// \brief Set the placeholder text shown in a plugin-pushed list when it
///        is empty. Pass an empty string to clear the override.
pub fn set_list_empty<T: AsRef<[u8]>>(text: T) -> Result<()> {
    let c = cstring(text)?;
    check(unsafe { ffi::host_ui_set_view_empty(c.as_ptr()) })
}

/// \brief Register hide/show callbacks on the plugin's current top view.
///
/// `hide_action_id` fires (via `on_action`) when the view is covered by another
/// view or modal; `show_action_id` fires when it becomes visible again. The
/// host queues both and delivers them in order on the next tick, never from
/// inside a running plugin call. Pass 0 for either id to leave that event
/// unhooked. Lets a plugin pause/resume work (scans, timers, sensors) while
/// its view is not visible.
/// \return `Err(Error::NotFound)` when the top view is not the plugin's.
pub fn set_view_lifecycle(hide_action_id: u32, show_action_id: u32) -> Result<()> {
    check(unsafe { ffi::host_ui_set_view_lifecycle(hide_action_id, show_action_id) })
}

/// \brief One list row for the host; the label must outlive the call.
fn row(label: &CString, item_id: u32, icon: u8) -> UiItem {
    UiItem {
        label: label.as_ptr(),
        icon,
        icon_disabled: false,
        item_id,
    }
}

/// \brief Update a single row of the plugin's current top list in place.
///
/// Redraws only the given row (partial refresh) instead of re-pushing the
/// whole list, so a list can be refreshed cell-by-cell without flicker or
/// growing the view stack. `index` is the row position; `label`, `item_id`
/// and `icon` replace the row's values. The host copies the label, so the
/// borrow only needs to live for the call.
/// \param index   Row index in the list.
/// \param label   New display label.
/// \param item_id New plugin-defined id echoed back via `_user_data`.
/// \param icon    One of the `UI_ICON_*` constants.
/// \return `Err(Error::NotFound)` when the plugin's list is not the top view.
pub fn update_list_item<L: AsRef<[u8]>>(
    index: u16,
    label: L,
    item_id: u32,
    icon: u8,
) -> Result<()> {
    let c = cstring(label)?;
    check(unsafe { ffi::host_ui_update_list_item(index, &row(&c, item_id, icon)) })
}

/// \brief Insert a new row into the plugin's current top list at `index`.
///
/// Later rows shift down; the list is rebuilt host-side and partial-repainted
/// (no full re-push). `index` is clamped to the current count (append). The
/// host copies the label, so the borrow only needs to live for the call.
/// \param index   Position to insert at.
/// \param label   Display label.
/// \param item_id Plugin-defined id echoed back via `_user_data`.
/// \param icon    One of the `UI_ICON_*` constants.
/// \return `Err(Error::NotFound)` when the plugin's list is not the top view.
pub fn insert_list_item<L: AsRef<[u8]>>(
    index: u16,
    label: L,
    item_id: u32,
    icon: u8,
) -> Result<()> {
    let c = cstring(label)?;
    check(unsafe { ffi::host_ui_insert_list_item(index, &row(&c, item_id, icon)) })
}

/// \brief Remove the row at `index` from the plugin's current top list.
///
/// Later rows shift up; the list is rebuilt host-side and partial-repainted.
/// \param index Index of the row to remove.
/// \return `Err(Error::NotFound)` when the plugin's list is not the top view,
///         `Err(Error::InvalidArg)` for a bad index.
pub fn remove_list_item(index: u16) -> Result<()> {
    check(unsafe { ffi::host_ui_remove_list_item(index) })
}

/// \brief Builder for a modal context-menu overlay (popup), invoked with key `3`.
///
/// Use `push()` to show the overlay. On select the configured `action_id`
/// fires with `idx = item position`, `user_data = item_id`. On cancel the
/// host pops the menu automatically (no event). A title with a NUL byte
/// makes `push()` fail with `Err(Error::InvalidArg)`; a label is cut before
/// its first NUL byte.
pub struct ContextMenuBuilder {
    title: Result<CString>,
    items: Items,
    select_action: u32,
}

impl ContextMenuBuilder {
    pub fn new(title: &str) -> Self {
        Self {
            title: cstring(title),
            items: Items::default(),
            select_action: 0,
        }
    }

    pub fn on_select(mut self, action_id: u32) -> Self {
        self.select_action = action_id;
        self
    }

    pub fn item<L: AsRef<[u8]>>(mut self, label: L, item_id: u32, icon: u8) -> Self {
        self.items.add(label, item_id, icon);
        self
    }

    pub fn push(self) -> Result<()> {
        let (title, items, count) = self.items.raw(&self.title)?;
        check(unsafe { ffi::host_ui_push_context_menu(title, items, count, self.select_action) })
    }
}

/// \brief Pop back to the plugin's first view.
///
/// Pops every view the plugin pushed during or after `plugin_on_enter`, back
/// to its first view (the stack depth recorded at entry). Only the plugin's
/// own views go: a system view above them (a prompt, a PIN entry, a
/// confirmation) stays and the pops stop there. Modals and the views below the
/// plugin are untouched. No-op if the plugin pushed nothing.
pub fn pop_to_plugin() -> Result<()> {
    check(unsafe { ffi::host_ui_pop_to_plugin() })
}

/// \brief Force a redraw of the current view.
pub fn repaint() -> Result<()> {
    check(unsafe { ffi::host_ui_repaint() })
}

/// \brief Builder for an integer slider view.
///
/// Push with `push()`; read the selected value in `plugin_on_action` via
/// `consume_input_int`. A title or unit with a NUL byte makes `push()` fail
/// with `Err(Error::InvalidArg)`.
pub struct SliderBuilder {
    title: Result<CString>,
    unit: Result<CString>,
    min: i32,
    max: i32,
    initial: i32,
    step: i32,
    action: u32,
}

impl SliderBuilder {
    /// \brief Start a slider with the given title and the defaults
    ///        `[0..100]`, initial `0`, step `1`, no unit.
    /// \param title Slider header text.
    pub fn new(title: &str) -> Self {
        Self {
            title: cstring(title),
            unit: Ok(CString::default()),
            min: 0,
            max: 100,
            initial: 0,
            step: 1,
            action: 0,
        }
    }

    /// \brief Set the inclusive `[min..max]` range.
    /// \param min Lower bound.
    /// \param max Upper bound.
    pub fn range(mut self, min: i32, max: i32) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    /// \brief Set the pre-selected value.
    /// \param value Must be inside the configured range.
    pub fn initial(mut self, value: i32) -> Self {
        self.initial = value;
        self
    }

    /// \brief Set the step size; values below 1 are clamped to 1.
    /// \param step Increment per knob tick.
    pub fn step(mut self, step: i32) -> Self {
        self.step = step.max(1);
        self
    }

    /// \brief Set the unit suffix shown next to the value.
    /// \param unit Unit string (e.g. `"%"`, `"min"`).
    pub fn unit(mut self, unit: &str) -> Self {
        self.unit = cstring(unit);
        self
    }

    /// \brief Set the action fired when the slider closes.
    ///
    /// Fires on confirm (`user_data = 1`; read the value via
    /// [`consume_input_int`]) and on cancel (`user_data = 0`, nothing pending).
    /// \param action_id Action id echoed back to the plugin.
    pub fn on_save(mut self, action_id: u32) -> Self {
        self.action = action_id;
        self
    }

    /// \brief Hand the slider view to the host. Consumes the builder.
    pub fn push(self) -> Result<()> {
        let title = self.title?;
        let unit = self.unit?;
        check(unsafe {
            ffi::host_ui_push_slider(
                title.as_ptr(),
                self.min,
                self.max,
                self.initial,
                self.step,
                unit.as_ptr(),
                self.action,
            )
        })
    }
}

/// \brief Push the global RGB color picker.
///
/// Fires `action_id` on Y with `idx = packed RGB (0xRRGGBB)` and
/// `user_data = 1`. Read the value via [`consume_input_int`] which
/// returns the same packed integer. On N (cancel) it fires with
/// `user_data = 0` and nothing pending. The view pops itself first.
pub fn push_color_picker(r: u8, g: u8, b: u8, action_id: u32) -> Result<()> {
    check(unsafe { ffi::host_ui_push_color_picker(r, g, b, action_id) })
}

/// \brief First id of the 16x16 bitmap icons. Lower ids (0x001 to 0x0FF) are
///        the CP437 glyphs of the built-in font, named `"glyph:XX"`; 0 is no
///        icon. The id table is in the manifest docs.
pub const HOST_ICON_BITMAP_BASE: u16 = ffi::HOST_ICON_BITMAP_BASE as u16;

/// \brief Push the icon picker: the bitmap icons, then the glyphs. Firmware
///        0.9.1 and newer; a plugin that imports it does not load on 0.9.0.
///
/// Fires `action_id` on Y with `idx` = the chosen icon id and
/// `user_data = 1`; read the id via [`consume_input_int`] as well. On N it
/// fires with `user_data = 0`. The view pops itself first.
/// \param title     View header text.
/// \param preselect Icon id selected first; an invalid id selects the first icon.
/// \param action_id Action id echoed back to the plugin.
pub fn push_icon_picker(title: &str, preselect: u16, action_id: u32) -> Result<()> {
    let t = cstring(title)?;
    check(unsafe { ffi::host_ui_push_icon_picker(t.as_ptr(), preselect, action_id) })
}

/// \brief Id of the built-in icon \p name (`"sun"`, `"glyph:03"`). Firmware
///        0.9.1 and newer; a plugin that imports it does not load on 0.9.0.
/// \return The icon id (greater than 0), `Ok(None)` for an unknown name, `Err`
///         on failure.
pub fn icon_id(name: &str) -> Result<Option<u16>> {
    let n = cstring(name)?;
    let rc = unsafe { ffi::host_ui_icon_id(n.as_ptr()) };
    match u16::try_from(rc) {
        Ok(id) => Ok(Some(id)),
        Err(_) => optional(Err(Error::from_code(rc))),
    }
}

/// \brief Set the count the plugin shows: a bubble on its favorite tile of
///        the unlocked screen and in the plugin list (`"99+"` above 99).
///        Firmware 0.9.1 and newer; a plugin that imports it does not load
///        on 0.9.0.
///
/// The firmware keeps the last count of each plugin across unloads and
/// restarts; uninstalling the plugin removes it.
/// \param count The count; 0 hides the bubble.
/// \return `Err(Error::NoMemory)` when the counts of 16 plugins are already
///         stored, `Err(Error::Generic)` when the count could not be stored.
pub fn set_count(count: u16) -> Result<()> {
    check(unsafe { ffi::host_ui_set_count(count) })
}

/// \brief Read the integer payload of the most recent slider / number
///        entry view that produced a confirmation event. A cancelled input
///        has no payload and returns `Ok(None)` (the confirm handler tells the
///        two apart via `user_data`: 1 = confirm, 0 = cancel).
/// \return The entered value, `Ok(None)` if there is no pending input, `Err`
///         on failure.
pub fn consume_input_int() -> Result<Option<i32>> {
    let mut out: i32 = 0;
    optional(check(unsafe { ffi::host_ui_consume_input_int(&mut out) }).map(|()| out))
}

type TextInputFn = unsafe extern "C" fn(*const c_char, *const c_char, u16, u32) -> c_int;

fn push_text_input(
    host_fn: TextInputFn,
    title: &str,
    initial: Option<&str>,
    max_len: u16,
    action_id: u32,
) -> Result<()> {
    let t = cstring(title)?;
    let i = cstring(initial.unwrap_or(""))?;
    check(unsafe { host_fn(t.as_ptr(), i.as_ptr(), max_len, action_id) })
}

/// \brief Push a T9 text input view.
///
/// Fires `action_id` on both outcomes; the view pops itself before it fires,
/// so do not call [`pop`] in the handler. On confirm: `user_data = 1`, `idx` =
/// entered text length, read the text with [`consume_input_text`]. On cancel
/// (back): `user_data = 0`, `idx = 0` and no text is pending, so
/// [`consume_input_text`] returns `Ok(None)`.
/// \param title     Input header text.
/// \param initial   Optional pre-filled buffer; `None` starts empty.
/// \param max_len   Maximum number of characters the user may enter.
/// \param action_id Action id echoed back to the plugin.
pub fn push_t9_input(
    title: &str,
    initial: Option<&str>,
    max_len: u16,
    action_id: u32,
) -> Result<()> {
    push_text_input(
        ffi::host_ui_push_t9_input,
        title,
        initial,
        max_len,
        action_id,
    )
}

/// \brief Push a password input view (masked T9).
///
/// Same contract as [`push_t9_input`]: confirm fires `action_id` with
/// `user_data = 1` and `idx` = the entered text length (read the text with
/// [`consume_input_text`]); cancel fires with `user_data = 0` and nothing
/// pending. The view pops itself first, so do not call [`pop`] in the handler.
/// `initial` is rarely useful here; pass `None` unless you have a concrete
/// edit-existing flow.
/// \param title     Input header text.
/// \param initial   Optional pre-filled buffer; `None` starts empty.
/// \param max_len   Maximum number of characters the user may enter.
/// \param action_id Action id echoed back to the plugin.
pub fn push_password(
    title: &str,
    initial: Option<&str>,
    max_len: u16,
    action_id: u32,
) -> Result<()> {
    push_text_input(
        ffi::host_ui_push_password,
        title,
        initial,
        max_len,
        action_id,
    )
}

/// \brief Read the text payload of the most recent T9 / password view that
///        produced a confirmation event. A cancelled input has no payload, so
///        this returns `Ok(None)` (a confirm handler distinguishes the two via
///        the `user_data` argument: 1 = confirm, 0 = cancel).
/// \param max_len Maximum number of characters to read. The buffer is sized
///                for the UTF-8 worst case, so non-ASCII entries are never
///                truncated mid-string.
/// \return The entered text, `Ok(None)` if no text is pending, `Err` on
///         failure.
pub fn consume_input_text(max_len: usize) -> Result<Option<String>> {
    let cap = max_len.saturating_mul(4).saturating_add(1);
    let text = crate::host_read_str(cap, |buf, cap| unsafe {
        ffi::host_ui_consume_input_text(buf, cap)
    })?;
    Ok(Some(text).filter(|t| !t.is_empty()))
}

/// \brief Push a date picker view.
///
/// Fires `action_id` on confirm (`user_data = 1`; read the packed value via
/// [`consume_input_int`], the host encodes the picked date) and on cancel
/// (`user_data = 0`, nothing pending). The view pops itself first.
/// \param title     View header text.
/// \param day       Initial day (1-31).
/// \param month     Initial month (1-12).
/// \param year      Initial year.
/// \param action_id Action id echoed back to the plugin.
pub fn push_date(title: &str, day: u8, month: u8, year: u16, action_id: u32) -> Result<()> {
    let t = cstring(title)?;
    check(unsafe { ffi::host_ui_push_date(t.as_ptr(), day, month, year, action_id) })
}

/// \brief Push a time-of-day picker view.
///
/// Fires `action_id` on confirm (`user_data = 1`; read via [`consume_input_int`])
/// and on cancel (`user_data = 0`, nothing pending). The view pops itself first.
/// \param title     View header text.
/// \param hour      Initial hour (0-23).
/// \param minute    Initial minute (0-59).
/// \param action_id Action id echoed back to the plugin.
pub fn push_time(title: &str, hour: u8, minute: u8, action_id: u32) -> Result<()> {
    let t = cstring(title)?;
    check(unsafe { ffi::host_ui_push_time(t.as_ptr(), hour, minute, action_id) })
}

/// \brief Push a numeric PIN entry view.
///
/// The view is not tied to the badge PIN. The plugin checks the PIN and the
/// host counts the wrong answers:
/// - Confirm fires `action_id` with `user_data = 1` and `idx` = PIN length;
///   read the digits with [`consume_input_text`]. The view stays open and
///   takes no further entry until the plugin gives its verdict with
///   [`pin_entry_result`].
/// - Cancel pops the view and fires `user_data = 0`.
/// - After the last allowed wrong PIN the view pops and fires `user_data = 2`.
///
/// \param title       View header text.
/// \param max_len      Number of digit places, at most 8.
/// \param max_attempts Wrong PINs before the view closes, `0` for unlimited.
///                     With a limit the view shows the attempts left.
/// \param action_id    Action id echoed back to the plugin.
pub fn push_pin_entry(title: &str, max_len: u8, max_attempts: u8, action_id: u32) -> Result<()> {
    let t = cstring(title)?;
    check(unsafe { ffi::host_ui_push_pin_entry(t.as_ptr(), max_len, max_attempts, action_id) })
}

/// \brief Give the verdict on the PIN confirmed in the [`push_pin_entry`] view.
/// \param correct `true` closes the view. `false` shows "Wrong PIN" and counts
///                one attempt; the user enters the PIN again, or at the limit
///                the view closes and fires `user_data = 2`.
/// \return `Err(Error::NotFound)` when no PIN entry waits for a verdict.
pub fn pin_entry_result(correct: bool) -> Result<()> {
    check(unsafe { ffi::host_ui_pin_entry_result(correct) })
}

/// \brief Claim exclusive UI ownership, blocking other plugins from pushing views.
/// \return `Ok(())` on success, `Err` on failure.
pub fn acquire_exclusive() -> Result<()> {
    check(unsafe { ffi::host_ui_acquire_exclusive() })
}

/// \brief Release a previously acquired exclusive UI lock.
/// \return `Ok(())` on success, `Err` on failure.
pub fn release_exclusive() -> Result<()> {
    check(unsafe { ffi::host_ui_release_exclusive() })
}

/// \brief Arm an inactivity timer for the plugin's current view.
/// \param timeout_ms Idle time before firing.
/// \param action_id  Action fired when no input arrives within `timeout_ms`.
pub fn set_inactivity(timeout_ms: u32, action_id: u32) -> Result<()> {
    check(unsafe { ffi::host_ui_set_inactivity(timeout_ms, action_id) })
}

/// \brief Blink the backlight as a visual identification signal.
///
/// Returns at once; the blink runs for `2 * count * period_ms` milliseconds
/// in the background and a new call restarts it.
/// \param count     On/off cycles, clamped by the host to 1..10 (`0` = default 2).
/// \param period_ms Duration of each phase, clamped to 50..1000 (`0` = default 150).
pub fn wink(count: u8, period_ms: u16) -> Result<()> {
    check(unsafe { ffi::host_ui_wink(count, period_ms) })
}
