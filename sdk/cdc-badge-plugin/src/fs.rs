//! \file
//! \brief Sandboxed vFAT file storage for plugins.
//!
//! Each plugin gets a private folder `/vfat/data/<plugin id>/` on the badge's
//! vFAT partition. The host confines every path to that folder, so a plugin
//! can only ever touch its own files. Requires the `vfat` capability in the
//! manifest. `name` is a bare filename ([A-Za-z0-9._-], no path separators,
//! no leading dot).
//!
//! Writes are limited per plugin: one file holds at most 128 KiB and the
//! folder at most 512 KiB, counted in 4 KiB clusters with at least one per
//! file (at most 128 files). Files a user copies into the folder over USB
//! mass storage count too. A write past a limit returns `Err(Error::NoMemory)`
//! and writes nothing. See `docs/capabilities.md`.
//!
//! [`view`], [`view_image`] and [`view_markdown`] open a screen and work only
//! for the foreground plugin of an unlocked badge; any other caller gets
//! `Err(Error::Busy)`. The view closes on [`crate::ui::pop`], when the plugin
//! stops and when the badge locks.

use crate::{check, cstring, ffi, optional, Error, Result};
use alloc::string::String;
use alloc::vec::Vec;

/// \brief Create or overwrite a file with raw bytes.
/// \param name File name inside the plugin's folder.
/// \param data Payload bytes, at most 128 KiB.
/// \return `Ok(())` on success, `Err(Error::NoMemory)` past the storage
///         quota, `Err` on other failures.
pub fn write(name: &str, data: &[u8]) -> Result<()> {
    let n = cstring(name)?;
    check(unsafe { ffi::host_fs_write(n.as_ptr(), crate::slice_ptr(data), data.len()) })
}

/// \brief Create or overwrite a file with UTF-8 text. Same limits as `write`.
pub fn write_str(name: &str, text: &str) -> Result<()> {
    write(name, text.as_bytes())
}

/// \brief Read the first `max_len` bytes of a file.
/// \param name    File name inside the plugin's folder.
/// \param max_len Maximum number of bytes to read; a longer file is cut.
/// \return The bytes, `Ok(None)` if the file is missing, `Err` on failure.
pub fn read(name: &str, max_len: usize) -> Result<Option<Vec<u8>>> {
    let n = cstring(name)?;
    optional(crate::host_read(max_len, |buf, cap| unsafe {
        ffi::host_fs_read(n.as_ptr(), buf, cap)
    }))
}

/// \brief Read the first `max_len` bytes of a file as a UTF-8 string.
/// \return The text, `Ok(None)` if the file is missing,
///         `Err(Error::Generic)` if it is not UTF-8, `Err` on failure.
pub fn read_str(name: &str, max_len: usize) -> Result<Option<String>> {
    read(name, max_len)?
        .map(|bytes| String::from_utf8(bytes).map_err(|_| Error::Generic))
        .transpose()
}

/// \brief Delete a file.
/// \return `Ok(())` on success, `Err(Error::NotFound)` if missing, `Err` on
///         other failures.
pub fn remove(name: &str) -> Result<()> {
    let n = cstring(name)?;
    check(unsafe { ffi::host_fs_remove(n.as_ptr()) })
}

/// \brief Get the size of a file in bytes.
/// \return The size, `Ok(None)` if the file does not exist, `Err` on
///         failure.
pub fn size(name: &str) -> Result<Option<usize>> {
    let n = cstring(name)?;
    let rc = unsafe { ffi::host_fs_size(n.as_ptr()) };
    if rc < 0 {
        optional(Err(Error::from_code(rc)))
    } else {
        Ok(Some(rc as usize))
    }
}

/// \brief List the plugin's own files.
/// \param max_bytes Capacity for the '\n'-separated name list from the host;
///        names beyond it are dropped.
/// \return The file names (none while the folder does not exist yet), or
///         `Err` on failure.
pub fn list(max_bytes: usize) -> Result<Vec<String>> {
    let list = optional(crate::host_read(max_bytes, |buf, cap| unsafe {
        ffi::host_fs_list(buf.cast(), cap)
    }))?;
    Ok(list.map(|l| crate::split_names(&l)).unwrap_or_default())
}

/// \brief Open one of the plugin's files in the on-screen text viewer
///        (the same scrollable view the file explorer uses). Handy for a
///        bundled readme / help page.
/// \return `Ok(())` on success, `Err(Error::Busy)` unless the caller is the
///         foreground plugin of an unlocked badge, `Err` on other failures.
pub fn view(name: &str) -> Result<()> {
    let n = cstring(name)?;
    check(unsafe { ffi::host_fs_view(n.as_ptr()) })
}

/// \brief Open one of the plugin's PNG or JPEG files in the image viewer,
///        dithered and scaled to fit. Reads at most
///        [`crate::ui::VIEW_IMAGE_MAX_BYTES`]; a larger file does not decode
///        and the viewer shows an error.
/// \return `Ok(())` once the view is shown, `Err(Error::NotFound)` if the
///         file is missing, `Err(Error::InvalidArg)` for a name that is not a
///         bare file name, `Err(Error::Busy)` as for [`view`], `Err` on other
///         failures.
pub fn view_image(name: &str) -> Result<()> {
    let n = cstring(name)?;
    check(unsafe { ffi::host_fs_view_image(n.as_ptr()) })
}

/// \brief Render one of the plugin's Markdown files in the scrollable
///        Markdown viewer. Shows at most the first
///        [`crate::ui::VIEW_MARKDOWN_MAX_BYTES`] of the file. Links follow the
///        same rule as in [`crate::ui::view_markdown`]: a URL link is
///        selectable only with the `http` capability, an image link only with
///        a bare file name of this folder; every other link shows as plain
///        text.
/// \return `Ok(())` once the view is shown, `Err(Error::NotFound)` if the
///         file is missing, `Err(Error::InvalidArg)` for a name that is not a
///         bare file name, `Err(Error::Busy)` as for [`view`], `Err` on other
///         failures.
pub fn view_markdown(name: &str) -> Result<()> {
    let n = cstring(name)?;
    check(unsafe { ffi::host_fs_view_markdown(n.as_ptr()) })
}
