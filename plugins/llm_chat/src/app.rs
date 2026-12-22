//! \file
//! \brief Badge glue: chat list, chat canvas, settings, HTTP requests and the
//! lifecycle exports.

use crate::actions::*;
use crate::agent::{self, AgentCmd};
use crate::api::{self, Failure};
use crate::chat::{self, Chat, Line, Wrapped};
use crate::config::{self, Config, MAX_TOKENS_LIMIT, TEMP_SLIDER_MAX, TEMP_UNSET};
use crate::index::{self, Index};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use cdc_badge_plugin::{
    canvas, cmd, fs, http, i18n, log, nvs, plugin_main, rmem, ui, Error, PluginCell, Result,
};

plugin_main!();

const TAG: &str = "llm_chat";
const NVS_CONFIG: &str = "config";
const NVS_INDEX: &str = "index";
const NVS_VALUE_MAX: usize = 2048;
const KEY_SLOT: &str = "llm_key";
/// Longest T9 entry the host takes, in bytes.
const INPUT_MAX: u16 = 320;
const ENDPOINT_MAX: u16 = 200;
const MODEL_MAX: u16 = 128;
/// Size a chat file is trimmed to; the same history is sent.
const CHAT_BUDGET: usize = 32 * 1024;
/// Largest file the host writes.
const CHAT_READ_MAX: usize = 128 * 1024;
const RESPONSE_MAX: usize = 64 * 1024;
const MODELS_RESPONSE_MAX: usize = 128 * 1024;
const LIST_FILES_MAX: usize = 4096;
/// Per network operation; the host caps a whole request at 60 s.
const HTTP_TIMEOUT_MS: u32 = 30_000;
const HTTP_UNAUTHORIZED: i32 = 401;
const MAX_TOKENS_STEP: i32 = 64;
const CHAR_W: u16 = 6;
const LINE_H: u16 = 10;
/// Left edge of canvas text; the display loses the pixel column at x = 0.
const TEXT_X: i16 = 2;
const SUMMARY_CHARS: usize = 20;
const ERROR_CHARS: usize = 120;
const TOAST_MS: u16 = 2500;
const ERROR_TOAST_MS: u16 = 5000;

const KEY_Y: u32 = b'Y' as u32;
const KEY_N: u32 = b'N' as u32;
const KEY_UP: u32 = b'2' as u32;
const KEY_DOWN: u32 = b'8' as u32;
const KEY_MENU: u32 = b'3' as u32;

/// \brief The chat on the canvas. `id` is `None` until its first answer
///        round saves it.
struct Open {
    id: Option<u32>,
    view: Wrapped,
    /// Display lines scrolled up from the newest.
    scroll: usize,
}

static OPEN: PluginCell<Option<Open>> = PluginCell::new(None);
/// A question waits for the next tick to be sent, after the canvas showed it.
static PENDING: PluginCell<bool> = PluginCell::new(false);
static MENU_ID: PluginCell<u32> = PluginCell::new(ITEM_NEW);
static MODELS: PluginCell<Vec<String>> = PluginCell::new(Vec::new());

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
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    *OPEN.borrow_mut() = None;
    PENDING.set(false);
    MODELS.borrow_mut().clear();
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_tick(_uptime_ms: u64) -> i32 {
    if PENDING.get() {
        PENDING.set(false);
        log::if_err(TAG, complete());
    }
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
        ACT_LIST_SELECT if data == ITEM_NEW => new_chat(),
        ACT_LIST_SELECT => open_chat(data),
        ACT_LIST_MENU => list_menu(data),
        ACT_LIST_MENU_PICK => list_menu_pick(data),
        ACT_DELETE_CONFIRM if confirmed => delete_chat(MENU_ID.get()),
        ACT_CHAT_KEY => chat_key(data),
        ACT_ASK_DONE if confirmed => ask_done(false),
        ACT_EDIT_DONE if confirmed => ask_done(true),
        ACT_CHAT_MENU_PICK => chat_menu_pick(data),
        ACT_CLEAR_CONFIRM if confirmed => clear_chat(),
        ACT_SETTINGS_SELECT => settings_select(data),
        ACT_ENDPOINT_DONE if confirmed => endpoint_done(),
        ACT_KEY_DONE if confirmed => key_done(),
        ACT_MODEL_PICK => model_pick(data),
        ACT_MODEL_DONE if confirmed => {
            let model = input_text(MODEL_MAX)?;
            update_config(|c| c.model = model)
        }
        ACT_SYSTEM_DONE if confirmed => {
            let system = input_text(INPUT_MAX)?;
            update_config(|c| c.system = system)
        }
        ACT_MAX_TOKENS_DONE if confirmed => match ui::consume_input_int()? {
            Some(v) => update_config(|c| c.max_tokens = v.clamp(0, MAX_TOKENS_LIMIT as i32) as u32),
            None => Ok(()),
        },
        ACT_TEMP_DONE if confirmed => match ui::consume_input_int()? {
            Some(v) => update_config(|c| c.temp_x10 = config::temp_from_slider(v)),
            None => Ok(()),
        },
        ACT_RESET_CONFIRM if confirmed => reset_all(),
        _ => Ok(()),
    }
}

