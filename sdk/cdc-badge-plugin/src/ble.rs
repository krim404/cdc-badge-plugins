//! \file
//! \brief Bluetooth Low Energy peripheral (GATT server) and central operations.
//!
//! A plugin publishes one GATT service with characteristics as a peripheral, or
//! scans, connects and talks to a remote device as a central. All operations
//! require the `ble` manifest capability.
//!
//! The BLE stack delivers inbound events asynchronously: a write to one of the
//! plugin's characteristics, or a central read/notification/discovery result,
//! fires the `action_id` the plugin passed for that operation. The plugin's
//! `plugin_on_action` handler then pulls the payload with the matching
//! `consume_*` call. A published service UUID must be listed in the manifest's
//! `ble_service_uuids` and must not be a Bluetooth SIG 16-bit UUID or a system
//! service. Plugin characteristics are readable and writable only over an
//! encrypted, authenticated link. The central role belongs to the plugin that
//! called [`connect`] until it unloads; the central calls act only on the link
//! it opened.

use crate::{check, ffi, Error, Result};
use alloc::string::String;
use alloc::vec::Vec;

/// Device name buffer: 63 bytes and the NUL.
const DEVICE_NAME_BYTES: usize = 64;

/// \brief GATT characteristic property flags (mirror `BLE_PROP_*`).
pub const PROP_READ: u8 = ffi::BLE_PROP_READ as u8;
pub const PROP_WRITE_NO_RSP: u8 = ffi::BLE_PROP_WRITE_NO_RSP as u8;
pub const PROP_WRITE: u8 = ffi::BLE_PROP_WRITE as u8;
pub const PROP_NOTIFY: u8 = ffi::BLE_PROP_NOTIFY as u8;
pub const PROP_INDICATE: u8 = ffi::BLE_PROP_INDICATE as u8;

/// \brief One characteristic of a plugin GATT service (peripheral role).
#[repr(C)]
pub struct CharDef {
    pub uuid: [u8; 16],
    pub properties: u8,
    pub(crate) reserved: [u8; 3],
    pub write_action_id: u32,
    /// Assigned by the host on a successful [`register_service`].
    pub char_handle: u32,
}

impl CharDef {
    /// \brief Define a characteristic.
    /// \param uuid            128-bit UUID (little-endian byte order).
    /// \param properties      Bitmask of the `PROP_*` constants.
    /// \param write_action_id Action fired on each inbound write (0 = none).
    pub fn new(uuid: [u8; 16], properties: u8, write_action_id: u32) -> Self {
        Self {
            uuid,
            properties,
            reserved: [0; 3],
            write_action_id,
            char_handle: 0,
        }
    }
}

/// \brief A device discovered by a central scan.
#[derive(Debug, Clone)]
pub struct ScanResult {
    pub addr: [u8; 6],
    pub addr_type: u8,
    pub rssi: i8,
    pub name: String,
}

/// \brief A characteristic discovered on a connected peer (central role).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct RemoteChar {
    pub uuid: [u8; 16],
    pub value_handle: u16,
    pub properties: u8,
    pub(crate) reserved: u8,
}

/* ----------------------------------------------------------------- state -- */

/// \brief Whether the BLE stack is initialised and advertising/connectable.
pub fn is_enabled() -> bool {
    unsafe { ffi::host_ble_is_enabled() }
}

/// \brief Read the local BLE MAC address, least significant byte first like
///        scan result addresses.
/// \return The 6-byte address, or `Err` on failure.
pub fn mac() -> Result<[u8; 6]> {
    let mut out = [0u8; 6];
    check(unsafe { ffi::host_ble_mac(out.as_mut_ptr()) })?;
    Ok(out)
}

/// \brief Read the local BLE device name.
/// \return The name, or `Err` on failure.
pub fn device_name() -> Result<String> {
    crate::host_read_str(DEVICE_NAME_BYTES, |p, n| unsafe {
        ffi::host_ble_device_name(p, n)
    })
}

