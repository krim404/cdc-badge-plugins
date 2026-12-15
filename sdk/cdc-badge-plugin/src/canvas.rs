//! \file
//! \brief Plugin-drawn canvas view with inline widgets.
//!
//! Push a canvas, then draw into the body and add interactive widgets
//! (slider, T9 text input, button). The host owns input handling for
//! focused widgets; the plugin owns all rendering.
//!
//! Only the foreground plugin of an unlocked badge uses the canvas: for any
//! other caller push and footer calls return `Err(Error::Busy)`, and every
//! other canvas call returns `Err(Error::NotFound)`. Text with a NUL byte is
//! rejected with `Err(Error::InvalidArg)`.
//!
//! Event flow:
//! - Every key press not consumed by a focused widget fires the canvas
//!   `key_action_id` with `idx = focused_widget`, `user_data = key_code` (the
//!   ASCII code of the key). Read the pressed key from `user_data`.
//! - Widget events (changed / committed / cancelled) fire
//!   `widget_action_id` with `idx = widget_id`, `user_data` one of
//!   [`WIDGET_CHANGED`], [`WIDGET_COMMITTED`], [`WIDGET_CANCELLED`].
//! - The end of a frame sequence ([`frames_play`]) fires the
//!   [`crate::event::FRAMES_DONE`] event for a subscription.

use crate::{check, cstring, ffi, Error, Result};
use alloc::string::String;

pub const WIDGET_CHANGED: u32 = ffi::CANVAS_WIDGET_CHANGED as u32;
pub const WIDGET_COMMITTED: u32 = ffi::CANVAS_WIDGET_COMMITTED as u32;
pub const WIDGET_CANCELLED: u32 = ffi::CANVAS_WIDGET_CANCELLED as u32;

pub const ALIGN_LEFT: u8 = 0;
pub const ALIGN_CENTER: u8 = 1;
pub const ALIGN_RIGHT: u8 = 2;

/// \brief Adafruit-GFX 6x8 builtin; CP437 codepoints for umlauts.
pub const FONT_BUILTIN: u8 = ffi::HOST_FONT_BUILTIN as u8;
/// \brief FreeMonoBold 9pt; Latin-1 indexed.
pub const FONT_BOLD_9PT: u8 = ffi::HOST_FONT_BOLD_9PT as u8;
/// \brief FreeMonoBold 12pt; Latin-1 indexed.
pub const FONT_BOLD_12PT: u8 = ffi::HOST_FONT_BOLD_12PT as u8;
/// \brief FreeMonoBold 18pt; ASCII only.
pub const FONT_BOLD_18PT: u8 = ffi::HOST_FONT_BOLD_18PT as u8;
/// \brief FreeMonoBold 24pt; ASCII only.
pub const FONT_BOLD_24PT: u8 = ffi::HOST_FONT_BOLD_24PT as u8;

/// \brief Fill ink: nothing drawn (white).
pub const SHADE_NONE: u8 = 0;
/// \brief Fill ink: ~25% dithered grey.
pub const SHADE_LIGHT: u8 = 64;
/// \brief Fill ink: ~50% dithered grey.
pub const SHADE_MEDIUM: u8 = 128;
/// \brief Fill ink: ~75% dithered grey.
pub const SHADE_DARK: u8 = 192;
/// \brief Fill ink: solid black (default).
pub const SHADE_SOLID: u8 = 255;

/// \brief Push a fresh canvas view onto the badge view stack.
///
/// \param title Header title (empty for no header bar).
/// \param key_action_id    Action id fired on plugin key events.
/// \param widget_action_id Action id fired on widget events.
pub fn push(title: &str, key_action_id: u32, widget_action_id: u32) -> Result<()> {
    let c = cstring(title)?;
    check(unsafe { ffi::host_view_canvas_push(c.as_ptr(), key_action_id, widget_action_id) })
}

/// \brief Read the drawable body area in pixels.
pub fn body_size() -> Result<(u16, u16)> {
    let mut w: u16 = 0;
    let mut h: u16 = 0;
    check(unsafe { ffi::host_view_canvas_get_body_size(&mut w, &mut h) })?;
    Ok((w, h))
}

/// \brief Set the footer hint of the canvas view.
pub fn set_footer(hint: &str) -> Result<()> {
    let c = cstring(hint)?;
    check(unsafe { ffi::host_view_canvas_set_footer(c.as_ptr()) })
}