fn tr(key: &str) -> &'static str {
    i18n::tr_key(key)
}

fn toast(key: &str, icon: u8) -> Result<()> {
    ui::push_toast(tr(key), icon, TOAST_MS)
}

/// \brief Confirmed T9 text, trimmed; empty when nothing is pending.
fn input_text(max: u16) -> Result<String> {
    Ok(ui::consume_input_text(max as usize)?
        .map(|t| t.trim().to_string())
        .unwrap_or_default())
}

fn shorten(text: &str, chars: usize) -> String {
    let mut out: String = text.chars().take(chars).collect();
    if text.chars().nth(chars).is_some() {
        out.push_str("...");
    }
    out
}

// ---- Storage ----------------------------------------------------------------

fn load_config() -> Result<Config> {
    Ok(nvs::get_blob(NVS_CONFIG, NVS_VALUE_MAX)?
        .map(|b| Config::decode(&b))
        .unwrap_or_default())
}

fn load_index() -> Result<Index> {
    Ok(nvs::get_blob(NVS_INDEX, NVS_VALUE_MAX)?
        .map(|b| Index::decode(&b))
        .unwrap_or_default())
}

fn save_index(idx: &Index) -> Result<()> {
    nvs::set_blob(NVS_INDEX, &idx.encode())
}

fn api_key() -> Option<String> {
    let bytes = rmem::read(KEY_SLOT, rmem::slot_size() as usize).ok()?;
    String::from_utf8(bytes).ok().filter(|k| !k.is_empty())
}

/// \brief Write a chat to its file and move it to the top of the list; a
///        new chat (`id` `None`) gets its id here.
/// \return The text key of the failure.
fn save_chat(id: &mut Option<u32>, chat: &mut Chat) -> core::result::Result<u32, &'static str> {
    let bytes = chat.encode_within(CHAT_BUDGET);
    let mut idx = load_index().map_err(|_| "save_failed")?;
    let chat_id = match *id {
        Some(n) => n,
        None => idx.add(&chat.title).ok_or("full")?,
    };
    *id = Some(chat_id);
    idx.touch(chat_id, &chat.title);
    let saved = fs::write(&index::file_name(chat_id), &bytes).and_then(|()| save_index(&idx));
    if let Err(e) = saved {
        log::error(TAG, &format!("save chat {chat_id}: {e:?}"));
        return Err("save_failed");
    }
    Ok(chat_id)
}

// ---- Chat list --------------------------------------------------------------

fn render_list() -> Result<()> {
    let idx = load_index()?;
    let mut b = ui::ListBuilder::new(i18n::tr_meta("name"))
        .on_select(ACT_LIST_SELECT)
        .on_menu(ACT_LIST_MENU)
        .item(tr("new_chat"), ITEM_NEW, ui::UI_ICON_PLAY);
    for e in &idx.chats {
        let title = if e.title.is_empty() {
            tr("untitled")
        } else {
            e.title.as_str()
        };
        b = b.item(title, e.id, ui::UI_ICON_NONE);
    }
    b.replace()?;
    ui::set_footer(tr("hint_list"))
}

fn list_menu(item: u32) -> Result<()> {
    MENU_ID.set(item);
    let mut b = ui::ContextMenuBuilder::new(i18n::tr_meta("name")).on_select(ACT_LIST_MENU_PICK);
    if item != ITEM_NEW {
        b = b.item(tr("menu_delete"), LM_DELETE, ui::UI_ICON_REMOVE);
    }
    b.item(tr("menu_settings"), LM_SETTINGS, ui::UI_ICON_TASK)
        .push()
}

