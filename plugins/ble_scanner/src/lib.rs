//! \file
//! \brief BLE central scanner.
//!
//! Runs a 2 s scan every 60 s, driven by `plugin_on_tick`, accumulates every
//! discovered device and keeps a per-device sighting counter. The list keeps
//! the order of first sighting and is edited in place via the insert / update
//! / remove list primitives so the view updates live without a full re-push.
//! Leaving the scanner writes the devices to an export file (see `EXPORT.md`).

#![no_std]

extern crate alloc;

use alloc::{format, string::String, vec::Vec};
use cdc_badge_plugin::{
    ble, describe, fs, i18n, log, plugin_main, time,
    ui::{self, ListBuilder},
    PluginCell, Result,
};

plugin_main!();

const TAG: &str = "ble_scanner";

const SCAN_MS: u32 = 2000;
const POLL_INTERVAL_MS: u64 = 250;
const RESCAN_INTERVAL_MS: u64 = 60_000;
const MAX_RESULTS: usize = 32;
const MAX_DEVICES: usize = 64;
const STALE_AFTER: u8 = 2;
// Row capacity at the built-in 6px font: (296 - 8 scroll - 20 icon/pad - 2) / 6.
const LABEL_W: usize = 42;
/// Export files kept in the plugin folder; writing a new one deletes the
/// oldest beyond this count.
const EXPORTS_MAX: usize = 20;
/// Capacity for the folder listing: 128 files with names of 31 bytes.
const LIST_BYTES: usize = 4096;
/// Shown in place of a control character in a device name.
const CONTROL_MARK: char = '?';

// Calendar slots of an export name's minute of the year.
const DAYS_PER_MONTH_SLOT: u32 = 32;
const HOURS_PER_DAY: u32 = 24;
const MINUTES_PER_HOUR: u32 = 60;
const MONTHS_PER_YEAR: u32 = 12;
/// One more than the largest minute of the year an export name can give.
const YEAR_MINUTES: u32 =
    (MONTHS_PER_YEAR + 1) * DAYS_PER_MONTH_SLOT * HOURS_PER_DAY * MINUTES_PER_HOUR;

const ACT_SELECT: u32 = 1;

/// \brief One discovered peer and how often it has been seen.
#[derive(Clone)]
struct Device {
    addr: [u8; 6],
    addr_type: u8,
    rssi: i8,
    name: String,
    count: u32,
    missed: u8,
}

impl Device {
    fn is_stale(&self) -> bool {
        self.missed >= STALE_AFTER
    }
}

/// \brief One rendered list row, mirroring exactly what is on screen.
#[derive(Clone)]
struct Row {
    addr: [u8; 6],
    label: String,
    icon: u8,
    /// i18n key of what speech output says for `icon`.
    alt: &'static str,
}

/// \brief Scan loop and view flags.
#[derive(Copy, Clone)]
struct Scan {
    scanning: bool,
    last_poll_ms: u64,
    last_scan_ms: u64,
    active: bool,
    last_ble_enabled: bool,
    start: Option<time::LocalTime>,
}

/// Discovered devices in first-seen order.
static DEVICES: PluginCell<Vec<Device>> = PluginCell::new(Vec::new());
/// The rows on screen.
static ORDER: PluginCell<Vec<Row>> = PluginCell::new(Vec::new());
static SCAN: PluginCell<Scan> = PluginCell::new(Scan {
    scanning: false,
    last_poll_ms: 0,
    last_scan_ms: 0,
    active: false,
    last_ble_enabled: false,
    start: None,
});

// --- Formatting -----------------------------------------------------------

fn mac_short(addr: &[u8; 6]) -> String {
    format!("{:02X}{:02X}{:02X}", addr[3], addr[4], addr[5])
}

fn mac_full(addr: &[u8; 6]) -> String {
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        addr[0], addr[1], addr[2], addr[3], addr[4], addr[5]
    )
}

