//! \file
//! \brief GPIO-to-MQTT example plugin.
//!
//! Monitors the Grove, SAO and header GPIO lines as inputs and publishes a
//! snapshot plus state changes to an MQTT broker over the generic TCP socket
//! host API (plain TCP, no TLS).

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use cdc_badge_plugin::{
    canvas, gpio, i18n, log, nvs, plugin_main, rmem, socket, time, ui, wifi, Error, PluginCell,
};

plugin_main!();

const TAG: &str = "gpio_mqtt";

const DEFAULT_TOPIC: &str = "cdc-badge/gpio";
/// Client id prefix; the station MAC in hex follows (20 characters in all).
const CLIENT_ID_PREFIX: &str = "cdcbadge";
const KEEPALIVE_SECS: u16 = 60;
/// Timeout of each socket operation (connect, write, CONNACK read).
const SOCKET_TIMEOUT_MS: u32 = 500;
/// Timeout of the read that collects broker answers before the next PINGREQ.
const DRAIN_TIMEOUT_MS: u32 = 1;
const POLL_INTERVAL_MS: u64 = 100;
/// Spacing between broker connection attempts; it doubles after every failed
/// attempt up to CONNECT_RETRY_MAX_MS.
const CONNECT_RETRY_MS: u64 = 5_000;
const CONNECT_RETRY_MAX_MS: u64 = 60_000;
/// Idle time after which a PINGREQ keeps the broker session alive (must stay
/// below KEEPALIVE_SECS).
const PING_INTERVAL_MS: u64 = 30_000;
const MQTT_PINGREQ: [u8; 2] = [0xC0, 0x00];
/// CONNACK: packet type 2, remaining length 2.
const MQTT_CONNACK_TYPE: u8 = 0x20;
const MQTT_CONNACK_REMAINING: u8 = 0x02;

const NVS_URL: &str = "mqtt_url";
const NVS_USER: &str = "username";
const RMEM_PASS: &str = "mqtt_pass";
const NVS_TOPIC: &str = "topic";

const ACT_CANVAS_KEY: u32 = 1;
const ACT_CTX_PICK: u32 = 2;
const ACT_URL_DONE: u32 = 3;
const ACT_USER_DONE: u32 = 4;
const ACT_PASS_DONE: u32 = 5;
const ACT_TOPIC_DONE: u32 = 6;

const CTX_URL: u32 = 1;
const CTX_USER: u32 = 2;
const CTX_PASS: u32 = 3;
const CTX_TOPIC: u32 = 4;
const CTX_PASS_CLEAR: u32 = 5;

// Canvas key callback delivers the firmware KeyCodes char: '3' opens the
// settings menu, 'N' (back) leaves the view. A canvas view with a key
// callback consumes every key, so the plugin must pop itself on back.
const KEY_MENU: u32 = b'3' as u32;
const KEY_BACK: u32 = b'N' as u32;

const URL_MAX_LEN: u16 = 160;
const USER_MAX_LEN: u16 = 96;
const PASS_MAX_LEN: u16 = 96;
/// Bytes of the stored password: PASS_MAX_LEN characters in UTF-8.
const PASS_MAX_BYTES: usize = 4 * PASS_MAX_LEN as usize;
const TOPIC_MAX_LEN: u16 = 128;

// Grove (2/3) and SAO (15/16) are covered by the grove/sao manifest caps;
// the 40-pin header GPIOs are covered by the manifest gpio_pins list. Every
// pin here is allowed by the firmware GPIO policy in every build.
const PINS: &[(u8, &str)] = &[
    (gpio::pins::GROVE_0, "grove0"),
    (gpio::pins::GROVE_1, "grove1"),
    (gpio::pins::SAO_GPIO1, "sao1"),
    (gpio::pins::SAO_GPIO2, "sao2"),
    (4, "io4"),
    (5, "io5"),
    (6, "io6"),
    (7, "io7"),
    (9, "io9"),
    (14, "io14"),
    (40, "io40"),
];

const PIN_COUNT: usize = PINS.len();

