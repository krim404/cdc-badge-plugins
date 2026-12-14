//! \file
//! \brief In-memory stand-ins for the `host_nvs_*`, `host_rmem_*`,
//!        `host_random*`, `host_sha256` and `host_aes_gcm_*` imports, for the
//!        native `store` tests only. `host_random_strict` reports no secure
//!        element, so `random::fill` uses `host_random`. The AES-GCM stand-in copies the plaintext
//!        and uses an all-zero tag: it keeps the sealed layout, not secrecy.

use crate::host_test_stubs::bytes;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::CStr;
use std::os::raw::{c_char, c_int};

const ERR_GENERIC: c_int = -1;
const ERR_NOT_FOUND: c_int = -4;
const ERR_NOT_SUPPORTED: c_int = -8;
/// Payload bytes one fake rmem slot holds.
const RMEM_SLOT_LEN: usize = 1024;

thread_local! {
    static NVS: RefCell<HashMap<String, Vec<u8>>> = RefCell::new(HashMap::new());
    static RMEM: RefCell<HashMap<String, Vec<u8>>> = RefCell::new(HashMap::new());
    /// xorshift32 state of `host_random`; advances across calls.
    static RANDOM: Cell<u32> = const { Cell::new(0x9e37_79b9) };
}

pub fn reset() {
    NVS.with(|n| n.borrow_mut().clear());
    RMEM.with(|r| r.borrow_mut().clear());
}

pub fn nvs_keys() -> Vec<String> {
    NVS.with(|n| n.borrow().keys().cloned().collect())
}

unsafe fn key(p: *const c_char) -> String {
    CStr::from_ptr(p).to_string_lossy().into_owned()
}

unsafe fn copy_out(src: &[u8], out: *mut u8, cap: usize) -> c_int {
    if src.len() > cap {
        return ERR_GENERIC;
    }
    core::ptr::copy_nonoverlapping(src.as_ptr(), out, src.len());
    src.len() as c_int
}

#[no_mangle]
extern "C" fn host_nvs_get_blob(k: *const c_char, buf: *mut u8, buf_size: usize) -> c_int {
    let k = unsafe { key(k) };
    NVS.with(|n| match n.borrow().get(&k) {
        Some(v) => unsafe { copy_out(v, buf, buf_size) },
        None => ERR_NOT_FOUND,
    })
}

#[no_mangle]
extern "C" fn host_nvs_set_blob(k: *const c_char, buf: *const u8, len: usize) -> c_int {
    let k = unsafe { key(k) };
    let v = unsafe { bytes(buf, len) }.to_vec();
    NVS.with(|n| n.borrow_mut().insert(k, v));
    0
}

#[no_mangle]
extern "C" fn host_nvs_get_str(k: *const c_char, buf: *mut c_char, buf_size: usize) -> c_int {
    let k = unsafe { key(k) };
    NVS.with(|n| match n.borrow().get(&k) {
        Some(v) if v.len() < buf_size => unsafe {
            core::ptr::copy_nonoverlapping(v.as_ptr(), buf as *mut u8, v.len());
            *buf.add(v.len()) = 0;
            0
        },
        Some(_) => ERR_GENERIC,
        None => ERR_NOT_FOUND,
    })
}

#[no_mangle]
extern "C" fn host_nvs_set_str(k: *const c_char, value: *const c_char) -> c_int {
    let k = unsafe { key(k) };
    let v = unsafe { CStr::from_ptr(value) }.to_bytes().to_vec();
    NVS.with(|n| n.borrow_mut().insert(k, v));
    0
}

#[no_mangle]
extern "C" fn host_nvs_get_u32(k: *const c_char, out: *mut u32) -> c_int {
    let k = unsafe { key(k) };
    NVS.with(|n| match n.borrow().get(&k) {
        Some(v) if v.len() == 4 => {
            unsafe { *out = u32::from_le_bytes([v[0], v[1], v[2], v[3]]) };
            0
        }
        _ => ERR_NOT_FOUND,
    })
}

