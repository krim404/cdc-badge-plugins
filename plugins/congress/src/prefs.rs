//! \file
//! \brief Persisted user data in NVS and rmem: blob reads that keep load errors apart from missing keys, settings with defaults.

use alloc::vec::Vec;
use cdc_badge_plugin::{Error, Result};

/// \brief A stored value exists but cannot be read; it must not be overwritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadError;

/// \brief A stored blob: missing means empty, any read failure (a blob larger than asked for included) is an error.
pub fn blob_or_default(read: Result<Option<Vec<u8>>>) -> core::result::Result<Vec<u8>, LoadError> {
    read.map(Option::unwrap_or_default).map_err(|_| LoadError)
}

/// \brief Result of deleting a key: a missing key is not an error.
pub fn absent_ok(r: Result<()>) -> Result<()> {
    match r {
        Err(Error::NotFound) => Ok(()),
        other => other,
    }
}

#[cfg(target_arch = "wasm32")]
mod host {
    use super::{absent_ok, blob_or_default, LoadError};
    use crate::consts::SETTING_MAX_BYTES;
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;
    use cdc_badge_plugin::{log, nvs, rmem, Result};

    const TAG: &str = "congress";

    /// \brief NVS blob `key` of at most `max` bytes; a larger blob is a load error.
    pub fn read_blob(key: &str, max: usize) -> core::result::Result<Vec<u8>, LoadError> {
        blob_or_default(nvs::get_blob(key, max))
    }

    /// \brief Value of an optional read; a failed read is logged and yields `None`. Only for values the caller
    /// never writes back on the strength of this read.
    pub fn or_log<T>(what: &str, r: Result<Option<T>>) -> Option<T> {
        r.unwrap_or_else(|e| {
            log::warn(TAG, &format!("{what}: {e:?}"));
            None
        })
    }

    /// \brief NVS integer `key`; `None` when missing or unreadable.
    pub fn get_u32(key: &str) -> Option<u32> {
        or_log(key, nvs::get_u32(key))
    }

    /// \brief NVS string `key` of at most `SETTING_MAX_BYTES`; `None` when missing or unreadable.
    pub fn get_str(key: &str) -> Option<String> {
        or_log(key, nvs::get_str(key, SETTING_MAX_BYTES))
    }

    /// \brief NVS string setting, `default` when unset, empty or unreadable.
    pub fn setting(key: &str, default: &str) -> String {
        get_str(key)
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| String::from(default))
    }

    /// \brief Delete NVS `key`; a missing key is not an error.
    pub fn erase(key: &str) -> Result<()> {
        absent_ok(nvs::erase(key))
    }

    /// \brief Text of rmem slot `name`; `None` when empty, unreadable or not UTF-8.
    pub fn rmem_text(name: &str) -> Option<String> {
        let bytes = rmem::read(name, usize::from(rmem::slot_size())).ok()?;
        String::from_utf8(bytes).ok().filter(|u| !u.is_empty())
    }
}

#[cfg(target_arch = "wasm32")]
pub use host::{erase, get_str, get_u32, or_log, read_blob, rmem_text, setting};

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn blob_mapping() {
        assert_eq!(blob_or_default(Ok(Some(vec![1, 2]))), Ok(vec![1, 2]));
        assert_eq!(blob_or_default(Ok(None)), Ok(Vec::new()));
        assert_eq!(blob_or_default(Err(Error::NoMemory)), Err(LoadError));
        assert_eq!(blob_or_default(Err(Error::Generic)), Err(LoadError));
    }

    #[test]
    fn missing_key_erases_fine() {
        assert_eq!(absent_ok(Err(Error::NotFound)), Ok(()));
        assert_eq!(absent_ok(Ok(())), Ok(()));
        assert_eq!(absent_ok(Err(Error::Generic)), Err(Error::Generic));
    }
}