fn list_menu_pick(item: u32) -> Result<()> {
    match item {
        LM_DELETE => ui::push_confirm(tr("delete_confirm"), ui::UI_ICON_ALERT, ACT_DELETE_CONFIRM),
        LM_SETTINGS => open_settings(),
        _ => Ok(()),
    }
}

fn delete_chat(id: u32) -> Result<()> {
    remove_chat(id)?;
    render_list()
}

/// \brief Delete a chat's file and its list entry.
fn remove_chat(id: u32) -> Result<()> {
    match fs::remove(&index::file_name(id)) {
        Ok(()) | Err(Error::NotFound) => {}
        Err(e) => log::error(TAG, &format!("remove chat {id}: {e:?}")),
    }
    let mut idx = load_index()?;
    idx.remove(id);
    save_index(&idx)
}

fn new_chat() -> Result<()> {
    if !load_config()?.is_ready() {
        toast("not_configured", ui::UI_ICON_ALERT)?;
        return open_settings();
    }
    if load_index()?.is_full() {
        return toast("full", ui::UI_ICON_ALERT);
    }
    show_chat(Open {
        id: None,
        view: Wrapped::default(),
        scroll: 0,
    })?;
    ask(None, ACT_ASK_DONE)
}

fn open_chat(id: u32) -> Result<()> {
    let chat = fs::read(&index::file_name(id), CHAT_READ_MAX)?.and_then(|b| Chat::decode(&b));
    let Some(chat) = chat else {
        return toast("load_failed", ui::UI_ICON_ERROR);
    };
    show_chat(Open {
        id: Some(id),
        view: Wrapped::new(chat),
        scroll: 0,
    })
}

// ---- Chat canvas ------------------------------------------------------------

fn show_chat(open: Open) -> Result<()> {
    let title = if open.view.chat().title.is_empty() {
        tr("untitled")
    } else {
        open.view.chat().title.as_str()
    };
    canvas::push(title, ACT_CHAT_KEY, 0)?;
    canvas::set_footer(tr("hint_chat"))?;
    *OPEN.borrow_mut() = Some(open);
    draw()
}

/// \brief Text columns and rows of the canvas body.
fn grid() -> Result<(usize, usize)> {
    let (w, h) = canvas::body_size()?;
    Ok((
        usize::from(w.saturating_sub(TEXT_X as u16) / CHAR_W).max(1),
        usize::from(h / LINE_H).max(1),
    ))
}

fn chat_lines(view: &mut Wrapped, cols: usize) -> (&Chat, &[Line]) {
    view.lines(cols, tr("you"), tr("ai"))
}

/// \brief Draw the visible page of the open chat bottom-anchored, newest at
///        the bottom, with a placeholder line while a question waits for its
///        answer.
fn draw() -> Result<()> {
    let (cols, rows) = grid()?;
    let (_, h) = canvas::body_size()?;
    let mut open = OPEN.borrow_mut();
    let Some(o) = open.as_mut() else {
        return Ok(());
    };
    let (_, lines) = chat_lines(&mut o.view, cols);
    let waiting = format!("{}: ...", tr("ai"));
    let pending: &[&str] = if PENDING.get() { &["", &waiting] } else { &[] };
    let total = lines.len() + pending.len();
    canvas::clear()?;
    if total == 0 {
        canvas::draw_text(TEXT_X, 2, tr("no_messages"))?;
        return canvas::commit(false);
    }
    o.scroll = o.scroll.min(total.saturating_sub(rows));
    let end = total - o.scroll;
    let start = end.saturating_sub(rows);
    for i in start..end {
        let text = match lines.get(i) {
            Some(line) => line.text.as_str(),
            None => pending[i - lines.len()],
        };
        let y = h as i16 - ((end - i) as i16) * LINE_H as i16;
        canvas::draw_text(TEXT_X, y, text)?;
    }
    canvas::commit(false)
}