/// \brief Build a row label: name/MAC left, RSSI and `xN` flush right.
fn make_label(d: &Device) -> String {
    let raw = if d.name.is_empty() {
        mac_short(&d.addr)
    } else {
        d.name.clone()
    };
    let right = format!("{:>4} dBm  x{}", d.rssi, d.count);
    let name_w = LABEL_W.saturating_sub(right.chars().count() + 1);
    let name: String = raw.chars().take(name_w).collect();
    format!("{:<nw$} {}", name, right, nw = name_w)
}

/// \brief A device name with every control character replaced by
///        [`CONTROL_MARK`], so it stays on one row and one export line.
fn printable(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { CONTROL_MARK } else { c })
        .collect()
}

/// \brief Icon of the row of `d`, live or stale, and the i18n key of what
///        speech output says for it.
fn state_of(d: &Device) -> (u8, &'static str) {
    if d.is_stale() {
        (ui::UI_ICON_CIRCLE, "a11y_stale")
    } else {
        (ui::UI_ICON_INVERSE_CIRCLE, "a11y_live")
    }
}

/// \brief Tell speech output what the icon of `row`, edited in place at
///        `index`, shows.
fn say_state(index: usize, row: &Row) -> Result<()> {
    describe::item_alt(index as u16, i18n::tr_key(row.alt))
}

// --- Scan handling --------------------------------------------------------

/// \brief Fold one scan round into the device model and bump counters.
fn merge(results: &[ble::ScanResult]) {
    let mut devices = DEVICES.borrow_mut();
    for r in results {
        if let Some(d) = devices.iter_mut().find(|d| d.addr == r.addr) {
            d.count = d.count.saturating_add(1);
            d.rssi = r.rssi;
            d.addr_type = r.addr_type;
            if !r.name.is_empty() {
                d.name = printable(&r.name);
            }
            d.missed = 0;
        } else {
            if devices.len() >= MAX_DEVICES {
                evict_one(&mut devices);
                if devices.len() >= MAX_DEVICES {
                    continue;
                }
            }
            devices.push(Device {
                addr: r.addr,
                addr_type: r.addr_type,
                rssi: r.rssi,
                name: printable(&r.name),
                count: 1,
                missed: 0,
            });
        }
    }

    for d in devices.iter_mut() {
        if !results.iter().any(|r| r.addr == d.addr) {
            d.missed = d.missed.saturating_add(1);
        }
    }
}

/// \brief Drop the most-stale device to make room when the cap is hit.
fn evict_one(devices: &mut Vec<Device>) {
    let worst = devices
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.missed.cmp(&b.1.missed).then(b.1.rssi.cmp(&a.1.rssi)));
    if let Some((idx, dev)) = worst {
        if dev.missed > 0 {
            devices.remove(idx);
        }
    }
}

// --- Rendering ------------------------------------------------------------

/// \brief Target rows in stable first-seen order.
///
/// Devices keep the position they were first discovered at, so a live RSSI
/// change only updates a row in place instead of reshuffling the whole list
/// (which previously caused the list to churn every scan round).
fn build_desired() -> Vec<Row> {
    DEVICES
        .borrow()
        .iter()
        .map(|d| {
            let (icon, alt) = state_of(d);
            Row {
                addr: d.addr,
                label: make_label(d),
                icon,
                alt,
            }
        })
        .collect()
}

/// \brief Edit the on-screen list to match `desired` using insert/update/remove.
///
/// The rows on screen change only after the matching list edit succeeded, so
/// they keep mirroring the screen when an edit fails.
fn render() -> Result<()> {
    let desired = build_desired();
    let mut order = ORDER.take();
    let result = edit_rows(&mut order, desired);
    ORDER.set(order);
    result
}

