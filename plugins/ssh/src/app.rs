//! \file
//! \brief Badge glue: profile list and editor, badge keys, socket pump, host
//! key and key login prompts, terminal canvas, command line and the lifecycle
//! exports.

use crate::actions::*;
use crate::ansi::AnsiFilter;
use crate::authkeys;
use crate::cli::{self, Cmd};
use crate::keys::{self, KeyAction, Modifier, NamedKey, SPECIALS};
use crate::known_hosts::{self, HostKeyStatus};
use crate::profile::{self, Field, KeySource, Login, Profile, ProfileError, MAX_PROFILES};
use crate::screen::Screen;
use crate::session::{Auth, CloseReason, Failure, Session, SessionEvent};
use crate::store::{Kv, StoreError};
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use cdc_badge_plugin::event::{self, Subscription};
use cdc_badge_plugin::key_access::{self, Algo, Key, SignOutcome, Source};
use cdc_badge_plugin::socket::TcpStream;
use cdc_badge_plugin::{
    canvas, cmd, describe, i18n, lifecycle, log, nvs, plugin_main, qr, time, ui, Error, PluginCell,
    Result,
};
use zeroize::Zeroizing;

plugin_main!();

const TAG: &str = "ssh";
const CHAR_W: u16 = 6;
const CHAR_H: u16 = 8;
/// Left edge of canvas text; the display loses the pixel column at x = 0.
const TEXT_X: i16 = 2;
const CONNECT_TIMEOUT_MS: u32 = 10_000;
/// Shortest read timeout the host takes; 0 would select its 5 s default.
const READ_TIMEOUT_MS: u32 = 1;
const WRITE_TIMEOUT_MS: u32 = 5_000;
/// Socket reads per tick at most; the tick budget usually ends them first.
const READS_PER_TICK: usize = 16;
const IO_CHUNK: usize = 2048;
/// Time one tick spends on the socket; the host ticks every 50 ms.
const TICK_BUDGET_MS: u64 = 30;
/// A redraw waits until the output was quiet this long ...
const REDRAW_QUIET_MS: u64 = 300;
/// ... or the oldest undrawn change is this old.
const REDRAW_MAX_MS: u64 = 2_000;
/// Raw server output kept for the command line `out`; the oldest goes first.
const OUT_MAX: usize = 16 * 1024;
const TERM_CANVAS: &str = "dumb";
const TERM_GATEWAY: &str = "xterm";
const NVS_VALUE_MAX: usize = 512;
const LINE_MAX: u16 = 320;
const PASSWORD_MAX: u16 = 128;
const FIELD_MAX: u16 = 64;
const MOD_CHAR_MAX: u16 = 4;
const DEFAULT_PORT: &str = "22";
/// Time from connect (or from the host key or signature answer) to a
/// finished login.
const HANDSHAKE_TIMEOUT_MS: u64 = 30_000;
/// Pause before a login signature the badge refused as busy is asked again.
const SIGN_RETRY_MS: u64 = 500;
/// Time from the first busy refusal until the key login gives up.
const SIGN_RETRY_FOR_MS: u64 = 5_000;
const TOAST_MS: u16 = 2500;
/// Entries of a context menu at most (the firmware's ContextMenuView).
const MENU_MAX: usize = 8;
/// Entries of the first terminal menu page: Disconnect, Line without Enter,
/// the four Ctrl keys and "More keys".
const MENU_MAIN_MAX: usize = 7;
/// Largest QR version the key view renders (the host's maximum).
const QR_MAX_VERSION: u8 = 20;
/// Quiet zone around the QR code in modules, and the least one when the
/// code would not fit the body height with the full zone.
const QR_QUIET: u8 = 4;
const QR_QUIET_MIN: u8 = 2;
const QR_GAP: u16 = 4;
const GPG_COMMENT: &str = "gpg-aut";

/// \brief NVS namespace of the plugin as a `Kv`.
struct NvsKv;

impl Kv for NvsKv {
    fn get(&self, key: &str) -> Option<Vec<u8>> {
        nvs::get_blob(key, NVS_VALUE_MAX).ok().flatten()
    }
    fn set(&mut self, key: &str, val: &[u8]) -> core::result::Result<(), StoreError> {
        nvs::set_blob(key, val).map_err(|_| StoreError)
    }
    fn erase(&mut self, key: &str) {
        match nvs::erase(key) {
            Ok(()) | Err(Error::NotFound) => {}
            Err(e) => log::error(TAG, &format!("erase {key}: {e:?}")),
        }
    }
}

/// \brief Profile being created or edited, one field per T9 prompt.
struct Draft {
    slot: usize,
    field: Field,
    profile: Profile,
}

/// \brief A connect of profile `slot`; `gateway` holds the PTY size of a
/// command line session.
struct OpenReq {
    slot: usize,
    gateway: Option<(u16, u16)>,
}

/// \brief Background residency while a session runs; dropping it lets the
/// plugin unload.
struct Residency;

impl Residency {
    fn hold() -> Self {
        log::if_err(TAG, lifecycle::set_resident(true));
        Residency
    }
}

impl Drop for Residency {
    fn drop(&mut self) {
        log::if_err(TAG, lifecycle::set_resident(false));
    }
}

/// \brief Login signature data the badge refused as busy, asked again on a
/// later tick.
struct SignRetry {
    msg: Vec<u8>,
    /// Uptime of the first busy refusal.
    since: u64,
    /// Uptime of the next request.
    next: u64,
}

/// \brief A connection and its terminal state.
struct Conn {
    tcp: Option<TcpStream>,
    /// The TCP connect runs on the next tick.
    connect_pending: bool,
    session: Session,
    slot: usize,
    name: String,
    host: String,
    port: u16,
    /// Badge key of a key login.
    key: Option<Key>,
    /// Opened over the command line.
    gateway: bool,
    term: &'static str,
    size: (u16, u16),
    filter: AnsiFilter,
    screen: Screen,
    rows: usize,
    modifier: Modifier,
    last_line: String,
    pending_fp: Option<[u8; 32]>,
    /// The badge asks the user for a key signature.
    signing: bool,
    sign_retry: Option<SignRetry>,
    /// Uptime when the current login phase started, for the handshake timeout.
    phase_ms: u64,
    /// The terminal canvas of this session is on the view stack.
    on_canvas: bool,
    /// The terminal canvas is covered by another view.
    hidden: bool,
    /// Footer the canvas shows; `None` when it has to be set again.
    footer: Option<String>,
    closed: Option<String>,
    /// Raw server output for the command line `out`.
    out: VecDeque<u8>,
    /// Bytes dropped from `out` since the last `out`.
    lost: usize,
    /// Uptime of the oldest undrawn screen change.
    undrawn_since: Option<u64>,
    last_change_ms: u64,
    resident: Option<Residency>,
    _lock: Option<Subscription>,
}