fn chat_key(key: u32) -> Result<()> {
    if PENDING.get() {
        return Ok(());
    }
    match key {
        KEY_Y => ask(None, ACT_ASK_DONE),
        KEY_N => {
            ui::pop()?;
            *OPEN.borrow_mut() = None;
            render_list()
        }
        KEY_UP | KEY_DOWN => {
            let page = grid()?.1.saturating_sub(1).max(1);
            if let Some(o) = OPEN.borrow_mut().as_mut() {
                o.scroll = if key == KEY_UP {
                    o.scroll + page
                } else {
                    o.scroll.saturating_sub(page)
                };
            }
            draw()
        }
        KEY_MENU => ui::ContextMenuBuilder::new(tr("menu_chat"))
            .on_select(ACT_CHAT_MENU_PICK)
            .item(tr("menu_show"), CM_SHOW, ui::UI_ICON_PARAGRAPH)
            .item(tr("menu_regenerate"), CM_REGENERATE, ui::UI_ICON_PLAY)
            .item(tr("menu_edit"), CM_EDIT, ui::UI_ICON_NOTES)
            .item(tr("menu_clear"), CM_CLEAR, ui::UI_ICON_REMOVE)
            .push(),
        _ => Ok(()),
    }
}

fn ask(initial: Option<&str>, action: u32) -> Result<()> {
    ui::push_t9_input(tr("ask_prompt"), initial, INPUT_MAX, action)
}

/// \brief A typed question: append it (replacing the last question when
///        `edit`) and send it on the next tick.
fn ask_done(edit: bool) -> Result<()> {
    let text = input_text(INPUT_MAX)?;
    if text.is_empty() {
        return Ok(());
    }
    if let Some(o) = OPEN.borrow_mut().as_mut() {
        let chat = o.view.chat_mut();
        if edit {
            chat.take_last_question();
        }
        chat.push_user(&text);
        o.scroll = 0;
    }
    send()
}

fn send() -> Result<()> {
    PENDING.set(true);
    draw()
}

fn chat_menu_pick(item: u32) -> Result<()> {
    match item {
        CM_SHOW => show_answer(),
        CM_REGENERATE => {
            let ready = OPEN.borrow_mut().as_mut().is_some_and(|o| {
                let chat = o.view.chat_mut();
                chat.drop_last_answer();
                chat.ends_with_question()
            });
            if ready {
                send()
            } else {
                toast("nothing_to_send", ui::UI_ICON_INFO)
            }
        }
        CM_EDIT => {
            let question = OPEN
                .borrow()
                .as_ref()
                .and_then(|o| o.view.chat().last_question().map(String::from));
            match question {
                Some(q) => ask(
                    Some(chat::truncate_bytes(&q, INPUT_MAX as usize)),
                    ACT_EDIT_DONE,
                ),
                None => toast("nothing_to_send", ui::UI_ICON_INFO),
            }
        }
        CM_CLEAR => ui::push_confirm(tr("clear_confirm"), ui::UI_ICON_ALERT, ACT_CLEAR_CONFIRM),
        _ => Ok(()),
    }
}

/// \brief Open the answer at the bottom of the view in the Markdown viewer.
fn show_answer() -> Result<()> {
    let (cols, _) = grid()?;
    let answer = OPEN.borrow_mut().as_mut().and_then(|o| {
        let (chat, lines) = chat_lines(&mut o.view, cols);
        chat::answer_near(&chat.msgs, lines, o.scroll)
            .filter(|a| !a.is_empty())
            .map(String::from)
    });
    match answer {
        Some(a) => ui::view_markdown(&a),
        None => toast("no_answer", ui::UI_ICON_INFO),
    }
}

fn clear_chat() -> Result<()> {
    if let Some(o) = OPEN.borrow_mut().as_mut() {
        o.view.chat_mut().clear();
        o.scroll = 0;
        if o.id.is_some() {
            if let Err(key) = save_chat(&mut o.id, o.view.chat_mut()) {
                toast(key, ui::UI_ICON_ERROR)?;
            }
        }
    }
    draw()
}

/// \brief Send the open chat and append the answer; failures show a toast
///        and keep the question for Regenerate.
fn complete() -> Result<()> {
    let cfg = load_config()?;
    let mut open = OPEN.borrow_mut();
    let Some(o) = open.as_mut() else {
        return Ok(());
    };
    match answer(&cfg, o.view.chat_mut()) {
        Ok(false) => {}
        Ok(true) => toast("truncated", ui::UI_ICON_INFO)?,
        Err(f) => ui::push_toast(failure_text(&f), ui::UI_ICON_ERROR, ERROR_TOAST_MS)?,
    }
    if let Err(key) = save_chat(&mut o.id, o.view.chat_mut()) {
        toast(key, ui::UI_ICON_ERROR)?;
    }
    drop(open);
    draw()
}

