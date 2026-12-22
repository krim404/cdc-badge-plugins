//! \file
//! \brief Safe Rust bindings for the CDC Badge OS WASM plugin host API.
//!
//! Mirrors `sdk/host_api.h`. Host functions live in the `cdc` WASM import
//! module. This crate provides:
//!   - Raw `extern "C"` declarations under `ffi`
//!   - Safe high-level wrappers in the top-level modules
//!   - The `plugin_main!` macro to wire up the lifecycle exports

#![no_std]

extern crate alloc;

use alloc::ffi::CString;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::ffi::{c_char, c_int};

/// \brief Major part of the host API level this SDK targets.
pub const HOST_API_LEVEL_MAJOR: u16 = ffi::HOST_API_LEVEL_MAJOR as u16;
/// \brief Minor part of the host API level this SDK targets.
pub const HOST_API_LEVEL_MINOR: u16 = ffi::HOST_API_LEVEL_MINOR as u16;
/// \brief Patch part of the host API level this SDK targets.
pub const HOST_API_LEVEL_PATCH: u16 = ffi::HOST_API_LEVEL_PATCH as u16;

/// \brief Unified error type for every fallible host API call.
///
/// Variants mirror the `HOST_ERR_*` codes in `sdk/host_api.h`. Any other code
/// the host returns maps to [`Error::Other`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Unspecified failure (`HOST_ERR_GENERIC`).
    Generic,
    /// An argument was invalid (`HOST_ERR_INVALID_ARG`).
    InvalidArg,
    /// The plugin lacks the required capability (`HOST_ERR_NO_CAPABILITY`).
    NoCapability,
    /// The requested item does not exist (`HOST_ERR_NOT_FOUND`).
    NotFound,
    /// The operation timed out (`HOST_ERR_TIMEOUT`).
    Timeout,
    /// Allocation failed (`HOST_ERR_NO_MEMORY`).
    NoMemory,
    /// The resource is busy (`HOST_ERR_BUSY`).
    Busy,
    /// The operation is not supported (`HOST_ERR_NOT_SUPPORTED`).
    NotSupported,
    /// The retained-memory pool is full (`HOST_ERR_RMEM_FULL`).
    RmemFull,
    /// Refused for a short time after an earlier failed attempt
    /// (`HOST_ERR_COOLDOWN`).
    Cooldown,
    /// A host return code outside the documented `HOST_ERR_*` set.
    Other(c_int),
}

impl Error {
    /// \brief Map a non-zero host return code to an [`Error`].
    /// \param code Raw host return code; `0`/`HOST_OK` maps to [`Error::Generic`].
    pub fn from_code(code: c_int) -> Self {
        match code {
            ffi::HOST_ERR_GENERIC => Error::Generic,
            ffi::HOST_ERR_INVALID_ARG => Error::InvalidArg,
            ffi::HOST_ERR_NO_CAPABILITY => Error::NoCapability,
            ffi::HOST_ERR_NOT_FOUND => Error::NotFound,
            ffi::HOST_ERR_TIMEOUT => Error::Timeout,
            ffi::HOST_ERR_NO_MEMORY => Error::NoMemory,
            ffi::HOST_ERR_BUSY => Error::Busy,
            ffi::HOST_ERR_NOT_SUPPORTED => Error::NotSupported,
            ffi::HOST_ERR_RMEM_FULL => Error::RmemFull,
            ffi::HOST_ERR_COOLDOWN => Error::Cooldown,
            ffi::HOST_OK => Error::Generic,
            other => Error::Other(other),
        }
    }

    /// \brief The raw host return code this error maps to.
    pub fn code(self) -> c_int {
        match self {
            Error::Generic => ffi::HOST_ERR_GENERIC,
            Error::InvalidArg => ffi::HOST_ERR_INVALID_ARG,
            Error::NoCapability => ffi::HOST_ERR_NO_CAPABILITY,
            Error::NotFound => ffi::HOST_ERR_NOT_FOUND,
            Error::Timeout => ffi::HOST_ERR_TIMEOUT,
            Error::NoMemory => ffi::HOST_ERR_NO_MEMORY,
            Error::Busy => ffi::HOST_ERR_BUSY,
            Error::NotSupported => ffi::HOST_ERR_NOT_SUPPORTED,
            Error::RmemFull => ffi::HOST_ERR_RMEM_FULL,
            Error::Cooldown => ffi::HOST_ERR_COOLDOWN,
            Error::Other(c) => c,
        }
    }
}

/// \brief Result alias used throughout the SDK: `Ok` on `HOST_OK`, otherwise
///        an [`Error`].
pub type Result<T> = core::result::Result<T, Error>;