static DRAFT: PluginCell<Option<Draft>> = PluginCell::new(None);
static MENU_SLOT: PluginCell<Option<usize>> = PluginCell::new(None);
static OPEN: PluginCell<Option<OpenReq>> = PluginCell::new(None);
/// Keys of the open login or badge key list, in list order.
static PICK_KEYS: PluginCell<Vec<Key>> = PluginCell::new(Vec::new());
static CONN: PluginCell<Option<Conn>> = PluginCell::new(None);
/// Hook generation of the newest terminal canvas; hooks of older canvases
/// still queued are ignored.
static TERM_GEN: PluginCell<u32> = PluginCell::new(0);

fn tr(key: &str) -> &'static str {
    i18n::tr_key(key)
}

fn toast(text: &str) -> Result<()> {
    ui::push_toast(text, ui::UI_ICON_ERROR, TOAST_MS)
}

#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    log::if_err(TAG, render_list());
    if let Some(c) = CONN.borrow_mut().as_mut() {
        if c.closed.is_none() {
            log::if_err(TAG, reattach(c));
        }
    }
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    *DRAFT.borrow_mut() = None;
    *OPEN.borrow_mut() = None;
    let mut conn = CONN.borrow_mut();
    match conn.as_mut() {
        Some(c) if c.closed.is_none() => {
            c.on_canvas = false;
            c.footer = None;
        }
        _ => *conn = None,
    }
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    log::if_err(TAG, pump(uptime_ms));
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _position: u32, user_data: u32) -> i32 {
    log::if_err(TAG, on_action(action_id, user_data));
    0
}

fn on_action(action: u32, data: u32) -> Result<()> {
    let confirmed = data == 1;
    match action {
        ACT_LIST_SELECT if data == ITEM_NEW => start_new(),
        ACT_LIST_SELECT if data == ITEM_KEYS => show_keys(),
        ACT_LIST_SELECT => select_profile(data as usize),
        ACT_LIST_MENU if data == ITEM_NEW => start_new(),
        ACT_LIST_MENU if data == ITEM_KEYS => show_keys(),
        ACT_LIST_MENU => {
            *MENU_SLOT.borrow_mut() = Some(data as usize);
            ui::ContextMenuBuilder::new(i18n::tr_meta("name"))
                .on_select(ACT_PROFILE_MENU_PICK)
                .item(tr("menu_edit"), PM_EDIT, ui::UI_ICON_NONE)
                .item(tr("menu_delete"), PM_DELETE, ui::UI_ICON_NONE)
                .item(tr("menu_forget"), PM_FORGET, ui::UI_ICON_NONE)
                .push()
        }
        ACT_PROFILE_MENU_PICK => profile_menu(data),
        ACT_DELETE_CONFIRM if confirmed => {
            if let Some(slot) = *MENU_SLOT.borrow() {
                profile::delete(&mut NvsKv, slot);
            }
            render_list()
        }
        ACT_EDIT_DONE => edit_done(confirmed),
        ACT_LOGIN_PICK => login_picked(data),
        ACT_KEYS_SELECT => show_key(data as usize),
        ACT_KEYVIEW_KEY if data == u32::from(b'N') => ui::pop(),
        ACT_PASSWORD_DONE => {
            let req = OPEN.borrow_mut().take();
            if !confirmed {
                return Ok(());
            }
            let pw =
                Zeroizing::new(ui::consume_input_text(PASSWORD_MAX as usize)?.unwrap_or_default());
            match req {
                Some(req) => ui_result(connect(req, Some(pw))),
                None => Ok(()),
            }
        }
        ACT_HOSTKEY_CONFIRM => hostkey_answer(confirmed),
        ACT_SIGN_DONE => sign_done(data),
        ACT_LOCKED => with_conn(|c| {
            if c.closed.is_none() {
                close(c, tr("locked").to_string());
            }
        }),
        ACT_TERM_KEY => term_key(data as u8, false),
        ACT_TERM_LONG => term_key(data as u8, true),
        ACT_LINE_DONE | ACT_LINE_RAW_DONE if confirmed => {
            let line = ui::consume_input_text(LINE_MAX as usize)?.unwrap_or_default();
            with_conn(|c| {
                let mut bytes = line.clone().into_bytes();
                if action == ACT_LINE_DONE {
                    bytes.push(b'\r');
                }
                send(c, &bytes);
                c.last_line = line;
            })
        }
        ACT_MODCHAR_DONE => {
            let text = if confirmed {
                ui::consume_input_text(MOD_CHAR_MAX as usize)?
            } else {
                None
            };
            with_conn(|c| {
                if let Some(ch) = text.as_deref().and_then(|t| t.chars().next()) {
                    let mut bytes = Vec::new();
                    keys::with_modifier(c.modifier, ch, &mut bytes);
                    send(c, &bytes);
                }
                c.modifier = Modifier::None;
            })
        }
        ACT_TERM_MENU_PICK => term_menu_pick(data),
        ACT_DISCONNECT_CONFIRM if confirmed => end_session(),
        ACT_LIST_SHOWN => {
            // The list is visible again while the terminal is hidden: the
            // terminal canvas was closed by the system cancel. A command line
            // session keeps running without it.
            let mut conn = CONN.borrow_mut();
            let ended = match conn.as_mut() {
                Some(c) if c.on_canvas && c.hidden => {
                    let keep = c.gateway && c.closed.is_none();
                    if keep {
                        c.on_canvas = false;
                        c.footer = None;
                    }
                    !keep
                }
                _ => false,
            };
            if ended {
                *conn = None;
            }
            Ok(())
        }
        _ => match term_hook(action) {
            Some((gen, shown)) if gen == *TERM_GEN.borrow() => term_visible(shown),
            _ => Ok(()),
        },
    }
}

/// \brief Hide or show hook of the current terminal canvas.
fn term_visible(shown: bool) -> Result<()> {
    with_conn(|c| {
        c.hidden = !shown;
        if shown {
            c.footer = None;
        }
    })?;
    if shown {
        redraw_now()
    } else {
        Ok(())
    }
}