/// \brief Signal strength of the active BLE link.
/// \return RSSI in dBm, or `0` when idle.
pub fn rssi() -> i8 {
    unsafe { ffi::host_ble_rssi() }
}

/* ------------------------------------------------------ peripheral (GATT) -- */

/// \brief Register the plugin's GATT service and its characteristics.
///
/// On success each `chars[i].char_handle` is filled in. The service UUID must
/// not be a reserved system UUID and the plugin service slot must be free.
/// \param uuid  128-bit primary service UUID (little-endian byte order).
/// \param chars Characteristics to expose (1-6).
/// \return The service handle (for [`unregister_service`]), or `Err`.
pub fn register_service(uuid: [u8; 16], chars: &mut [CharDef]) -> Result<u32> {
    if chars.is_empty() || chars.len() > 6 {
        return Err(Error::InvalidArg);
    }
    let mut def = ffi::ServiceDefRaw {
        uuid,
        num_chars: chars.len() as u8,
        reserved: [0; 3],
        service_handle: 0,
    };
    check(unsafe {
        ffi::host_ble_register_service(&mut def, chars.as_mut_ptr(), chars.len() as u32)
    })?;
    Ok(def.service_handle)
}

/// \brief Tear down the plugin's registered GATT service.
pub fn unregister_service(service_handle: u32) -> Result<()> {
    check(unsafe { ffi::host_ble_unregister_service(service_handle) })
}

/// \brief Notify subscribers of a value on a registered characteristic.
pub fn notify(char_handle: u32, data: &[u8]) -> Result<()> {
    check(unsafe {
        ffi::host_ble_send_notification(char_handle, crate::slice_ptr(data), data.len())
    })
}

/// \brief Indicate (acknowledged notify) a value on a registered characteristic.
pub fn indicate(char_handle: u32, data: &[u8]) -> Result<()> {
    check(unsafe { ffi::host_ble_send_indication(char_handle, crate::slice_ptr(data), data.len()) })
}

/// \brief Pull the inbound write queued for `char_handle`.
///
/// Call from the characteristic's write action handler (the action fires with
/// `idx` = char handle, `user_data` = connection handle).
/// \return Number of bytes copied into `buf` (`0` when nothing is pending).
pub fn consume_write(char_handle: u32, buf: &mut [u8]) -> Result<usize> {
    let n = unsafe { ffi::host_ble_consume_write(char_handle, buf.as_mut_ptr(), buf.len()) };
    if n < 0 {
        Err(Error::from_code(n))
    } else {
        Ok(n as usize)
    }
}

/* ---------------------------------------------------------- central role -- */

/// \brief Start a central scan for `duration_ms` milliseconds.
pub fn scan_start(duration_ms: u32) -> Result<()> {
    check(unsafe { ffi::host_ble_scan_start(duration_ms) })
}

/// \brief Whether the scan started by [`scan_start`] has finished.
pub fn scan_done() -> bool {
    unsafe { ffi::host_ble_scan_done() }
}

/// \brief Read the results of the last central scan.
/// \param max Maximum number of devices to return.
pub fn scan_results(max: usize) -> Result<Vec<ScanResult>> {
    let mut raw: Vec<ffi::ScanResultRaw> = crate::zeroed_vec(max);
    let mut count = max;
    check(unsafe { ffi::host_ble_scan_results(raw.as_mut_ptr(), &mut count) })?;
    raw.truncate(count.min(max));
    Ok(raw
        .iter()
        .map(|d| {
            let end = d.name.iter().position(|&b| b == 0).unwrap_or(d.name.len());
            ScanResult {
                addr: d.addr,
                addr_type: d.addr_type,
                rssi: d.rssi,
                name: String::from_utf8_lossy(&d.name[..end]).into_owned(),
            }
        })
        .collect())
}

