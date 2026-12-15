//! \file
//! \brief WiFi request and release helpers.
//!
//! Usually not called directly because plugins put `wifi_connected` in
//! their manifest prerequisites and the host brings the connection up
//! before `plugin_on_enter`. Use these only when a plugin needs to drop
//! and re-acquire WiFi mid-session.

use crate::{check, ffi, Result};
use alloc::string::String;
use alloc::vec::Vec;

/// SSID buffer: 32 characters and the NUL.
const SSID_BYTES: usize = 33;
/// Dotted-decimal IPv4 buffer: 15 characters and the NUL.
const IPV4_BYTES: usize = 16;

/// \brief One access point from a completed scan.
#[derive(Debug, Clone)]
pub struct ScanResult {
    pub ssid: String,
    pub bssid: [u8; 6],
    pub rssi: i8,
    pub channel: u8,
    pub auth_mode: u8,
}

/// \brief Take a hold on the shared WiFi radio and wait for the join.
/// \param timeout_ms Longest wait for the join in milliseconds; 0 selects the
///                   badge's configured connect timeout.
/// \return `Ok(())` once connected; `Err(Error::Timeout)` when the join did
///         not finish in time, in which case no hold is taken.
pub fn request(timeout_ms: u32) -> Result<()> {
    check(unsafe { ffi::host_wifi_request(timeout_ms) })
}

/// \brief Release one hold taken with [`request`]. Unloading the plugin
///        releases the holds it still has.
/// \return `Err(Error::NotFound)` when the plugin holds none.
pub fn release() -> Result<()> {
    check(unsafe { ffi::host_wifi_release() })
}

/// \brief A WiFi hold that is released when the guard is dropped.
#[must_use = "dropping the guard releases the hold"]
pub struct Hold(());

impl Hold {
    /// \brief [`request`] WiFi and keep the hold until the guard is dropped.
    pub fn request(timeout_ms: u32) -> Result<Self> {
        request(timeout_ms)?;
        Ok(Self(()))
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        crate::log::if_err("wifi", release());
    }
}

/// \brief Whether the badge currently has an active WiFi connection.
/// \return `true` if associated with an access point.
pub fn is_connected() -> bool {
    unsafe { ffi::host_wifi_is_connected() }
}

/// \brief Read the SSID of the currently joined network.
/// \return The SSID (empty when not connected), or `Err` on failure.
pub fn ssid() -> Result<String> {
    crate::host_read_str(SSID_BYTES, |p, n| unsafe { ffi::host_wifi_ssid(p, n) })
}

/// \brief Read the current IPv4 address as dotted decimal.
/// \return The address string, or `Err` without an address.
pub fn ip() -> Result<String> {
    crate::host_read_str(IPV4_BYTES, |p, n| unsafe { ffi::host_wifi_ip(p, n) })
}

/// \brief Current access-point signal strength.
/// \return RSSI in dBm.
pub fn rssi() -> i8 {
    unsafe { ffi::host_wifi_rssi() }
}

/// \brief Read the station MAC address.
/// \return The 6-byte MAC, or `Err` on failure.
pub fn mac() -> Result<[u8; 6]> {
    let mut out = [0u8; 6];
    check(unsafe { ffi::host_wifi_mac(out.as_mut_ptr()) })?;
    Ok(out)
}

/// \brief Start an asynchronous WiFi scan.
/// \return `Ok(())` on success, `Err` on failure.
pub fn start_scan() -> Result<()> {
    check(unsafe { ffi::host_wifi_start_scan() })
}

/// \brief Whether the scan started by [`start_scan`] has finished.
pub fn scan_done() -> bool {
    unsafe { ffi::host_wifi_scan_done() }
}

/// \brief Read the results of the last completed scan.
/// \param max Maximum number of access points to return.
/// \return The discovered access points, or `Err` on failure.
pub fn scan_results(max: usize) -> Result<Vec<ScanResult>> {
    let mut raw: Vec<ffi::WifiScanRaw> = crate::zeroed_vec(max);
    let mut count = max;
    check(unsafe { ffi::host_wifi_scan_results(raw.as_mut_ptr(), &mut count) })?;
    raw.truncate(count.min(max));
    let out = raw
        .iter()
        .map(|r| {
            let end = r.ssid.iter().position(|&b| b == 0).unwrap_or(r.ssid.len());
            ScanResult {
                ssid: String::from_utf8_lossy(&r.ssid[..end]).into_owned(),
                bssid: r.bssid,
                rssi: r.rssi,
                channel: r.channel,
                auth_mode: r.auth_mode,
            }
        })
        .collect();
    Ok(out)
}