#[derive(Clone, Copy, PartialEq, Eq)]
enum PublishState {
    Never,
    Ok,
    Failed,
}

static LAST_LEVELS: PluginCell<[bool; PIN_COUNT]> = PluginCell::new([false; PIN_COUNT]);
static HAVE_LEVELS: PluginCell<bool> = PluginCell::new(false);
static LAST_POLL_MS: PluginCell<u64> = PluginCell::new(0);
static LAST_PUBLISH: PluginCell<PublishState> = PluginCell::new(PublishState::Never);
static CONN: PluginCell<Option<socket::TcpStream>> = PluginCell::new(None);
static LAST_CONNECT_MS: PluginCell<u64> = PluginCell::new(0);
static LAST_TX_MS: PluginCell<u64> = PluginCell::new(0);
/// Current spacing between connection attempts.
static RETRY_MS: PluginCell<u64> = PluginCell::new(CONNECT_RETRY_MS);
/// A PINGREQ was sent and no broker answer was read since.
static PING_PENDING: PluginCell<bool> = PluginCell::new(false);

struct MqttTarget {
    host: String,
    port: u16,
}

fn parse_mqtt_url(input: &str) -> Option<MqttTarget> {
    let trimmed = input.trim();
    let rest = trimmed.strip_prefix("mqtt://").unwrap_or(trimmed);
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port_s)) if !host.is_empty() && !port_s.is_empty() => {
            let port = port_s.parse::<u16>().ok()?;
            (host, port)
        }
        _ => (rest, 1883),
    };
    if host.is_empty() {
        return None;
    }
    Some(MqttTarget {
        host: host.to_string(),
        port,
    })
}

fn push_utf8(s: &str, out: &mut Vec<u8>) {
    let len = s.len().min(u16::MAX as usize) as u16;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&s.as_bytes()[..len as usize]);
}

fn encode_remaining_len(mut len: usize, out: &mut Vec<u8>) {
    loop {
        let mut byte = (len % 128) as u8;
        len /= 128;
        if len > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if len == 0 {
            break;
        }
    }
}

fn encode_connect(client_id: &str, username: Option<&str>, password: Option<&str>) -> Vec<u8> {
    let username = username.filter(|s| !s.is_empty());
    let password = password.filter(|s| !s.is_empty());
    let mut variable = Vec::new();
    push_utf8("MQTT", &mut variable);
    variable.push(0x04);
    let mut flags = 0x02;
    if password.is_some() {
        flags |= 0x40;
    }
    if username.is_some() {
        flags |= 0x80;
    }
    variable.push(flags);
    variable.extend_from_slice(&KEEPALIVE_SECS.to_be_bytes());
    push_utf8(client_id, &mut variable);
    if let Some(user) = username {
        push_utf8(user, &mut variable);
    }
    if let Some(pass) = password {
        push_utf8(pass, &mut variable);
    }

    let mut out = Vec::new();
    out.push(0x10);
    encode_remaining_len(variable.len(), &mut out);
    out.extend_from_slice(&variable);
    out
}

fn encode_publish(topic: &str, payload: &[u8]) -> Vec<u8> {
    let mut variable = Vec::new();
    push_utf8(topic, &mut variable);
    variable.extend_from_slice(payload);

    let mut out = Vec::new();
    out.push(0x30);
    encode_remaining_len(variable.len(), &mut out);
    out.extend_from_slice(&variable);
    out
}

fn config_url() -> cdc_badge_plugin::Result<String> {
    Ok(nvs::get_str(NVS_URL, URL_MAX_LEN as usize)?
        .unwrap_or_default()
        .trim()
        .to_string())
}

fn config_user() -> cdc_badge_plugin::Result<String> {
    Ok(nvs::get_str(NVS_USER, USER_MAX_LEN as usize)?.unwrap_or_default())
}

/// Password from retained memory, empty when none is stored.
fn config_pass() -> cdc_badge_plugin::Result<String> {
    match rmem::read(RMEM_PASS, PASS_MAX_BYTES) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| Error::Generic),
        Err(Error::NotFound) => Ok(String::new()),
        Err(e) => Err(e),
    }
}

