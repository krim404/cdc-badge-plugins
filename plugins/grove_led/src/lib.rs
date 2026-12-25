//! \file
//! \brief WS2812 / WS2813 / SK6812 controller driving a strip on the Grove
//!        SIG0 pin.
//!
//! Background plugin while the LEDs are switched on: ticks on every host
//! frame to render the effects. With the LEDs off it holds no strip, sends
//! nothing on the pin and does not stay resident. Settings persist via plugin
//! NVS and the lockscreen quick-action toggles the strip on / off.

#![no_std]

extern crate alloc;

use alloc::format;
use cdc_badge_plugin::{
    event, gpio, i18n, lifecycle, lockscreen, log, nvs, pixel_strip, plugin_main, power, sysinfo,
    ui::{self, ListBuilder, SliderBuilder},
    PluginCell, Result,
};

plugin_main!();

const TAG: &str = "grove_led";
const DATA_PIN: u8 = gpio::pins::GROVE_0;
const MAX_LEDS: u16 = 100;
const DEFAULT_COUNT: u8 = 8;
const DEFAULT_BRIGHT: u8 = 64;
const FRAME_INTERVAL_MS: u64 = 20;
const OFF: (u8, u8, u8) = (0, 0, 0);

// Event ordinals as plugin_on_action receives them in `idx`: the bit position
// of the subscribed mask constant.
const ET_SYSTEM_SLEEP: u32 = event::SYSTEM_SLEEP.trailing_zeros();
const ET_SYSTEM_WAKE: u32 = event::SYSTEM_WAKE.trailing_zeros();

const NVS_ENABLED: &str = "enabled";
const NVS_COUNT: &str = "count";
const NVS_BRIGHT: &str = "bright";
const NVS_R: &str = "color_r";
const NVS_G: &str = "color_g";
const NVS_B: &str = "color_b";
const NVS_EFFECT: &str = "effect";
const NVS_SPEED: &str = "speed";
const NVS_RIDER_RGB: &str = "rider_rgb";

const DEFAULT_SPEED: u8 = 50;
const DEFAULT_RIDER_RGB: u32 = 0xFF0000;

/// Rider: duration of one end-to-end sweep at full speed, and the time
/// added per percent below it.
const SWEEP_MIN_MS: u64 = 300;
const SWEEP_MS_PER_PERCENT: u64 = 20;

const ACT_TOP_SELECT: u32 = 1;
const ACT_COUNT_SAVE: u32 = 2;
const ACT_BRIGHT_SAVE: u32 = 3;
const ACT_COLOR_SAVE: u32 = 4;
const ACT_SPEED_SAVE: u32 = 5;
const ACT_EFFECT_SELECT: u32 = 7;
const ACT_EVENT: u32 = 8;
const ACT_LOCK_TOGGLE: u32 = 9;

const ITEM_TOGGLE: u32 = 0;
const ITEM_COUNT: u32 = 1;
const ITEM_BRIGHT: u32 = 2;
const ITEM_COLOR: u32 = 3;
const ITEM_EFFECT: u32 = 4;
const ITEM_SPEED: u32 = 5;

/// \brief Selectable LED animation modes. Stored as `u8` in NVS.
#[derive(Copy, Clone, Eq, PartialEq)]
enum Effect {
    Rainbow = 0,
    Static = 1,
    Blink = 2,
    Breathing = 3,
    Random = 4,
    CpuLoad = 5,
    Rider = 6,
}

impl Effect {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Effect::Static,
            2 => Effect::Blink,
            3 => Effect::Breathing,
            4 => Effect::Random,
            5 => Effect::CpuLoad,
            6 => Effect::Rider,
            _ => Effect::Rainbow,
        }
    }
}

/// \brief User settings, persisted in NVS.
#[derive(Copy, Clone)]
struct Settings {
    enabled: bool,
    count: u8,
    brightness: u8,
    r: u8,
    g: u8,
    b: u8,
    effect: Effect,
    speed: u8,
    /// Colour of the Rider effect as 0xRRGGBB, separate from `r`, `g`, `b`.
    rider_rgb: u32,
}

