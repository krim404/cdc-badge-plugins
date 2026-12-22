//! Host tests of the wrapper contracts, against stubs of the host functions.
//!
//! Each stub reads its behaviour from thread-local state, so tests running in
//! parallel threads do not interfere.

extern crate std;

use crate::{canvas, describe, ffi, http, i18n, key_access, msg, nvs, random, ui, Error};
use core::cell::{Cell, RefCell};
use core::ffi::{c_char, c_int, CStr};
use std::string::String;
use std::vec::Vec;

std::thread_local! {
    /// `host_nvs_get_blob`: bytes it writes and the code it returns.
    static BLOB: RefCell<(Vec<u8>, c_int)> = const { RefCell::new((Vec::new(), 0)) };
    /// `host_ui_push_t9_input` / `host_ui_push_list` calls.
    static UI_CALLS: Cell<u32> = const { Cell::new(0) };
    /// Labels and item ids of the last `host_ui_push_list`.
    static LIST_ITEMS: RefCell<Vec<(String, u32)>> = const { RefCell::new(Vec::new()) };
    /// `initial` text `host_ui_push_t9_input` received; `None` for a null pointer.
    static T9_INITIAL: RefCell<Option<String>> = const { RefCell::new(None) };
    /// `host_random_strict` result and the largest length it was asked for.
    static STRICT_RC: Cell<c_int> = const { Cell::new(0) };
    static STRICT_MAX_LEN: Cell<usize> = const { Cell::new(0) };
    /// Bytes `host_random` and `host_random_strict` fill with.
    static FILL_BYTE: Cell<u8> = const { Cell::new(0) };
    /// `host_i18n_tr_key` calls.
    static I18N_CALLS: Cell<u32> = const { Cell::new(0) };
    /// Response body `host_http_read_chunk` hands out, consumed from the front.
    static HTTP_BODY: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// `host_http_set_header` calls.
    static HEADER_CALLS: Cell<u32> = const { Cell::new(0) };
    /// Arguments of the last `host_frames_set` (len, width, height, count)
    /// and the number of calls.
    static FRAMES_SET: Cell<(u32, u32, u32, u32)> = const { Cell::new((0, 0, 0, 0)) };
    static FRAMES_SET_CALLS: Cell<u32> = const { Cell::new(0) };
    /// Arguments of the last `host_frames_play`.
    static FRAMES_PLAY: Cell<(u32, u32, bool, u32, i32, i32, u32)> =
        const { Cell::new((0, 0, false, 0, 0, 0, 0)) };
    /// What `host_frames_state` returns.
    static FRAMES_STATE: Cell<c_int> = const { Cell::new(0) };
}

const STRICT_BYTE: u8 = 0x5A;
const WEAK_BYTE: u8 = 0xA5;
const LONG_TEXT_LEN: usize = 300;

std::thread_local! {
    /// `host_msg_sender`: the sender it writes; `None` reports HOST_ERR_NOT_FOUND.
    static SENDER: RefCell<Option<msg::Sender>> = const { RefCell::new(None) };
}

#[no_mangle]
extern "C" fn host_msg_sender(out: *mut ffi::MsgSenderRaw) -> c_int {
    SENDER.with_borrow(|sender| {
        let Some(s) = sender else {
            return ffi::HOST_ERR_NOT_FOUND;
        };
        let out = unsafe { &mut *out };
        let n = s.name.len().min(out.name.len() - 1);
        out.name[..n].copy_from_slice(&s.name.as_bytes()[..n]);
        out.name[n] = 0;
        out.addr = s.addr;
        out.addr_type = s.addr_type;
        out.known = u8::from(s.known);
        0
    })
}

#[no_mangle]
extern "C" fn host_nvs_get_blob(_key: *const c_char, buf: *mut u8, buf_size: usize) -> c_int {
    BLOB.with_borrow(|(bytes, rc)| {
        let n = bytes.len().min(buf_size);
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, n) };
        *rc
    })
}

#[no_mangle]
extern "C" fn host_ui_push_t9_input(
    _title: *const c_char,
    initial: *const c_char,
    _max_len: u16,
    _action_id: u32,
) -> c_int {
    UI_CALLS.set(UI_CALLS.get() + 1);
    let text = (!initial.is_null()).then(|| c_text(initial));
    T9_INITIAL.set(text);
    ffi::HOST_OK
}

#[no_mangle]
extern "C" fn host_ui_push_list(
    _title: *const c_char,
    items: *const ffi::UiItem,
    count: u16,
    _select_action_id: u32,
    _menu_action_id: u32,
) -> c_int {
    UI_CALLS.set(UI_CALLS.get() + 1);
    let items = unsafe { core::slice::from_raw_parts(items, usize::from(count)) };
    let seen = items.iter().map(|i| (c_text(i.label), i.item_id)).collect();
    LIST_ITEMS.set(seen);
    ffi::HOST_OK
}