/// \brief Shows the error text of a failed connect as a toast.
fn ui_result(r: core::result::Result<(), String>) -> Result<()> {
    match r {
        Ok(()) => Ok(()),
        Err(text) => toast(&text),
    }
}

/// \brief Text for a UI call the firmware refused; such a call is busy only
/// outside the foreground.
fn refused_text(e: Error) -> String {
    match e {
        Error::Busy => tr("fg_needed").to_string(),
        e => {
            log::error(TAG, &format!("refused: {e:?}"));
            tr("err_badge").to_string()
        }
    }
}

/// \brief Text for a refused key list; it is busy also while a key source
/// serves USB.
fn list_refused_text(e: Error) -> String {
    match e {
        Error::Busy => tr("badge_busy").to_string(),
        e => refused_text(e),
    }
}

// ---- Profile list and editor ------------------------------------------------

fn render_list() -> Result<()> {
    let mut b = ui::ListBuilder::new(i18n::tr_meta("name"))
        .on_select(ACT_LIST_SELECT)
        .on_menu(ACT_LIST_MENU);
    for (slot, p) in profile::load_all(&NvsKv) {
        b = b.item(
            format!("{} ({})", p.name, p.target()),
            slot as u32,
            ui::UI_ICON_NONE,
        );
    }
    b = b.item(tr("new_profile"), ITEM_NEW, ui::UI_ICON_NONE).item(
        tr("badge_keys"),
        ITEM_KEYS,
        ui::UI_ICON_NONE,
    );
    b.replace()?;
    log::if_err(TAG, ui::set_view_lifecycle(0, ACT_LIST_SHOWN));
    ui::set_footer(tr("hint_list"))
}

fn select_profile(slot: usize) -> Result<()> {
    if let Some(c) = CONN.borrow_mut().as_mut() {
        if c.closed.is_none() {
            return reattach(c);
        }
    }
    ui_result(start_open(OpenReq {
        slot,
        gateway: None,
    }))
}

fn profile_menu(item: u32) -> Result<()> {
    let Some(slot) = *MENU_SLOT.borrow() else {
        return Ok(());
    };
    let Some(p) = slot_profile(slot) else {
        return Ok(());
    };
    match item {
        PM_EDIT => start_edit(Draft {
            slot,
            field: Field::Name,
            profile: p,
        }),
        PM_DELETE => ui::push_confirm(tr("delete_confirm"), ui::UI_ICON_ALERT, ACT_DELETE_CONFIRM),
        PM_FORGET => {
            known_hosts::forget(&mut NvsKv, &p.host, p.port);
            ui::push_toast(tr("forgot"), ui::UI_ICON_SUCCESS, TOAST_MS)
        }
        _ => Ok(()),
    }
}

fn slot_profile(slot: usize) -> Option<Profile> {
    profile::load_all(&NvsKv)
        .into_iter()
        .find(|(s, _)| *s == slot)
        .map(|(_, p)| p)
}

fn start_new() -> Result<()> {
    let Some(slot) = profile::free_slot(&NvsKv) else {
        return ui::push_toast(tr("full"), ui::UI_ICON_ALERT, TOAST_MS);
    };
    let profile = Profile {
        name: String::new(),
        host: String::new(),
        port: 22,
        user: String::new(),
        login: Login::Password,
    };
    start_edit(Draft {
        slot,
        field: Field::Name,
        profile,
    })
}

fn start_edit(d: Draft) -> Result<()> {
    let r = prompt_field(&d);
    *DRAFT.borrow_mut() = Some(d);
    r
}

fn prompt_field(d: &Draft) -> Result<()> {
    let port = d.profile.port.to_string();
    let (key, value) = match d.field {
        Field::Name => ("prompt_name", d.profile.name.as_str()),
        Field::Host => ("prompt_host", d.profile.host.as_str()),
        Field::Port => (
            "prompt_port",
            if port == "0" {
                DEFAULT_PORT
            } else {
                port.as_str()
            },
        ),
        Field::User => ("prompt_user", d.profile.user.as_str()),
    };
    ui::push_t9_input(tr(key), Some(value), FIELD_MAX, ACT_EDIT_DONE)
}

fn error_key(e: ProfileError) -> &'static str {
    match e {
        ProfileError::EmptyHost => "err_host",
        ProfileError::EmptyUser => "err_user",
        ProfileError::UserTooLong => "err_user_long",
        ProfileError::BadPort => "err_port",
    }
}

/// \brief Takes one editor field. An empty or invalid field asks again; only
/// a cancelled prompt discards the draft.
fn edit_done(confirmed: bool) -> Result<()> {
    if !confirmed {
        *DRAFT.borrow_mut() = None;
        return Ok(());
    }
    let text = ui::consume_input_text(FIELD_MAX as usize)?.unwrap_or_default();
    let text = text.trim().to_string();
    let mut slot_draft = DRAFT.borrow_mut();
    let Some(d) = slot_draft.as_mut() else {
        return Ok(());
    };
    match d.field {
        Field::Name => d.profile.name = text,
        Field::Host => d.profile.host = text,
        Field::Port => d.profile.port = text.parse().unwrap_or(0),
        Field::User => d.profile.user = text,
    }
    if let Some(e) = d.profile.field_error(d.field) {
        toast(tr(error_key(e)))?;
        return prompt_field(d);
    }
    let next = match d.field {
        Field::Name => Field::Host,
        Field::Host => Field::Port,
        Field::Port => Field::User,
        Field::User => {
            drop(slot_draft);
            return prompt_login();
        }
    };
    d.field = next;
    prompt_field(d)
}

/// \brief Last editor step: password or one of the badge keys, the draft's
/// current login first.
fn prompt_login() -> Result<()> {
    let keys = key_access::list().unwrap_or_else(|e| {
        log::error(TAG, &format!("key list: {e:?}"));
        Vec::new()
    });
    let current = DRAFT
        .borrow()
        .as_ref()
        .and_then(|d| keys.iter().position(|k| is_login_key(k, &d.profile.login)))
        .map_or(LOGIN_PASSWORD, |i| i as u32 + 1);
    let mut b = ui::ListBuilder::new(tr("prompt_login")).on_select(ACT_LOGIN_PICK);
    for id in login_items(keys.len(), current) {
        let label = match id.checked_sub(1) {
            None => tr("login_password").to_string(),
            Some(i) => key_label(&keys[i as usize]),
        };
        b = b.item(label, id, ui::UI_ICON_NONE);
    }
    b.push()?;
    *PICK_KEYS.borrow_mut() = keys;
    Ok(())
}