fn store_pass(value: &str) -> cdc_badge_plugin::Result<()> {
    rmem::write(RMEM_PASS, value.as_bytes())
}

fn clear_pass() -> cdc_badge_plugin::Result<()> {
    match rmem::erase(RMEM_PASS) {
        Ok(()) | Err(Error::NotFound) => Ok(()),
        Err(e) => Err(e),
    }
}

/// MQTT client id unique per badge: prefix and station MAC.
fn client_id() -> cdc_badge_plugin::Result<String> {
    let mut id = String::from(CLIENT_ID_PREFIX);
    for b in wifi::mac()? {
        id.push_str(&format!("{:02x}", b));
    }
    Ok(id)
}

fn config_topic() -> cdc_badge_plugin::Result<String> {
    let topic = nvs::get_str(NVS_TOPIC, TOPIC_MAX_LEN as usize)?
        .unwrap_or_default()
        .trim()
        .to_string();
    if topic.is_empty() {
        Ok(DEFAULT_TOPIC.to_string())
    } else {
        Ok(topic)
    }
}

fn read_levels() -> cdc_badge_plugin::Result<[bool; PIN_COUNT]> {
    let mut levels = [false; PIN_COUNT];
    for (i, (pin, _name)) in PINS.iter().enumerate() {
        levels[i] = gpio::read(*pin)?;
    }
    Ok(levels)
}

fn level_u8(v: bool) -> u8 {
    if v {
        1
    } else {
        0
    }
}

fn snapshot_payload(levels: &[bool; PIN_COUNT]) -> String {
    let mut out = String::from("{\"type\":\"snapshot\",\"pins\":{");
    for (i, (_pin, name)) in PINS.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!("\"{}\":{}", name, level_u8(levels[i])));
    }
    out.push_str("}}");
    out
}

fn change_payload(pin_name: &str, level: bool) -> String {
    format!(
        "{{\"type\":\"change\",\"pin\":\"{}\",\"value\":{}}}",
        pin_name,
        level_u8(level)
    )
}

fn write_all(stream: &socket::TcpStream, mut data: &[u8]) -> Result<(), &'static str> {
    while !data.is_empty() {
        let n = stream
            .write(data, SOCKET_TIMEOUT_MS)
            .map_err(|_| "socket write failed")?;
        if n == 0 {
            return Err("socket write failed");
        }
        data = &data[n..];
    }
    Ok(())
}

/// Open a broker session (CONNECT + CONNACK).
fn mqtt_connect() -> Result<socket::TcpStream, &'static str> {
    let url = config_url().map_err(|_| "url read failed")?;
    let target = parse_mqtt_url(&url).ok_or("invalid url: expected host or mqtt://host[:port]")?;
    let user = config_user().map_err(|_| "username read failed")?;
    let pass = config_pass().map_err(|_| "password read failed")?;
    let client_id = client_id().map_err(|_| "mac read failed")?;
    let user_opt = if user.is_empty() {
        None
    } else {
        Some(user.as_str())
    };
    let pass_opt = if pass.is_empty() {
        None
    } else {
        Some(pass.as_str())
    };

    let stream = socket::TcpStream::connect(&target.host, target.port, SOCKET_TIMEOUT_MS)
        .map_err(|_| "tcp connect failed")?;
    let connect = encode_connect(&client_id, user_opt, pass_opt);
    write_all(&stream, &connect)?;

    let mut connack = [0u8; 4];
    let mut got = 0;
    while got < connack.len() {
        match stream.read(&mut connack[got..], SOCKET_TIMEOUT_MS) {
            Ok(0) => return Err("no connack from broker"),
            Ok(n) => got += n,
            Err(_) => return Err("connack read failed"),
        }
    }
    if connack[0] != MQTT_CONNACK_TYPE || connack[1] != MQTT_CONNACK_REMAINING {
        return Err("no connack from broker");
    }
    // connack[3] is the MQTT CONNACK return code (0x00 = accepted).
    match connack[3] {
        0x00 => {}
        0x01 => return Err("broker: unacceptable protocol version"),
        0x02 => return Err("broker: client id rejected"),
        0x03 => return Err("broker: server unavailable"),
        0x04 => return Err("broker: bad username/password"),
        0x05 => return Err("broker: not authorized (set username/password)"),
        _ => return Err("broker rejected connect"),
    }
    Ok(stream)
}