/// \brief The text of a C string from the SDK, lossy.
fn c_text(text: *const c_char) -> String {
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

#[no_mangle]
extern "C" fn host_random(buf: *mut u8, len: usize) -> c_int {
    unsafe { core::ptr::write_bytes(buf, WEAK_BYTE, len) };
    ffi::HOST_OK
}

#[no_mangle]
extern "C" fn host_random_strict(buf: *mut u8, len: usize) -> c_int {
    STRICT_MAX_LEN.set(STRICT_MAX_LEN.get().max(len));
    if len > usize::from(u16::MAX) {
        return ffi::HOST_ERR_INVALID_ARG;
    }
    let rc = STRICT_RC.get();
    if rc == ffi::HOST_OK {
        unsafe { core::ptr::write_bytes(buf, FILL_BYTE.get(), len) };
    }
    rc
}

/// Knows `known` (a short text) and `long` (a text longer than the first
/// lookup buffer); returns `""` for anything else, as the host does.
#[no_mangle]
extern "C" fn host_i18n_tr_key(key: *const c_char, out: *mut c_char, out_cap: u32) -> c_int {
    I18N_CALLS.set(I18N_CALLS.get() + 1);
    let text = match unsafe { CStr::from_ptr(key) }.to_bytes() {
        b"test_known" => String::from("Hallo"),
        b"test_long" => "x".repeat(LONG_TEXT_LEN),
        _ => String::new(),
    };
    let n = text.len().min(out_cap as usize - 1);
    unsafe {
        core::ptr::copy_nonoverlapping(text.as_ptr(), out.cast(), n);
        *out.add(n) = 0;
    }
    n as c_int
}

/// Knows no meta field.
#[no_mangle]
extern "C" fn host_i18n_tr_meta(_field: *const c_char, out: *mut c_char, _out_cap: u32) -> c_int {
    unsafe { *out = 0 };
    0
}

/// Knows no core key.
#[no_mangle]
extern "C" fn host_i18n_tr_core(_key: *const c_char, out: *mut c_char, _out_cap: u32) -> c_int {
    unsafe { *out = 0 };
    0
}

const HTTP_HANDLE: c_int = 1;

#[no_mangle]
extern "C" fn host_http_open(_method: u8, _url: *const c_char, _timeout_ms: u32) -> c_int {
    HTTP_HANDLE
}

#[no_mangle]
extern "C" fn host_http_content_length(_handle: c_int) -> usize {
    0
}

#[no_mangle]
extern "C" fn host_http_read_chunk(_handle: c_int, buf: *mut u8, buf_size: usize) -> c_int {
    HTTP_BODY.with_borrow_mut(|body| {
        let n = body.len().min(buf_size);
        unsafe { core::ptr::copy_nonoverlapping(body.as_ptr(), buf, n) };
        body.drain(..n);
        n as c_int
    })
}

#[no_mangle]
extern "C" fn host_http_close(_handle: c_int) -> c_int {
    ffi::HOST_OK
}

#[no_mangle]
extern "C" fn host_http_set_header(
    _handle: c_int,
    _key: *const c_char,
    _value: *const c_char,
) -> c_int {
    HEADER_CALLS.set(HEADER_CALLS.get() + 1);
    ffi::HOST_OK
}

#[no_mangle]
extern "C" fn host_frames_set(
    _bitmaps: *const u8,
    len: u32,
    width: u32,
    height: u32,
    count: u32,
) -> c_int {
    FRAMES_SET_CALLS.set(FRAMES_SET_CALLS.get() + 1);
    FRAMES_SET.set((len, width, height, count));
    ffi::HOST_OK
}

#[no_mangle]
extern "C" fn host_frames_play(
    first: u32,
    length: u32,
    backward: bool,
    frame_ms: u32,
    x: i32,
    y: i32,
    final_refresh: u32,
) -> c_int {
    FRAMES_PLAY.set((first, length, backward, frame_ms, x, y, final_refresh));
    ffi::HOST_OK
}

#[no_mangle]
extern "C" fn host_frames_state() -> c_int {
    FRAMES_STATE.get()
}

/// The body of a GET whose response is `body`, read with `max`.
fn http_text(body: &[u8], max: usize) -> crate::Result<String> {
    HTTP_BODY.set(body.to_vec());
    http::Request::open(http::GET, "http://t/", 0)?.read_to_string_max(max)
}

fn set_blob(bytes: &[u8], rc: c_int) {
    BLOB.set((bytes.to_vec(), rc));
}

#[test]
fn nvs_missing_key_is_none_and_read_errors_stay_errors() {
    set_blob(&[], ffi::HOST_ERR_NOT_FOUND);
    assert_eq!(nvs::get_blob("k", 16), Ok(None));
    set_blob(&[], ffi::HOST_ERR_NO_MEMORY);
    assert_eq!(nvs::get_blob("k", 16), Err(Error::NoMemory));
    set_blob(&[], ffi::HOST_ERR_GENERIC);
    assert_eq!(nvs::get_blob("k", 16), Err(Error::Generic));
}

#[test]
fn read_never_returns_bytes_the_host_did_not_write() {
    // The host writes 4 bytes but reports far more than the buffer holds.
    set_blob(&[1, 2, 3, 4], 1000);
    let got = nvs::get_blob("k", 8).unwrap().unwrap();
    assert_eq!(got, [1, 2, 3, 4, 0, 0, 0, 0]);
}

#[test]
fn absent_initial_text_reaches_the_host_as_empty_string() {
    ui::push_t9_input("t", None, 8, 1).unwrap();
    assert_eq!(T9_INITIAL.take().as_deref(), Some(""));
    ui::push_t9_input("t", Some("abc"), 8, 1).unwrap();
    assert_eq!(T9_INITIAL.take().as_deref(), Some("abc"));
}

#[test]
fn text_with_nul_is_rejected_before_the_host_call() {
    UI_CALLS.set(0);
    assert_eq!(
        ui::push_t9_input("a\0b", None, 8, 1),
        Err(Error::InvalidArg)
    );
    let list = ui::ListBuilder::new("t\0u").item("ok", 0, 0);
    assert_eq!(list.push(), Err(Error::InvalidArg));
    assert_eq!(UI_CALLS.get(), 0);
}

#[test]
fn list_label_with_nul_is_cut_and_keeps_its_row() {
    ui::ListBuilder::new("t")
        .item("a", 0, 0)
        .item("x\0y", 7, 0)
        .item("b", 2, 0)
        .push()
        .unwrap();
    let expected = std::vec![
        (String::from("a"), 0),
        (String::from("x"), 7),
        (String::from("b"), 2)
    ];
    assert_eq!(LIST_ITEMS.take(), expected);
}

#[test]
fn list_alts_follow_the_shown_list() {
    ITEM_ALTS.with_borrow_mut(Vec::clear);
    ui::ListBuilder::new("t")
        .alt("ignored")
        .item("a", 0, 0)
        .item("b", 1, 0)
        .alt("unread")
        .item("c", 2, 0)
        .alt("")
        .push()
        .unwrap();
    ITEM_ALTS.with_borrow(|a| {
        assert_eq!(a, &[(1, String::from("unread")), (2, String::new())]);
    });
    ITEM_ALTS.with_borrow_mut(Vec::clear);
    let refused = ui::ListBuilder::new("t\0").item("a", 0, 0).alt("x");
    assert_eq!(refused.push(), Err(Error::InvalidArg));
    ITEM_ALTS.with_borrow(|a| assert!(a.is_empty()));
}

#[test]
fn random_fill_prefers_the_secure_element_in_chunks() {
    STRICT_RC.set(ffi::HOST_OK);
    STRICT_MAX_LEN.set(0);
    FILL_BYTE.set(STRICT_BYTE);
    let mut buf = std::vec![0u8; 70_000];
    random::fill(&mut buf).unwrap();
    assert!(buf.iter().all(|&b| b == STRICT_BYTE));
    assert_eq!(STRICT_MAX_LEN.get(), usize::from(u16::MAX));
}

#[test]
fn random_fill_falls_back_when_the_secure_element_fails() {
    STRICT_RC.set(ffi::HOST_ERR_NOT_SUPPORTED);
    let mut buf = [0u8; 32];
    random::fill(&mut buf).unwrap();
    assert!(buf.iter().all(|&b| b == WEAK_BYTE));
    assert_eq!(random::fill_strict(&mut buf), Err(Error::NotSupported));
}

#[test]
fn i18n_caches_known_keys_only_and_keeps_long_texts_whole() {
    I18N_CALLS.set(0);
    assert_eq!(i18n::tr_key("test_known"), "Hallo");
    assert_eq!(i18n::tr_key("test_known"), "Hallo");
    assert_eq!(I18N_CALLS.get(), 1);

    I18N_CALLS.set(0);
    assert_eq!(i18n::tr_key("test_unknown"), "");
    assert_eq!(i18n::tr_key("test_unknown"), "");
    assert_eq!(I18N_CALLS.get(), 2);

    assert_eq!(i18n::tr_key("test_long").len(), LONG_TEXT_LEN);
}

#[test]
fn capped_http_body_ends_at_the_last_whole_character() {
    // "aä" is 61 C3 A4: a cap of 2 bytes falls inside the "ä".
    assert_eq!(http_text("aäb".as_bytes(), 2).as_deref(), Ok("a"));
    assert_eq!(http_text("aäb".as_bytes(), 3).as_deref(), Ok("aä"));
    assert_eq!(http_text("aäb".as_bytes(), 64).as_deref(), Ok("aäb"));
    // A byte that is not UTF-8 stays an error, also right before the cap.
    assert_eq!(http_text(&[b'a', 0xFF, b'b'], 64), Err(Error::Generic));
    assert_eq!(http_text(&[b'a', 0xFF], 2), Err(Error::Generic));
}

#[test]
fn error_codes_round_trip() {
    let all = [
        Error::Generic,
        Error::InvalidArg,
        Error::NoCapability,
        Error::NotFound,
        Error::Timeout,
        Error::NoMemory,
        Error::Busy,
        Error::NotSupported,
        Error::RmemFull,
        Error::Cooldown,
        Error::Other(-1000),
    ];
    for e in all {
        assert_eq!(Error::from_code(e.code()), e);
    }
    assert_eq!(Error::from_code(ffi::HOST_OK), Error::Generic);
}

#[test]
fn otpauth_uris_parse_into_totp_entries() {
    use key_access::{TotpAlgo, TotpEntry};
    let e = TotpEntry::from_otpauth(
        "otpauth://totp/ACME%20Co:john.doe%40email.com?secret=JBSWY3DPEHPK3PXP&issuer=ACME%20Co&algorithm=SHA256&digits=8&period=60",
    )
    .unwrap();
    assert_eq!(e.name, "john.doe@email.com");
    assert_eq!(e.issuer, "ACME Co");
    assert_eq!(e.secret, "JBSWY3DPEHPK3PXP");
    assert_eq!((e.digits, e.period, e.algorithm), (8, 60, TotpAlgo::Sha256));

    let plain = TotpEntry::from_otpauth("otpauth://totp/alice?secret=ABC").unwrap();
    assert_eq!((plain.name.as_str(), plain.issuer.as_str()), ("alice", ""));
    assert_eq!(
        (plain.digits, plain.period, plain.algorithm),
        (0, 0, TotpAlgo::Sha1)
    );

    for bad in [
        "otpauth://hotp/alice?secret=ABC&counter=1",
        "otpauth://totp/alice",
        "otpauth://totp/alice?secret=ABC&algorithm=MD5",
        "otpauth://totp/al%2?secret=ABC",
        "https://example.com/?secret=ABC",
    ] {
        assert_eq!(
            TotpEntry::from_otpauth(bad),
            Err(Error::InvalidArg),
            "{bad}"
        );
    }
}

#[test]
fn name_lists_skip_empty_and_zero_filled_entries() {
    let list = b"a\n\0\0\n\0bc\n\nd\n";
    assert_eq!(crate::split_names(list), ["a", "bc", "d"]);
}

#[test]
fn http_header_with_line_break_or_colon_is_rejected_before_the_host_call() {
    HEADER_CALLS.set(0);
    let rq = http::Request::open(http::GET, "http://t/", 0).unwrap();
    assert_eq!(rq.header("X-A\r\nX-B", "1"), Err(Error::InvalidArg));
    assert_eq!(rq.header("X-A:", "1"), Err(Error::InvalidArg));
    assert_eq!(rq.header("X-A", "1\nX-B: 2"), Err(Error::InvalidArg));
    assert_eq!(HEADER_CALLS.get(), 0);
    assert_eq!(rq.header("X-A", "1"), Ok(()));
    assert_eq!(HEADER_CALLS.get(), 1);
}

#[test]
fn frames_set_counts_whole_frames_of_padded_rows() {
    // 12 x 5: two bytes per row, ten bytes per frame.
    assert_eq!(canvas::frame_bytes(12, 5), 10);
    assert_eq!(canvas::frame_bytes(8, 5), 5);
    assert_eq!(canvas::frames_set(12, 5, &[0u8; 30]), Ok(3));
    assert_eq!(FRAMES_SET.get(), (30, 12, 5, 3));
}

#[test]
fn frames_set_refuses_partial_frames_before_the_host_call() {
    FRAMES_SET_CALLS.set(0);
    assert_eq!(
        canvas::frames_set(12, 5, &[0u8; 29]),
        Err(Error::InvalidArg)
    );
    assert_eq!(
        canvas::frames_set(12, 5, &[0u8; 31]),
        Err(Error::InvalidArg)
    );
    assert_eq!(canvas::frames_set(12, 5, &[]), Err(Error::InvalidArg));
    assert_eq!(canvas::frames_set(0, 5, &[0u8; 10]), Err(Error::InvalidArg));
    assert_eq!(
        canvas::frames_set(12, 0, &[0u8; 10]),
        Err(Error::InvalidArg)
    );
    assert_eq!(FRAMES_SET_CALLS.get(), 0);
}

#[test]
fn frames_play_passes_the_run_and_the_final_refresh() {
    canvas::frames_play(2, 3, true, 800, -1, 40, canvas::FinalRefresh::Settle).unwrap();
    assert_eq!(
        FRAMES_PLAY.get(),
        (
            2,
            3,
            true,
            800,
            -1,
            40,
            ffi::HOST_FRAMES_REFRESH_SETTLE as u32
        )
    );
    canvas::frames_play(0, 1, false, 200, 0, 0, canvas::FinalRefresh::Partial).unwrap();
    assert_eq!(FRAMES_PLAY.get().6, ffi::HOST_FRAMES_REFRESH_PARTIAL as u32);
    canvas::frames_play(0, 1, false, 200, 0, 0, canvas::FinalRefresh::Full).unwrap();
    assert_eq!(FRAMES_PLAY.get().6, ffi::HOST_FRAMES_REFRESH_FULL as u32);
}

#[test]
fn frames_state_is_none_without_a_running_sequence() {
    FRAMES_STATE.set(ffi::HOST_ERR_NOT_FOUND);
    assert_eq!(canvas::frames_state(), None);
    FRAMES_STATE.set(0);
    assert_eq!(canvas::frames_state(), Some(0));
    FRAMES_STATE.set(15);
    assert_eq!(canvas::frames_state(), Some(15));
}

#[test]
fn msg_sender_decodes_name_address_and_known_flag() {
    let sent = msg::Sender {
        name: String::from("QA-A"),
        addr: [1, 2, 3, 4, 5, 6],
        addr_type: 1,
        known: true,
    };
    SENDER.set(Some(sent.clone()));
    assert_eq!(msg::sender(), Ok(sent));

    SENDER.set(None);
    assert_eq!(msg::sender(), Err(Error::NotFound));
}

/// Knows `sun` (the first bitmap icon) and `glyph:03`; `bad\x01` is refused.
#[no_mangle]
extern "C" fn host_ui_icon_id(name: *const c_char) -> c_int {
    match unsafe { CStr::from_ptr(name) }.to_bytes() {
        b"sun" => c_int::from(ui::HOST_ICON_BITMAP_BASE),
        b"glyph:03" => 3,
        b"bad\x01" => ffi::HOST_ERR_INVALID_ARG,
        _ => ffi::HOST_ERR_NOT_FOUND,
    }
}

#[test]
fn icon_id_maps_unknown_names_to_none() {
    assert_eq!(ui::icon_id("sun"), Ok(Some(ui::HOST_ICON_BITMAP_BASE)));
    assert_eq!(ui::icon_id("glyph:03"), Ok(Some(3)));
    assert_eq!(ui::icon_id("nope"), Ok(None));
    assert_eq!(ui::icon_id("bad\x01"), Err(Error::InvalidArg));
    assert_eq!(ui::icon_id("a\0b"), Err(Error::InvalidArg));
}

/// A `host_key_list` entry: (source, algo, public key, application).
type KeyEntry = (u8, u8, Vec<u8>, String);

std::thread_local! {
    /// Entries `host_key_list` reports.
    static KEYS: RefCell<Vec<KeyEntry>> = const { RefCell::new(Vec::new()) };
    /// (source, index, length) of the last `host_key_sign` and the number of calls.
    static KEY_SIGN: Cell<(u8, u32, usize)> = const { Cell::new((0, 0, 0)) };
    static KEY_SIGN_CALLS: Cell<u32> = const { Cell::new(0) };
    /// What `host_key_sign_result` returns; a signature of bytes 1..=64.
    static KEY_RESULT: Cell<c_int> = const { Cell::new(0) };
}

#[no_mangle]
extern "C" fn host_key_list(out: *mut ffi::HostKeyRaw, count: *mut usize) -> c_int {
    KEYS.with_borrow(|keys| {
        let n = keys.len().min(unsafe { *count });
        for (i, (source, algo, public, app)) in keys.iter().take(n).enumerate() {
            let k = unsafe { &mut *out.add(i) };
            k.source = *source;
            k.algo = *algo;
            k.pub_len = public.len() as u8;
            k.pubkey[..public.len()].copy_from_slice(public);
            k.application[..app.len()].copy_from_slice(app.as_bytes());
        }
        unsafe { *count = n };
        ffi::HOST_OK
    })
}

#[no_mangle]
extern "C" fn host_key_sign(
    source: u8,
    index: u32,
    _msg: *const u8,
    len: usize,
    _action_id: u32,
) -> c_int {
    KEY_SIGN.set((source, index, len));
    KEY_SIGN_CALLS.set(KEY_SIGN_CALLS.get() + 1);
    ffi::HOST_OK
}

#[no_mangle]
extern "C" fn host_key_sign_result(sig: *mut u8, flags: *mut u8, counter: *mut u32) -> c_int {
    let rc = KEY_RESULT.get();
    if rc == ffi::HOST_KEY_STATUS_OK {
        for i in 0..64 {
            unsafe { *sig.add(i) = i as u8 + 1 };
        }
        unsafe {
            *flags = 0x05;
            *counter = 7;
        }
    }
    rc
}

fn sk_key() -> key_access::Key {
    key_access::Key {
        index: 1,
        source: key_access::Source::Fido2,
        algo: key_access::Algo::SkEd25519,
        public_key: std::vec![0xAA; 32],
        application: String::from("ssh:"),
    }
}

#[test]
fn key_list_maps_entries_and_skips_unknown_ones() {
    KEYS.set(std::vec![
        (
            ffi::HOST_KEY_SRC_GPG_AUT as u8,
            ffi::HOST_KEY_ALG_ED25519 as u8,
            std::vec![1; 32],
            String::new()
        ),
        (
            ffi::HOST_KEY_SRC_PIV_9A as u8,
            ffi::HOST_KEY_ALG_P256 as u8,
            std::vec![4; 65],
            String::new()
        ),
        (
            ffi::HOST_KEY_SRC_FIDO2 as u8,
            ffi::HOST_KEY_ALG_SK_P256 as u8,
            std::vec![4; 65],
            String::from("ssh:work")
        ),
    ]);
    let keys = key_access::list().unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0].index, 0);
    assert_eq!(keys[0].source, key_access::Source::GpgAut);
    assert_eq!(keys[0].algo, key_access::Algo::Ed25519);
    assert_eq!(keys[0].public_key, std::vec![1; 32]);
    assert_eq!(keys[1].index, 2);
    assert_eq!(keys[1].algo, key_access::Algo::SkP256);
    assert_eq!(keys[1].public_key.len(), 65);
    assert_eq!(keys[1].application, "ssh:work");
}