fn login_picked(item: u32) -> Result<()> {
    ui::pop()?;
    let Some(mut d) = DRAFT.borrow_mut().take() else {
        return Ok(());
    };
    d.profile.login = match item.checked_sub(1) {
        None => Login::Password,
        Some(i) => match PICK_KEYS.borrow().get(i as usize) {
            Some(k) => Login::Key {
                source: profile_source(k.source),
                blob: k.ssh_public_key_blob(),
            },
            None => return Ok(()),
        },
    };
    finish_edit(d)
}

fn finish_edit(mut d: Draft) -> Result<()> {
    if let Err(e) = d.profile.validate() {
        toast(tr(error_key(e)))?;
        d.field = e.field();
        return start_edit(d);
    }
    let mut p = d.profile;
    if p.name.is_empty() {
        p.name = p.host.clone();
    }
    if profile::save(&mut NvsKv, d.slot.min(MAX_PROFILES - 1), &p).is_err() {
        return toast(tr("err_save"));
    }
    render_list()
}

// ---- Badge keys -------------------------------------------------------------

fn profile_source(s: Source) -> KeySource {
    match s {
        Source::GpgAut => KeySource::GpgAut,
        Source::Fido2 => KeySource::Fido2,
    }
}

fn source_name(s: Source) -> &'static str {
    match s {
        Source::GpgAut => "gpg",
        Source::Fido2 => "fido2",
    }
}

fn algo_short(a: Algo) -> &'static str {
    match a {
        Algo::Ed25519 => "ed25519",
        Algo::SkEd25519 => "ed25519-sk",
        Algo::SkP256 => "ecdsa-sk",
    }
}

fn key_label(k: &Key) -> String {
    match k.source {
        Source::GpgAut => format!("GPG AUT {}", algo_short(k.algo)),
        Source::Fido2 => format!("FIDO2 {} {}", k.application, algo_short(k.algo)),
    }
}

/// \brief `authorized_keys` line of a badge key, commented with its FIDO2
/// application or `gpg-aut`.
fn key_line(k: &Key) -> String {
    let comment = match k.source {
        Source::GpgAut => GPG_COMMENT,
        Source::Fido2 => k.application.as_str(),
    };
    authkeys::line(&k.ssh_public_key_blob(), comment).unwrap_or_default()
}

/// \brief Whether `k` is the badge key of the key login `login`.
fn is_login_key(k: &Key, login: &Login) -> bool {
    matches!(login, Login::Key { source, blob }
        if profile_source(k.source) == *source && k.ssh_public_key_blob() == *blob)
}

/// \brief The badge key a profile logs in with; `Ok(None)` for a password
/// profile, `Err` with the text for a key the badge no longer has.
fn resolve_key(login: &Login) -> core::result::Result<Option<Key>, String> {
    let Login::Key { .. } = login else {
        return Ok(None);
    };
    key_access::list()
        .map_err(list_refused_text)?
        .into_iter()
        .find(|k| is_login_key(k, login))
        .map(Some)
        .ok_or_else(|| tr("key_missing").to_string())
}

fn show_keys() -> Result<()> {
    let keys = match key_access::list() {
        Ok(k) if k.is_empty() => return toast(tr("no_keys")),
        Ok(k) => k,
        Err(e) => return toast(&list_refused_text(e)),
    };
    let mut b = ui::ListBuilder::new(tr("badge_keys")).on_select(ACT_KEYS_SELECT);
    for (i, k) in keys.iter().enumerate() {
        b = b.item(key_label(k), i as u32, ui::UI_ICON_NONE);
    }
    b.push()?;
    *PICK_KEYS.borrow_mut() = keys;
    Ok(())
}

/// \brief Canvas with the key's `authorized_keys` line as QR code and text.
fn show_key(index: usize) -> Result<()> {
    let Some(k) = PICK_KEYS.borrow().get(index).cloned() else {
        return Ok(());
    };
    let line = key_line(&k);
    canvas::push(&key_label(&k), ACT_KEYVIEW_KEY, 0)?;
    canvas::set_footer(tr("hint_key"))?;
    let (w, h) = canvas::body_size()?;
    canvas::clear()?;
    canvas::set_font(canvas::FONT_BUILTIN)?;
    let modules = qr::measure(&line, QR_MAX_VERSION, qr::Ecc::Low)?;
    let quiet = if modules + 2 * u16::from(QR_QUIET) <= h {
        QR_QUIET
    } else {
        QR_QUIET_MIN
    };
    let scale = (h / (modules + 2 * u16::from(quiet))).clamp(1, u16::from(u8::MAX)) as u8;
    let bmp = qr::render_bitmap(&line, QR_MAX_VERSION, qr::Ecc::Low, scale, quiet)?;
    let side = bmp.side_px as i16;
    canvas::draw_bitmap(0, 0, side, side, &bmp.data)?;
    let x = bmp.side_px + QR_GAP;
    let cols = usize::from((w.saturating_sub(x) / CHAR_W).max(1));
    let chars: Vec<char> = line.chars().collect();
    for (row, chunk) in chars.chunks(cols).take(usize::from(h / CHAR_H)).enumerate() {
        let text: String = chunk.iter().collect();
        canvas::draw_text(x as i16, (row as u16 * CHAR_H) as i16, &text)?;
    }
    canvas::commit(false)?;
    describe_key_view();
    Ok(())
}

/// Characters per spelled group of a fingerprint for speech output.
const SPELL_GROUP: u8 = 4;

/// \brief Speech output: has the plugin's top view spell each `(label,
///        value)` where it shows it. Without speech output or with another
///        view on top it changes nothing.
fn describe_top(values: &[(&str, &str)]) {
    let amended = describe::amend(|edit| {
        for (label, value) in values {
            edit.spell_shown(value, label, SPELL_GROUP, describe::Spell::Text)?;
        }
        Ok(())
    });
    log::if_err(TAG, amended);
}

/// \brief Speech output reads the key view as one alt text in place of the
///        key's QR code and text.
fn describe_key_view() {
    let amended = describe::amend(|edit| {
        edit.remove(describe::Part::Text)?;
        edit.alt(tr("a11y_key_qr"))
    });
    log::if_err(TAG, amended);
}

// ---- Connection -------------------------------------------------------------