/// \brief Bring the list from `order` to `desired`, keeping `order` in step
///        with every successful edit.
fn edit_rows(order: &mut Vec<Row>, desired: Vec<Row>) -> Result<()> {
    // First fill builds the whole list in one call; later rounds edit in place.
    if order.is_empty() {
        if desired.is_empty() {
            return Ok(());
        }
        let mut lb = ListBuilder::new(i18n::tr_meta("name")).on_select(ACT_SELECT);
        for d in &desired {
            lb = lb.item(&d.label, 0, d.icon).alt(i18n::tr_key(d.alt));
        }
        lb.replace()?;
        *order = desired;
        return Ok(());
    }

    // Remove rows whose device no longer exists (evicted by the cap).
    let mut i = order.len();
    while i > 0 {
        i -= 1;
        if !desired.iter().any(|d| d.addr == order[i].addr) {
            ui::remove_list_item(i as u16)?;
            order.remove(i);
        }
    }

    for (i, d) in desired.iter().enumerate() {
        match order.iter().position(|r| r.addr == d.addr) {
            None => {
                ui::insert_list_item(i as u16, &d.label, 0, d.icon)?;
                order.insert(i, d.clone());
                say_state(i, d)?;
            }
            Some(j) if j != i => {
                ui::remove_list_item(j as u16)?;
                order.remove(j);
                ui::insert_list_item(i as u16, &d.label, 0, d.icon)?;
                order.insert(i, d.clone());
                say_state(i, d)?;
            }
            Some(_) => {
                if order[i].label != d.label || order[i].icon != d.icon {
                    ui::update_list_item(i as u16, &d.label, 0, d.icon)?;
                    order[i] = d.clone();
                    say_state(i, d)?;
                }
            }
        }
    }
    Ok(())
}

fn placeholder_for(enabled: bool) -> &'static str {
    if enabled {
        i18n::tr_key("empty")
    } else {
        i18n::tr_key("disabled")
    }
}

fn push_list() -> Result<()> {
    ListBuilder::new(i18n::tr_meta("name"))
        .on_select(ACT_SELECT)
        .push()?;
    ORDER.borrow_mut().clear();
    let enabled = ble::is_enabled();
    SCAN.borrow_mut().last_ble_enabled = enabled;
    ui::set_list_empty(placeholder_for(enabled))
}

// --- Export ---------------------------------------------------------------

/// \brief Format a local time as "DD.MM HH:MM".
fn fmt_ts(t: &time::LocalTime) -> String {
    format!("{:02}.{:02} {:02}:{:02}", t.day, t.month, t.hour, t.minute)
}

/// \brief One export line: `MAC RSSIdBm xCOUNT NAME`.
fn export_line(d: &Device) -> String {
    format!(
        "{} {:>4}dBm x{} {}\n",
        mac_full(&d.addr),
        d.rssi,
        d.count,
        d.name
    )
}

/// \brief Minute of the year for a day, month (1 to 12), hour and minute.
fn year_minute(day: u32, month: u32, hour: u32, minute: u32) -> u32 {
    ((month * DAYS_PER_MONTH_SLOT + day) * HOURS_PER_DAY + hour) * MINUTES_PER_HOUR + minute
}

/// \brief Minute of the year an export name `DDMM-HHMM.txt` stands for;
///        `None` for any other file name.
fn export_minute(name: &str) -> Option<u32> {
    let (date, clock) = name.strip_suffix(".txt")?.split_once('-')?;
    let four_digits = |part: &str| part.len() == 4 && part.bytes().all(|c| c.is_ascii_digit());
    if !four_digits(date) || !four_digits(clock) {
        return None;
    }
    let two = |part: &str, at: usize| part[at..at + 2].parse::<u32>().ok();
    let (day, month) = (two(date, 0)?, two(date, 2)?);
    let (hour, minute) = (two(clock, 0)?, two(clock, 2)?);
    let valid = day < DAYS_PER_MONTH_SLOT
        && month <= MONTHS_PER_YEAR
        && hour < HOURS_PER_DAY
        && minute < MINUTES_PER_HOUR;
    valid.then(|| year_minute(day, month, hour, minute))
}