/// \brief Send the chat and append the answer.
/// \return Whether the answer was cut at the token limit.
fn answer(cfg: &Config, chat: &mut Chat) -> core::result::Result<bool, Failure> {
    let body = api::request_body(cfg, &chat.msgs);
    let url = api::url(&cfg.endpoint, api::CHAT_PATH);
    let text = call(http::POST, &url, Some(&body), RESPONSE_MAX)?;
    let a = api::answer_from(&text)?;
    chat.push_assistant(a.text);
    Ok(a.truncated)
}

fn failure_text(f: &Failure) -> String {
    let key = match f {
        Failure::Status(s, Some(m)) => return format!("HTTP {s}: {}", shorten(m, ERROR_CHARS)),
        Failure::Status(s, None) => return format!("HTTP {s}"),
        Failure::Timeout => "timeout",
        Failure::Network => "net_error",
        Failure::KeyRejected => "key_invalid",
        Failure::BadAnswer => "bad_answer",
        Failure::Empty => "empty_answer",
        Failure::Truncated => "truncated",
    };
    tr(key).to_string()
}

/// \brief Send a request with the API key and return the body of a 2xx
///        response.
fn call(
    method: u8,
    url: &str,
    body: Option<&[u8]>,
    max: usize,
) -> core::result::Result<String, Failure> {
    let net = |e: Error| -> Failure {
        log::error(TAG, &format!("{url}: {e:?}"));
        if e == Error::Timeout {
            Failure::Timeout
        } else {
            Failure::Network
        }
    };
    let req = http::Request::open(method, url, HTTP_TIMEOUT_MS).map_err(net)?;
    req.header("Accept", "application/json").map_err(net)?;
    if let Some(key) = api_key() {
        req.header("Authorization", &format!("Bearer {key}"))
            .map_err(net)?;
    }
    if let Some(body) = body {
        req.header("Content-Type", "application/json")
            .map_err(net)?;
        req.body(body).map_err(net)?;
    }
    let status = req.perform().map_err(net)?;
    let text = req.read_to_string_max(max).map_err(net)?;
    match status {
        200..=299 => Ok(text),
        HTTP_UNAUTHORIZED => Err(Failure::KeyRejected),
        s => Err(Failure::Status(s, api::parse_error(&text))),
    }
}

// ---- Settings ---------------------------------------------------------------

/// \brief Label, item id and icon of each settings row, top to bottom.
fn settings_rows() -> Result<Vec<(String, u32, u8)>> {
    let cfg = load_config()?;
    let or_none = |v: &str| {
        if v.is_empty() {
            tr("value_none").to_string()
        } else {
            shorten(v, SUMMARY_CHARS)
        }
    };
    let key = if rmem::is_used(KEY_SLOT).unwrap_or(false) {
        tr("value_set")
    } else {
        tr("value_none")
    };
    let max_tokens = match cfg.max_tokens() {
        Some(n) => n.to_string(),
        None => tr("value_default").to_string(),
    };
    let temp = if cfg.temp_x10 == TEMP_UNSET {
        tr("value_default").to_string()
    } else {
        format!("{}.{}", cfg.temp_x10 / 10, cfg.temp_x10 % 10)
    };
    let row = |label: &str, value: &str| format!("{}: {}", tr(label), value);
    Ok(vec![
        (
            row("set_endpoint", &or_none(&cfg.endpoint)),
            SET_ENDPOINT,
            ui::UI_ICON_ANGLE,
        ),
        (row("set_key", key), SET_KEY, ui::UI_ICON_DIAMOND),
        (
            row("set_model", &or_none(&cfg.model)),
            SET_MODEL,
            ui::UI_ICON_TASK,
        ),
        (
            row("set_system", &or_none(&cfg.system)),
            SET_SYSTEM,
            ui::UI_ICON_PARAGRAPH,
        ),
        (
            row("set_max_tokens", &max_tokens),
            SET_MAX_TOKENS,
            ui::UI_ICON_BAR,
        ),
        (row("set_temp", &temp), SET_TEMP, ui::UI_ICON_SUN),
        (tr("set_reset").to_string(), SET_RESET, ui::UI_ICON_ALERT),
    ])
}

