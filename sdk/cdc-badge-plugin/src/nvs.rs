//! \file
//! \brief Plugin-namespaced NVS (non-volatile storage) access.
//!
//! The host routes every call into the plugin's own namespace: `plg_<id>`
//! (cut to 15 characters), or the manifest's `capabilities.nvs_namespace`,
//! which must start with that prefix. Two installed plugins with the same
//! namespace do not start. Uninstalling the plugin wipes its namespace.
//!
//! Writes are limited per plugin: one value holds at most 64 KiB and the
//! namespace at most 160 KiB, counted in 32-byte NVS entries. An overwrite
//! needs room for the old and the new copy, so at the quota even `set_u32`
//! fails until a key is erased. A write past a limit returns
//! `Err(Error::NoMemory)` and stores nothing. See `docs/capabilities.md`.
//!
//! The read functions return `Ok(None)` only for a missing key. A failed
//! read, or a value larger than the given maximum (`Err(Error::NoMemory)`),
//! is an `Err`: never treat it as "no value yet" and overwrite the stored one.

use crate::{check, cstring, ffi, optional, Result};
use alloc::string::String;
use alloc::vec::Vec;

/// \brief Read a binary blob from NVS.
/// \param key     NVS key inside the plugin's namespace.
/// \param max_len Maximum number of bytes to read.
/// \return The stored bytes, `Ok(None)` if the key is missing,
///         `Err(Error::NoMemory)` if the blob is larger than `max_len`, `Err`
///         on other failures.
pub fn get_blob(key: &str, max_len: usize) -> Result<Option<Vec<u8>>> {
    let k = cstring(key)?;
    optional(crate::host_read(max_len, |buf, cap| unsafe {
        ffi::host_nvs_get_blob(k.as_ptr(), buf, cap)
    }))
}

/// \brief Write a binary blob to NVS.
/// \param key   NVS key inside the plugin's namespace.
/// \param value Payload bytes, at most 64 KiB.
/// \return `Ok(())` on success, `Err(Error::NoMemory)` past the storage
///         quota, `Err` on other failures.
pub fn set_blob(key: &str, value: &[u8]) -> Result<()> {
    let k = cstring(key)?;
    check(unsafe { ffi::host_nvs_set_blob(k.as_ptr(), crate::slice_ptr(value), value.len()) })
}

/// \brief Read a UTF-8 string from NVS.
/// \param key     NVS key inside the plugin's namespace.
/// \param max_len Maximum number of bytes to read (excl. NUL).
/// \return The stored string, `Ok(None)` if the key is missing,
///         `Err(Error::NoMemory)` if the string is longer than `max_len`,
///         `Err(Error::Generic)` if it is not UTF-8, `Err` on other failures.
pub fn get_str(key: &str, max_len: usize) -> Result<Option<String>> {
    let k = cstring(key)?;
    optional(crate::host_read_str(
        max_len.saturating_add(1),
        |buf, cap| unsafe { ffi::host_nvs_get_str(k.as_ptr(), buf, cap) },
    ))
}

/// \brief Write a UTF-8 string to NVS.
/// \param key   NVS key inside the plugin's namespace.
/// \param value String value (must not contain interior NULs).
/// \return `Ok(())` on success, `Err(Error::NoMemory)` past the storage
///         quota, `Err` on other failures.
pub fn set_str(key: &str, value: &str) -> Result<()> {
    let k = cstring(key)?;
    let v = cstring(value)?;
    check(unsafe { ffi::host_nvs_set_str(k.as_ptr(), v.as_ptr()) })
}

/// \brief Read a 32-bit unsigned integer from NVS.
/// \param key NVS key inside the plugin's namespace.
/// \return The stored value, `Ok(None)` if the key is missing, `Err` on
///         failure.
pub fn get_u32(key: &str) -> Result<Option<u32>> {
    let k = cstring(key)?;
    let mut out: u32 = 0;
    optional(check(unsafe { ffi::host_nvs_get_u32(k.as_ptr(), &mut out) }).map(|()| out))
}

/// \brief Write a 32-bit unsigned integer to NVS.
/// \param key   NVS key inside the plugin's namespace.
/// \param value Value to store.
/// \return `Ok(())` on success, `Err(Error::NoMemory)` past the storage
///         quota, `Err` on other failures.
pub fn set_u32(key: &str, value: u32) -> Result<()> {
    let k = cstring(key)?;
    check(unsafe { ffi::host_nvs_set_u32(k.as_ptr(), value) })
}

/// \brief Remove a key from NVS.
/// \param key NVS key inside the plugin's namespace.
/// \return `Ok(())` on success, `Err(Error::NotFound)` if the key is absent,
///         `Err` on other failures.
pub fn erase(key: &str) -> Result<()> {
    let k = cstring(key)?;
    check(unsafe { ffi::host_nvs_erase(k.as_ptr()) })
}

/// \brief Erase every key in the plugin's own NVS namespace.
///
/// Scoped to the calling plugin's own namespace by the host; it
/// cannot touch other plugins' data or firmware NVS. Destructive only to
/// this plugin's own stored values.
/// \return `Ok(())` on success, `Err` on failure.
pub fn erase_all() -> Result<()> {
    check(unsafe { ffi::host_nvs_erase_all() })
}

/// \brief Enumerate the keys stored in the plugin's namespace.
/// \param max_bytes Capacity for the newline-separated key list returned by
///        the host; keys beyond it are dropped.
/// \return The keys, or `Err` on failure.
pub fn list_keys(max_bytes: usize) -> Result<Vec<String>> {
    let mut buf = alloc::vec![0u8; max_bytes];
    let mut len = max_bytes;
    check(unsafe { ffi::host_nvs_list_keys(buf.as_mut_ptr().cast(), &mut len) })?;
    buf.truncate(len.min(max_bytes));
    Ok(crate::split_names(&buf))
}