impl Settings {
    const fn defaults() -> Self {
        Self {
            enabled: false,
            count: DEFAULT_COUNT,
            brightness: DEFAULT_BRIGHT,
            r: 255,
            g: 255,
            b: 255,
            effect: Effect::Rainbow,
            speed: DEFAULT_SPEED,
            rider_rgb: DEFAULT_RIDER_RGB,
        }
    }

    /// \brief The picked colour scaled by the brightness setting.
    fn color(&self) -> (u8, u8, u8) {
        let scaled = |c| apply_brightness(c, self.brightness);
        (scaled(self.r), scaled(self.g), scaled(self.b))
    }
}

/// \brief Animation state of the running plugin.
#[derive(Copy, Clone)]
struct Anim {
    rainbow_offset: u16,
    last_frame_ms: u64,
    sleeping: bool,
    /// Breathing dither accumulators for red, green and blue.
    dither: [u8; 3],
    /// The last frame failed; further failures are not logged again.
    failing: bool,
}

static SETTINGS: PluginCell<Settings> = PluginCell::new(Settings::defaults());
static ANIM: PluginCell<Anim> = PluginCell::new(Anim {
    rainbow_offset: 0,
    last_frame_ms: 0,
    sleeping: false,
    dither: [0; 3],
    failing: false,
});
/// Sleep / wake subscription, held while the plugin is loaded.
static EVENTS: PluginCell<Option<event::Subscription>> = PluginCell::new(None);

fn dim_dither(target_high_res: u16, acc: &mut u8) -> u8 {
    let target_lo = (target_high_res >> 8) as u8;
    let frac = target_high_res & 0xFF;
    let (sum, overflow) = (*acc as u16).overflowing_add(frac);
    if overflow || sum >= 256 {
        *acc = (sum & 0xFF) as u8;
        target_lo.saturating_add(1)
    } else {
        *acc = sum as u8;
        target_lo
    }
}

// --- NVS ------------------------------------------------------------------

/// \brief Read the stored settings into `cfg`; a value read before an error
///        stays applied.
fn load_state(cfg: &mut Settings) -> Result<()> {
    if let Some(v) = nvs::get_u32(NVS_ENABLED)? {
        cfg.enabled = v != 0;
    }
    if let Some(v) = nvs::get_u32(NVS_COUNT)? {
        cfg.count = clamp_count(v as u8);
    }
    if let Some(v) = nvs::get_u32(NVS_BRIGHT)? {
        cfg.brightness = v as u8;
    }
    if let Some(v) = nvs::get_u32(NVS_R)? {
        cfg.r = v as u8;
    }
    if let Some(v) = nvs::get_u32(NVS_G)? {
        cfg.g = v as u8;
    }
    if let Some(v) = nvs::get_u32(NVS_B)? {
        cfg.b = v as u8;
    }
    if let Some(v) = nvs::get_u32(NVS_EFFECT)? {
        cfg.effect = Effect::from_u8(v as u8);
    }
    if let Some(v) = nvs::get_u32(NVS_SPEED)? {
        cfg.speed = (v as u8).clamp(1, 100);
    }
    if let Some(v) = nvs::get_u32(NVS_RIDER_RGB)? {
        cfg.rider_rgb = v;
    }
    Ok(())
}

// --- Strip ----------------------------------------------------------------

/// \brief Turn every pixel off and latch it on the strip.
fn blank() -> Result<()> {
    pixel_strip::clear()?;
    pixel_strip::refresh()
}

/// \brief Blank and release the strip, which frees the Grove data pin. Does
///        nothing while the plugin holds no strip.
fn strip_off() -> Result<()> {
    if !pixel_strip::is_ready() {
        return Ok(());
    }
    let blanked = blank();
    pixel_strip::deinit()?;
    blanked
}