/// \brief Starts a connect: asks the password on the badge, or connects with
/// the profile's badge key.
fn start_open(req: OpenReq) -> core::result::Result<(), String> {
    let p = slot_profile(req.slot).ok_or_else(|| tr("err_profile").to_string())?;
    if p.login != Login::Password {
        return connect(req, None);
    }
    ui::push_password(tr("password"), None, PASSWORD_MAX, ACT_PASSWORD_DONE)
        .map_err(refused_text)?;
    *OPEN.borrow_mut() = Some(req);
    Ok(())
}

/// \brief Pushes the terminal canvas with its footer.
/// \return Columns and rows of the body.
fn show_terminal(title: &str) -> Result<(u16, u16)> {
    canvas::push(title, ACT_TERM_KEY, 0)?;
    canvas::set_long_press_action(ACT_TERM_LONG)?;
    let gen = next_term_gen(*TERM_GEN.borrow());
    *TERM_GEN.borrow_mut() = gen;
    let (hide, show) = term_hooks(gen);
    ui::set_view_lifecycle(hide, show)?;
    canvas::set_footer(tr("hint_term"))?;
    let (w, h) = canvas::body_size()?;
    let text_w = w.saturating_sub(TEXT_X as u16);
    Ok(((text_w / CHAR_W).max(1), (h / CHAR_H).max(1)))
}

/// \brief Shows the terminal canvas of a running session again.
fn reattach(c: &mut Conn) -> Result<()> {
    if c.on_canvas {
        return Ok(());
    }
    let (_, rows) = show_terminal(&c.name)?;
    c.rows = usize::from(rows);
    c.on_canvas = true;
    c.hidden = false;
    c.footer = Some(tr("hint_term").to_string());
    draw(c)
}

/// \brief Opens the terminal and the session; the TCP connect follows on the
/// next tick. `Err` is the text for the user.
fn connect(req: OpenReq, password: Option<Zeroizing<String>>) -> core::result::Result<(), String> {
    let p = slot_profile(req.slot).ok_or_else(|| tr("err_profile").to_string())?;
    let key = resolve_key(&p.login)?;
    let auth = match &key {
        Some(k) => Auth::Key(k.ssh_public_key_blob()),
        None => Auth::Password(password),
    };
    let (cols, rows) = show_terminal(&p.name).map_err(refused_text)?;
    let gateway = req.gateway.is_some();
    let size = req.gateway.unwrap_or((cols, rows));
    let term = if gateway { TERM_GATEWAY } else { TERM_CANVAS };
    let lock = Subscription::new(event::SYSTEM_LOCK, ACT_LOCKED)
        .map_err(|e| log::error(TAG, &format!("lock event: {e:?}")))
        .ok();
    let mut conn = Conn {
        tcp: None,
        connect_pending: true,
        session: Session::new(&p.user, auth, term, size.0.into(), size.1.into()),
        slot: req.slot,
        name: p.name.clone(),
        host: p.host.clone(),
        port: p.port,
        key,
        gateway,
        term,
        size,
        filter: AnsiFilter::new(),
        screen: Screen::new(cols.into()),
        rows: rows.into(),
        modifier: Modifier::None,
        last_line: String::new(),
        pending_fp: None,
        signing: false,
        sign_retry: None,
        phase_ms: time::uptime_ms(),
        on_canvas: true,
        hidden: false,
        footer: Some(tr("hint_term").to_string()),
        closed: None,
        out: VecDeque::new(),
        lost: 0,
        undrawn_since: None,
        last_change_ms: 0,
        resident: Some(Residency::hold()),
        _lock: lock,
    };
    conn.screen
        .write(format!("{} {}:{}\r\n", tr("connecting"), p.host, p.port).as_bytes());
    log::if_err(TAG, draw(&mut conn));
    *CONN.borrow_mut() = Some(conn);
    Ok(())
}

fn with_conn(f: impl FnOnce(&mut Conn)) -> Result<()> {
    if let Some(c) = CONN.borrow_mut().as_mut() {
        f(c);
    }
    Ok(())
}

fn close(c: &mut Conn, why: String) {
    c.screen.write(b"\r\n");
    c.screen.write_words(&format!("[{why}]"));
    c.screen.write(b"\r\n");
    c.closed = Some(why);
    c.tcp = None;
    c.pending_fp = None;
    c.signing = false;
    c.sign_retry = None;
    c.resident = None;
}

/// \brief Ends the session; takes its terminal canvas off the stack.
fn end_session() -> Result<()> {
    let on_canvas = CONN.borrow_mut().take().is_some_and(|c| c.on_canvas);
    if on_canvas {
        ui::pop_to_plugin()?;
        render_list()?;
    }
    Ok(())
}

fn send(c: &mut Conn, bytes: &[u8]) {
    if c.closed.is_some() {
        return;
    }
    if let Err(e) = c.session.send(bytes) {
        log::error(TAG, &format!("send: {}", e.0));
        log::if_err(
            TAG,
            ui::push_toast(tr("not_sent"), ui::UI_ICON_ALERT, TOAST_MS),
        );
    }
}

fn socket_error_key(e: Error) -> &'static str {
    match e {
        Error::NotFound => "err_dns",
        Error::Timeout => "timeout",
        Error::Generic => "err_refused",
        _ => "err_net",
    }
}

fn pump(now: u64) -> Result<()> {
    let mut guard = CONN.borrow_mut();
    let Some(c) = guard.as_mut() else {
        return Ok(());
    };
    if c.connect_pending {
        c.connect_pending = false;
        match TcpStream::connect(&c.host, c.port, CONNECT_TIMEOUT_MS) {
            Ok(tcp) => c.tcp = Some(tcp),
            Err(e) => close(
                c,
                format!("{}: {}", tr("connect_failed"), tr(socket_error_key(e))),
            ),
        }
        c.phase_ms = time::uptime_ms();
    }
    if let Some(r) = c.sign_retry.take_if(|r| now >= r.next) {
        request_sign(c, r.msg, Some(r.since));
    }
    let waiting_for_login =
        c.closed.is_none() && !c.session.is_authenticated() && c.pending_fp.is_none() && !c.signing;
    if waiting_for_login && now.saturating_sub(c.phase_ms) > HANDSHAKE_TIMEOUT_MS {
        close(c, tr("timeout").to_string());
    }
    if c.closed.is_none() {
        pump_socket(c, time::uptime_ms());
    }
    let now = time::uptime_ms();
    if c.screen.take_dirty() {
        c.undrawn_since.get_or_insert(now);
        c.last_change_ms = now;
    }
    let due = c.undrawn_since.is_some_and(|since| {
        now.saturating_sub(c.last_change_ms) >= REDRAW_QUIET_MS
            || now.saturating_sub(since) >= REDRAW_MAX_MS
    });
    if due && c.on_canvas {
        c.undrawn_since = None;
        draw(c)?;
    }
    Ok(())
}

