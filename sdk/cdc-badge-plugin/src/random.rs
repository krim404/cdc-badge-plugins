//! \file
//! \brief Random number generation.
//!
//! Both fill functions draw from the TRNG of the TROPIC01 secure element,
//! which costs a few milliseconds per call over its SPI bus.

use crate::{check, ffi, Result};

/// Bytes one `host_random_strict` call fills at most.
const STRICT_CHUNK: usize = u16::MAX as usize;

/// \brief Fill `buf` with random bytes for keys and nonces.
///
/// Uses the secure element's TRNG; only when that fails it falls back to the
/// ESP32 RNG, which can be a pseudo-random generator while no radio runs.
/// \param buf Destination buffer to fill.
/// \return `Ok(())` once `buf` is filled, `Err` when both sources fail.
pub fn fill(buf: &mut [u8]) -> Result<()> {
    if fill_strict(buf).is_ok() {
        return Ok(());
    }
    check(unsafe { ffi::host_random(buf.as_mut_ptr(), buf.len()) })
}

/// \brief Fill `buf` with bytes of the secure element's TRNG only.
/// \param buf Destination buffer to fill.
/// \return `Ok(())` on success, `Err(Error::NotSupported)` when the secure
///         element is not ready.
pub fn fill_strict(buf: &mut [u8]) -> Result<()> {
    for chunk in buf.chunks_mut(STRICT_CHUNK) {
        check(unsafe { ffi::host_random_strict(chunk.as_mut_ptr(), chunk.len()) })?;
    }
    Ok(())
}

/// \brief Draw a single random `u32` through [`fill`].
/// \return A random value, or `Err` if the RNG call failed.
pub fn u32() -> Result<u32> {
    let mut bytes = [0u8; 4];
    fill(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}
