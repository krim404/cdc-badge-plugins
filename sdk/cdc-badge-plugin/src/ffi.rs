//! \file
//! \brief Raw FFI bindings: host functions imported from the WASM `cdc`
//!        module.
//!
//! Use the higher-level wrappers in the sibling modules instead of calling
//! these directly. build.rs generates the constants and function
//! declarations from `sdk/host_api.h` and checks the layout of every struct
//! mirror against it.

use core::ffi::c_char;

include!(concat!(env!("OUT_DIR"), "/host_api.rs"));

/// Mirrors `ui_item_t` in host_api.h.
#[repr(C)]
pub struct UiItem {
    pub label: *const c_char,
    pub icon: u8,
    pub icon_disabled: bool,
    pub item_id: u32,
}

/// Mirrors `host_anim_t` in host_api.h.
#[repr(C)]
pub struct HostAnim {
    pub elem_id: u32,
    pub from_x: i16,
    pub from_y: i16,
    pub to_x: i16,
    pub to_y: i16,
    pub duration_ms: u16,
    pub delay_ms: u16,
    pub repeat: u16,
    pub easing: u8,
    pub flags: u8,
    pub done_action_id: u32,
    pub start_after: u32,
}

/// Mirrors `struct host_tm` in host_api.h.
#[repr(C)]
pub struct HostTm {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub weekday: u8,
}

/// Mirrors `host_alarm_t` in host_api.h.
#[repr(C)]
pub struct HostAlarm {
    pub unix_time: i64,
    pub id: u32,
    pub hour: u8,
    pub minute: u8,
    pub day_mask: u8,
    pub enabled: u8,
    pub label: [u8; HOST_ALARM_LABEL_BYTES as usize],
}

/// Mirrors `wifi_scan_result_t` in host_api.h.
#[repr(C)]
pub struct WifiScanRaw {
    pub ssid: [u8; 33],
    pub bssid: [u8; 6],
    pub rssi: i8,
    pub channel: u8,
    pub auth_mode: u8,
}

/// Mirrors `ble_service_def_t` in host_api.h.
#[repr(C)]
pub struct ServiceDefRaw {
    pub uuid: [u8; 16],
    pub num_chars: u8,
    pub reserved: [u8; 3],
    pub service_handle: u32,
}

/// Mirrors `ble_scan_result_t` in host_api.h.
#[repr(C)]
pub struct ScanResultRaw {
    pub addr: [u8; 6],
    pub addr_type: u8,
    pub rssi: i8,
    pub name: [u8; 32],
}

/// Mirrors `host_ftm_result_t` in host_api.h.
#[repr(C)]
pub struct FtmResultRaw {
    pub status: u8,
    pub rssi: i8,
    pub frames: u8,
    pub reserved: u8,
    pub dist_cm: u32,
}

/// Mirrors `ble_rssi_sample_t` in host_api.h.
#[repr(C)]
pub struct RssiSampleRaw {
    pub rssi: i8,
    pub reserved: [u8; 3],
    pub age_ms: u32,
}

/// Mirrors `host_msg_sender_t` in host_api.h.
#[repr(C)]
pub struct MsgSenderRaw {
    pub name: [u8; HOST_MSG_SENDER_NAME_MAX as usize],
    pub addr: [u8; 6],
    pub addr_type: u8,
    pub known: u8,
}

/// Mirrors `host_key_t` in host_api.h.
#[repr(C)]
pub struct HostKeyRaw {
    pub source: u8,
    pub algo: u8,
    pub pub_len: u8,
    pub reserved: u8,
    pub pubkey: [u8; HOST_KEY_PUB_MAX as usize],
    pub application: [u8; HOST_KEY_APP_MAX as usize],
}

/// Mirrors `host_key_totp_t` in host_api.h.
#[repr(C)]
pub struct HostKeyTotpRaw {
    pub id: u32,
    pub period: u32,
    pub digits: u8,
    pub algorithm: u8,
    pub reserved: [u8; 2],
    pub name: [u8; HOST_KEY_TOTP_NAME_MAX as usize],
    pub issuer: [u8; HOST_KEY_TOTP_ISSUER_MAX as usize],
}

/// \brief C struct mirrors made of integers and integer arrays only, for
///        which all-zero bytes are a valid value.
///
/// # Safety
/// Implement only for such types.
pub(crate) unsafe trait Zeroable {}
unsafe impl Zeroable for HostAlarm {}
unsafe impl Zeroable for WifiScanRaw {}
unsafe impl Zeroable for ScanResultRaw {}
unsafe impl Zeroable for MsgSenderRaw {}
unsafe impl Zeroable for FtmResultRaw {}
unsafe impl Zeroable for RssiSampleRaw {}
unsafe impl Zeroable for HostKeyRaw {}
unsafe impl Zeroable for HostKeyTotpRaw {}
unsafe impl Zeroable for crate::ble::RemoteChar {}