/// \brief Initiate a central connection and take the central role, which
///        stays with this plugin until it unloads. Completion arrives as a
///        `BLE_CONNECTED` event; read the handle with [`conn_handle`].
/// \param addr      Peer address (6 bytes).
/// \param addr_type 0 = public, 1 = random.
/// \return `Err(Error::Busy)` while another plugin holds the central role or
///         this plugin's link is still up.
pub fn connect(addr: [u8; 6], addr_type: u8) -> Result<()> {
    check(unsafe { ffi::host_ble_connect(addr.as_ptr(), addr_type) })
}

/// \brief Handle of the link this plugin opened with [`connect`], or `0`
///        while it is not up. Links of the firmware or other plugins are never
///        reported.
pub fn conn_handle() -> u32 {
    unsafe { ffi::host_ble_conn_handle() }
}

/// \brief Identity address and address type of the peer on `conn`, in the
///        byte order of [`ScanResult::addr`]. `Err(NotFound)` when `conn` is
///        not this plugin's open link.
pub fn conn_peer(conn: u32) -> Result<([u8; 6], u8)> {
    let mut addr = [0u8; 6];
    let mut addr_type = 0u8;
    check(unsafe { ffi::host_ble_conn_peer(conn, addr.as_mut_ptr(), &mut addr_type) })?;
    Ok((addr, addr_type))
}

/// \brief Disconnect this plugin's link; `Err(NotFound)` for any other
///        handle or when the link is already down.
pub fn disconnect(conn: u32) -> Result<()> {
    check(unsafe { ffi::host_ble_disconnect(conn) })
}

/// \brief Discover the characteristics of one service on a connected peer.
///        Completion fires `action_id`; read them with [`consume_discovery`].
pub fn discover(conn: u32, uuid: [u8; 16], action_id: u32) -> Result<()> {
    check(unsafe { ffi::host_ble_discover(conn, uuid.as_ptr(), action_id) })
}

/// \brief Pull discovered characteristics after a discovery action fires.
/// \param max Maximum number of characteristics to return.
pub fn consume_discovery(max: usize) -> Result<Vec<RemoteChar>> {
    let mut raw: Vec<RemoteChar> = crate::zeroed_vec(max);
    let mut count = max;
    check(unsafe { ffi::host_ble_consume_discovery(raw.as_mut_ptr(), &mut count) })?;
    raw.truncate(count.min(max));
    Ok(raw)
}

/// \brief Start reading a peer characteristic by value handle. Completion fires
///        `action_id`; read the value with [`consume_read`].
pub fn read_char(conn: u32, value_handle: u16, action_id: u32) -> Result<()> {
    check(unsafe { ffi::host_ble_read_char(conn, value_handle, action_id) })
}

/// \brief Pull the value delivered by the last read action.
/// \return Number of bytes copied into `buf`.
pub fn consume_read(buf: &mut [u8]) -> Result<usize> {
    let n = unsafe { ffi::host_ble_consume_read(buf.as_mut_ptr(), buf.len()) };
    if n < 0 {
        Err(Error::from_code(n))
    } else {
        Ok(n as usize)
    }
}

/// \brief Write a value to a peer characteristic by value handle.
pub fn write_char(conn: u32, value_handle: u16, data: &[u8], with_response: bool) -> Result<()> {
    check(unsafe {
        ffi::host_ble_write_char(
            conn,
            value_handle,
            crate::slice_ptr(data),
            data.len(),
            with_response as u8,
        )
    })
}

/// \brief Subscribe to notifications on a peer characteristic (by CCCD handle).
///        Each notification fires `action_id`; read it with
///        [`consume_notification`].
///
/// Low-level variant: the caller must already know the CCCD handle. Prefer
/// [`subscribe_char`], which resolves the CCCD via descriptor discovery
/// instead of the historical `value_handle + 1` guess.
pub fn subscribe(conn: u32, cccd_handle: u16, action_id: u32) -> Result<()> {
    check(unsafe { ffi::host_ble_subscribe(conn, cccd_handle, action_id) })
}