/// Open a session unless one is open. Attempts are RETRY_MS apart, and
/// RETRY_MS doubles after a failed attempt.
fn mqtt_ensure_connected(now: u64) -> Result<(), &'static str> {
    if CONN.borrow().is_some() {
        return Ok(());
    }
    let last = *LAST_CONNECT_MS.borrow();
    let retry = *RETRY_MS.borrow();
    if last != 0 && now.wrapping_sub(last) < retry {
        return Err("not connected");
    }
    *LAST_CONNECT_MS.borrow_mut() = now;
    match mqtt_connect() {
        Ok(stream) => {
            *CONN.borrow_mut() = Some(stream);
            *RETRY_MS.borrow_mut() = CONNECT_RETRY_MS;
            *PING_PENDING.borrow_mut() = false;
            Ok(())
        }
        Err(reason) => {
            *RETRY_MS.borrow_mut() = (retry * 2).min(CONNECT_RETRY_MAX_MS);
            Err(reason)
        }
    }
}

/// Send on the broker session, opening one first when needed.
fn mqtt_send(packet: &[u8]) -> Result<(), &'static str> {
    let now = time::uptime_ms();
    mqtt_ensure_connected(now)?;
    let result = match CONN.borrow().as_ref() {
        Some(stream) => write_all(stream, packet),
        None => Err("not connected"),
    };
    if result.is_err() {
        *CONN.borrow_mut() = None;
    } else {
        *LAST_TX_MS.borrow_mut() = now;
    }
    result
}

fn mqtt_publish(payload: &str) -> Result<(), &'static str> {
    let topic = config_topic().map_err(|_| "topic read failed")?;
    let publish = encode_publish(&topic, payload.as_bytes());
    mqtt_send(&publish)
}

/// Read what the broker sent since the last call.
/// \return `false` when the session is dead: the broker closed it, the read
///         failed, or a PINGREQ is still unanswered.
fn drain_input() -> bool {
    let mut buf = [0u8; 16];
    let read = match CONN.borrow().as_ref() {
        Some(stream) => stream.read(&mut buf, DRAIN_TIMEOUT_MS),
        None => return false,
    };
    match read {
        Ok(0) => false,
        Ok(_) => {
            *PING_PENDING.borrow_mut() = false;
            true
        }
        Err(Error::Timeout) => !*PING_PENDING.borrow(),
        Err(_) => false,
    }
}

/// Every PING_INTERVAL_MS without traffic: check the answer to the previous
/// PINGREQ, then send the next one. A dead session is dropped and reopened.
fn mqtt_keepalive(now_ms: u64) {
    if CONN.borrow().is_none() || now_ms.wrapping_sub(*LAST_TX_MS.borrow()) < PING_INTERVAL_MS {
        return;
    }
    if !drain_input() {
        log::warn(TAG, "broker session lost");
        *CONN.borrow_mut() = None;
    }
    match mqtt_send(&MQTT_PINGREQ) {
        Ok(()) => *PING_PENDING.borrow_mut() = true,
        Err(reason) => log::warn(TAG, reason),
    }
}

fn remember_publish(result: Result<(), &'static str>) {
    let prev = *LAST_PUBLISH.borrow();
    match result {
        Ok(()) => {
            if prev != PublishState::Ok {
                log::info(TAG, "publish ok");
            }
            *LAST_PUBLISH.borrow_mut() = PublishState::Ok;
        }
        Err(reason) => {
            if prev != PublishState::Failed {
                log::error(TAG, reason);
            }
            *LAST_PUBLISH.borrow_mut() = PublishState::Failed;
        }
    }
}

