//! \file
//! \brief Software crypto primitives and binary-to-text codecs.
//!
//! Hashing, AES-256-GCM AEAD and base32/base64/hex codecs backed by the
//! firmware's mbedTLS. Random bytes live in the [`crate::random`] module;
//! asymmetric key operations live in [`crate::secure_element`].

use crate::{check, cstring, ffi, Error, Result};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::{c_char, c_int};

/// \brief SHA-256 digest of `data`.
/// \return The 32-byte hash, or `Err` on failure.
pub fn sha256(data: &[u8]) -> Result<[u8; 32]> {
    let mut out = [0u8; 32];
    check(unsafe { ffi::host_sha256(crate::slice_ptr(data), data.len(), out.as_mut_ptr()) })?;
    Ok(out)
}

/// \brief HMAC-SHA-256 of `data` under `key`.
/// \return The 32-byte MAC, or `Err` on failure.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<[u8; 32]> {
    let mut out = [0u8; 32];
    check(unsafe {
        ffi::host_hmac_sha256(
            crate::slice_ptr(key),
            key.len(),
            crate::slice_ptr(data),
            data.len(),
            out.as_mut_ptr(),
        )
    })?;
    Ok(out)
}

/// \brief Ciphertext plus authentication tag from an AES-256-GCM seal.
pub struct GcmSealed {
    pub ciphertext: Vec<u8>,
    pub tag: [u8; 16],
}

/// \brief AES-256-GCM encrypt.
/// \param key       32-byte key.
/// \param iv        12-byte nonce.
/// \param aad       Additional authenticated data (may be empty).
/// \param plaintext Data to encrypt.
/// \return The ciphertext and 16-byte tag, or `Err` on bad key/iv length or
///         failure.
pub fn aes_gcm_encrypt(key: &[u8], iv: &[u8], aad: &[u8], plaintext: &[u8]) -> Result<GcmSealed> {
    if key.len() != 32 || iv.len() != 12 {
        return Err(Error::InvalidArg);
    }
    let mut ct = vec![0u8; plaintext.len()];
    let mut tag = [0u8; 16];
    let rc = unsafe {
        ffi::host_aes_gcm_encrypt(
            key.as_ptr(),
            iv.as_ptr(),
            crate::slice_ptr(aad),
            aad.len(),
            crate::slice_ptr(plaintext),
            plaintext.len(),
            ct.as_mut_ptr(),
            tag.as_mut_ptr(),
        )
    };
    check(rc)?;
    Ok(GcmSealed {
        ciphertext: ct,
        tag,
    })
}

/// \brief AES-256-GCM decrypt and verify.
/// \param key        32-byte key.
/// \param iv         12-byte nonce.
/// \param aad        Additional authenticated data (may be empty).
/// \param ciphertext Data to decrypt.
/// \param tag        16-byte tag to verify.
/// \return The plaintext, or `Err` when the tag fails to verify or on bad
///         key/iv/tag length.
pub fn aes_gcm_decrypt(
    key: &[u8],
    iv: &[u8],
    aad: &[u8],
    ciphertext: &[u8],
    tag: &[u8],
) -> Result<Vec<u8>> {
    if key.len() != 32 || iv.len() != 12 || tag.len() != 16 {
        return Err(Error::InvalidArg);
    }
    let mut pt = vec![0u8; ciphertext.len()];
    let rc = unsafe {
        ffi::host_aes_gcm_decrypt(
            key.as_ptr(),
            iv.as_ptr(),
            crate::slice_ptr(aad),
            aad.len(),
            crate::slice_ptr(ciphertext),
            ciphertext.len(),
            tag.as_ptr(),
            pt.as_mut_ptr(),
        )
    };
    check(rc)?;
    Ok(pt)
}

fn encode_with(
    data: &[u8],
    out_size: usize,
    f: unsafe extern "C" fn(*const u8, usize, *mut c_char, usize) -> c_int,
) -> Result<String> {
    crate::host_read_str(out_size, |buf, cap| unsafe {
        f(crate::slice_ptr(data), data.len(), buf, cap)
    })
}

fn decode_with(
    text: &str,
    out_size: usize,
    f: unsafe extern "C" fn(*const c_char, usize, *mut u8, usize) -> c_int,
) -> Result<Vec<u8>> {
    let c = cstring(text)?;
    crate::host_read(out_size, |buf, cap| unsafe {
        f(c.as_ptr(), text.len(), buf, cap)
    })
}

/// \brief Base32-encode `data` (RFC 4648 alphabet, no padding).
pub fn base32_encode(data: &[u8]) -> Result<String> {
    encode_with(
        data,
        data.len().div_ceil(5) * 8 + 1,
        ffi::host_base32_encode,
    )
}

/// \brief Base32-decode `text` into raw bytes.
pub fn base32_decode(text: &str) -> Result<Vec<u8>> {
    decode_with(text, text.len(), ffi::host_base32_decode)
}

/// \brief Base64-encode `data` (standard alphabet, no `=` padding).
pub fn base64_encode(data: &[u8]) -> Result<String> {
    encode_with(
        data,
        data.len().div_ceil(3) * 4 + 1,
        ffi::host_base64_encode,
    )
}

/// \brief Base64-decode `text` into raw bytes.
pub fn base64_decode(text: &str) -> Result<Vec<u8>> {
    decode_with(text, text.len(), ffi::host_base64_decode)
}

/// \brief Hex-encode `data` in upper case.
pub fn hex_encode(data: &[u8]) -> Result<String> {
    encode_with(data, data.len() * 2 + 1, ffi::host_hex_encode)
}

/// \brief Hex-decode `text` (case-insensitive) into raw bytes.
pub fn hex_decode(text: &str) -> Result<Vec<u8>> {
    decode_with(text, text.len() / 2, ffi::host_hex_decode)
}