/// \brief Hold a light-sleep inhibitor only while an animated effect runs with
///        the LEDs on. A static colour latches in the strip and survives light
///        sleep, so it needs no inhibitor; disabling the LEDs releases it.
fn update_caffeinate() {
    // Animated effects need the CPU awake; Static latches and survives sleep,
    // and CpuLoad explicitly permits sleep (an idle/asleep CPU is "no load").
    let cfg = SETTINGS.get();
    let needs_cpu = cfg.effect != Effect::Static && cfg.effect != Effect::CpuLoad;
    power::set_sleep_inhibit(cfg.enabled && needs_cpu);
}

fn phase_divisor(speed: u8) -> u64 {
    (102 - speed.max(1) as u64).max(2)
}

/// \brief Milliseconds between re-randomisations; faster speed shortens the
///        interval.
fn random_interval(speed: u8) -> u64 {
    ((101 - speed as u64) * 6).max(1)
}

/// \brief Milliseconds the Rider light takes from one end to the other.
fn sweep_ms(speed: u8) -> u64 {
    SWEEP_MIN_MS + 100u64.saturating_sub(speed as u64) * SWEEP_MS_PER_PERCENT
}

/// \brief xorshift64 step. `state` must be non-zero.
fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

fn clamp_count(v: u8) -> u8 {
    if v == 0 {
        1
    } else if v as u16 > MAX_LEDS {
        MAX_LEDS as u8
    } else {
        v
    }
}