fn publish_snapshot(levels: &[bool; PIN_COUNT]) {
    let payload = snapshot_payload(levels);
    remember_publish(mqtt_publish(&payload));
}

fn publish_change(pin_name: &str, level: bool) {
    let payload = change_payload(pin_name, level);
    remember_publish(mqtt_publish(&payload));
}

fn draw_canvas() -> cdc_badge_plugin::Result<()> {
    let levels = *LAST_LEVELS.borrow();
    let have_levels = *HAVE_LEVELS.borrow();
    let last_publish = *LAST_PUBLISH.borrow();
    let target = config_url()?;
    let not_configured;
    let target_label: &str = if target.is_empty() {
        not_configured = i18n::tr_key("not_configured");
        not_configured
    } else {
        &target
    };
    let wifi_label = wifi::ip().unwrap_or_else(|_| "-".to_string());
    let publish_label = match last_publish {
        PublishState::Never => i18n::tr_key("never"),
        PublishState::Ok => i18n::tr_key("ok"),
        PublishState::Failed => i18n::tr_key("failed"),
    };

    let (w, h) = canvas::body_size()?;
    canvas::clear()?;
    canvas::set_text_size(1)?;
    canvas::draw_text(
        0,
        0,
        &format!("MQTT ({}): {}", i18n::tr_key("unencrypted"), target_label),
    )?;
    canvas::draw_text(0, 12, &format!("{}: {}", i18n::tr_key("wifi"), wifi_label))?;
    canvas::draw_text(
        0,
        24,
        &format!("{}: {}", i18n::tr_key("last_publish"), publish_label),
    )?;
    canvas::hline(0, 35, w as i16)?;

    // Pin grid: fill columns top-to-bottom, then wrap to the next column so all
    // pins stay visible on the wide display without scrolling.
    const PIN_TOP: i16 = 40;
    const ROW_H: i16 = 10;
    const MIN_COL_W: i16 = 54;
    let rows = (((h as i16 - PIN_TOP) / ROW_H).max(1)) as usize;
    let max_cols = ((w as i16 / MIN_COL_W).max(1)) as usize;
    let cols = PIN_COUNT.div_ceil(rows).clamp(1, max_cols);
    let col_w = w as i16 / cols as i16;
    let capacity = rows * cols;
    for (i, (_pin, name)) in PINS.iter().take(capacity).enumerate() {
        let value = if have_levels { level_u8(levels[i]) } else { 0 };
        let x = (i / rows) as i16 * col_w;
        let y = PIN_TOP + (i % rows) as i16 * ROW_H;
        canvas::draw_text(x, y, &format!("{}:{}", name, value))?;
    }
    canvas::commit(false)?;
    Ok(())
}

fn open_settings_menu() -> cdc_badge_plugin::Result<()> {
    ui::ContextMenuBuilder::new(i18n::tr_key("settings"))
        .on_select(ACT_CTX_PICK)
        .item(i18n::tr_key("mqtt_url"), CTX_URL, ui::UI_ICON_ANGLE)
        .item(i18n::tr_key("username"), CTX_USER, ui::UI_ICON_MALE)
        .item(i18n::tr_key("password"), CTX_PASS, ui::UI_ICON_PARAGRAPH)
        .item(
            i18n::tr_key("password_clear"),
            CTX_PASS_CLEAR,
            ui::UI_ICON_REMOVE,
        )
        .item(i18n::tr_key("topic"), CTX_TOPIC, ui::UI_ICON_SECTION)
        .push()
}