fn settings_list(rows: &[(String, u32, u8)]) -> ui::ListBuilder {
    rows.iter().fold(
        ui::ListBuilder::new(tr("settings")).on_select(ACT_SETTINGS_SELECT),
        |b, (label, id, icon)| b.item(label, *id, *icon),
    )
}

fn open_settings() -> Result<()> {
    settings_list(&settings_rows()?).push()?;
    ui::set_footer(tr("hint_settings"))
}

/// \brief Update the settings rows in place after an edit, keeping the
///        selection; replace the list when it is not the plugin's top list.
fn refresh_settings() -> Result<()> {
    let rows = settings_rows()?;
    let updated = rows.iter().enumerate().try_for_each(|(i, (label, id, icon))| {
        ui::update_list_item(i as u16, label, *id, *icon)
    });
    if updated.is_ok() {
        return Ok(());
    }
    settings_list(&rows).replace()?;
    ui::set_footer(tr("hint_settings"))
}

fn update_config(change: impl FnOnce(&mut Config)) -> Result<()> {
    let mut cfg = load_config()?;
    change(&mut cfg);
    if let Err(e) = nvs::set_blob(NVS_CONFIG, &cfg.encode()) {
        log::error(TAG, &format!("save config: {e:?}"));
        toast("save_failed", ui::UI_ICON_ERROR)?;
    }
    refresh_settings()
}

fn settings_select(item: u32) -> Result<()> {
    let cfg = load_config()?;
    match item {
        SET_ENDPOINT => ui::push_t9_input(
            tr("prompt_endpoint"),
            Some(&cfg.endpoint),
            ENDPOINT_MAX,
            ACT_ENDPOINT_DONE,
        ),
        SET_KEY => ui::push_password(tr("set_key"), None, INPUT_MAX, ACT_KEY_DONE),
        SET_MODEL => load_models(&cfg),
        SET_SYSTEM => ui::push_t9_input(
            tr("set_system"),
            Some(&cfg.system),
            INPUT_MAX,
            ACT_SYSTEM_DONE,
        ),
        SET_MAX_TOKENS => ui::SliderBuilder::new(tr("slider_max_tokens"))
            .range(0, MAX_TOKENS_LIMIT as i32)
            .step(MAX_TOKENS_STEP)
            .initial(cfg.max_tokens as i32)
            .on_save(ACT_MAX_TOKENS_DONE)
            .push(),
        SET_TEMP => ui::SliderBuilder::new(tr("slider_temp"))
            .range(0, TEMP_SLIDER_MAX)
            .step(1)
            .initial(config::temp_to_slider(cfg.temp_x10))
            .on_save(ACT_TEMP_DONE)
            .push(),
        SET_RESET => ui::push_confirm(tr("reset_confirm"), ui::UI_ICON_ALERT, ACT_RESET_CONFIRM),
        _ => Ok(()),
    }
}

/// \brief An empty endpoint clears it; anything else must be an http(s) URL.
fn endpoint_done() -> Result<()> {
    let text = input_text(ENDPOINT_MAX)?;
    if text.is_empty() {
        return update_config(|c| c.endpoint.clear());
    }
    match config::normalize_endpoint(&text) {
        Some(url) => update_config(|c| c.endpoint = url),
        None => toast("endpoint_invalid", ui::UI_ICON_ERROR),
    }
}

/// \brief An empty key removes the stored one.
fn key_done() -> Result<()> {
    let key = input_text(INPUT_MAX)?;
    if key.is_empty() {
        match rmem::erase(KEY_SLOT) {
            Ok(()) | Err(Error::NotFound) => toast("key_removed", ui::UI_ICON_SUCCESS)?,
            Err(e) => {
                log::error(TAG, &format!("erase key: {e:?}"));
                toast("save_failed", ui::UI_ICON_ERROR)?;
            }
        }
    } else if key.len() > rmem::slot_size() as usize {
        toast("key_too_long", ui::UI_ICON_ERROR)?;
    } else if let Err(e) = rmem::write(KEY_SLOT, key.as_bytes()) {
        log::error(TAG, &format!("write key: {e:?}"));
        toast("save_failed", ui::UI_ICON_ERROR)?;
    } else {
        toast("key_saved", ui::UI_ICON_SUCCESS)?;
    }
    refresh_settings()
}