/// \brief A hold on the WiFi radio without a network join; released when
///        the guard is dropped.
#[must_use = "dropping the guard releases the hold"]
pub struct RadioHold(());

impl RadioHold {
    /// \brief Switch the radio on in station mode, if it is off, and keep it
    ///        on until the guard is dropped. A connection that is up stays.
    pub fn request() -> Result<Self> {
        check(unsafe { ffi::host_wifi_request_radio() })?;
        Ok(Self(()))
    }
}

impl Drop for RadioHold {
    fn drop(&mut self) {
        crate::log::if_err("wifi", release());
    }
}

/// \brief Start an asynchronous scan of one channel (1..14), or of all
///        channels for 0. Read the results with [`scan_results`].
pub fn start_scan_channel(channel: u8) -> Result<()> {
    check(unsafe { ffi::host_wifi_start_scan_channel(channel) })
}

/// \brief State of the last FTM session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtmStatus {
    /// No session started.
    Idle,
    /// The session runs.
    Pending,
    /// The responder answered with valid measurements.
    Ok,
    /// No response, rejected or no valid measurement.
    Failed,
}

/// \brief Outcome of the last FTM session.
#[derive(Debug, Clone, Copy)]
pub struct FtmResult {
    pub status: FtmStatus,
    /// Mean RSSI of the measurement frames in dBm.
    pub rssi: i8,
    /// Measurement frames received.
    pub frames: u8,
    /// Estimated one-way distance in cm; body shadowing and multipath make
    /// it read long, never short.
    pub dist_cm: u32,
}

/// \brief Start one FTM session against a responder; returns at once.
///        Needs the radio on ([`RadioHold`]); poll [`ftm_result`].
/// \param frames Measurement frames: 0 (default), 16, 24, 32 or 64.
pub fn ftm_start(bssid: &[u8; 6], channel: u8, frames: u8) -> Result<()> {
    check(unsafe { ffi::host_wifi_ftm_start(bssid.as_ptr(), channel, frames) })
}

/// \brief Read the outcome of the last FTM session.
pub fn ftm_result() -> Result<FtmResult> {
    let mut raw = ffi::FtmResultRaw { status: 0, rssi: 0, frames: 0, reserved: 0, dist_cm: 0 };
    check(unsafe { ffi::host_wifi_ftm_result(&mut raw) })?;
    let status = match core::ffi::c_int::from(raw.status) {
        ffi::HOST_FTM_IDLE => FtmStatus::Idle,
        ffi::HOST_FTM_PENDING => FtmStatus::Pending,
        ffi::HOST_FTM_OK => FtmStatus::Ok,
        _ => FtmStatus::Failed,
    };
    Ok(FtmResult { status, rssi: raw.rssi, frames: raw.frames, dist_cm: raw.dist_cm })
}

/// \brief The FTM responder soft-AP of this plugin; stopped when dropped.
#[must_use = "dropping the guard stops the responder"]
pub struct FtmResponder {
    /// BSSID of the soft-AP, new for every start.
    pub bssid: [u8; 6],
    /// Primary channel of the soft-AP.
    pub channel: u8,
}

impl FtmResponder {
    /// \brief Start a soft-AP with the visible `ssid` (1..32 bytes) that
    ///        answers FTM requests. Needs the radio on ([`RadioHold`]).
    /// \return `Err(Error::Busy)` if a responder already runs.
    pub fn start(ssid: &str) -> Result<Self> {
        let ssid = crate::cstring(ssid)?;
        let mut bssid = [0u8; 6];
        let mut channel = 0u8;
        check(unsafe {
            ffi::host_wifi_ftm_responder_start(ssid.as_ptr(), bssid.as_mut_ptr(), &mut channel)
        })?;
        Ok(Self { bssid, channel })
    }
}

impl Drop for FtmResponder {
    fn drop(&mut self) {
        crate::log::if_err("wifi", check(unsafe { ffi::host_wifi_ftm_responder_stop() }));
    }
}