#[test]
fn key_sign_passes_source_and_index_and_checks_length_first() {
    KEY_SIGN_CALLS.set(0);
    assert_eq!(key_access::sign(&sk_key(), &[0; 100], 9), Ok(()));
    assert_eq!(KEY_SIGN.get(), (ffi::HOST_KEY_SRC_FIDO2 as u8, 1, 100));
    assert_eq!(key_access::sign(&sk_key(), &[], 9), Err(Error::InvalidArg));
    assert_eq!(
        key_access::sign(&sk_key(), &[0; key_access::MSG_MAX + 1], 9),
        Err(Error::InvalidArg)
    );
    assert_eq!(KEY_SIGN_CALLS.get(), 1);
}

#[test]
fn key_sign_result_maps_signature_and_statuses() {
    KEY_RESULT.set(ffi::HOST_KEY_STATUS_OK);
    let key_access::SignOutcome::Signed(sig) = key_access::sign_result().unwrap() else {
        panic!("no signature");
    };
    assert_eq!(sig.sig[0], 1);
    assert_eq!(sig.sig[63], 64);
    assert_eq!((sig.flags, sig.counter), (0x05, 7));

    KEY_RESULT.set(ffi::HOST_KEY_STATUS_DECLINED);
    assert_eq!(
        key_access::sign_result(),
        Ok(key_access::SignOutcome::Declined)
    );
    KEY_RESULT.set(ffi::HOST_KEY_STATUS_PIN_BLOCKED);
    assert_eq!(
        key_access::sign_result(),
        Ok(key_access::SignOutcome::PinBlocked)
    );
    KEY_RESULT.set(ffi::HOST_ERR_BUSY);
    assert_eq!(key_access::sign_result(), Err(Error::Busy));
    KEY_RESULT.set(ffi::HOST_ERR_NOT_FOUND);
    assert_eq!(key_access::sign_result(), Err(Error::NotFound));
}