/// \brief Reads the socket, runs the session and writes its output until no
/// byte arrives or the tick budget is spent.
fn pump_socket(c: &mut Conn, start: u64) {
    let mut buf = [0u8; IO_CHUNK];
    for _ in 0..READS_PER_TICK {
        let room = c.session.rx_room().min(IO_CHUNK);
        let Some(tcp) = c.tcp.as_ref() else { return };
        let got = if room == 0 {
            0
        } else {
            match tcp.read(&mut buf[..room], READ_TIMEOUT_MS) {
                Ok(0) => {
                    run_session(c);
                    if c.closed.is_none() {
                        close(c, tr("closed").to_string());
                    }
                    return;
                }
                Ok(n) => {
                    c.session.input(&buf[..n]);
                    n
                }
                Err(Error::Timeout) => 0,
                Err(e) => {
                    log::error(TAG, &format!("read: {e:?}"));
                    return close(c, tr("closed").to_string());
                }
            }
        };
        run_session(c);
        flush_output(c);
        if got == 0
            || c.closed.is_some()
            || time::uptime_ms().saturating_sub(start) >= TICK_BUDGET_MS
        {
            return;
        }
    }
}

/// \brief Handles the session's events and takes its shell output.
fn run_session(c: &mut Conn) {
    let mut term = Vec::new();
    while c.closed.is_none() {
        let Some(ev) = c.session.poll(&mut term) else {
            break;
        };
        on_session_event(c, ev);
    }
    if !term.is_empty() {
        let mut text = Vec::new();
        c.filter.feed(&term, &mut text);
        c.screen.write(&text);
        c.out.extend(&term);
        let over = c.out.len().saturating_sub(OUT_MAX);
        if over > 0 {
            c.out.drain(..over);
            c.lost += over;
        }
    }
}

fn flush_output(c: &mut Conn) {
    let mut buf = [0u8; IO_CHUNK];
    loop {
        let n = c.session.output(&mut buf);
        if n == 0 {
            return;
        }
        let Some(tcp) = c.tcp.as_ref() else { return };
        let mut off = 0;
        while off < n {
            match tcp.write(&buf[off..n], WRITE_TIMEOUT_MS) {
                Ok(0) | Err(_) => return close(c, tr("closed").to_string()),
                Ok(w) => off += w,
            }
        }
    }
}

fn on_session_event(c: &mut Conn, ev: SessionEvent) {
    match ev {
        SessionEvent::HostKey { algo, fp } => {
            match known_hosts::check(&NvsKv, &c.host, c.port, &fp) {
                HostKeyStatus::Known => c.session.answer_hostkey(true),
                HostKeyStatus::Changed(old) => {
                    c.session.answer_hostkey(false);
                    let old_text = known_hosts::fingerprint_text(&old);
                    let new_text = known_hosts::fingerprint_text(&fp);
                    let body = format!(
                        "{}\n{} {old_text}\n{} {new_text}",
                        tr("key_changed_body"),
                        tr("key_old"),
                        tr("key_new"),
                    );
                    log::if_err(TAG, ui::push_info(tr("key_changed_title"), body));
                    describe_top(&[(tr("key_old"), &old_text), (tr("key_new"), &new_text)]);
                    close(c, tr("key_changed_title").to_string());
                }
                HostKeyStatus::Unknown => {
                    c.pending_fp = Some(fp);
                    let fp_text = known_hosts::fingerprint_text(&fp);
                    let text = format!("{}\n{algo}\n{fp_text}", tr("trust"));
                    if let Err(e) = ui::push_confirm(text, ui::UI_ICON_ALERT, ACT_HOSTKEY_CONFIRM) {
                        close(c, refused_text(e));
                    } else {
                        describe_top(&[(tr("a11y_fingerprint"), &fp_text)]);
                    }
                }
            }
        }
        SessionEvent::SignRequest(msg) => request_sign(c, msg, None),
        SessionEvent::Authenticated => {}
        SessionEvent::AuthFailed => {
            let key = if c.key.is_some() {
                "key_rejected"
            } else {
                "login_failed"
            };
            close(c, tr(key).to_string())
        }
        SessionEvent::Closed(CloseReason::Exited(code)) => {
            close(c, format!("{} ({code})", tr("closed")))
        }
        SessionEvent::Closed(CloseReason::Remote) => close(c, tr("closed").to_string()),
        SessionEvent::Closed(CloseReason::Error(f)) => close(c, failure_text(&f)),
    }
}

fn failure_text(f: &Failure) -> String {
    match f {
        Failure::PasswordNotOffered => tr("err_no_password").to_string(),
        Failure::KeyNotOffered => tr("err_no_key_login").to_string(),
        Failure::KeyUnusable => tr("err_key_type").to_string(),
        Failure::NoCommonAlgorithm(kind) => format!("{} ({kind})", tr("err_no_algo")),
        Failure::HostKeyChanged => tr("key_changed_title").to_string(),
        Failure::HostKeyRejected => tr("rejected").to_string(),
        Failure::Protocol(text) => format!("{}: {text}", tr("err_protocol")),
    }
}

/// \brief Asks the badge to sign the login with the profile's key; the
/// outcome arrives as `ACT_SIGN_DONE`. A busy badge is asked again every
/// `SIGN_RETRY_MS` until `SIGN_RETRY_FOR_MS` after `since`, the uptime of the
/// first busy refusal.
fn request_sign(c: &mut Conn, msg: Vec<u8>, since: Option<u64>) {
    let r = match &c.key {
        Some(k) => key_access::sign(k, &msg, ACT_SIGN_DONE),
        None => Err(Error::Generic),
    };
    let now = time::uptime_ms();
    match r {
        Ok(()) => c.signing = true,
        Err(Error::Busy) => {
            let since = since.unwrap_or(now);
            if now.saturating_sub(since) < SIGN_RETRY_FOR_MS {
                c.sign_retry = Some(SignRetry {
                    msg,
                    since,
                    next: now + SIGN_RETRY_MS,
                });
            } else {
                close(c, tr("badge_busy").to_string());
            }
        }
        Err(Error::Cooldown) => close(c, tr("sign_cooldown").to_string()),
        Err(e) => {
            log::error(TAG, &format!("sign: {e:?}"));
            close(c, tr("sign_failed").to_string());
        }
    }
}