/// \brief Erase the body to white (queued until `commit`).
pub fn clear() -> Result<()> {
    check(unsafe { ffi::host_view_canvas_clear() })
}

/// \brief Keep sprite assets across [`clear_ex`] (their playback stops).
pub const CLEAR_KEEP_SPRITES: u32 = ffi::HOST_CANVAS_CLEAR_KEEP_SPRITES as u32;

/// \brief Erase the body like [`clear`], with options.
///
/// [`CLEAR_KEEP_SPRITES`] keeps the sprite sheets (frames, masks, flags,
/// scale, current frame) so a plugin can create them once and rebuild
/// screens around them; playback is stopped - call
/// [`crate::sprite::Sprite::play`] again after re-recording the screen.
/// Elements, tweens and widgets are dropped either way.
pub fn clear_ex(flags: u32) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_clear_ex(flags) })
}

/// \brief Set the text size used by subsequent text draws (1..3).
pub fn set_text_size(size: u8) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_set_text_size(size) })
}

/// \brief Switch the canvas font to one of the `FONT_*` ids.
///
/// Persists until the next [`clear`] or `set_font` call.
/// \param font_id One of the `FONT_*` constants.
/// \return `Ok(())` on success, `Err` for an out-of-range id.
pub fn set_font(font_id: u8) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_set_font(font_id) })
}

/// \brief Pick the largest candidate font whose rendered `text` fits within
///        `max_width_px`.
///
/// Pure measurement; does not change canvas state. Pair with [`set_font`]
/// to apply the result. Candidates are evaluated in array order, so sort
/// them largest to smallest; the last entry is the fallback.
/// \param text         String to measure.
/// \param max_width_px Pixel budget.
/// \param candidates   `FONT_*` ids to consider.
/// \return The chosen font id, `Err(Error::InvalidArg)` on invalid input.
pub fn pick_font_that_fits(text: &str, max_width_px: i16, candidates: &[u8]) -> Result<u8> {
    let c = cstring(text)?;
    let count = crate::len_u32(candidates.len())?;
    let mut out: u8 = 0;
    check(unsafe {
        ffi::host_text_pick_font_that_fits(
            c.as_ptr(),
            max_width_px,
            crate::slice_ptr(candidates),
            count,
            &mut out,
        )
    })?;
    Ok(out)
}

/// \brief Set text color (true = white text for use over black bg).
pub fn set_text_inverted(inverted: bool) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_set_text_color(inverted) })
}

/// \brief Set the fill ink for subsequent filled shapes (rect, circle, triangle).
///
/// `SHADE_NONE` (0) draws nothing, `SHADE_SOLID` (255, the default) fills solid
/// black; values between dither an ordered-grey approximation (~64 levels) so the
/// 1-bpp panel can fake grey fills. Outlines, lines, text and bitmaps stay solid.
pub fn set_shade(shade: u8) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_set_shade(shade) })
}

/// \brief Draw text at (x, y).
pub fn draw_text(x: i16, y: i16, text: &str) -> Result<()> {
    let c = cstring(text)?;
    check(unsafe { ffi::host_view_canvas_draw_text(x, y, c.as_ptr()) })
}

/// \brief Draw text aligned within (x, y, w).
pub fn draw_text_aligned(x: i16, y: i16, w: i16, text: &str, align: u8) -> Result<()> {
    let c = cstring(text)?;
    check(unsafe { ffi::host_view_canvas_draw_text_aligned(x, y, w, c.as_ptr(), align) })
}

/// \brief Draw a rectangle (filled = solid black, else outline).
pub fn draw_rect(x: i16, y: i16, w: i16, h: i16, filled: bool) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_draw_rect(x, y, w, h, filled) })
}

/// \brief Draw a single pixel.
pub fn draw_pixel(x: i16, y: i16) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_draw_pixel(x, y) })
}

/// \brief Draw a line between two points.
pub fn draw_line(x0: i16, y0: i16, x1: i16, y1: i16) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_draw_line(x0, y0, x1, y1) })
}

/// \brief Draw a circle (filled = solid, else outline), radius `r` centred at (x, y).
pub fn draw_circle(x: i16, y: i16, r: i16, filled: bool) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_draw_circle(x, y, r, filled) })
}