#[test]
fn ssh_blobs_follow_the_openssh_layouts() {
    let key = sk_key();
    let mut expected = Vec::new();
    expected.extend_from_slice(&26u32.to_be_bytes());
    expected.extend_from_slice(b"sk-ssh-ed25519@openssh.com");
    expected.extend_from_slice(&32u32.to_be_bytes());
    expected.extend_from_slice(&[0xAA; 32]);
    expected.extend_from_slice(&4u32.to_be_bytes());
    expected.extend_from_slice(b"ssh:");
    assert_eq!(key.ssh_public_key_blob(), expected);

    let mut raw = [0u8; 64];
    raw[0] = 0x80; // r needs a leading zero byte
    raw[33] = 0x01; // s has one leading zero byte to drop
    let sig = key_access::Signature {
        sig: raw,
        flags: 0x01,
        counter: 0x0102_0304,
    };
    let blob = sig.ssh_signature_blob(key_access::Algo::SkP256);
    let name = b"sk-ecdsa-sha2-nistp256@openssh.com";
    let mut want = Vec::new();
    want.extend_from_slice(&(name.len() as u32).to_be_bytes());
    want.extend_from_slice(name);
    want.extend_from_slice(&((4 + 33 + 4 + 31) as u32).to_be_bytes());
    want.extend_from_slice(&33u32.to_be_bytes());
    want.push(0);
    want.extend_from_slice(&raw[..32]);
    want.extend_from_slice(&31u32.to_be_bytes());
    want.extend_from_slice(&raw[33..]);
    want.push(0x01);
    want.extend_from_slice(&[1, 2, 3, 4]);
    assert_eq!(blob, want);

    let ed = key_access::Signature {
        sig: [9; 64],
        flags: 0,
        counter: 0,
    };
    let blob = ed.ssh_signature_blob(key_access::Algo::Ed25519);
    assert_eq!(blob.len(), 4 + 11 + 4 + 64);
    assert_eq!(&blob[4..15], b"ssh-ed25519");
}