#[no_mangle]
extern "C" fn host_nvs_set_u32(k: *const c_char, value: u32) -> c_int {
    let k = unsafe { key(k) };
    NVS.with(|n| n.borrow_mut().insert(k, value.to_le_bytes().to_vec()));
    0
}

#[no_mangle]
extern "C" fn host_nvs_erase(k: *const c_char) -> c_int {
    let k = unsafe { key(k) };
    NVS.with(|n| n.borrow_mut().remove(&k));
    0
}

#[no_mangle]
extern "C" fn host_nvs_erase_all() -> c_int {
    NVS.with(|n| n.borrow_mut().clear());
    0
}

#[no_mangle]
extern "C" fn host_rmem_read_named(name: *const u8, buf: *mut u8, buf_size: i32) -> c_int {
    let k = unsafe { key(name as *const c_char) };
    RMEM.with(|r| match r.borrow().get(&k) {
        Some(v) => unsafe { copy_out(v, buf, buf_size as usize) },
        None => ERR_NOT_FOUND,
    })
}

#[no_mangle]
extern "C" fn host_rmem_write_named(name: *const u8, buf: *const u8, len: i32) -> c_int {
    if len as usize > RMEM_SLOT_LEN {
        return ERR_GENERIC;
    }
    let k = unsafe { key(name as *const c_char) };
    let v = unsafe { bytes(buf, len as usize) }.to_vec();
    RMEM.with(|r| r.borrow_mut().insert(k, v));
    0
}

#[no_mangle]
extern "C" fn host_rmem_slot_size() -> u16 {
    RMEM_SLOT_LEN as u16
}

#[no_mangle]
extern "C" fn host_rmem_erase_named(name: *const u8) -> c_int {
    let k = unsafe { key(name as *const c_char) };
    RMEM.with(|r| match r.borrow_mut().remove(&k) {
        Some(_) => 0,
        None => ERR_NOT_FOUND,
    })
}

#[no_mangle]
extern "C" fn host_random_strict(_buf: *mut u8, _len: usize) -> c_int {
    ERR_NOT_SUPPORTED
}

#[no_mangle]
extern "C" fn host_random(buf: *mut u8, len: usize) -> c_int {
    let out = unsafe { core::slice::from_raw_parts_mut(buf, len) };
    let mut x = RANDOM.get();
    for b in out.iter_mut() {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *b = x as u8;
    }
    RANDOM.set(x);
    0
}

#[no_mangle]
extern "C" fn host_sha256(data: *const u8, len: usize, out: *mut u8) -> c_int {
    use sha2::Digest;
    let data = unsafe { bytes(data, len) };
    let digest = sha2::Sha256::digest(data);
    unsafe { core::ptr::copy_nonoverlapping(digest.as_ptr(), out, digest.len()) };
    0
}

const GCM_TAG_LEN: usize = 16;

#[no_mangle]
extern "C" fn host_aes_gcm_encrypt(
    _key: *const u8,
    _iv: *const u8,
    _aad: *const u8,
    _aad_len: usize,
    pt: *const u8,
    pt_len: usize,
    ct: *mut u8,
    tag: *mut u8,
) -> c_int {
    let pt = unsafe { bytes(pt, pt_len) };
    unsafe {
        core::slice::from_raw_parts_mut(ct, pt.len()).copy_from_slice(pt);
        core::ptr::write_bytes(tag, 0, GCM_TAG_LEN);
    }
    0
}

#[no_mangle]
extern "C" fn host_aes_gcm_decrypt(
    _key: *const u8,
    _iv: *const u8,
    _aad: *const u8,
    _aad_len: usize,
    ct: *const u8,
    ct_len: usize,
    tag: *const u8,
    pt: *mut u8,
) -> c_int {
    let tag = unsafe { core::slice::from_raw_parts(tag, GCM_TAG_LEN) };
    if tag.iter().any(|&b| b != 0) {
        return ERR_GENERIC;
    }
    let ct = unsafe { bytes(ct, ct_len) };
    unsafe { core::slice::from_raw_parts_mut(pt, ct.len()) }.copy_from_slice(ct);
    0
}

#[no_mangle]
extern "C" fn host_log(_level: u8, _tag: *const c_char, _msg: *const c_char) {}