/// \brief Offer the server's models, the current one first; without a
///        list, ask for the name.
fn load_models(cfg: &Config) -> Result<()> {
    if cfg.endpoint.is_empty() {
        return toast("endpoint_missing", ui::UI_ICON_ALERT);
    }
    log::if_err(TAG, toast("models_loading", ui::UI_ICON_NONE));
    let url = api::url(&cfg.endpoint, api::MODELS_PATH);
    let mut models = match call(http::GET, &url, None, MODELS_RESPONSE_MAX) {
        Ok(body) => api::parse_models(&body).unwrap_or_default(),
        Err(f) => {
            log::warn(TAG, &f.reason());
            Vec::new()
        }
    };
    if let Some(i) = models.iter().position(|m| *m == cfg.model) {
        models[..=i].rotate_right(1);
    }
    if models.is_empty() {
        toast("models_failed", ui::UI_ICON_ALERT)?;
        return ui::push_t9_input(tr("set_model"), Some(&cfg.model), MODEL_MAX, ACT_MODEL_DONE);
    }
    let mut b = ui::ListBuilder::new(tr("models_title")).on_select(ACT_MODEL_PICK);
    for (i, m) in models.iter().enumerate() {
        b = if *m == cfg.model {
            b.item(m, i as u32, ui::UI_ICON_SUCCESS)
                .alt(tr("a11y_current"))
        } else {
            b.item(m, i as u32, ui::UI_ICON_NONE)
        };
    }
    b = b.item(tr("model_manual"), ITEM_MODEL_MANUAL, ui::UI_ICON_NOTES);
    *MODELS.borrow_mut() = models;
    b.push()
}

fn model_pick(item: u32) -> Result<()> {
    ui::pop()?;
    let models = core::mem::take(&mut *MODELS.borrow_mut());
    if item == ITEM_MODEL_MANUAL {
        let cfg = load_config()?;
        return ui::push_t9_input(tr("set_model"), Some(&cfg.model), MODEL_MAX, ACT_MODEL_DONE);
    }
    match models.into_iter().nth(item as usize) {
        Some(model) => update_config(|c| c.model = model),
        None => Ok(()),
    }
}

/// \brief Erase settings, API key and every chat file, then close the
///        settings onto the emptied chat list.
fn reset_all() -> Result<()> {
    let mut ok = nvs::erase_all().is_ok();
    for name in fs::list(LIST_FILES_MAX)? {
        ok &= fs::remove(&name).is_ok();
    }
    ok &= matches!(rmem::erase(KEY_SLOT), Ok(()) | Err(Error::NotFound));
    let key = if ok { "reset_done" } else { "reset_failed" };
    ui::pop()?;
    render_list()?;
    toast(
        key,
        if ok {
            ui::UI_ICON_SUCCESS
        } else {
            ui::UI_ICON_ERROR
        },
    )
}

// ---- Command line -----------------------------------------------------------

#[no_mangle]
pub extern "C" fn plugin_on_cmd(len: u32) -> i32 {
    cmd::handle(len, |line| {
        let result = agent::parse(line)
            .map_err(|e| e.reason().to_string())
            .and_then(run_cmd);
        match result {
            Ok(lines) => lines.iter().try_for_each(|l| cmd::reply_line(l)),
            Err(reason) => {
                cmd::reply_line(&format!("{} ERR {reason}", agent::PREFIX))?;
                Err(Error::InvalidArg)
            }
        }
    })
}

type CmdResult = core::result::Result<Vec<String>, String>;

fn storage_reason(e: Error) -> String {
    format!("storage error {e:?}")
}

fn save_reason(key: &str) -> String {
    String::from(if key == "full" {
        "chats full"
    } else {
        "save failed"
    })
}

fn ok_reply() -> Vec<String> {
    vec![format!("{} OK", agent::PREFIX)]
}