std::thread_local! {
    /// Body lines the `host_ui_desc_begin` stub records; `None` refuses the edit.
    static DESC_LINES: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    /// `host_ui_desc_commit` calls.
    static DESC_COMMITS: Cell<u32> = const { Cell::new(0) };
    /// Amendments `host_ui_desc_amend` received: (part, index, op, text, label, group).
    static DESC_AMENDS: RefCell<Vec<(u8, u16, u8, String, String, u8)>> = const { RefCell::new(Vec::new()) };
}

#[no_mangle]
extern "C" fn host_ui_desc_begin() -> c_int {
    DESC_AMENDS.with_borrow_mut(Vec::clear);
    DESC_LINES.with_borrow(|lines| {
        lines
            .as_ref()
            .map_or(ffi::HOST_ERR_NOT_FOUND, |l| l.len() as c_int)
    })
}

#[no_mangle]
extern "C" fn host_ui_desc_get(part: u8, index: u16, out: *mut c_char, cap: u32) -> c_int {
    DESC_LINES.with_borrow(|lines| {
        let text = match (part, lines) {
            (ffi::UI_DESC_LINE, Some(l)) => l.get(usize::from(index)).cloned(),
            (ffi::UI_DESC_TEXT, Some(l)) => {
                Some(l.iter().map(|line| line.clone() + "\n").collect())
            }
            _ => None,
        };
        let Some(line) = text else {
            return ffi::HOST_ERR_NOT_FOUND;
        };
        let n = line.len().min(cap as usize - 1);
        unsafe {
            core::ptr::copy_nonoverlapping(line.as_ptr(), out.cast(), n);
            *out.add(n) = 0;
        }
        n as c_int
    })
}