/// \brief Subscribe to notifications on a peer characteristic by VALUE handle.
///
/// The host discovers the characteristic's CCCD descriptor and writes it
/// (falling back to `value_handle + 1` when the peer exposes no 0x2902).
/// Call after [`discover`] on the same connection - the last discovered
/// service bounds the descriptor search. Each notification fires `action_id`;
/// read it with [`consume_notification`].
pub fn subscribe_char(conn: u32, value_handle: u16, action_id: u32) -> Result<()> {
    check(unsafe { ffi::host_ble_subscribe_char(conn, value_handle, action_id) })
}

/// \brief Usable ATT payload of the plugin's own link (negotiated MTU - 3).
/// \param conn Handle from [`conn_handle`].
/// \return Payload bytes per write/notification, or 0 when `conn` is not the
///         link this plugin opened with [`connect`].
pub fn get_mtu(conn: u32) -> u16 {
    unsafe { ffi::host_ble_get_mtu(conn) }
}

/// \brief Register an action fired on every completed central write.
///
/// Fires `plugin_on_action(action_id, attr_handle, status)` per completed
/// write (with-response completions and CCCD writes; status 0 = success).
/// Use it to pace chunked transfers. Pass 0 to unregister.
pub fn on_write_complete(action_id: u32) -> Result<()> {
    check(unsafe { ffi::host_ble_on_write_complete(action_id) })
}

/// \brief Pull the next queued inbound notification.
/// \return `Some((value_handle, bytes_copied))`, or `None` when the queue is
///         empty.
pub fn consume_notification(buf: &mut [u8]) -> Result<Option<(u16, usize)>> {
    let mut vh: u16 = 0;
    let n = unsafe { ffi::host_ble_consume_notification(&mut vh, buf.as_mut_ptr(), buf.len()) };
    if n >= 0 {
        Ok(Some((vh, n as usize)))
    } else if n == Error::NotFound.code() {
        Ok(None)
    } else {
        Err(Error::from_code(n))
    }
}

/// \brief Whether a device of the last [`scan_results`] is a badge: its
///        advertising carries the badge-to-badge transfer service (beacon).
/// \return `Err(Error::NotFound)` if `addr` is not in the last results.
pub fn scan_is_badge(addr: &[u8; 6]) -> Result<bool> {
    let rc = unsafe { ffi::host_ble_scan_is_badge(addr.as_ptr()) };
    if rc < 0 {
        check(rc)?;
    }
    Ok(rc == 1)
}

/// \brief One advertising packet of the tracked device.
#[derive(Debug, Clone, Copy)]
pub struct RssiSample {
    /// Signal strength in dBm.
    pub rssi: i8,
    /// Time since the packet arrived.
    pub age_ms: u32,
}

/// \brief RSSI tracking of one address; stopped when the guard is dropped.
///
/// Samples are taken during any scan ([`scan_start`] or background
/// searches), also when the scan result list is full.
#[must_use = "dropping the guard stops tracking"]
pub struct Track(());

impl Track {
    /// \brief Start recording every advertising packet from `addr`
    ///        (byte order of [`ScanResult::addr`]).
    /// \return `Err(Error::Busy)` if another plugin tracks.
    pub fn start(addr: &[u8; 6]) -> Result<Self> {
        check(unsafe { ffi::host_ble_track_start(addr.as_ptr()) })?;
        Ok(Self(()))
    }

    /// \brief Take the samples recorded since the last call, oldest first;
    ///        the badge keeps the newest 32.
    pub fn samples(&self, max: usize) -> Result<Vec<RssiSample>> {
        let mut raw: Vec<ffi::RssiSampleRaw> = crate::zeroed_vec(max);
        let mut count = max;
        check(unsafe { ffi::host_ble_track_samples(raw.as_mut_ptr(), &mut count) })?;
        raw.truncate(count.min(max));
        Ok(raw.iter().map(|s| RssiSample { rssi: s.rssi, age_ms: s.age_ms }).collect())
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        crate::log::if_err("ble", check(unsafe { ffi::host_ble_track_stop() }));
    }
}