/// \brief Map a raw host return code to `Result<()>`.
///
/// `HOST_OK` (0) becomes `Ok(())`; any other value becomes
/// `Err(Error::from_code(code))`.
pub fn check(code: c_int) -> Result<()> {
    if code == ffi::HOST_OK {
        Ok(())
    } else {
        Err(Error::from_code(code))
    }
}

/// \brief FFI-safe pointer for an input slice passed with a separate length.
///
/// An empty slice's `as_ptr()` is a dangling non-null placeholder pointer;
/// hand the host null instead (it must not read anything at length 0).
pub(crate) fn slice_ptr<T>(s: &[T]) -> *const T {
    if s.is_empty() {
        core::ptr::null()
    } else {
        s.as_ptr()
    }
}

/// \brief A length for a host parameter declared `uint32_t`.
/// \return `Err(Error::InvalidArg)` above `u32::MAX`.
pub(crate) fn len_u32(len: usize) -> Result<u32> {
    u32::try_from(len).map_err(|_| Error::InvalidArg)
}

/// \brief Mutable plugin state in a `static`.
///
/// A plugin instance runs on one thread, and the host calls into it only when
/// none of its calls is running: view hooks, events and timers arrive after
/// the running call returned. The one exception is
/// [`feature::report_result`] for a job the plugin gave itself, which runs
/// the status action at once. A borrow therefore lives within one call; a
/// second `borrow_mut` while one is alive panics and traps the plugin.
///
/// ```ignore
/// static COUNT: PluginCell<u32> = PluginCell::new(0);
/// static NAMES: PluginCell<Vec<String>> = PluginCell::new(Vec::new());
///
/// COUNT.set(COUNT.get() + 1);
/// NAMES.borrow_mut().push(name);
/// ```
pub struct PluginCell<T>(RefCell<T>);

// SAFETY: a plugin instance runs on a single thread.
unsafe impl<T> Sync for PluginCell<T> {}

impl<T> PluginCell<T> {
    /// \brief A cell holding `value`, usable in a `static`.
    pub const fn new(value: T) -> Self {
        Self(RefCell::new(value))
    }

    /// \brief Replace the value.
    pub fn set(&self, value: T) {
        *self.0.borrow_mut() = value;
    }
}

impl<T: Copy> PluginCell<T> {
    /// \brief A copy of the value.
    pub fn get(&self) -> T {
        *self.0.borrow()
    }
}

impl<T> core::ops::Deref for PluginCell<T> {
    type Target = RefCell<T>;

    fn deref(&self) -> &RefCell<T> {
        &self.0
    }
}

/// \brief NUL-terminated copy of `text` for the host.
/// \return `Err(Error::InvalidArg)` when `text` holds a NUL byte.
pub(crate) fn cstring<T: AsRef<[u8]>>(text: T) -> Result<CString> {
    CString::new(text.as_ref()).map_err(|_| Error::InvalidArg)
}

/// \brief Map `Err(Error::NotFound)` to `Ok(None)`.
pub(crate) fn optional<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::NotFound) => Ok(None),
        Err(e) => Err(e),
    }
}

/// \brief Let the host fill a zeroed buffer of `cap` bytes.
/// \param f Receives the buffer and `cap`; returns the byte count the host
///          wrote or a negative `HOST_ERR_*` code.
/// \return The buffer cut to the reported count, never longer than `cap`.
pub(crate) fn host_read(cap: usize, f: impl FnOnce(*mut u8, usize) -> c_int) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; cap];
    let rc = f(buf.as_mut_ptr(), cap);
    if rc < 0 {
        return Err(Error::from_code(rc));
    }
    buf.truncate((rc as usize).min(cap));
    Ok(buf)
}

/// \brief Let the host write a NUL-terminated string into a zeroed buffer of
///        `cap` bytes.
/// \param f Receives the buffer and `cap`; returns a negative `HOST_ERR_*`
///          code on failure.
/// \return The bytes before the first NUL.
pub(crate) fn host_read_cstr(
    cap: usize,
    f: impl FnOnce(*mut c_char, usize) -> c_int,
) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; cap];
    let rc = f(buf.as_mut_ptr().cast(), cap);
    if rc < 0 {
        return Err(Error::from_code(rc));
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(cap);
    buf.truncate(end);
    Ok(buf)
}