#[no_mangle]
extern "C" fn host_ui_desc_amend(
    part: u8,
    index: u16,
    op: u8,
    text: *const c_char,
    label: *const c_char,
    group: u8,
) -> c_int {
    DESC_AMENDS.with_borrow_mut(|a| a.push((part, index, op, c_text(text), c_text(label), group)));
    0
}

#[no_mangle]
extern "C" fn host_ui_desc_commit() -> c_int {
    DESC_COMMITS.set(DESC_COMMITS.get() + 1);
    0
}

#[test]
fn describe_amend_commits_only_after_the_closure_succeeds() {
    set_desc_lines(&["a"]);
    DESC_COMMITS.set(0);
    assert_eq!(describe::amend(|edit| edit.alt("Board")), Ok(()));
    assert_eq!(DESC_COMMITS.get(), 1);
    assert_eq!(
        describe::amend(|_| Err(Error::NoMemory)),
        Err(Error::NoMemory)
    );
    assert_eq!(DESC_COMMITS.get(), 1);
    DESC_LINES.with_borrow_mut(|l| *l = None);
    assert_eq!(
        describe::amend(|edit| edit.alt("Board")),
        Err(Error::NotFound)
    );
    assert_eq!(DESC_COMMITS.get(), 1);
}

#[test]
fn describe_amend_refuses_a_text_over_the_cap() {
    set_desc_lines(&["a"]);
    let longest = "a".repeat(describe::AMEND_TEXT_MAX);
    let too_long = "a".repeat(describe::AMEND_TEXT_MAX + 1);
    assert_eq!(describe::amend(|edit| edit.alt(longest.as_str())), Ok(()));
    assert_eq!(describe::amend(|edit| edit.alt(too_long.as_str())), Err(Error::InvalidArg));
    DESC_AMENDS.with_borrow(|a| assert!(a.is_empty()));
}