/// \brief Draw a triangle through three points (filled = solid, else outline).
pub fn draw_triangle(
    x0: i16,
    y0: i16,
    x1: i16,
    y1: i16,
    x2: i16,
    y2: i16,
    filled: bool,
) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_draw_triangle(x0, y0, x1, y1, x2, y2, filled) })
}

/// \brief Draw a rounded rectangle (filled = solid, else outline), corner radius `r`.
pub fn draw_round_rect(x: i16, y: i16, w: i16, h: i16, r: i16, filled: bool) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_draw_round_rect(x, y, w, h, r, filled) })
}

/// \brief Draw a 1-bpp bitmap; set bits render black, unset bits are transparent.
///
/// Rows are byte-padded (stride = `(w + 7) / 8`), MSB first. `data` must hold
/// at least `stride * h` bytes; the host copies it, so it may be reused after.
pub fn draw_bitmap(x: i16, y: i16, w: i16, h: i16, data: &[u8]) -> Result<()> {
    let len = crate::len_u32(data.len())?;
    check(unsafe { ffi::host_view_canvas_draw_bitmap(x, y, w, h, crate::slice_ptr(data), len) })
}

/// \brief Draw built-in icon `icon_id` (see [`crate::ui::push_icon_picker`]),
///        16x16 with its top left at (x, y); set pixels in the current ink,
///        the others transparent. Firmware 0.9.1 and newer; a plugin that
///        imports it does not load on 0.9.0.
/// \return `Err(Error::InvalidArg)` for an invalid id.
pub fn draw_icon(x: i16, y: i16, icon_id: u16) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_draw_icon(x, y, icon_id) })
}

/// \brief Draw a horizontal line.
pub fn hline(x: i16, y: i16, w: i16) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_hline(x, y, w) })
}

/// \brief Draw a vertical line.
pub fn vline(x: i16, y: i16, h: i16) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_vline(x, y, h) })
}

/// \brief Flush queued draws to the display.
///
/// \param full_refresh true forces an anti-ghosting full refresh, false
///                     triggers a partial refresh.
pub fn commit(full_refresh: bool) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_commit(full_refresh) })
}

/// \brief Start recording draw calls under element `elem_id`.
///
/// Elements group draw commands so they can later be moved, hidden or removed
/// without rebuilding the whole display list. They are the building block for
/// animations on the e-paper panel: record an element once, then per frame
/// only adjust its offset ([`elem_set_offset`] / [`elem_move`]) and [`commit`],
/// instead of re-sending every draw call.
///
/// The element is created on first use; a second `elem_begin` with the same id
/// appends further commands to it. Element ids have their own namespace
/// (unrelated to widget ids); at most 16 elements can exist at once. [`clear`]
/// drops all elements together with the display list.
///
/// ```ignore
/// canvas::elem_begin(ELEM_BALL)?;
/// canvas::draw_circle(0, 0, 6, true)?; // recorded relative to (0, 0)
/// canvas::elem_end()?;
/// // per animation step:
/// canvas::elem_set_offset(ELEM_BALL, x, y)?;
/// canvas::commit(false)?;
/// ```
///
/// \return `Ok(())`, `Err` for id 0 or a full element table.
pub fn elem_begin(elem_id: u32) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_elem_begin(elem_id) })
}

/// \brief Stop recording draw calls into an element.
///
/// Subsequent draw calls are untagged (static background). Switching to
/// another element via [`elem_begin`] ends the previous one implicitly.
pub fn elem_end() -> Result<()> {
    check(unsafe { ffi::host_view_canvas_elem_end() })
}

/// \brief Set an element's offset relative to its recorded coordinates.
///
/// Applied on replay; call [`commit`] afterwards to show the change.
/// `(0, 0)` restores the recorded position.
/// \return `Ok(())`, `Err` for an unknown element id.
pub fn elem_set_offset(elem_id: u32, ox: i16, oy: i16) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_elem_set_offset(elem_id, ox, oy) })
}

/// \brief Shift an element's offset by a delta.
/// \return `Ok(())`, `Err` for an unknown element id.
pub fn elem_move(elem_id: u32, dx: i16, dy: i16) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_elem_move(elem_id, dx, dy) })
}

/// \brief Show or hide an element (hidden elements are skipped on replay).
///
/// Hiding keeps the element recorded, so it can be shown again cheaply
/// (blink patterns). Call [`commit`] afterwards.
/// \return `Ok(())`, `Err` for an unknown element id.
pub fn elem_show(elem_id: u32, visible: bool) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_elem_show(elem_id, visible) })
}

