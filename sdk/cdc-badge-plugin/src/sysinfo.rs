//! \file
//! \brief Firmware identity and feature gating.

use crate::{ffi, Result};
use alloc::string::String;

/// Buffer for the version and profile strings, NUL included.
const INFO_BYTES: usize = 32;

/// \brief Whether the firmware was built with the given feature id enabled.
/// \param feature_id Firmware feature identifier.
pub fn feature_enabled(feature_id: u16) -> bool {
    unsafe { ffi::host_feature_enabled(feature_id) }
}

/// \brief Read the firmware semver string.
/// \return The version string, or `Err` on failure.
pub fn firmware_version() -> Result<String> {
    crate::host_read_str(INFO_BYTES, |p, n| unsafe {
        ffi::host_get_firmware_version(p, n)
    })
}

/// \brief Read the build profile byte as text: `0x` and two upper-case hex
///        digits.
/// \return The profile string, or `Err` on failure.
pub fn build_profile() -> Result<String> {
    crate::host_read_str(INFO_BYTES, |p, n| unsafe {
        ffi::host_get_build_profile(p, n)
    })
}

/// \brief Aggregate CPU load across all cores as 0..100 percent.
///
/// Sampled on demand and refreshed at most a few times per second, so calling
/// this every frame is cheap and returns a stable value between refreshes.
/// \return Current CPU load percentage (0..100).
pub fn cpu_load() -> u8 {
    unsafe { ffi::host_cpu_load() }
}