#[test]
fn set_alt_amends_only_the_alt_text() {
    set_desc_lines(&["a"]);
    describe::set_alt(Some("Board")).unwrap();
    let alt = (
        ffi::UI_DESC_ALT,
        0,
        ffi::UI_DESC_REPLACE,
        String::from("Board"),
        String::new(),
        0,
    );
    assert_eq!(DESC_AMENDS.with_borrow(Clone::clone), [alt]);
    describe::set_alt(None).unwrap();
    assert!(DESC_AMENDS.with_borrow(Vec::is_empty));
}

#[test]
fn committed_commits_a_key_once_and_again_after_a_failure() {
    let mut committed = describe::Committed::new();
    let mut calls = 0;
    let mut commit = |key: u8, ok: bool| {
        committed.commit(key, |_| {
            calls += 1;
            if ok {
                Ok(())
            } else {
                Err(Error::NotFound)
            }
        })
    };
    assert_eq!(commit(1, true), Ok(()));
    assert_eq!(commit(1, true), Ok(()));
    assert_eq!(commit(2, false), Err(Error::NotFound));
    assert_eq!(commit(2, true), Ok(()));
    assert_eq!(calls, 3);
}

#[test]
fn words_joins_parts_for_speech() {
    assert_eq!(describe::words(&["favorite", "on"]), "favorite, on");
    assert_eq!(describe::words::<&str>(&[]), "");
}

std::thread_local! {
    /// Texts `host_ui_announce` received.
    static ANNOUNCED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Alt texts `host_ui_set_list_item_alt` received: (index, text).
    static ITEM_ALTS: RefCell<Vec<(u16, String)>> = const { RefCell::new(Vec::new()) };
}

#[no_mangle]
extern "C" fn host_ui_announce(text: *const c_char) -> c_int {
    ANNOUNCED.with_borrow_mut(|a| a.push(c_text(text)));
    0
}