/// \brief The exports among `names` to delete so that, together with one
///        more written at minute `now` of the year, at most [`EXPORTS_MAX`]
///        remain. Oldest first; other files are never chosen.
///
/// Export names carry no year: an export's age counts back from `now`, so
/// the order holds for exports from the last twelve months.
fn exports_to_delete(names: Vec<String>, now: u32) -> Vec<String> {
    let mut exports: Vec<(u32, String)> = names
        .into_iter()
        .filter_map(|n| export_minute(&n).map(|m| ((now + YEAR_MINUTES - m) % YEAR_MINUTES, n)))
        .collect();
    exports.sort_unstable_by_key(|(age, _)| core::cmp::Reverse(*age));
    let excess = (exports.len() + 1).saturating_sub(EXPORTS_MAX);
    exports.into_iter().take(excess).map(|(_, n)| n).collect()
}

/// \brief Delete the oldest exports so that the next one makes at most
///        [`EXPORTS_MAX`].
fn prune_exports(now: &time::LocalTime) -> Result<()> {
    let now = year_minute(
        now.day.into(),
        now.month.into(),
        now.hour.into(),
        now.minute.into(),
    );
    for name in exports_to_delete(fs::list(LIST_BYTES)?, now) {
        fs::remove(&name)?;
    }
    Ok(())
}

/// \brief Write the collected devices to a timestamped text file in the
///        plugin's vFAT folder, headed by the scan start and end times so the
///        duration is visible. Called when the user leaves the scanner.
///        Deletes the oldest exports beyond [`EXPORTS_MAX`] first.
///        Without a clock there is no meaningful filename, so nothing is
///        written and the clock error is returned.
fn save_results() -> Result<()> {
    let end = time::local_time()?;
    if DEVICES.borrow().is_empty() {
        return Ok(());
    }
    log::if_err(TAG, prune_exports(&end));

    let fname = format!(
        "{:02}{:02}-{:02}{:02}.txt",
        end.day, end.month, end.hour, end.minute
    );

    let start = SCAN
        .get()
        .start
        .map(|t| fmt_ts(&t))
        .unwrap_or_else(|| String::from("?"));
    let mut out = String::new();
    out.push_str(&format!("Start: {}\n", start));
    out.push_str(&format!("End:   {}\n", fmt_ts(&end)));
    {
        let devices = DEVICES.borrow();
        out.push_str(&format!("Devices: {}\n\n", devices.len()));
        for d in devices.iter() {
            out.push_str(&export_line(d));
        }
    }

    fs::write_str(&fname, &out)?;
    ui::push_toast(
        format!("{} {}", i18n::tr_core("core.saved"), fname),
        ui::UI_ICON_SUCCESS,
        2500,
    )
}

// --- Lifecycle ------------------------------------------------------------

/// \brief Lifecycle hook fired once when the plugin is loaded.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    log::info(TAG, "ble_scanner initialised");
    0
}

/// \brief Lifecycle hook fired once when the plugin is unloaded.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    0
}

/// \brief Lifecycle hook fired every time the user opens the plugin.
///
/// Pushes a fresh empty list and arms continuous scanning.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    // No clock leaves the start unknown; the export then shows "?".
    let start = time::local_time().ok();
    {
        let mut scan = SCAN.borrow_mut();
        scan.active = true;
        scan.scanning = false;
        scan.start = start;
    }
    log::if_err(TAG, push_list().and_then(|()| render()));
    if ble::is_enabled() {
        log::if_err(
            TAG,
            ui::push_toast(i18n::tr_key("empty"), ui::UI_ICON_SENSOR, 2000),
        );
        if ble::scan_start(SCAN_MS).is_ok() {
            let mut scan = SCAN.borrow_mut();
            scan.scanning = true;
            scan.last_poll_ms = 0;
        }
    }
    0
}

/// \brief Lifecycle hook fired when the user leaves the plugin view.
///
/// Writes the export file and stops the live list updates.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    log::if_err(TAG, save_results());
    SCAN.borrow_mut().active = false;
    0
}