/// \brief Split a packed 0xRRGGBB colour into red, green and blue.
fn unpack_rgb(rgb: u32) -> (u8, u8, u8) {
    ((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

// --- Pixel rendering ------------------------------------------------------

fn apply_brightness(c: u8, brightness: u8) -> u8 {
    ((c as u16 * brightness as u16) / 255) as u8
}

fn hsv_to_rgb(h: u16, sat: u8, val: u8) -> (u8, u8, u8) {
    let region = (h / 60) % 6;
    let remainder = ((h % 60) as u32 * 255) / 60;
    let p = ((val as u32 * (255 - sat as u32)) / 255) as u8;
    let q = ((val as u32 * (255 - (sat as u32 * remainder) / 255)) / 255) as u8;
    let t = ((val as u32 * (255 - (sat as u32 * (255 - remainder)) / 255)) / 255) as u8;
    match region {
        0 => (val, t, p),
        1 => (q, val, p),
        2 => (p, val, t),
        3 => (p, q, val),
        4 => (t, p, val),
        _ => (val, p, q),
    }
}

/// \brief Triangle-wave "breathing" curve over a 0..=255 phase.
///
/// Pure integer maths so no libm dependency is needed.
/// \param phase Current phase position.
/// \return The amplitude at this phase.
fn breath_curve(phase: u8) -> u8 {
    if phase < 128 {
        phase.saturating_mul(2)
    } else {
        (255 - phase).saturating_mul(2)
    }
}

/// \brief Afterglow of one pixel under a light bouncing between the strip ends.
/// \param i         Pixel index, below `lit`.
/// \param lit       Number of pixels the light travels over.
/// \param uptime_ms Current uptime in milliseconds.
/// \param sweep     Duration of one end-to-end sweep in milliseconds.
/// \return 255 as the light passes the pixel, fading quadratically to 0.
fn afterglow(i: u16, lit: u16, uptime_ms: u64, sweep: u64) -> u8 {
    let steps = (lit as u64).saturating_sub(1).max(1);
    let period = 2 * sweep;
    let now = uptime_ms % period;
    // The light passes each pixel once on the way out and once on the way back.
    let out = i as u64 * sweep / steps;
    let age = ((now + period - out) % period).min((now + out) % period);
    // One pixel step longer than the visible trail, so short strips never go dark.
    let fade = sweep / steps + sweep / 3;
    let left = fade.saturating_sub(age);
    (255 * left * left / (fade * fade)) as u8
}

/// \brief Set the first `lit` pixels to `color(index)` and every further pixel
///        of the strip to off.
fn paint(lit: u16, strip_len: u16, mut color: impl FnMut(u16) -> (u8, u8, u8)) -> Result<()> {
    for i in 0..strip_len {
        let (r, g, b) = if i < lit { color(i) } else { OFF };
        pixel_strip::set(i, r, g, b)?;
    }
    Ok(())
}

/// \brief Render one animation frame to the pixel strip, creating the strip
///        first when the plugin holds none.
/// \param uptime_ms Current uptime in milliseconds (drives time-based
///                  effects).
fn render_frame(uptime_ms: u64) -> Result<()> {
    let cfg = SETTINGS.get();
    let count = cfg.count as u16;
    if !pixel_strip::is_ready() {
        pixel_strip::init(DATA_PIN, count, pixel_strip::Format::Grb)?;
    }
    let strip_len = pixel_strip::length();
    let lit = strip_len.min(count);
    let mut anim = ANIM.get();

    match cfg.effect {
        Effect::Rainbow => {
            let offset = anim.rainbow_offset;
            paint(lit, strip_len, |i| {
                let hue = ((offset as u32 + (i as u32 * 360) / count as u32) % 360) as u16;
                hsv_to_rgb(hue, 255, cfg.brightness)
            })?;
            let rainbow_step = (cfg.speed as u16).div_ceil(10).max(1);
            anim.rainbow_offset = (offset + rainbow_step) % 360;
        }
        Effect::Static => paint(lit, strip_len, |_| cfg.color())?,
        Effect::Blink => {
            let on = (uptime_ms / 500).is_multiple_of(2);
            let c = if on { cfg.color() } else { OFF };
            paint(lit, strip_len, |_| c)?;
        }
        Effect::Breathing => {
            let phase = ((uptime_ms / phase_divisor(cfg.speed)) % 256) as u8;
            let curve = breath_curve(phase) as u32;
            let hi = |c: u8| ((c as u32 * curve * cfg.brightness as u32) / 255) as u16;
            let [acc_r, acc_g, acc_b] = &mut anim.dither;
            let c = (
                dim_dither(hi(cfg.r), acc_r),
                dim_dither(hi(cfg.g), acc_g),
                dim_dither(hi(cfg.b), acc_b),
            );
            paint(lit, strip_len, |_| c)?;
        }
        Effect::Random => {
            let mut rng = (uptime_ms / random_interval(cfg.speed)) ^ 0x9E3779B97F4A7C15;
            if rng == 0 {
                rng = 0x9E3779B97F4A7C15;
            }
            paint(lit, strip_len, |_| {
                let v = xorshift64(&mut rng);
                if v & 0b11 == 0 {
                    OFF
                } else {
                    hsv_to_rgb(((v >> 8) % 360) as u16, 255, cfg.brightness)
                }
            })?;
        }
        Effect::CpuLoad => {
            // Server-rack activity look: every LED flickers independently in the
            // picked colour. CPU load raises both the change rate and how many
            // LEDs are lit, so idle = sparse slow blips, busy = dense fast churn.
            let load = sysinfo::cpu_load() as u64;
            let interval = 600u64.saturating_sub(load * 5).max(50); // 600..100 ms
            let threshold = 25 + load * 55 / 100; // ~25..80 % lit
            let on_color = cfg.color();
            paint(lit, strip_len, |i| {
                // Per-LED staggered bucket -> each pixel re-rolls on its own clock.
                let bucket = (uptime_ms + (i as u64) * 37) / interval;
                let mut rng = bucket ^ (i as u64).wrapping_add(1).wrapping_mul(0x9E3779B97F4A7C15);
                if rng == 0 {
                    rng = 0x9E3779B97F4A7C15;
                }
                if (xorshift64(&mut rng) % 100) < threshold {
                    on_color
                } else {
                    OFF
                }
            })?;
        }
        Effect::Rider => {
            let sweep = sweep_ms(cfg.speed);
            let (r, g, b) = unpack_rgb(cfg.rider_rgb);
            paint(lit, strip_len, |i| {
                let glow = afterglow(i, lit, uptime_ms, sweep);
                let level = apply_brightness(glow, cfg.brightness);
                let scaled = |c| apply_brightness(c, level);
                (scaled(r), scaled(g), scaled(b))
            })?;
        }
    }
    ANIM.set(anim);
    pixel_strip::refresh()
}

// --- Menus ----------------------------------------------------------------

/// \brief Label for the enable/disable row, e.g. "LEDs: On".
fn toggle_label() -> alloc::string::String {
    format!(
        "{}: {}",
        i18n::tr_key("menu_enable"),
        if SETTINGS.get().enabled {
            i18n::tr_core("core.on")
        } else {
            i18n::tr_core("core.off")
        },
    )
}

/// \brief Icon for the enable/disable row reflecting the current state.
fn toggle_icon() -> u8 {
    if SETTINGS.get().enabled {
        ui::UI_ICON_SUCCESS
    } else {
        ui::UI_ICON_CIRCLE
    }
}

/// \brief Refresh just the toggle row in place, instead of re-pushing the whole
///        list (which would grow the view stack on every on/off toggle).
fn refresh_toggle_row() -> Result<()> {
    ui::update_list_item(
        ITEM_TOGGLE as u16,
        toggle_label(),
        ITEM_TOGGLE,
        toggle_icon(),
    )
}

fn show_top_menu() -> Result<()> {
    ListBuilder::new(i18n::tr_meta("name"))
        .on_select(ACT_TOP_SELECT)
        .item(toggle_label(), ITEM_TOGGLE, toggle_icon())
        .item(i18n::tr_key("menu_count"), ITEM_COUNT, ui::UI_ICON_BAR)
        .item(
            i18n::tr_core("core.brightness"),
            ITEM_BRIGHT,
            ui::UI_ICON_SUN,
        )
        .item(i18n::tr_key("menu_color"), ITEM_COLOR, ui::UI_ICON_DIAMOND)
        .item(i18n::tr_key("menu_effect"), ITEM_EFFECT, ui::UI_ICON_NOTES)
        .item(
            i18n::tr_key("menu_speed"),
            ITEM_SPEED,
            ui::UI_ICON_LEFTRIGHT,
        )
        .replace()
}

fn show_speed_slider() -> Result<()> {
    SliderBuilder::new(i18n::tr_key("menu_speed"))
        .range(1, 100)
        .initial(SETTINGS.get().speed as i32)
        .step(5)
        .unit("%")
        .on_save(ACT_SPEED_SAVE)
        .push()
}

fn show_count_slider() -> Result<()> {
    SliderBuilder::new(i18n::tr_key("menu_count"))
        .range(1, MAX_LEDS as i32)
        .initial(SETTINGS.get().count as i32)
        .step(1)
        .on_save(ACT_COUNT_SAVE)
        .push()
}

fn show_bright_slider() -> Result<()> {
    SliderBuilder::new(i18n::tr_core("core.brightness"))
        .range(0, 255)
        .initial(SETTINGS.get().brightness as i32)
        .step(5)
        .on_save(ACT_BRIGHT_SAVE)
        .push()
}

/// \brief Pick the Rider colour while that effect is selected, else the colour
///        shared by the other effects.
fn show_color_picker() -> Result<()> {
    let cfg = SETTINGS.get();
    let (r, g, b) = if cfg.effect == Effect::Rider {
        unpack_rgb(cfg.rider_rgb)
    } else {
        (cfg.r, cfg.g, cfg.b)
    };
    ui::push_color_picker(r, g, b, ACT_COLOR_SAVE)
}

fn show_effect_menu() -> Result<()> {
    ListBuilder::new(i18n::tr_key("menu_effect"))
        .on_select(ACT_EFFECT_SELECT)
        .item(i18n::tr_key("effect_rainbow"), 0, ui::UI_ICON_DIAMOND)
        .item(i18n::tr_key("effect_static"), 1, ui::UI_ICON_CIRCLE)
        .item(i18n::tr_key("effect_blink"), 2, ui::UI_ICON_ALERT)
        .item(i18n::tr_key("effect_breathing"), 3, ui::UI_ICON_UPDOWN)
        .item(i18n::tr_key("effect_random"), 4, ui::UI_ICON_ALERT)
        .item(i18n::tr_key("effect_cpuload"), 5, ui::UI_ICON_BAR)
        .item(i18n::tr_key("effect_rider"), 6, ui::UI_ICON_LEFTRIGHT)
        .push()
}

fn toast_saved() -> Result<()> {
    ui::push_toast(i18n::tr_core("core.saved"), ui::UI_ICON_SUCCESS, 600)
}

/// \brief Flip the LEDs on / off, apply it to the sleep inhibitor and the
///        residency and persist it. Switching off blanks and releases the
///        strip; switching on lets the next tick create it.
fn toggle_enabled() -> Result<()> {
    let enabled = !SETTINGS.get().enabled;
    SETTINGS.borrow_mut().enabled = enabled;
    update_caffeinate();
    let released = if enabled { Ok(()) } else { strip_off() };
    lifecycle::set_resident(enabled)?;
    nvs::set_u32(NVS_ENABLED, enabled as u32)?;
    released
}

// --- Lifecycle ------------------------------------------------------------

/// \brief Lifecycle hook fired once when the plugin is loaded.
///
/// Restores state from NVS, subscribes to sleep/wake events and registers the
/// lockscreen quick action. The strip is created by the first tick with the
/// LEDs on.
/// \return `0`.
#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    let mut cfg = SETTINGS.get();
    log::if_err(TAG, load_state(&mut cfg));
    SETTINGS.set(cfg);
    log::if_err(
        TAG,
        event::Subscription::new(event::SYSTEM_SLEEP | event::SYSTEM_WAKE, ACT_EVENT)
            .map(|sub| EVENTS.set(Some(sub))),
    );
    log::if_err(TAG, lockscreen::register("menu_enable", ACT_LOCK_TOGGLE));
    // The background/autoload capabilities are permission only. The strip
    // driver stays resident only while the LEDs are switched on, so with the
    // LEDs off the boot load ends right after this call.
    log::if_err(TAG, lifecycle::set_resident(cfg.enabled));
    update_caffeinate();
    log::info(TAG, "grove_led initialised");
    0
}

/// \brief Lifecycle hook fired once when the plugin is unloaded.
///
/// Blanks and releases the strip and cancels the event subscription.
/// \return `0`.
#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    log::if_err(TAG, strip_off());
    EVENTS.set(None);
    0
}

/// \brief Lifecycle hook fired every time the user opens the plugin.
///
/// Renders the top settings menu.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    log::if_err(TAG, show_top_menu());
    0
}