/// \brief Remove an element and all draw commands recorded under it.
///
/// Display-list slots and arena bytes are reclaimed, so an element can be
/// removed and re-recorded repeatedly (a sprite whose content changes).
/// Call [`commit`] afterwards.
/// \return `Ok(())`, `Err` for an unknown element id.
pub fn elem_remove(elem_id: u32) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_elem_remove(elem_id) })
}

/// \brief Drop only an element's draw commands, keeping the element itself.
///
/// Offset, visibility, z layer and running tweens survive; follow with
/// [`elem_begin`] plus draw calls to re-record the content in place (live
/// counters, changing labels).
/// \return `Ok(())`, `Err` for an unknown element id.
pub fn elem_clear(elem_id: u32) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_elem_clear(elem_id) })
}

/// \brief Set an element's replay layer (-128..127, default 0).
///
/// Layers draw in ascending order; untagged commands live in layer 0. Ties
/// keep recording order.
pub fn elem_set_z(elem_id: u32, z: i8) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_elem_set_z(elem_id, z) })
}

/// \brief Read an element's current replay offset.
pub fn elem_offset(elem_id: u32) -> Result<(i16, i16)> {
    let mut ox: i16 = 0;
    let mut oy: i16 = 0;
    check(unsafe { ffi::host_view_canvas_elem_get_offset(elem_id, &mut ox, &mut oy) })?;
    Ok((ox, oy))
}

/// \brief Bounding box `(x, y, w, h)` of an element's recorded commands with
///        its offset applied, in body-local pixels.
pub fn elem_bounds(elem_id: u32) -> Result<(i16, i16, u16, u16)> {
    let mut x: i16 = 0;
    let mut y: i16 = 0;
    let mut w: u16 = 0;
    let mut h: u16 = 0;
    check(unsafe {
        ffi::host_view_canvas_elem_get_bounds(elem_id, &mut x, &mut y, &mut w, &mut h)
    })?;
    Ok((x, y, w, h))
}

/// \brief Record a draw of a sprite's current frame at `(x, y)`.
///
/// Draw-by-reference: frame changes from [`crate::sprite`] playback replay
/// automatically. Record it inside an element to move, hide, layer or tween
/// the sprite.
pub fn draw_sprite(x: i16, y: i16, sprite: u32) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_draw_sprite(x, y, sprite) })
}

/// \brief Flash-free while animating + one FAST cleanup after idle (default).
pub const ANIM_REFRESH_AUTO: u8 = ffi::HOST_CANVAS_ANIM_REFRESH_AUTO as u8;
/// \brief Never clean up automatically; the plugin manages ghosting itself.
pub const ANIM_REFRESH_LIGHT: u8 = ffi::HOST_CANVAS_ANIM_REFRESH_LIGHT as u8;

/// \brief Configure host-driven animation pacing.
///
/// `max_fps` caps the animation step rate at 1..5 (0 = default 4); the
/// e-paper partial waveform makes ~5 fps the physical ceiling, so design
/// tweens with durations of 500 ms and up.
pub fn set_anim_policy(refresh_policy: u8, max_fps: u8) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_set_anim_policy(refresh_policy, max_fps) })
}

/// \brief Draw subsequent shapes in white instead of black - an eraser for
///        wipe transitions and cut-outs. Text keeps [`set_text_inverted`].
pub fn set_ink_white(white: bool) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_set_ink(white) })
}

/// \brief Record a host-driven text marquee: a `window_w`-wide window
///        scrolls seamlessly through the text (rendered once with the
///        current font/size). Returns the backing sprite handle
///        ([`crate::sprite::Sprite::from_handle`] to stop/destroy it).
pub fn marquee(
    x: i16,
    y: i16,
    window_w: i16,
    text: &str,
    step_px: u16,
    frame_ms: u16,
) -> Result<u32> {
    let c = cstring(text)?;
    let rc =
        unsafe { ffi::host_view_canvas_marquee(x, y, window_w, c.as_ptr(), step_px, frame_ms) };
    if rc <= 0 {
        return Err(crate::Error::from_code(rc));
    }
    Ok(rc as u32)
}