fn poll_gpio(now_ms: u64) -> cdc_badge_plugin::Result<()> {
    if now_ms.wrapping_sub(*LAST_POLL_MS.borrow()) < POLL_INTERVAL_MS {
        return Ok(());
    }
    *LAST_POLL_MS.borrow_mut() = now_ms;
    mqtt_keepalive(now_ms);

    let next = read_levels()?;
    if !*HAVE_LEVELS.borrow() {
        *LAST_LEVELS.borrow_mut() = next;
        *HAVE_LEVELS.borrow_mut() = true;
        draw_canvas()?;
        publish_snapshot(&next);
        return draw_canvas();
    }

    let mut current = LAST_LEVELS.borrow_mut();
    for (i, (_pin, name)) in PINS.iter().enumerate() {
        if current[i] != next[i] {
            current[i] = next[i];
            drop(current);
            draw_canvas()?;
            publish_change(name, next[i]);
            draw_canvas()?;
            current = LAST_LEVELS.borrow_mut();
        }
    }
    Ok(())
}

fn open_canvas() -> cdc_badge_plugin::Result<()> {
    *LAST_LEVELS.borrow_mut() = read_levels()?;
    *HAVE_LEVELS.borrow_mut() = true;
    *LAST_PUBLISH.borrow_mut() = PublishState::Never;
    log::info(TAG, &format!("enter: url='{}'", config_url()?));
    canvas::push(i18n::tr_meta("name"), ACT_CANVAS_KEY, 0)?;
    canvas::set_footer(i18n::tr_key("hint_main"))?;
    draw_canvas()?;
    let levels = *LAST_LEVELS.borrow();
    publish_snapshot(&levels);
    draw_canvas()
}

/// Toast the outcome of a password change; a failure is logged too.
fn report_stored(result: cdc_badge_plugin::Result<()>) -> cdc_badge_plugin::Result<()> {
    match result {
        Ok(()) => ui::push_toast(i18n::tr_key("saved"), ui::UI_ICON_SUCCESS, 1000),
        Err(e) => {
            log::warn(TAG, &format!("password store failed: {:?}", e));
            ui::push_toast(i18n::tr_key("save_failed"), ui::UI_ICON_ERROR, 1500)
        }
    }
}

fn handle_action(action_id: u32, idx: u32, user_data: u32) -> cdc_badge_plugin::Result<()> {
    match action_id {
        ACT_CANVAS_KEY => {
            if user_data == KEY_MENU || idx == KEY_MENU {
                open_settings_menu()?;
            } else if user_data == KEY_BACK {
                ui::pop()?;
            }
        }
        ACT_CTX_PICK => match user_data {
            CTX_URL => {
                let initial = config_url()?;
                ui::push_t9_input(
                    i18n::tr_key("mqtt_url"),
                    Some(&initial),
                    URL_MAX_LEN,
                    ACT_URL_DONE,
                )?;
            }
            CTX_USER => {
                let initial = config_user()?;
                ui::push_t9_input(
                    i18n::tr_key("username"),
                    Some(&initial),
                    USER_MAX_LEN,
                    ACT_USER_DONE,
                )?;
            }
            CTX_PASS => {
                ui::push_password(i18n::tr_key("password"), None, PASS_MAX_LEN, ACT_PASS_DONE)?;
            }
            CTX_PASS_CLEAR => {
                let cleared = clear_pass();
                *CONN.borrow_mut() = None;
                report_stored(cleared)?;
            }
            CTX_TOPIC => {
                let initial = config_topic()?;
                ui::push_t9_input(
                    i18n::tr_key("topic"),
                    Some(&initial),
                    TOPIC_MAX_LEN,
                    ACT_TOPIC_DONE,
                )?;
            }
            _ => {}
        },
        ACT_URL_DONE => {
            if user_data == 1 {
                if let Some(value) = ui::consume_input_text(URL_MAX_LEN as usize)? {
                    nvs::set_str(NVS_URL, value.trim())?;
                    *CONN.borrow_mut() = None;
                }
            }
            draw_canvas()?;
        }
        ACT_USER_DONE => {
            if user_data == 1 {
                if let Some(value) = ui::consume_input_text(USER_MAX_LEN as usize)? {
                    nvs::set_str(NVS_USER, value.trim())?;
                    *CONN.borrow_mut() = None;
                }
            }
            draw_canvas()?;
        }
        ACT_PASS_DONE => {
            if user_data == 1 {
                if let Some(value) = ui::consume_input_text(PASS_MAX_LEN as usize)? {
                    if !value.is_empty() {
                        let stored = store_pass(&value);
                        *CONN.borrow_mut() = None;
                        report_stored(stored)?;
                    }
                }
            }
            draw_canvas()?;
        }
        ACT_TOPIC_DONE => {
            if user_data == 1 {
                if let Some(value) = ui::consume_input_text(TOPIC_MAX_LEN as usize)? {
                    nvs::set_str(NVS_TOPIC, value.trim())?;
                }
            }
            draw_canvas()?;
        }
        _ => {}
    }
    Ok(())
}