#[no_mangle]
extern "C" fn host_ui_set_list_item_alt(index: u16, alt: *const c_char) -> c_int {
    ITEM_ALTS.with_borrow_mut(|a| a.push((index, c_text(alt))));
    0
}

#[test]
fn describe_item_alt_passes_index_and_text() {
    ITEM_ALTS.with_borrow_mut(Vec::clear);
    assert_eq!(describe::item_alt(2, "unread"), Ok(()));
    assert_eq!(describe::item_alt(0, ""), Ok(()));
    assert_eq!(describe::item_alt(1, "a\0b"), Err(Error::InvalidArg));
    let too_long = "a".repeat(describe::ITEM_ALT_MAX + 1);
    assert_eq!(describe::item_alt(1, &too_long), Err(Error::InvalidArg));
    ITEM_ALTS.with_borrow(|a| {
        assert_eq!(a, &[(2, String::from("unread")), (0, String::new())]);
    });
}

fn set_desc_lines(lines: &[&str]) {
    DESC_LINES.with_borrow_mut(|l| *l = Some(lines.iter().map(|s| String::from(*s)).collect()));
}

#[test]
fn describe_get_maps_a_missing_part_to_none() {
    set_desc_lines(&["Account", "123 456"]);
    let edit = describe::begin().unwrap();
    assert_eq!(edit.lines(), 2);
    assert_eq!(
        edit.get(describe::Part::Line(1)),
        Ok(Some(String::from("123 456")))
    );
    assert_eq!(edit.get(describe::Part::Line(2)), Ok(None));
    assert_eq!(edit.get(describe::Part::Title), Ok(None));
}

#[test]
fn describe_spell_passes_the_part_as_shown_and_hex_mode() {
    set_desc_lines(&["a"]);
    let mut edit = describe::begin().unwrap();
    edit.spell(
        describe::Part::Line(0),
        None,
        "Code",
        3,
        describe::Spell::Hex,
    )
    .unwrap();
    edit.alt("QR code").unwrap();
    edit.commit().unwrap();
    let amends = DESC_AMENDS.with_borrow(Clone::clone);
    assert_eq!(
        amends[0],
        (
            ffi::UI_DESC_LINE,
            0,
            ffi::UI_DESC_SPELL_HEX,
            String::new(),
            String::from("Code"),
            3
        )
    );
    assert_eq!(
        amends[1],
        (
            ffi::UI_DESC_ALT,
            0,
            ffi::UI_DESC_REPLACE,
            String::from("QR code"),
            String::new(),
            0
        )
    );
}

#[test]
fn describe_spell_shown_spells_a_wrapped_value_once() {
    set_desc_lines(&["Unknown host", "Key SHA256:abcdef", "ghijkl", "Trust it?"]);
    let mut edit = describe::begin().unwrap();
    assert_eq!(
        edit.spell_shown(
            "SHA256:abcdefghijkl",
            "Fingerprint",
            0,
            describe::Spell::Text
        ),
        Ok(true)
    );
    let amends = DESC_AMENDS.with_borrow(Clone::clone);
    assert_eq!(amends.len(), 2);
    assert_eq!(amends[0].0, ffi::UI_DESC_LINE);
    assert_eq!((amends[0].1, amends[0].2), (1, ffi::UI_DESC_SPELL));
    assert_eq!(amends[0].3, "SHA256:abcdefghijkl");
    assert_eq!((amends[1].1, amends[1].2), (2, ffi::UI_DESC_DROP));
    assert_eq!(
        edit.spell_shown("zzzz", "", 0, describe::Spell::Text),
        Ok(false)
    );

    set_desc_lines(&["ssh-ed25519", "AAAA", "comment"]);
    let mut edit = describe::begin().unwrap();
    let key = "ssh-ed25519 AAAA comment";
    assert_eq!(
        edit.spell_shown(key, "Key", 4, describe::Spell::Text),
        Ok(true)
    );
    let ops: Vec<(u16, u8)> = DESC_AMENDS.with_borrow(|a| a.iter().map(|a| (a.1, a.2)).collect());
    let (spell, drop) = (ffi::UI_DESC_SPELL, ffi::UI_DESC_DROP);
    assert_eq!(ops, [(0, spell), (1, drop), (2, drop)]);
}

#[test]
fn announce_refuses_empty_nul_and_long_text_before_the_host() {
    ANNOUNCED.with_borrow_mut(Vec::clear);
    let longest = "x".repeat(describe::ANNOUNCE_MAX);
    assert_eq!(describe::announce(&longest), Ok(()));
    for refused in [String::new(), String::from("a\0b"), longest.clone() + "x"] {
        assert_eq!(describe::announce(&refused), Err(Error::InvalidArg));
    }
    ANNOUNCED.with_borrow(|a| assert_eq!(a, &[longest]));
}

#[test]
fn fill_placeholders() {
    assert_eq!(i18n::fill("in {n} min", &[("n", "48")]), "in 48 min");
}

#[test]
fn fill_does_not_expand_values() {
    assert_eq!(i18n::fill("{a} {b}", &[("a", "{b}"), ("b", "x")]), "{b} x");
}