/// \brief Lifecycle hook fired when the user leaves the plugin view.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    0
}

/// \brief Background tick used to advance the animation.
///
/// Sends nothing while the LEDs are off or the badge is asleep, and renders
/// at most one frame per `FRAME_INTERVAL_MS` milliseconds. Of a run of failed
/// frames only the first is logged.
/// \param uptime_ms Current uptime in milliseconds.
/// \return `0`.
#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    let anim = ANIM.get();
    if !SETTINGS.get().enabled
        || anim.sleeping
        || uptime_ms.saturating_sub(anim.last_frame_ms) < FRAME_INTERVAL_MS
    {
        return 0;
    }
    ANIM.borrow_mut().last_frame_ms = uptime_ms;
    let result = render_frame(uptime_ms);
    let failed = result.is_err();
    if !anim.failing {
        log::if_err(TAG, result);
    }
    ANIM.borrow_mut().failing = failed;
    0
}

/// \brief Action dispatch for menu items, sliders, events and lockscreen.
/// \param action_id  Identifier set when pushing the originating view.
/// \param idx        Item index (for lists) or event type (for ACT_EVENT).
/// \param _user_data Unused.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, idx: u32, _user_data: u32) -> i32 {
    log::if_err(TAG, on_action(action_id, idx));
    0
}