#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    for (pin, _name) in PINS {
        if gpio::set_direction(*pin, gpio::Direction::Input).is_err() {
            log::error(TAG, "gpio direction failed");
            return -1;
        }
        log::if_err(TAG, gpio::set_pull(*pin, gpio::Pull::Down));
    }
    0
}

#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    for (pin, _name) in PINS {
        log::if_err(TAG, gpio::release(*pin));
    }
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    log::if_err(TAG, open_canvas());
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    *HAVE_LEVELS.borrow_mut() = false;
    *LAST_POLL_MS.borrow_mut() = 0;
    *CONN.borrow_mut() = None;
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    log::if_err(TAG, poll_gpio(uptime_ms));
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, idx: u32, user_data: u32) -> i32 {
    log::if_err(TAG, handle_action(action_id, idx, user_data));
    0
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use core::cell::RefCell;
    use core::ffi::{c_char, c_int, CStr};
    use std::collections::VecDeque;

    const MAC: [u8; 6] = [0x02, 0xab, 0xcd, 0x01, 0x23, 0x45];
    const BROKER: &str = "broker.local";

    std::thread_local! {
        /// Chunks `host_socket_read` hands out, one per call; empty means EOF.
        static BROKER_REPLY: RefCell<VecDeque<Vec<u8>>> = const { RefCell::new(VecDeque::new()) };
        /// Bytes `host_socket_write` received.
        static SENT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    #[no_mangle]
    extern "C" fn host_log(_level: u8, _tag: *const c_char, _msg: *const c_char) {}

    #[no_mangle]
    extern "C" fn host_nvs_get_str(key: *const c_char, buf: *mut c_char, size: usize) -> c_int {
        if unsafe { CStr::from_ptr(key) }.to_bytes() != NVS_URL.as_bytes() {
            return cdc_badge_plugin::ffi::HOST_ERR_NOT_FOUND;
        }
        let n = BROKER.len().min(size - 1);
        unsafe {
            core::ptr::copy_nonoverlapping(BROKER.as_ptr(), buf.cast(), n);
            *buf.add(n) = 0;
        }
        0
    }

    #[no_mangle]
    extern "C" fn host_rmem_read_named(_name: *const c_char, _buf: *mut u8, _size: usize) -> c_int {
        cdc_badge_plugin::ffi::HOST_ERR_NOT_FOUND
    }

    #[no_mangle]
    extern "C" fn host_wifi_mac(out: *mut u8) -> c_int {
        unsafe { core::ptr::copy_nonoverlapping(MAC.as_ptr(), out, MAC.len()) };
        0
    }

    #[no_mangle]
    extern "C" fn host_socket_open(
        _proto: u8,
        _host: *const c_char,
        _port: u16,
        _to: u32,
    ) -> c_int {
        1
    }

    #[no_mangle]
    extern "C" fn host_socket_write(_h: c_int, data: *const u8, len: usize, _to: u32) -> c_int {
        SENT.with_borrow_mut(|s| {
            s.extend_from_slice(unsafe { core::slice::from_raw_parts(data, len) })
        });
        len as c_int
    }

    #[no_mangle]
    extern "C" fn host_socket_read(_h: c_int, out: *mut u8, cap: usize, _to: u32) -> c_int {
        let chunk = BROKER_REPLY
            .with_borrow_mut(|q| q.pop_front())
            .unwrap_or_default();
        let n = chunk.len().min(cap);
        unsafe { core::ptr::copy_nonoverlapping(chunk.as_ptr(), out, n) };
        n as c_int
    }

    #[no_mangle]
    extern "C" fn host_socket_close(_h: c_int) -> c_int {
        0
    }

    /// Run `mqtt_connect` against a broker that answers with `chunks`.
    fn connect_with(chunks: &[&[u8]]) -> Result<(), &'static str> {
        SENT.take();
        BROKER_REPLY.set(chunks.iter().map(|c| c.to_vec()).collect());
        mqtt_connect().map(drop)
    }

    #[test]
    fn connack_split_over_two_reads_is_accepted() {
        assert_eq!(connect_with(&[&[0x20, 0x02], &[0x00, 0x00]]), Ok(()));
    }

    #[test]
    fn connack_with_wrong_remaining_length_is_refused() {
        assert!(connect_with(&[&[0x20, 0xff, 0xff, 0x00]]).is_err());
    }

    #[test]
    fn broker_closing_before_connack_is_refused() {
        assert!(connect_with(&[&[0x20, 0x02]]).is_err());
    }

    #[test]
    fn client_id_comes_from_the_mac() {
        assert_eq!(connect_with(&[&[0x20, 0x02, 0x00, 0x00]]), Ok(()));
        let id = b"cdcbadge02abcd012345";
        assert!(SENT.take().windows(id.len()).any(|w| w == id));
    }

    #[test]
    fn mqtt_url_forms() {
        for (url, host, port) in [
            ("mqtt://broker.local", "broker.local", 1883),
            ("mqtt://10.0.0.5:1884", "10.0.0.5", 1884),
            ("10.0.0.4", "10.0.0.4", 1883),
            ("10.0.0.4:1884", "10.0.0.4", 1884),
        ] {
            let parsed = parse_mqtt_url(url).unwrap();
            assert_eq!((parsed.host.as_str(), parsed.port), (host, port), "{url}");
        }
        assert!(parse_mqtt_url("mqtts://broker.local").is_none());
    }

    #[test]
    fn encodes_remaining_length_boundaries() {
        let mut out = alloc::vec::Vec::new();
        encode_remaining_len(127, &mut out);
        assert_eq!(out, alloc::vec![0x7f]);

        out.clear();
        encode_remaining_len(128, &mut out);
        assert_eq!(out, alloc::vec![0x80, 0x01]);
    }

    #[test]
    fn encodes_connect_without_auth() {
        let pkt = encode_connect("cdc-badge-gpio", None, None);
        assert_eq!(
            pkt,
            alloc::vec![
                0x10, 0x1a, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, 0x02, 0x00, 0x3c, 0x00, 0x0e,
                b'c', b'd', b'c', b'-', b'b', b'a', b'd', b'g', b'e', b'-', b'g', b'p', b'i', b'o',
            ]
        );
    }

    #[test]
    fn encodes_connect_with_username_and_password() {
        let pkt = encode_connect("cid", Some("user"), Some("secret"));
        assert_eq!(
            pkt,
            alloc::vec![
                0x10, 0x1d, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, 0xc2, 0x00, 0x3c, 0x00, 0x03,
                b'c', b'i', b'd', 0x00, 0x04, b'u', b's', b'e', b'r', 0x00, 0x06, b's', b'e', b'c',
                b'r', b'e', b't',
            ]
        );
    }

    #[test]
    fn encodes_qos0_publish_packet() {
        let pkt = encode_publish("cdc-badge/gpio", br#"{"pin":"grove0","value":1}"#);
        assert_eq!(
            pkt,
            alloc::vec![
                0x30, 0x2a, 0x00, 0x0e, b'c', b'd', b'c', b'-', b'b', b'a', b'd', b'g', b'e', b'/',
                b'g', b'p', b'i', b'o', b'{', b'"', b'p', b'i', b'n', b'"', b':', b'"', b'g', b'r',
                b'o', b'v', b'e', b'0', b'"', b',', b'"', b'v', b'a', b'l', b'u', b'e', b'"', b':',
                b'1', b'}',
            ]
        );
    }
}