/// \brief Run one command; `Err` is the failure reason.
fn run_cmd(c: AgentCmd) -> CmdResult {
    match c {
        AgentCmd::Config => {
            let cfg = load_config().map_err(storage_reason)?;
            let key_set = rmem::is_used(KEY_SLOT).unwrap_or(false);
            Ok(agent::config_lines(&cfg, key_set))
        }
        AgentCmd::Set(field, value) => {
            let mut cfg = load_config().map_err(storage_reason)?;
            agent::apply_set(&mut cfg, field, &value).map_err(|e| e.reason().to_string())?;
            nvs::set_blob(NVS_CONFIG, &cfg.encode()).map_err(storage_reason)?;
            Ok(ok_reply())
        }
        AgentCmd::Key(None) => match rmem::erase(KEY_SLOT) {
            Ok(()) | Err(Error::NotFound) => Ok(ok_reply()),
            Err(e) => Err(storage_reason(e)),
        },
        AgentCmd::Key(Some(key)) => {
            if key.len() > rmem::slot_size() as usize {
                return Err("key too long".into());
            }
            rmem::write(KEY_SLOT, key.as_bytes()).map_err(storage_reason)?;
            Ok(ok_reply())
        }
        AgentCmd::List => Ok(agent::list_lines(&load_index().map_err(storage_reason)?)),
        AgentCmd::Show(id, offset) => {
            let chat = read_chat(id)?;
            Ok(agent::page(
                &agent::chat_lines(&chat),
                offset,
                cmd::REPLY_MAX,
            ))
        }
        AgentCmd::Ask(id, text) => ask_cmd(id, &text),
        AgentCmd::Clear(id) => {
            let mut chat = read_chat(id)?;
            chat.clear();
            save_chat(&mut Some(id), &mut chat).map_err(save_reason)?;
            sync_open(id, Some(chat));
            Ok(ok_reply())
        }
        AgentCmd::Delete(id) => {
            read_chat(id)?;
            remove_chat(id).map_err(storage_reason)?;
            sync_open(id, None);
            Ok(ok_reply())
        }
    }
}

/// \brief A saved chat; `Err` when the list has no such id or its file is
///        unreadable.
fn read_chat(id: u32) -> core::result::Result<Chat, String> {
    let idx = load_index().map_err(storage_reason)?;
    if !idx.chats.iter().any(|e| e.id == id) {
        return Err("no such chat".into());
    }
    fs::read(&index::file_name(id), CHAT_READ_MAX)
        .map_err(storage_reason)?
        .and_then(|b| Chat::decode(&b))
        .ok_or_else(|| "chat unreadable".into())
}

/// \brief `ask`: append the question, send the chat, save it (also when the
///        request failed) and reply `LC ID <id>`, `LC CUT` when the answer
///        hit the token limit, then the answer lines.
fn ask_cmd(id: Option<u32>, text: &str) -> CmdResult {
    let cfg = load_config().map_err(storage_reason)?;
    if !cfg.is_ready() {
        return Err("not configured".into());
    }
    let mut chat = match id {
        Some(id) => read_chat(id)?,
        None if load_index().map_err(storage_reason)?.is_full() => return Err("chats full".into()),
        None => Chat::default(),
    };
    chat.push_user(text);
    let outcome = answer(&cfg, &mut chat);
    let mut chat_id = id;
    let id = save_chat(&mut chat_id, &mut chat).map_err(save_reason)?;
    sync_open(id, Some(chat.clone()));
    let truncated = outcome.map_err(|f| format!("{} (chat {id})", f.reason()))?;

    let mut out = vec![format!("{} ID {id}", agent::PREFIX)];
    if truncated {
        out.push(format!("{} CUT", agent::PREFIX));
    }
    let used: usize = out.iter().map(|l| l.len() + 1).sum();
    let lines = agent::chat_lines(&chat);
    let first = agent::first_line_of(&lines, chat.msgs.len().saturating_sub(1));
    out.extend(agent::page(&lines, first, cmd::REPLY_MAX - used));
    Ok(out)
}

/// \brief Show a command's change in the chat open on the canvas: the new
///        content, or an empty unsaved chat after a delete.
fn sync_open(id: u32, chat: Option<Chat>) {
    let changed = match OPEN.borrow_mut().as_mut() {
        Some(o) if o.id == Some(id) => {
            match chat {
                Some(c) => o.view = Wrapped::new(c),
                None => {
                    o.id = None;
                    o.view.chat_mut().clear();
                }
            }
            o.scroll = 0;
            true
        }
        _ => false,
    };
    if changed {
        log::if_err(TAG, draw());
    }
}