/// \brief [`host_read_cstr`] for UTF-8 text.
/// \return The text, `Err(Error::Generic)` when it is not UTF-8.
pub(crate) fn host_read_str(
    cap: usize,
    f: impl FnOnce(*mut c_char, usize) -> c_int,
) -> Result<String> {
    String::from_utf8(host_read_cstr(cap, f)?).map_err(|_| Error::Generic)
}

/// \brief Names from a host list in which each name ends with `\n`.
///
/// A name that did not fit leaves a zero-filled hole before the next one;
/// names that are not UTF-8 are skipped.
pub(crate) fn split_names(list: &[u8]) -> Vec<String> {
    list.split(|&b| b == b'\n')
        .map(|s| s.iter().position(|&b| b != 0).map_or(&s[..0], |i| &s[i..]))
        .filter(|s| !s.is_empty())
        .filter_map(|s| core::str::from_utf8(s).ok().map(String::from))
        .collect()
}

/// \brief `n` all-zero C struct mirrors for the host to fill.
pub(crate) fn zeroed_vec<T: ffi::Zeroable>(n: usize) -> Vec<T> {
    // SAFETY: Zeroable types consist of integers and integer arrays only, for
    // which all-zero bytes are a valid value.
    (0..n).map(|_| unsafe { core::mem::zeroed() }).collect()
}

pub mod alarm;
pub mod anim;
pub mod ble;
pub mod canvas;
pub mod cmd;
pub mod crypto;
pub mod describe;
pub mod display;
pub mod event;
pub mod feature;
pub mod ffi;
pub mod fs;
pub mod gpio;
pub mod http;
pub mod i18n;
pub mod i2c;
pub mod image;
pub mod key_access;
pub mod keypad;
pub mod lifecycle;
pub mod lockscreen;
pub mod log;
pub mod msg;
pub mod net;
pub mod nvs;
pub mod pixel_strip;
pub mod power;
pub mod qr;
pub mod random;
pub mod rmem;
pub mod sao;
pub mod secure_element;
pub mod socket;
pub mod spi;
pub mod sprite;
pub mod surface;
pub mod sysinfo;
pub mod time;
pub mod uart;
pub mod ui;
pub mod usb;
pub mod vcard;
pub mod wifi;

#[cfg(test)]
mod tests;

#[cfg(all(feature = "allocator", target_arch = "wasm32"))]
#[global_allocator]
static GLOBAL: dlmalloc::GlobalDlmalloc = dlmalloc::GlobalDlmalloc;

/// \brief Emit the `plugin_required_api_major` / `_minor` / `_patch`
///        exports the host reads at load time.
///
/// Every plugin must invoke this exactly once, in the module that defines its
/// lifecycle exports. The build then fails unless that module defines the four
/// required exports `plugin_init`, `plugin_deinit`, `plugin_on_enter` and
/// `plugin_on_exit` as `extern "C" fn() -> i32`, the type the host checks at
/// load (`sdk/plugin_lifecycle.h`).
#[macro_export]
macro_rules! plugin_main {
    () => {
        const _: [extern "C" fn() -> i32; 4] =
            [plugin_init, plugin_deinit, plugin_on_enter, plugin_on_exit];
        #[no_mangle]
        pub extern "C" fn plugin_required_api_major() -> u16 {
            $crate::HOST_API_LEVEL_MAJOR
        }
        #[no_mangle]
        pub extern "C" fn plugin_required_api_minor() -> u16 {
            $crate::HOST_API_LEVEL_MINOR
        }
        #[no_mangle]
        pub extern "C" fn plugin_required_api_patch() -> u16 {
            $crate::HOST_API_LEVEL_PATCH
        }
    };
}

/// Fixed panic-message buffer: the handler must not allocate (an OOM panic
/// would recurse) and keeps a NUL byte for the host.
#[cfg(all(feature = "panic_handler", target_arch = "wasm32"))]
const PANIC_MSG_CAP: usize = 256;

#[cfg(all(feature = "panic_handler", target_arch = "wasm32"))]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    use core::fmt::Write;

    struct Buf {
        data: [u8; PANIC_MSG_CAP],
        len: usize,
    }
    impl Write for Buf {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let room = PANIC_MSG_CAP - 1 - self.len;
            let n = s.len().min(room);
            self.data[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
            self.len += n;
            Ok(())
        }
    }

    let mut buf = Buf {
        data: [0u8; PANIC_MSG_CAP],
        len: 0,
    };
    let _ = write!(buf, "{}", info);
    unsafe {
        ffi::host_log(
            ffi::LOG_LEVEL_ERROR,
            c"PANIC".as_ptr(),
            buf.data.as_ptr() as *const core::ffi::c_char,
        );
        core::arch::wasm32::unreachable()
    }
}