/// \brief Most frames [`frames_set`] takes.
pub const FRAMES_MAX_COUNT: u32 = ffi::HOST_FRAMES_MAX_COUNT as u32;
/// \brief Shortest frame time of [`frames_play`], in ms.
pub const FRAMES_MIN_FRAME_MS: u32 = ffi::HOST_FRAMES_MIN_FRAME_MS as u32;
/// \brief Longest frame time of [`frames_play`], in ms.
pub const FRAMES_MAX_FRAME_MS: u32 = ffi::HOST_FRAMES_MAX_FRAME_MS as u32;
/// \brief Frame time of about one partial refresh of the panel, in ms.
pub const FRAMES_DEFAULT_FRAME_MS: u32 = ffi::HOST_FRAMES_DEFAULT_FRAME_MS as u32;

/// \brief Refresh of the final frame of a frame sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinalRefresh {
    /// Partial refresh.
    Partial,
    /// Full refresh, no ghosting.
    Full,
    /// Full once enough partials ran since the last full, else partial.
    Settle,
}

impl FinalRefresh {
    fn raw(self) -> u32 {
        let raw = match self {
            FinalRefresh::Partial => ffi::HOST_FRAMES_REFRESH_PARTIAL,
            FinalRefresh::Full => ffi::HOST_FRAMES_REFRESH_FULL,
            FinalRefresh::Settle => ffi::HOST_FRAMES_REFRESH_SETTLE,
        };
        raw as u32
    }
}

/// \brief Bytes of one `width x height` frame: rows padded to whole bytes.
pub const fn frame_bytes(width: u16, height: u16) -> usize {
    (width as usize).div_ceil(8) * height as usize
}

/// \brief Copy the frames for [`frames_play`], replacing the previous ones.
///
/// A frame is a 1-bpp bitmap like [`draw_bitmap`] takes (rows byte-padded,
/// MSB first, set bit = black) of [`frame_bytes`]`(width, height)` bytes;
/// `bitmaps` holds the frames back to back, at most [`FRAMES_MAX_COUNT`]. The
/// size is at most the [`body_size`]. The host keeps a copy until the next
/// call or until the canvas is popped.
///
/// \return The number of frames. `Err(Error::InvalidArg)` without a host call
///         when `bitmaps` is empty or not a whole number of frames; from the
///         host `Err(Error::InvalidArg)` for a size or count out of range,
///         `Err(Error::Busy)` while a sequence plays, `Err(Error::NoMemory)`.
pub fn frames_set(width: u16, height: u16, bitmaps: &[u8]) -> Result<u32> {
    let frame = frame_bytes(width, height);
    if frame == 0 || bitmaps.is_empty() || !bitmaps.len().is_multiple_of(frame) {
        return Err(Error::InvalidArg);
    }
    let count = crate::len_u32(bitmaps.len() / frame)?;
    let len = crate::len_u32(bitmaps.len())?;
    check(unsafe {
        ffi::host_frames_set(
            bitmaps.as_ptr(),
            len,
            u32::from(width),
            u32::from(height),
            count,
        )
    })?;
    Ok(count)
}

/// \brief Play a run of the frames from [`frames_set`] as a flip-book.
///
/// Shows frames `first`, `first + 1`, ... `first + length - 1` (with
/// `backward`: counting down from `first`) with their box at body-local
/// `(x, y)`, one every `frame_ms` ([`FRAMES_MIN_FRAME_MS`] to
/// [`FRAMES_MAX_FRAME_MS`]; [`FRAMES_DEFAULT_FRAME_MS`] is one partial
/// refresh); frames that are overdue on a slow panel are skipped. A frame
/// replaces its whole box. Then, `length * frame_ms` after the first frame,
/// the canvas content shows again as the final frame, refreshed as
/// `final_refresh`: draw the picture that should stay before playing.
///
/// The firmware owns the pacing and the refreshes: intermediate frames are
/// flash-free partial refreshes, and the sequence keeps its total time. Any key press and any view or modal covering the canvas skip to the
/// final frame; the key still reaches the plugin as usual. Toasts wait while
/// a sequence runs. [`crate::event::FRAMES_DONE`] fires at the final frame. A
/// running sequence is replaced without the event.
///
/// ```ignore
/// canvas::draw_bitmap(x, y, W, H, &rest)?;      // the final frame
/// canvas::commit(false)?;
/// canvas::frames_set(W, H, &frames)?;
/// canvas::frames_play(0, 3, false, canvas::FRAMES_DEFAULT_FRAME_MS, x, y,
///                     canvas::FinalRefresh::Settle)?;
/// ```
///
/// \return `Err(Error::InvalidArg)` for a run outside the frames, a box
///         outside the body or a frame time out of range, `Err(Error::Busy)`
///         when the canvas is covered or the display has failed.
pub fn frames_play(
    first: u32,
    length: u32,
    backward: bool,
    frame_ms: u32,
    x: i16,
    y: i16,
    final_refresh: FinalRefresh,
) -> Result<()> {
    check(unsafe {
        ffi::host_frames_play(
            first,
            length,
            backward,
            frame_ms,
            i32::from(x),
            i32::from(y),
            final_refresh.raw(),
        )
    })
}