fn sign_text(o: &SignOutcome) -> &'static str {
    tr(match o {
        SignOutcome::Declined => "sign_declined",
        SignOutcome::Cancelled => "sign_cancelled",
        SignOutcome::PinBlocked => "sign_blocked",
        SignOutcome::Timeout => "sign_timeout",
        SignOutcome::Signed(_) | SignOutcome::Failed => "sign_failed",
    })
}

fn sign_done(status: u32) -> Result<()> {
    let outcome = key_access::sign_result()
        .unwrap_or_else(|_| SignOutcome::from_status(status).unwrap_or(SignOutcome::Failed));
    with_conn(|c| {
        if !c.signing {
            return;
        }
        c.signing = false;
        c.phase_ms = time::uptime_ms();
        match (&outcome, &c.key) {
            (SignOutcome::Signed(sig), Some(k)) => {
                let blob = sig.ssh_signature_blob(k.algo);
                c.session.answer_sign(blob);
            }
            _ => close(c, sign_text(&outcome).to_string()),
        }
    })
}

fn hostkey_answer(accept: bool) -> Result<()> {
    with_conn(|c| {
        let Some(fp) = c.pending_fp.take() else {
            return;
        };
        if accept {
            if known_hosts::remember(&mut NvsKv, &c.host, c.port, &fp).is_err() {
                log::error(TAG, "host key not stored");
            }
            c.session.answer_hostkey(true);
            c.phase_ms = time::uptime_ms();
        } else {
            c.session.answer_hostkey(false);
            close(c, tr("rejected").to_string());
        }
    })
}

// ---- Terminal ---------------------------------------------------------------

fn term_key(key: u8, long: bool) -> Result<()> {
    let closed = CONN
        .borrow()
        .as_ref()
        .map(|c| c.closed.is_some())
        .unwrap_or(true);
    if closed {
        return if key == b'N' && !long {
            end_session()
        } else {
            Ok(())
        };
    }
    let Some(action) = keys::keypad(key, long) else {
        return Ok(());
    };
    match action {
        KeyAction::LineInput => {
            let m = CONN
                .borrow()
                .as_ref()
                .map(|c| c.modifier)
                .unwrap_or(Modifier::None);
            if m == Modifier::None {
                ui::push_t9_input(tr("line"), None, LINE_MAX, ACT_LINE_DONE)
            } else {
                ui::push_t9_input(
                    &format!("{} + ?", m.label()),
                    None,
                    MOD_CHAR_MAX,
                    ACT_MODCHAR_DONE,
                )
            }
        }
        KeyAction::Menu | KeyAction::SpecialMenu => term_menu(0),
        KeyAction::RepeatLine => with_conn(|c| {
            let mut bytes = c.last_line.clone().into_bytes();
            bytes.push(b'\r');
            send(c, &bytes);
        }),
        KeyAction::CycleModifier => {
            with_conn(|c| c.modifier = c.modifier.next())?;
            redraw_now()
        }
        KeyAction::Send(bytes) => with_conn(|c| send(c, bytes)),
        KeyAction::Arrow(a) => with_conn(|c| {
            let bytes = keys::arrow(a, c.filter.app_cursor());
            send(c, bytes);
        }),
        KeyAction::ScrollPage(dir) => {
            with_conn(|c| c.screen.scroll_by(dir as isize * c.rows as isize))?;
            redraw_now()
        }
    }
}

/// \brief Terminal menu page whose special keys start at `start`; the first
/// page also holds Disconnect and Line without Enter.
fn term_menu(start: usize) -> Result<()> {
    let mut b = ui::ContextMenuBuilder::new(tr("keys")).on_select(ACT_TERM_MENU_PICK);
    let (reserved, max) = if start == 0 {
        b = b
            .item(tr("menu_disconnect"), TM_DISCONNECT, ui::UI_ICON_NONE)
            .item(tr("menu_line_raw"), TM_LINE_RAW, ui::UI_ICON_NONE);
        (2, MENU_MAIN_MAX)
    } else {
        (0, MENU_MAX)
    };
    let (end, more) = keys::menu_page(start, reserved, max);
    for (i, s) in SPECIALS.iter().enumerate().take(end).skip(start) {
        b = b.item(s.label, i as u32, ui::UI_ICON_NONE);
    }
    if more {
        b = b.item(tr("menu_more"), TM_PAGE + end as u32, ui::UI_ICON_NONE);
    }
    b.push()
}

fn term_menu_pick(item: u32) -> Result<()> {
    match item {
        TM_DISCONNECT => {
            ui::push_confirm(tr("disconnect"), ui::UI_ICON_ALERT, ACT_DISCONNECT_CONFIRM)
        }
        TM_LINE_RAW => ui::push_t9_input(tr("line_raw"), None, LINE_MAX, ACT_LINE_RAW_DONE),
        i if i >= TM_PAGE => term_menu((i - TM_PAGE) as usize),
        i => with_conn(|c| {
            if let Some(s) = SPECIALS.get(i as usize) {
                send(c, s.bytes);
            }
        }),
    }
}

fn redraw_now() -> Result<()> {
    let mut guard = CONN.borrow_mut();
    match guard.as_mut() {
        Some(c) => draw(c),
        None => Ok(()),
    }
}

fn footer_text(c: &Conn) -> String {
    match &c.closed {
        Some(_) => tr("hint_closed").to_string(),
        None if c.modifier != Modifier::None => {
            format!("[{}] {}", c.modifier.label(), tr("hint_mod"))
        }
        None => tr("hint_term").to_string(),
    }
}

/// \brief Draws the screen; sets the footer only while the canvas is on top.
fn draw(c: &mut Conn) -> Result<()> {
    if !c.on_canvas {
        return Ok(());
    }
    canvas::clear()?;
    canvas::set_font(canvas::FONT_BUILTIN)?;
    for (i, line) in c.screen.visible(c.rows).iter().enumerate() {
        canvas::draw_text(TEXT_X, (i as u16 * CHAR_H) as i16, line)?;
    }
    let footer = footer_text(c);
    if !c.hidden && c.footer.as_deref() != Some(footer.as_str()) {
        match canvas::set_footer(&footer) {
            Ok(()) => c.footer = Some(footer),
            // Another view is on top of the canvas.
            Err(Error::NotFound) => c.footer = None,
            Err(e) => {
                log::error(TAG, &format!("footer: {e:?}"));
                c.footer = None;
            }
        }
    }
    canvas::commit(false)
}