/// \brief Background tick driving the scan loop and live list updates.
/// \param uptime_ms Current uptime in milliseconds.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    let enabled = ble::is_enabled();
    let scan = SCAN.get();
    if scan.active && enabled != scan.last_ble_enabled {
        SCAN.borrow_mut().last_ble_enabled = enabled;
        log::if_err(TAG, ui::set_list_empty(placeholder_for(enabled)));
    }
    if !enabled {
        return 0;
    }

    if scan.scanning {
        if uptime_ms.saturating_sub(scan.last_poll_ms) < POLL_INTERVAL_MS {
            return 0;
        }
        SCAN.borrow_mut().last_poll_ms = uptime_ms;
        if !ble::scan_done() {
            return 0;
        }
        {
            let mut scan = SCAN.borrow_mut();
            scan.scanning = false;
            scan.last_scan_ms = uptime_ms;
        }
        if let Ok(results) = ble::scan_results(MAX_RESULTS) {
            merge(&results);
            if scan.active {
                log::if_err(TAG, render());
            }
        }
    } else if uptime_ms.saturating_sub(scan.last_scan_ms) >= RESCAN_INTERVAL_MS
        && ble::scan_start(SCAN_MS).is_ok()
    {
        let mut scan = SCAN.borrow_mut();
        scan.scanning = true;
        scan.last_poll_ms = uptime_ms;
    }
    0
}

/// \brief Action dispatch: open a detail screen for the picked device.
/// \param action_id  Identifier set when pushing the list.
/// \param idx        Picked row index.
/// \param _user_data Unused.
/// \return `0` on success.
#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, idx: u32, _user_data: u32) -> i32 {
    if action_id != ACT_SELECT {
        return 0;
    }
    let Some(addr) = ORDER.borrow().get(idx as usize).map(|row| row.addr) else {
        return 0;
    };
    let Some(d) = DEVICES.borrow().iter().find(|d| d.addr == addr).cloned() else {
        return 0;
    };

    let type_str = if d.addr_type == 0 {
        i18n::tr_key("type_pub")
    } else {
        i18n::tr_key("type_rnd")
    };
    let body = format!(
        "{}\n{} dBm  x{}  ({})",
        mac_full(&d.addr),
        d.rssi,
        d.count,
        type_str,
    );
    log::if_err(TAG, ui::push_toast(body, ui::UI_ICON_SENSOR, 3000));
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn a_device_name_cannot_add_an_export_line() {
        let d = Device {
            addr: [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF],
            addr_type: 0,
            rssi: -67,
            name: printable("x\nAA:BB:CC:DD:EE:FF  -40dBm x999 Chef\x1b"),
            count: 42,
            missed: 0,
        };
        assert_eq!(
            export_line(&d),
            "AA:BB:CC:DD:EE:FF  -67dBm x42 x?AA:BB:CC:DD:EE:FF  -40dBm x999 Chef?\n"
        );
    }

    #[test]
    fn the_oldest_exports_go_first_across_the_new_year() {
        // 21 exports: 25 Dec to 31 Dec at 12:00, then 1 Jan to 14 Jan at 08:30.
        let mut names: Vec<String> = (25..=31).map(|d| format!("{d:02}12-1200.txt")).collect();
        names.extend((1..=14).map(|d| format!("{d:02}01-0830.txt")));
        names.push("notes.txt".to_string());
        names.push("99xx-1200.txt".to_string());
        let now = year_minute(15, 1, 9, 0);
        assert_eq!(
            exports_to_delete(names, now),
            ["2512-1200.txt", "2612-1200.txt"]
        );
    }

    #[test]
    fn only_export_names_have_a_minute() {
        assert_eq!(
            export_minute("0305-2213.txt"),
            Some(year_minute(3, 5, 22, 13))
        );
        for other in [
            "notes.txt",
            "0305-2213.TXT",
            "3213-2213.txt",
            "0305-2460.txt",
            "0305_2213.txt",
        ] {
            assert_eq!(export_minute(other), None, "{other}");
        }
    }
}