/// \brief Skip a running frame sequence to its final frame; fires
///        [`crate::event::FRAMES_DONE`].
/// \return `Err(Error::NotFound)` when no sequence runs.
pub fn frames_skip() -> Result<()> {
    check(unsafe { ffi::host_frames_skip() })
}

/// \brief Stop a running frame sequence without its final frame or event.
///
/// Nothing redraws: the panel keeps the last frame until the next [`commit`].
pub fn frames_stop() -> Result<()> {
    check(unsafe { ffi::host_frames_stop() })
}

/// \brief Index of the frame the running sequence shows, `None` when no
///        sequence runs.
pub fn frames_state() -> Option<u32> {
    u32::try_from(unsafe { ffi::host_frames_state() }).ok()
}

/// \brief Add a slider widget. While focused, 6 and 2 increase by `step`, 4 and 8 decrease.
pub fn add_slider(widget_id: u32, min: i32, max: i32, initial: i32, step: i32) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_add_slider(widget_id, min, max, initial, step) })
}

/// \brief Add a T9 text-input widget.
pub fn add_text(widget_id: u32, max_len: u16, initial: Option<&str>) -> Result<()> {
    let init = cstring(initial.unwrap_or(""))?;
    check(unsafe { ffi::host_view_canvas_add_text(widget_id, max_len, init.as_ptr()) })
}

/// \brief Add a button widget (Y on focus fires committed event).
pub fn add_button(widget_id: u32) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_add_button(widget_id) })
}

/// \brief Remove a widget from the canvas.
pub fn remove_widget(widget_id: u32) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_remove_widget(widget_id) })
}

/// \brief Overwrite a slider widget's value (clamped to range).
pub fn set_value(widget_id: u32, value: i32) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_set_value(widget_id, value) })
}

/// \brief Read a slider widget's current value.
pub fn get_value(widget_id: u32) -> Result<i32> {
    let mut out: i32 = 0;
    check(unsafe { ffi::host_view_canvas_get_value(widget_id, &mut out) })?;
    Ok(out)
}

/// \brief Overwrite a text widget's buffer.
pub fn set_text(widget_id: u32, text: &str) -> Result<()> {
    let c = cstring(text)?;
    check(unsafe { ffi::host_view_canvas_set_text(widget_id, c.as_ptr()) })
}

/// \brief Read a text widget's current buffer.
pub fn get_text(widget_id: u32, max_len: usize) -> Result<String> {
    crate::host_read_str(max_len.saturating_add(1), |buf, cap| unsafe {
        ffi::host_view_canvas_get_text(widget_id, buf, cap)
    })
}

/// \brief Focus a widget (0 to clear focus and route all keys to plugin).
pub fn set_focus(widget_id: u32) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_set_focus(widget_id) })
}

/// \brief Read the currently focused widget id (0 if none).
pub fn get_focus() -> Result<u32> {
    let mut out: u32 = 0;
    check(unsafe { ffi::host_view_canvas_get_focus(&mut out) })?;
    Ok(out)
}

/// \brief Configure the host's key-repeat timing for held keys.
pub fn set_key_repeat(initial_ms: u16, repeat_ms: u16) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_set_key_repeat(initial_ms, repeat_ms) })
}

/// \brief Set the action fired on a canvas long-press (0 to disable).
///
/// Registering a non-zero action opts the canvas into deferred short-press
/// input: a tap fires the key callback on release while a hold fires this
/// action (idx = 0, user_data = the ASCII key code) and suppresses the tap.
pub fn set_long_press_action(action_id: u32) -> Result<()> {
    check(unsafe { ffi::host_view_canvas_set_long_press_action(action_id) })
}