// ---- Command line -----------------------------------------------------------

#[no_mangle]
pub extern "C" fn plugin_on_cmd(len: u32) -> i32 {
    cmd::handle(len, |line| {
        let result = cli::parse(line)
            .map_err(|e| e.reason().to_string())
            .and_then(run_cmd);
        match result {
            Ok(lines) => lines.iter().try_for_each(|l| cmd::reply_line(l)),
            Err(reason) => {
                cmd::reply_line(&format!("{} ERR {reason}", cli::PREFIX))?;
                Err(Error::InvalidArg)
            }
        }
    })
}

type CmdResult = core::result::Result<Vec<String>, String>;

const NO_SESSION: &str = "no session";

fn ok_reply() -> Vec<String> {
    vec![format!("{} OK", cli::PREFIX)]
}

/// \brief Run one command; `Err` is the failure reason. No command waits for
/// the network: `open` starts the connect, the tick does the rest.
fn run_cmd(c: Cmd) -> CmdResult {
    let p = cli::PREFIX;
    match c {
        Cmd::Profiles => {
            let all = profile::load_all(&NvsKv);
            let mut out: Vec<String> = all
                .iter()
                .map(|(slot, pr)| {
                    let login = match &pr.login {
                        Login::Password => "password",
                        Login::Key {
                            source: KeySource::GpgAut,
                            ..
                        } => "gpg",
                        Login::Key {
                            source: KeySource::Fido2,
                            ..
                        } => "fido2",
                    };
                    format!("{p} {slot} {} {login} {}", pr.target(), pr.name)
                })
                .collect();
            out.push(format!("{p} END {}", all.len()));
            Ok(out)
        }
        Cmd::Keys => {
            let keys = key_access::list().map_err(list_refused_text)?;
            let mut out: Vec<String> = keys
                .iter()
                .map(|k| {
                    format!(
                        "{p} KEY {} {} {}",
                        k.index,
                        source_name(k.source),
                        key_line(k)
                    )
                })
                .collect();
            out.push(format!("{p} END {}", keys.len()));
            Ok(out)
        }
        Cmd::Open(name, size) => {
            let busy = OPEN.borrow().is_some()
                || CONN.borrow().as_ref().is_some_and(|c| c.closed.is_none());
            if busy {
                return Err("session open".into());
            }
            let slot = find_slot(&name).ok_or("no such profile")?;
            end_session().map_err(refused_text)?;
            start_open(OpenReq {
                slot,
                gateway: Some(size.unwrap_or(cli::DEFAULT_SIZE)),
            })?;
            Ok(ok_reply())
        }
        Cmd::Status => Ok(status_lines()),
        Cmd::Send(bytes) => send_cmd(|_| bytes),
        Cmd::Key(NamedKey::Bytes(bytes)) => send_cmd(|_| bytes),
        Cmd::Key(NamedKey::Arrow(a)) => {
            send_cmd(|c| keys::arrow(a, c.filter.app_cursor()).to_vec())
        }
        Cmd::Out(max) => {
            let mut guard = CONN.borrow_mut();
            let c = guard.as_mut().ok_or(NO_SESSION)?;
            let mut out = Vec::new();
            if c.lost > 0 {
                out.push(format!("{p} LOST {}", core::mem::take(&mut c.lost)));
            }
            let used: usize = out.iter().map(|l| l.len() + 1).sum();
            out.extend(cli::drain_out(
                &mut c.out,
                max.unwrap_or(usize::MAX),
                cmd::REPLY_MAX - used,
            ));
            if let (true, Some(why)) = (c.out.is_empty(), &c.closed) {
                out.push(format!("{p} CLOSED {why}"));
            }
            Ok(out)
        }
        Cmd::Close => {
            if CONN.borrow().is_none() {
                return Err(NO_SESSION.into());
            }
            log::if_err(TAG, end_session());
            Ok(ok_reply())
        }
    }
}

/// \brief Profile slot of a slot number or a profile name.
fn find_slot(name: &str) -> Option<usize> {
    let all = profile::load_all(&NvsKv);
    let by_slot = name
        .parse::<usize>()
        .ok()
        .filter(|n| all.iter().any(|(s, _)| s == n));
    by_slot.or_else(|| all.iter().find(|(_, pr)| pr.name == name).map(|(s, _)| *s))
}

/// \brief Queues the bytes `f` makes for the running shell.
fn send_cmd(f: impl FnOnce(&Conn) -> Vec<u8>) -> CmdResult {
    let mut guard = CONN.borrow_mut();
    let c = guard.as_mut().ok_or(NO_SESSION)?;
    if let Some(why) = &c.closed {
        return Err(format!("closed: {why}"));
    }
    let bytes = f(c);
    c.session
        .send(&bytes)
        .map_err(|e| format!("not sent: {}", e.0))?;
    Ok(vec![format!("{} OK {}", cli::PREFIX, bytes.len())])
}

fn status_lines() -> Vec<String> {
    let p = cli::PREFIX;
    if let Some(req) = OPEN.borrow().as_ref() {
        return vec![
            format!("{p} STATE password"),
            format!(
                "{p} PROFILE {} {}",
                req.slot,
                slot_profile(req.slot).map(|pr| pr.name).unwrap_or_default()
            ),
        ];
    }
    let guard = CONN.borrow();
    let Some(c) = guard.as_ref() else {
        return vec![format!("{p} STATE idle")];
    };
    let state = if c.closed.is_some() {
        "closed"
    } else if c.tcp.is_none() {
        "connecting"
    } else if c.pending_fp.is_some() {
        "hostkey"
    } else if c.signing {
        "signing"
    } else if c.session.shell_open() {
        "open"
    } else {
        "login"
    };
    let mut out = vec![
        format!("{p} STATE {state}"),
        format!("{p} PROFILE {} {}", c.slot, c.name),
        format!("{p} TERM {} {}x{}", c.term, c.size.0, c.size.1),
        format!("{p} BUFFER {} LOST {}", c.out.len(), c.lost),
    ];
    if let Some(why) = &c.closed {
        out.push(format!("{p} REASON {why}"));
    }
    out
}