/// \brief Handle one action. A failed save skips the "saved" toast.
fn on_action(action_id: u32, idx: u32) -> Result<()> {
    match action_id {
        ACT_LOCK_TOGGLE => toggle_enabled()?,
        ACT_EVENT => match idx {
            ET_SYSTEM_SLEEP => {
                ANIM.borrow_mut().sleeping = true;
                if pixel_strip::is_ready() {
                    blank()?;
                }
            }
            ET_SYSTEM_WAKE => {
                ANIM.borrow_mut().sleeping = false;
            }
            _ => {}
        },
        ACT_TOP_SELECT => match idx {
            ITEM_TOGGLE => {
                log::if_err(TAG, toggle_enabled());
                refresh_toggle_row()?;
            }
            ITEM_COUNT => show_count_slider()?,
            ITEM_BRIGHT => show_bright_slider()?,
            ITEM_COLOR => show_color_picker()?,
            ITEM_EFFECT => show_effect_menu()?,
            ITEM_SPEED => show_speed_slider()?,
            _ => {}
        },
        ACT_COUNT_SAVE => {
            if let Some(v) = ui::consume_input_int()? {
                let count = clamp_count(v.clamp(1, MAX_LEDS as i32) as u8);
                SETTINGS.borrow_mut().count = count;
                nvs::set_u32(NVS_COUNT, count as u32)?;
                // The next tick with the LEDs on creates the strip anew with
                // the new length.
                strip_off()?;
                toast_saved()?;
            }
        }
        ACT_BRIGHT_SAVE => {
            if let Some(v) = ui::consume_input_int()? {
                let brightness = v.clamp(0, 255) as u8;
                SETTINGS.borrow_mut().brightness = brightness;
                nvs::set_u32(NVS_BRIGHT, brightness as u32)?;
                toast_saved()?;
            }
        }
        ACT_COLOR_SAVE => {
            if let Some(packed) = ui::consume_input_int()? {
                let p = packed as u32;
                if SETTINGS.get().effect == Effect::Rider {
                    SETTINGS.borrow_mut().rider_rgb = p;
                    nvs::set_u32(NVS_RIDER_RGB, p)?;
                    return toast_saved();
                }
                let cfg = {
                    let mut cfg = SETTINGS.borrow_mut();
                    (cfg.r, cfg.g, cfg.b) = unpack_rgb(p);
                    cfg.effect = Effect::Static;
                    *cfg
                };
                update_caffeinate();
                nvs::set_u32(NVS_R, cfg.r as u32)?;
                nvs::set_u32(NVS_G, cfg.g as u32)?;
                nvs::set_u32(NVS_B, cfg.b as u32)?;
                nvs::set_u32(NVS_EFFECT, cfg.effect as u32)?;
                toast_saved()?;
            }
        }
        ACT_EFFECT_SELECT => {
            let effect = Effect::from_u8(idx as u8);
            SETTINGS.borrow_mut().effect = effect;
            update_caffeinate();
            nvs::set_u32(NVS_EFFECT, effect as u32)?;
            toast_saved()?;
        }
        ACT_SPEED_SAVE => {
            if let Some(v) = ui::consume_input_int()? {
                let speed = (v as u8).clamp(1, 100);
                SETTINGS.borrow_mut().speed = speed;
                nvs::set_u32(NVS_SPEED, speed as u32)?;
                toast_saved()?;
            }
        }
        _ => {}
    }
    Ok(())
}
