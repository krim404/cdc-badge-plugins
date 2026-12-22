//! \file
//! \brief Home Assistant WASM plugin: setup wizard, favorites dashboard,
//!        browse/search of every entity, light/cover/climate detail editors.
//!
//! Storage:
//!   - URL parts in plugin NVS: `url` (host), `port`, `https` (u32 0/1)
//!   - Long-lived access token in TROPIC01 rmem slot `ha_token`
//!   - Favorites in plugin NVS `favs` as line-delimited
//!     `entity_id|friendly_name|domain_idx`.

#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use cdc_badge_plugin::{
    canvas, describe, http, i18n, log, nvs, plugin_main, rmem, ui, Error, PluginCell, Result,
};
use serde::Deserialize;
use serde_json::Number;

plugin_main!();

const TAG: &str = "ha";

const NVS_HOST: &str = "url";
const NVS_PORT: &str = "port";
const NVS_HTTPS: &str = "https";
const NVS_FAVS: &str = "favs";
const TOKEN_NAME: &str = "ha_token";

/// NVS strings hold at most 4000 bytes; keeps the favorites line list below that.
const MAX_FAVS: usize = 24;
const HTTP_GET_TIMEOUT_MS: u32 = 3000;
const HTTP_POST_TIMEOUT_MS: u32 = 6000;
const HTTP_TEMPLATE_TIMEOUT_MS: u32 = 10000;
/// Statuses with which Home Assistant refuses an admin-only endpoint.
const HTTP_UNAUTHORIZED: i32 = 401;
const HTTP_FORBIDDEN: i32 = 403;
/// Largest answer read for one entity or for the favorites; a longer one
/// counts as a failed request.
const STATE_BODY_MAX: usize = 16 * 1024;
/// Largest "Browse all" answer read; a longer one is cut after its last
/// complete row.
const BROWSE_BODY_MAX: usize = 64 * 1024;
/// Most rows a host list view shows; "Browse all" keeps no more entities.
const BROWSE_MAX: usize = 2048;
/// One JSON array per entity and line:
/// `[entity_id, name, state, unit, brightness, position]`.
const ROW_TEMPLATE: &str = "{{ [s.entity_id, s.attributes.friendly_name | default(s.entity_id), s.state, s.attributes.unit_of_measurement | default(''), s.attributes.brightness | default(0), s.attributes.current_position | default(0)] | tojson }}\n";

const ACT_HOME_SELECT: u32 = 10;
const ACT_HOME_MENU: u32 = 11;
const ACT_HOME_CTX_PICK: u32 = 12;

const ACT_BROWSE_SELECT: u32 = 20;
const ACT_BROWSE_MENU: u32 = 21;
const ACT_BROWSE_FILTER_PICK: u32 = 22;
const ACT_BROWSE_SEARCH_DONE: u32 = 23;

const ACT_SETUP_HOST_DONE: u32 = 30;
const ACT_SETUP_HTTP_CONFIRM: u32 = 31;
const ACT_SETUP_TOKEN_DONE: u32 = 33;

const ACT_LIGHT_BRIGHT_DONE: u32 = 40;
const ACT_LIGHT_COLOR_PICK: u32 = 41;

const ACT_COVER_POS_DONE: u32 = 50;

const ACT_REMOVE_FAV_CONFIRM: u32 = 60;
const ACT_RESET_CONFIRM: u32 = 61;

const ACT_CLIMATE_KEY: u32 = 70;
const ACT_CLIMATE_WIDGET: u32 = 71;

const W_CLIMATE_SLIDER: u32 = 100;

const CTX_BRIGHTNESS: u32 = 1;
const CTX_COLOR: u32 = 2;
const CTX_COVER_POSITION: u32 = 3;
const CTX_BROWSE: u32 = 4;
const CTX_REMOVE: u32 = 5;
const CTX_RESET: u32 = 6;
const CTX_SETUP: u32 = 7;
const CTX_EDIT_TOKEN: u32 = 8;

const FILTER_ALL: u32 = 0xFF;
const FILTER_SEARCH: u32 = 0xFE;

// =================== Domain ===================

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Domain {
    Light = 0,
    Switch = 1,
    InputBoolean = 2,
    Button = 3,
    Scene = 4,
    Script = 5,
    Automation = 6,
    Sensor = 7,
    BinarySensor = 8,
    Cover = 9,
    Climate = 10,
    Unknown = 0xFF,
}

impl Domain {
    fn parse(entity_id: &str) -> Self {
        let prefix = entity_id.split('.').next().unwrap_or("");
        match prefix {
            "light" => Domain::Light,
            "switch" => Domain::Switch,
            "input_boolean" => Domain::InputBoolean,
            "button" => Domain::Button,
            "scene" => Domain::Scene,
            "script" => Domain::Script,
            "automation" => Domain::Automation,
            "sensor" => Domain::Sensor,
            "binary_sensor" => Domain::BinarySensor,
            "cover" => Domain::Cover,
            "climate" => Domain::Climate,
            _ => Domain::Unknown,
        }
    }

    fn from_idx(idx: u8) -> Self {
        match idx {
            0 => Domain::Light,
            1 => Domain::Switch,
            2 => Domain::InputBoolean,
            3 => Domain::Button,
            4 => Domain::Scene,
            5 => Domain::Script,
            6 => Domain::Automation,
            7 => Domain::Sensor,
            8 => Domain::BinarySensor,
            9 => Domain::Cover,
            10 => Domain::Climate,
            _ => Domain::Unknown,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Domain::Light => "light",
            Domain::Switch => "switch",
            Domain::InputBoolean => "input_boolean",
            Domain::Button => "button",
            Domain::Scene => "scene",
            Domain::Script => "script",
            Domain::Automation => "automation",
            Domain::Sensor => "sensor",
            Domain::BinarySensor => "binary_sensor",
            Domain::Cover => "cover",
            Domain::Climate => "climate",
            Domain::Unknown => "?",
        }
    }

    fn is_readonly(self) -> bool {
        matches!(self, Domain::Sensor | Domain::BinarySensor)
    }

    fn icon(self) -> u8 {
        match self {
            Domain::Light => ui::UI_ICON_LIGHT,
            Domain::Switch | Domain::InputBoolean | Domain::Button => ui::UI_ICON_SWITCH,
            Domain::Scene | Domain::Script | Domain::Automation => ui::UI_ICON_SCENE,
            Domain::Sensor | Domain::BinarySensor => ui::UI_ICON_SENSOR,
            Domain::Cover => ui::UI_ICON_COVER,
            Domain::Climate => ui::UI_ICON_SUN,
            Domain::Unknown => ui::UI_ICON_NONE,
        }
    }

    fn primary_service(self) -> Option<(&'static str, &'static str)> {
        match self {
            Domain::Light | Domain::Switch | Domain::InputBoolean => {
                Some((self.as_str(), "toggle"))
            }
            Domain::Scene | Domain::Script | Domain::Automation => Some((self.as_str(), "turn_on")),
            Domain::Button => Some(("button", "press")),
            _ => None,
        }
    }

    /// \brief The glyph that shows `state` in front of a label, and the i18n
    ///        key of what speech output says for it.
    fn state_mark(self, state: &str) -> (char, &'static str) {
        match self {
            Domain::Scene | Domain::Script | Domain::Automation => ('>', "a11y_runnable"),
            _ if state == "unavailable" || state == "unknown" => ('!', "a11y_unavailable"),
            _ if state == "on" => ('*', "a11y_on"),
            _ if state == "off" => ('o', "a11y_off"),
            _ if state == "open" => ('*', "a11y_open"),
            _ if state == "closed" => ('o', "a11y_closed"),
            _ => ('?', "a11y_unknown"),
        }
    }
}

// =================== Entity / Favorite ===================

#[derive(Clone)]
struct Entity {
    id: String,
    name: String,
    state: String,
    unit: String,
    brightness_pct: u8,
    position: u8,
    domain: Domain,
}

impl Entity {
    /// An entity from server fields; a missing name is the id, a missing
    /// state `?`.
    fn new(
        id: String,
        name: Option<String>,
        state: Option<String>,
        unit: Option<String>,
        brightness: Option<Number>,
        position: Option<Number>,
    ) -> Self {
        let brightness_pct = brightness
            .and_then(|n| n.as_u64())
            .map_or(0, |b| ((b.min(255) * 100 + 127) / 255) as u8);
        let position = position
            .and_then(|n| n.as_u64())
            .map_or(0, |p| p.min(100) as u8);
        Self {
            name: name.unwrap_or_else(|| id.clone()),
            state: state.unwrap_or_else(|| "?".to_string()),
            unit: unit.unwrap_or_default(),
            brightness_pct,
            position,
            domain: Domain::parse(&id),
            id,
        }
    }

    /// A row for an entity whose state is unknown.
    fn placeholder(id: &str, name: &str, domain: Domain) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            state: "?".to_string(),
            unit: String::new(),
            brightness_pct: 0,
            position: 0,
            domain,
        }
    }

    fn label(&self) -> String {
        let s = match self.domain {
            Domain::Sensor | Domain::BinarySensor => {
                if self.unit.is_empty() {
                    format!("{}: {}", self.name, self.state)
                } else {
                    format!("{}: {}{}", self.name, self.state, self.unit)
                }
            }
            Domain::Scene | Domain::Script | Domain::Automation => format!("> {}", self.name),
            Domain::Light if self.state == "on" && self.brightness_pct > 0 => {
                format!("* {} ({}%)", self.name, self.brightness_pct)
            }
            Domain::Cover => {
                let (glyph, _) = self.domain.state_mark(&self.state);
                format!("{} {} ({}%)", glyph, self.name, self.position)
            }
            _ => {
                let (glyph, _) = self.domain.state_mark(&self.state);
                format!("{} {}", glyph, self.name)
            }
        };
        s
    }

    /// \brief What speech output says for the marks of the row of this
    ///        entity: favorite when `fav`, then the state its glyph shows.
    ///        Sensors show their state as text and get no state word.
    fn row_alt(&self, fav: bool) -> String {
        let mut words: Vec<&str> = Vec::new();
        if fav {
            words.push(i18n::tr_key("a11y_fav"));
        }
        if !matches!(self.domain, Domain::Sensor | Domain::BinarySensor) {
            words.push(i18n::tr_key(self.domain.state_mark(&self.state).1));
        }
        describe::words(&words)
    }

    /// \brief `builder` with the row of this entity added under `item_id`,
    ///        marked as a favorite when `fav`.
    fn add_row(&self, builder: ui::ListBuilder, item_id: u32, fav: bool) -> ui::ListBuilder {
        let icon = if fav {
            ui::UI_ICON_HEART
        } else {
            self.domain.icon()
        };
        let builder = builder.item(self.label(), item_id, icon);
        let alt = self.row_alt(fav);
        if alt.is_empty() {
            builder
        } else {
            builder.alt(&alt)
        }
    }
}

#[derive(Clone)]
struct Favorite {
    id: String,
    name: String,
    domain: Domain,
}

// =================== Plugin state ===================

struct BrowseState {
    all: Vec<Entity>,
    /// The server has more entities than `all` holds.
    more: bool,
    visible: Vec<u32>,
    filter_domain: u32,
    search: String,
}

impl BrowseState {
    const fn new() -> Self {
        Self {
            all: Vec::new(),
            more: false,
            visible: Vec::new(),
            filter_domain: FILTER_ALL,
            search: String::new(),
        }
    }
}

/// The server address the setup is probing.
struct WizardState {
    host: String,
    /// Decimal port, empty for the scheme's default.
    port: String,
    /// The user typed `https://`.
    https: bool,
}

impl WizardState {
    const fn new() -> Self {
        Self {
            host: String::new(),
            port: String::new(),
            https: false,
        }
    }
}

static FAVS: PluginCell<Vec<Favorite>> = PluginCell::new(Vec::new());
static ENTITIES: PluginCell<Vec<Entity>> = PluginCell::new(Vec::new());
static BROWSE: PluginCell<BrowseState> = PluginCell::new(BrowseState::new());
static WIZARD: PluginCell<WizardState> = PluginCell::new(WizardState::new());
static SELECTED: PluginCell<Option<Entity>> = PluginCell::new(None);
static PENDING_REMOVE: PluginCell<Option<usize>> = PluginCell::new(None);
static CLIMATE: PluginCell<Option<ClimateState>> = PluginCell::new(None);
/// Alt text of the climate view, which [`climate_open`] pushes anew.
static CLIMATE_ALT: PluginCell<describe::Committed<Option<String>>> =
    PluginCell::new(describe::Committed::new());
/// The favorites in `FAVS` are the stored ones; saving is refused otherwise.
static FAVS_LOADED: PluginCell<bool> = PluginCell::new(false);
/// The server refused `/api/template` to the stored token.
static TEMPLATE_DENIED: PluginCell<bool> = PluginCell::new(false);

struct ClimateState {
    entity_id: String,
    current_temp_tenths: i32,
    /// Setpoint (midpoint of the range for dual-setpoint devices).
    target_tenths: i32,
    current_mode: String,
    pending_mode: String,
    current_fan: Option<String>,
    pending_fan: Option<String>,
    fans: Vec<String>,
    min_temp_tenths: i32,
    max_temp_tenths: i32,
    step_tenths: i32,
    range_spread_tenths: i32,
    unit: String,
    slot_modes: [Option<String>; 3],
    has_range: bool,
}

// =================== Storage ===================

fn ha_host() -> Result<Option<String>> {
    Ok(nvs::get_str(NVS_HOST, 200)?.filter(|h| !h.is_empty()))
}

fn ha_port() -> Result<String> {
    Ok(nvs::get_str(NVS_PORT, 16)?.unwrap_or_default())
}

fn ha_https() -> Result<bool> {
    Ok(nvs::get_u32(NVS_HTTPS)?.unwrap_or(0) != 0)
}

/// Parse a server address typed in the setup: `[http[s]://]host[:port][/]`.
/// The scheme is matched without regard to case. `None` for anything else,
/// such as user info, IPv6 literals, a path or a port outside 1..=65535.
fn parse_server(raw: &str) -> Option<WizardState> {
    let raw = raw.trim();
    let (rest, https) = match raw.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => (rest, true),
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => (rest, false),
        Some(_) => return None,
        None => (raw, false),
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = rest.split_once(':').unwrap_or((rest, ""));
    let host_ok = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
    let port_ok = port.is_empty()
        || (port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p != 0));
    (host_ok && port_ok).then(|| WizardState {
        host: host.to_string(),
        port: port.to_string(),
        https,
    })
}

fn ha_token() -> Option<String> {
    let bytes = rmem::read(TOKEN_NAME, 320).ok()?;
    String::from_utf8(bytes)
        .ok()
        .map(|s| s.trim_end_matches('\0').trim().to_string())
        .filter(|s| !s.is_empty())
}

fn base_url() -> Result<Option<String>> {
    let Some(host) = ha_host()? else {
        return Ok(None);
    };
    let scheme = if ha_https()? { "https" } else { "http" };
    let port = ha_port()?;
    if port.trim().is_empty() {
        Ok(Some(format!("{}://{}", scheme, host.trim())))
    } else {
        Ok(Some(format!(
            "{}://{}:{}",
            scheme,
            host.trim(),
            port.trim()
        )))
    }
}

/// The base URL for a request; a failed settings read is logged and counts as
/// a failed request.
fn request_base() -> Option<String> {
    base_url().unwrap_or_else(|e| {
        log::warn(TAG, &format!("settings read failed: {:?}", e));
        None
    })
}

/// Whether host and token are set.
fn configured() -> Result<bool> {
    Ok(ha_host()?.is_some() && ha_token().is_some())
}

/// Read the favorites. A failed read leaves them unloaded, so a later save
/// cannot overwrite the stored list.
fn favs_load() -> Result<()> {
    FAVS_LOADED.set(false);
    let raw = nvs::get_str(NVS_FAVS, 4096)?.unwrap_or_default();
    let mut out: Vec<Favorite> = Vec::new();
    for line in raw.split('\n').filter(|l| !l.is_empty()) {
        let mut parts = line.split('|');
        let id = parts.next().unwrap_or("").to_string();
        let name = parts.next().unwrap_or(&id).to_string();
        let domain_idx: u8 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0xFF);
        if id.is_empty() {
            continue;
        }
        out.push(Favorite {
            id,
            name,
            domain: Domain::from_idx(domain_idx),
        });
    }
    *FAVS.borrow_mut() = out;
    FAVS_LOADED.set(true);
    Ok(())
}

/// Persist favorites; the line format reserves `|` and newlines. Refused
/// while the stored list could not be read.
fn favs_save() -> Result<bool> {
    if !FAVS_LOADED.get() {
        ui::push_toast(i18n::tr_key("favs_save_failed"), ui::UI_ICON_ERROR, 1500)?;
        return Ok(false);
    }
    let favs = FAVS.borrow();
    let mut s = String::new();
    for f in favs.iter() {
        s.push_str(&format!(
            "{}|{}|{}\n",
            favs_field(&f.id),
            favs_field(&f.name),
            f.domain as u8
        ));
    }
    let ok = nvs::set_str(NVS_FAVS, &s).is_ok();
    if !ok {
        ui::push_toast(i18n::tr_key("favs_save_failed"), ui::UI_ICON_ERROR, 1500)?;
    }
    Ok(ok)
}

fn favs_field(v: &str) -> String {
    v.replace(['|', '\n', '\r'], "_")
}

fn favs_contains(id: &str) -> bool {
    FAVS.borrow().iter().any(|f| f.id == id)
}

// =================== HTTP ===================

/// Send an authorized request to the configured server.
/// \return The request after a complete 2xx response; otherwise (logged)
///         `Err(Some(status))` for another status, `Err(None)` when no
///         response arrived or nothing is configured.
fn ha_request(
    method: u8,
    path: &str,
    body: Option<&str>,
    timeout_ms: u32,
) -> core::result::Result<http::Request, Option<i32>> {
    let url = format!("{}{}", request_base().ok_or(None)?, path);
    let token = ha_token().ok_or(None)?;
    log::info(TAG, &format!("request {}", url));
    let sent = http::Request::open(method, &url, timeout_ms).and_then(|req| {
        req.header("Authorization", &format!("Bearer {}", token))?;
        match body {
            Some(b) => {
                req.header("Content-Type", "application/json")?;
                req.body(b.as_bytes())?;
            }
            None => req.header("Accept", "application/json")?,
        }
        let status = req.perform()?;
        Ok((req, status))
    });
    match sent {
        Ok((req, status)) if status / 100 == 2 => Ok(req),
        Ok((_, status)) => {
            log::warn(TAG, &format!("HTTP {} for {}", status, path));
            Err(Some(status))
        }
        Err(e) => {
            log::warn(TAG, &format!("{:?} for {}", e, path));
            Err(None)
        }
    }
}

/// Read at most `max` body bytes.
/// \return The bytes and whether the body was longer, `None` on a read error.
fn read_body(req: &http::Request, max: usize) -> Option<(Vec<u8>, bool)> {
    match req.read_to_vec_max(max + 1) {
        Ok(mut body) => {
            let cut = body.len() > max;
            body.truncate(max);
            Some((body, cut))
        }
        Err(e) => {
            log::warn(TAG, &format!("body read failed: {:?}", e));
            None
        }
    }
}

/// GET `path` and return its body; a body above [`STATE_BODY_MAX`] counts as
/// a failure.
fn http_get(path: &str) -> Option<Vec<u8>> {
    let req = ha_request(http::GET, path, None, HTTP_GET_TIMEOUT_MS).ok()?;
    match read_body(&req, STATE_BODY_MAX)? {
        (body, false) => Some(body),
        (_, true) => {
            log::warn(TAG, &format!("answer for {} too long", path));
            None
        }
    }
}

fn state_path(entity_id: &str) -> String {
    format!("/api/states/{}", percent_encode(entity_id))
}

/// Encode everything outside the URL unreserved set (RFC 3986).
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn http_post(path: &str, body: &str) -> core::result::Result<(), ()> {
    ha_request(http::POST, path, Some(body), HTTP_POST_TIMEOUT_MS)
        .map(drop)
        .map_err(drop)
}

/// Home Assistant entity id: `domain.object_id`, both of `[a-z0-9_]`.
fn valid_entity_id(id: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    id.split_once('.').is_some_and(|(d, o)| part(d) && part(o))
}

fn fetch_one(entity_id: &str) -> Option<Entity> {
    let body = http_get(&state_path(entity_id))?;
    parse_state_json(entity_id, &body)
}

/// The fields of a `/api/states/<id>` answer the home list shows.
#[derive(Deserialize)]
struct StateJson {
    state: Option<String>,
    attributes: Option<StateAttrs>,
}

#[derive(Deserialize, Default)]
struct StateAttrs {
    friendly_name: Option<String>,
    unit_of_measurement: Option<String>,
    brightness: Option<Number>,
    current_position: Option<Number>,
}

fn parse_state_json(entity_id: &str, body: &[u8]) -> Option<Entity> {
    let val: StateJson = serde_json::from_slice(body).ok()?;
    let a = val.attributes.unwrap_or_default();
    Some(Entity::new(
        entity_id.to_string(),
        a.friendly_name,
        val.state,
        a.unit_of_measurement,
        a.brightness,
        a.current_position,
    ))
}

/// One line of [`ROW_TEMPLATE`].
#[derive(Deserialize)]
struct Row(
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<Number>,
    Option<Number>,
);

fn parse_row(line: &[u8]) -> Option<Entity> {
    let Row(id, name, state, unit, brightness, position) = serde_json::from_slice(line).ok()?;
    valid_entity_id(&id).then(|| Entity::new(id, name, state, unit, brightness, position))
}

/// Run [`ROW_TEMPLATE`] for every state `for_clause` yields (`s` is the
/// loop variable).
/// \return At most `max_rows` entities and whether the answer held more;
///         the error of [`ha_request`] when the request failed, `Err(None)`
///         for a failed body read. An answer above `max_body` bytes is cut
///         after its last complete line.
fn fetch_rows(
    for_clause: &str,
    max_body: usize,
    max_rows: usize,
) -> core::result::Result<(Vec<Entity>, bool), Option<i32>> {
    let tmpl = format!(
        "{{% for s in {} %}}{}{{% endfor %}}",
        for_clause, ROW_TEMPLATE
    );
    let body = format!("{{\"template\":{}}}", json_string(&tmpl));
    let req = ha_request(
        http::POST,
        "/api/template",
        Some(&body),
        HTTP_TEMPLATE_TIMEOUT_MS,
    )?;
    let (mut text, mut more) = read_body(&req, max_body).ok_or(None)?;
    if more {
        let complete = text.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        text.truncate(complete);
    }
    let mut rows = text.split(|&b| b == b'\n').filter_map(parse_row);
    let out: Vec<Entity> = rows.by_ref().take(max_rows).collect();
    more |= rows.next().is_some();
    log::info(TAG, &format!("template fetched {} entities", out.len()));
    Ok((out, more))
}

/// Current entities of the favorites. One `/api/template` request; once the
/// server refuses it to this token (non-admin), one `/api/states/<id>`
/// request per favorite until the token changes or the plugin is unloaded.
/// \return `None` when the server could not be reached.
fn fetch_favorites(favs: &[Favorite]) -> Option<Vec<Entity>> {
    if !TEMPLATE_DENIED.get() {
        let ids: Vec<String> = favs
            .iter()
            .filter(|f| valid_entity_id(&f.id))
            .map(|f| format!("'{}'", f.id))
            .collect();
        let clause = format!("states if s.entity_id in [{}]", ids.join(","));
        match fetch_rows(&clause, STATE_BODY_MAX, MAX_FAVS) {
            Ok((rows, _)) => return Some(rows),
            Err(Some(HTTP_UNAUTHORIZED | HTTP_FORBIDDEN)) => {
                log::info(TAG, "template refused, reading favorites one by one");
                TEMPLATE_DENIED.set(true);
            }
            Err(_) => return None,
        }
    }
    fetch_each(favs)
}

/// One `/api/states/<id>` request per favorite. The first failure ends the
/// run, so an unreachable server costs one timeout.
/// \return `None` when not even the first favorite could be read.
fn fetch_each(favs: &[Favorite]) -> Option<Vec<Entity>> {
    let mut out = Vec::new();
    for f in favs {
        match fetch_one(&f.id) {
            Some(e) => out.push(e),
            None => break,
        }
    }
    (!out.is_empty()).then_some(out)
}

fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn call_service(
    domain: &str,
    service: &str,
    entity_id: &str,
    extra: Option<&str>,
) -> core::result::Result<(), ()> {
    let body = match extra {
        Some(e) => format!("{{\"entity_id\":{},{}}}", json_string(entity_id), e),
        None => format!("{{\"entity_id\":{}}}", json_string(entity_id)),
    };
    let path = format!("/api/services/{}/{}", domain, service);
    http_post(&path, &body).map(|_| ())
}

// =================== Setup Wizard ===================

fn wizard_start() -> Result<()> {
    let initial = match (ha_host()?, ha_port()?, ha_https()?) {
        (Some(h), p, https) if !p.is_empty() => {
            let scheme = if https { "https" } else { "http" };
            format!("{}://{}:{}", scheme, h, p)
        }
        (Some(h), _, https) => {
            let scheme = if https { "https" } else { "http" };
            format!("{}://{}", scheme, h)
        }
        _ => String::new(),
    };
    ui::push_t9_input(
        i18n::tr_key("host"),
        if initial.is_empty() {
            None
        } else {
            Some(&initial)
        },
        96,
        ACT_SETUP_HOST_DONE,
    )
}

/// Token input, always empty; the title says whether a token is stored. An
/// empty input keeps the stored token.
fn wizard_step_token() -> Result<()> {
    let state = if ha_token().is_some() {
        "token_set"
    } else {
        "token_empty"
    };
    let title = format!("{} ({})", i18n::tr_key("token_title"), i18n::tr_key(state));
    ui::push_password(&title, None, 320, ACT_SETUP_TOKEN_DONE)
}

fn probe_url(url: &str) -> bool {
    log::info(TAG, &format!("probe {}", url));
    let req = match http::Request::open(http::GET, url, 3000) {
        Ok(r) => r,
        Err(_) => return false,
    };
    match req.perform() {
        Ok(s) => {
            log::info(TAG, &format!("probe {} -> {}", url, s));
            (200..500).contains(&s)
        }
        Err(_) => false,
    }
}

fn wizard_finalize_with_probe() -> Result<()> {
    let (host, port, user_https) = {
        let w = WIZARD.borrow();
        (w.host.clone(), w.port.clone(), w.https)
    };

    let port_suffix = if port.trim().is_empty() {
        String::new()
    } else {
        format!(":{}", port.trim())
    };

    ui::push_toast(i18n::tr_key("probing"), ui::UI_ICON_INFO, 1500)?;

    if probe_url(&format!("https://{}{}/api/", host.trim(), port_suffix)) {
        wizard_save(true)
    } else if user_https {
        ui::push_toast(i18n::tr_key("ha_unreachable"), ui::UI_ICON_ERROR, 2000)?;
        home_render()
    } else {
        ui::push_confirm(
            i18n::tr_key("ha_http_fallback"),
            ui::UI_ICON_ALERT,
            ACT_SETUP_HTTP_CONFIRM,
        )
    }
}

/// Plain-HTTP probe, only after the user accepted the unencrypted transport.
fn wizard_probe_http() -> Result<()> {
    let (host, port) = {
        let w = WIZARD.borrow();
        (w.host.clone(), w.port.clone())
    };
    let port_suffix = if port.trim().is_empty() {
        String::new()
    } else {
        format!(":{}", port.trim())
    };
    if probe_url(&format!("http://{}{}/api/", host.trim(), port_suffix)) {
        wizard_save(false)
    } else {
        ui::push_toast(i18n::tr_key("ha_unreachable"), ui::UI_ICON_ERROR, 2000)?;
        home_render()
    }
}

fn wizard_save(https: bool) -> Result<()> {
    let (host, port) = {
        let w = WIZARD.borrow();
        (w.host.trim().to_string(), w.port.trim().to_string())
    };
    nvs::set_str(NVS_HOST, &host)?;
    nvs::set_str(NVS_PORT, &port)?;
    nvs::set_u32(NVS_HTTPS, u32::from(https))?;

    ui::push_toast(i18n::tr_key("url_saved"), ui::UI_ICON_SUCCESS, 1200)?;

    if ha_token().is_none() {
        wizard_step_token()
    } else {
        home_render()
    }
}

// =================== Home View ===================

/// Fetch the favorites in one request and show them; a favorite the answer
/// lacks shows as a placeholder.
fn home_render() -> Result<()> {
    let configured = configured()?;
    let favs = FAVS.borrow().clone();

    let fetched = if configured && !favs.is_empty() {
        let rows = fetch_favorites(&favs);
        if rows.is_none() {
            ui::push_toast(i18n::tr_key("ha_unreachable"), ui::UI_ICON_ERROR, 1500)?;
        }
        rows.unwrap_or_default()
    } else {
        Vec::new()
    };
    let entities = favs
        .iter()
        .map(|f| {
            fetched
                .iter()
                .find(|e| e.id == f.id)
                .cloned()
                .unwrap_or_else(|| Entity::placeholder(&f.id, &f.name, f.domain))
        })
        .collect();
    *ENTITIES.borrow_mut() = entities;

    home_redraw_only()?;
    let empty_text = if !configured {
        i18n::tr_key("status_not_configured")
    } else {
        i18n::tr_key("status_no_favorites")
    };
    ui::set_list_empty(empty_text)
}

fn home_handle_select(idx: u32) -> Result<()> {
    let entity = match ENTITIES.borrow().get(idx as usize).cloned() {
        Some(e) => e,
        None => {
            return home_open_menu();
        }
    };
    *SELECTED.borrow_mut() = Some(entity.clone());

    if let Some((domain, service)) = entity.domain.primary_service() {
        match call_service(domain, service, &entity.id, None) {
            Ok(()) => {
                let current = fetch_one(&entity.id).unwrap_or_else(|| {
                    Entity::placeholder(&entity.id, &entity.name, entity.domain)
                });
                if let Some(e) = ENTITIES.borrow_mut().get_mut(idx as usize) {
                    *e = current;
                }
                ui::push_toast(i18n::tr_key("toggle_ok"), ui::UI_ICON_SUCCESS, 800)?;
                home_redraw_only()
            }
            Err(()) => ui::push_toast(i18n::tr_key("toggle_failed"), ui::UI_ICON_ERROR, 1500),
        }
    } else if entity.domain.is_readonly() {
        let msg = if entity.unit.is_empty() {
            format!("{}: {}", entity.name, entity.state)
        } else {
            format!("{}: {}{}", entity.name, entity.state, entity.unit)
        };
        ui::push_toast(&msg, ui::UI_ICON_INFO, 1500)
    } else if entity.domain == Domain::Cover {
        cover_position_start(&entity)
    } else if entity.domain == Domain::Climate {
        climate_open(&entity)
    } else {
        ui::push_toast(i18n::tr_key("unsupported"), ui::UI_ICON_INFO, 1200)
    }
}

fn home_redraw_only() -> Result<()> {
    let title = i18n::tr_meta("name");
    let mut builder = ui::ListBuilder::new(title)
        .on_select(ACT_HOME_SELECT)
        .on_menu(ACT_HOME_MENU);
    for (i, e) in ENTITIES.borrow().iter().enumerate() {
        builder = e.add_row(builder, i as u32, false);
    }
    builder.replace()?;
    ui::set_footer(i18n::tr_key("hint_home"))
}

fn home_open_menu() -> Result<()> {
    let configured = configured()?;
    let entity = SELECTED.borrow().clone();
    let mut builder =
        ui::ContextMenuBuilder::new(i18n::tr_core("core.actions")).on_select(ACT_HOME_CTX_PICK);

    if let Some(e) = entity.as_ref() {
        if e.domain == Domain::Light {
            builder = builder.item(
                i18n::tr_core("core.brightness"),
                CTX_BRIGHTNESS,
                ui::UI_ICON_SUN,
            );
            builder = builder.item(i18n::tr_key("color"), CTX_COLOR, ui::UI_ICON_DIAMOND);
        }
        if e.domain == Domain::Cover {
            builder = builder.item(
                i18n::tr_key("cover_position"),
                CTX_COVER_POSITION,
                ui::UI_ICON_UPDOWN,
            );
        }
    }
    if configured {
        builder = builder.item(
            i18n::tr_key("browse_all"),
            CTX_BROWSE,
            ui::UI_ICON_ARROW_RIGHT,
        );
    }
    if entity.is_some() {
        builder = builder.item(i18n::tr_key("remove"), CTX_REMOVE, ui::UI_ICON_REMOVE);
    }
    builder = builder.item(i18n::tr_key("setup_wizard"), CTX_SETUP, ui::UI_ICON_PLAY);
    builder = builder.item(
        i18n::tr_key("token_title"),
        CTX_EDIT_TOKEN,
        ui::UI_ICON_PARAGRAPH,
    );
    builder = builder.item(i18n::tr_key("reset_module"), CTX_RESET, ui::UI_ICON_ALERT);
    builder.push()
}

fn home_ctx_pick(item_id: u32) -> Result<()> {
    let entity = SELECTED.borrow().clone();
    let selected_idx = entity
        .as_ref()
        .and_then(|sel| ENTITIES.borrow().iter().position(|e| e.id == sel.id));
    match item_id {
        CTX_BRIGHTNESS => {
            if let Some(e) = entity {
                if e.domain == Domain::Light {
                    light_brightness_start(&e)?;
                }
            }
        }
        CTX_COLOR => {
            if let Some(e) = entity {
                if e.domain == Domain::Light {
                    light_color_start(&e)?;
                }
            }
        }
        CTX_COVER_POSITION => {
            if let Some(e) = entity {
                if e.domain == Domain::Cover {
                    cover_position_start(&e)?;
                }
            }
        }
        CTX_BROWSE => browse_open()?,
        CTX_SETUP => wizard_start()?,
        CTX_EDIT_TOKEN => wizard_step_token()?,
        CTX_REMOVE => {
            if let (Some(e), Some(i)) = (entity, selected_idx) {
                *PENDING_REMOVE.borrow_mut() = Some(i);
                let prompt = format!("{}\n{}", e.name, i18n::tr_key("remove_confirm"));
                ui::push_confirm(&prompt, ui::UI_ICON_ALERT, ACT_REMOVE_FAV_CONFIRM)?;
            }
        }
        CTX_RESET => {
            ui::push_confirm(
                i18n::tr_key("reset_confirm"),
                ui::UI_ICON_ALERT,
                ACT_RESET_CONFIRM,
            )?;
        }
        _ => {}
    }
    Ok(())
}

// =================== Browse View ===================

fn browse_open() -> Result<()> {
    ui::push_toast(i18n::tr_key("loading"), ui::UI_ICON_INFO, 800)?;
    match fetch_rows("states", BROWSE_BODY_MAX, BROWSE_MAX) {
        Ok((mut entities, more)) => {
            entities.sort_by_cached_key(|e| (e.name.to_lowercase(), e.id.clone()));
            let mut b = BROWSE.borrow_mut();
            b.all = entities;
            b.more = more;
            b.filter_domain = FILTER_ALL;
            b.search.clear();
            drop(b);
            browse_rebuild_visible();
            browse_render()
        }
        Err(_) => ui::push_toast(i18n::tr_key("ha_unreachable"), ui::UI_ICON_ERROR, 1500),
    }
}

fn browse_rebuild_visible() {
    let mut b = BROWSE.borrow_mut();
    let filter = b.filter_domain;
    let search = b.search.to_lowercase();
    let mut visible: Vec<u32> = Vec::with_capacity(b.all.len());
    for (i, e) in b.all.iter().enumerate() {
        if filter != FILTER_ALL && e.domain as u32 != filter {
            continue;
        }
        if !search.is_empty()
            && !e.name.to_lowercase().contains(&search)
            && !e.id.to_lowercase().contains(&search)
        {
            continue;
        }
        visible.push(i as u32);
    }
    b.visible = visible;
}

fn browse_render() -> Result<()> {
    let b = BROWSE.borrow();
    let suffix = match b.filter_domain {
        FILTER_ALL => "all".to_string(),
        d => Domain::from_idx(d as u8).as_str().to_string(),
    };
    let title = format!(
        "{} [{}/{}{}]",
        i18n::tr_key("browse"),
        b.visible.len(),
        b.all.len(),
        if b.more { "+" } else { "" }
    );
    let mut builder = ui::ListBuilder::new(&title)
        .on_select(ACT_BROWSE_SELECT)
        .on_menu(ACT_BROWSE_MENU);
    for &idx in b.visible.iter() {
        let e = &b.all[idx as usize];
        builder = e.add_row(builder, idx, favs_contains(&e.id));
    }
    builder.push()?;
    let footer = format!("{}  {}", suffix, i18n::tr_key("hint_browse"));
    ui::set_footer(&footer)
}

fn browse_select(idx: u32) -> Result<()> {
    let b = BROWSE.borrow();
    let entity = match b.all.get(idx as usize).cloned() {
        Some(e) => e,
        None => return Ok(()),
    };
    drop(b);
    if favs_contains(&entity.id) {
        return ui::push_toast(i18n::tr_key("already_fav"), ui::UI_ICON_INFO, 1000);
    }
    {
        let mut favs = FAVS.borrow_mut();
        if favs.len() >= MAX_FAVS {
            drop(favs);
            return ui::push_toast(i18n::tr_key("max_favs"), ui::UI_ICON_ALERT, 1500);
        }
        favs.push(Favorite {
            id: entity.id.clone(),
            name: entity.name.clone(),
            domain: entity.domain,
        });
    }
    let saved = favs_save()?;
    ui::pop()?;
    home_render()?;
    if saved {
        ui::push_toast(i18n::tr_key("added"), ui::UI_ICON_SUCCESS, 800)?;
    }
    Ok(())
}

fn browse_open_filter_menu() -> Result<()> {
    let mut builder =
        ui::ListBuilder::new(i18n::tr_key("filter")).on_select(ACT_BROWSE_FILTER_PICK);
    builder = builder.item(i18n::tr_key("search"), FILTER_SEARCH, ui::UI_ICON_CIRCLE);
    builder = builder.item(i18n::tr_key("all_domains"), FILTER_ALL, ui::UI_ICON_BAR);
    builder = builder.item(
        i18n::tr_key("lights"),
        Domain::Light as u32,
        ui::UI_ICON_LIGHT,
    );
    builder = builder.item(
        i18n::tr_key("switches"),
        Domain::Switch as u32,
        ui::UI_ICON_SWITCH,
    );
    builder = builder.item(
        i18n::tr_key("scenes"),
        Domain::Scene as u32,
        ui::UI_ICON_SCENE,
    );
    builder = builder.item(
        i18n::tr_key("scripts"),
        Domain::Script as u32,
        ui::UI_ICON_MUSIC,
    );
    builder = builder.item(
        i18n::tr_key("buttons"),
        Domain::Button as u32,
        ui::UI_ICON_PLAY,
    );
    builder = builder.item(
        i18n::tr_key("covers"),
        Domain::Cover as u32,
        ui::UI_ICON_COVER,
    );
    builder = builder.item(
        i18n::tr_key("climates"),
        Domain::Climate as u32,
        ui::UI_ICON_SUN,
    );
    builder = builder.item(
        i18n::tr_key("sensors"),
        Domain::Sensor as u32,
        ui::UI_ICON_SENSOR,
    );
    builder.push()
}

fn browse_filter_pick(item_id: u32) -> Result<()> {
    ui::pop()?;
    if item_id == FILTER_SEARCH {
        let initial = BROWSE.borrow().search.clone();
        return ui::push_t9_input(
            i18n::tr_key("search"),
            if initial.is_empty() {
                None
            } else {
                Some(&initial)
            },
            48,
            ACT_BROWSE_SEARCH_DONE,
        );
    }
    BROWSE.borrow_mut().filter_domain = item_id;
    browse_rebuild_visible();
    browse_render()
}

fn browse_search_done(text: Option<String>) -> Result<()> {
    if let Some(t) = text {
        BROWSE.borrow_mut().search = t.trim().to_string();
    }
    browse_rebuild_visible();
    browse_render()
}

// =================== Light Detail ===================

fn light_brightness_start(e: &Entity) -> Result<()> {
    *SELECTED.borrow_mut() = Some(e.clone());
    let initial = e.brightness_pct.clamp(1, 100) as i32;
    ui::SliderBuilder::new(i18n::tr_core("core.brightness"))
        .range(0, 100)
        .initial(initial)
        .step(5)
        .unit("%")
        .on_save(ACT_LIGHT_BRIGHT_DONE)
        .push()
}

fn light_brightness_done(value: i32) -> Result<()> {
    let entity = match SELECTED.borrow().clone() {
        Some(e) => e,
        None => return Ok(()),
    };
    let value = value.clamp(0, 100);
    let result = if value == 0 {
        call_service("light", "turn_off", &entity.id, None)
    } else {
        let extra = format!("\"brightness_pct\":{}", value);
        call_service("light", "turn_on", &entity.id, Some(&extra))
    };
    match result {
        Ok(()) => {
            ui::push_toast(i18n::tr_core("core.saved"), ui::UI_ICON_SUCCESS, 800)?;
            home_render()
        }
        Err(()) => ui::push_toast(i18n::tr_key("save_failed"), ui::UI_ICON_ERROR, 1500),
    }
}

fn light_color_start(e: &Entity) -> Result<()> {
    *SELECTED.borrow_mut() = Some(e.clone());
    ui::push_color_picker(255, 255, 255, ACT_LIGHT_COLOR_PICK)
}

fn light_color_done(packed: u32) -> Result<()> {
    let entity = match SELECTED.borrow().clone() {
        Some(e) => e,
        None => return Ok(()),
    };
    let r = (packed >> 16) & 0xFF;
    let g = (packed >> 8) & 0xFF;
    let b = packed & 0xFF;
    let result = if r == 0 && g == 0 && b == 0 {
        call_service("light", "turn_off", &entity.id, None)
    } else {
        let extra = format!("\"rgb_color\":[{},{},{}]", r, g, b);
        call_service("light", "turn_on", &entity.id, Some(&extra))
    };
    match result {
        Ok(()) => {
            ui::push_toast(i18n::tr_core("core.saved"), ui::UI_ICON_SUCCESS, 800)?;
            home_render()
        }
        Err(()) => ui::push_toast(i18n::tr_key("save_failed"), ui::UI_ICON_ERROR, 1500),
    }
}

// =================== Cover Detail ===================

fn cover_position_start(e: &Entity) -> Result<()> {
    *SELECTED.borrow_mut() = Some(e.clone());
    let initial = e.position.min(100) as i32;
    ui::SliderBuilder::new(i18n::tr_key("cover_position"))
        .range(0, 100)
        .initial(initial)
        .step(5)
        .unit("%")
        .on_save(ACT_COVER_POS_DONE)
        .push()
}

fn cover_position_done(value: i32) -> Result<()> {
    let entity = match SELECTED.borrow().clone() {
        Some(e) => e,
        None => return Ok(()),
    };
    let value = value.clamp(0, 100);
    let extra = format!("\"position\":{}", value);
    match call_service("cover", "set_cover_position", &entity.id, Some(&extra)) {
        Ok(()) => {
            ui::push_toast(i18n::tr_core("core.saved"), ui::UI_ICON_SUCCESS, 800)?;
            home_render()
        }
        Err(()) => ui::push_toast(i18n::tr_key("save_failed"), ui::UI_ICON_ERROR, 1500),
    }
}

// =================== Climate Detail ===================

/// The fields of a climate entity's `/api/states/<id>` answer.
#[derive(Deserialize)]
struct ClimateJson {
    state: Option<String>,
    attributes: Option<ClimateAttrs>,
}

#[derive(Deserialize)]
struct ClimateAttrs {
    current_temperature: Option<f64>,
    temperature: Option<f64>,
    target_temp_low: Option<f64>,
    target_temp_high: Option<f64>,
    min_temp: Option<f64>,
    max_temp: Option<f64>,
    target_temp_step: Option<f64>,
    temperature_unit: Option<String>,
    hvac_modes: Option<Vec<String>>,
    fan_modes: Option<Vec<String>>,
    fan_mode: Option<String>,
}

fn parse_climate_state(entity_id: &str, body: &[u8]) -> Option<ClimateState> {
    let val: ClimateJson = serde_json::from_slice(body).ok()?;
    let state = val.state.unwrap_or_else(|| "off".to_string());
    let attrs = val.attributes?;
    let current = attrs.current_temperature.unwrap_or(20.0);
    let target = attrs.temperature.unwrap_or(current);
    let target_low = attrs.target_temp_low;
    let target_high = attrs.target_temp_high;
    let min = attrs.min_temp.unwrap_or(5.0);
    let max = attrs.max_temp.unwrap_or(30.0);
    let step = attrs.target_temp_step.unwrap_or(0.5);
    let unit = attrs
        .temperature_unit
        .unwrap_or_else(|| "\u{00b0}C".to_string());
    let modes = attrs.hvac_modes.unwrap_or_default();
    let fans = attrs.fan_modes.unwrap_or_default();
    let current_fan = attrs.fan_mode;

    let (has_range, spread_tenths, target_tenths) = match (target_low, target_high) {
        (Some(lo), Some(hi)) => (true, ((hi - lo) * 10.0) as i32, ((lo + hi) * 5.0) as i32),
        _ => (false, 0, (target * 10.0) as i32),
    };

    let slot_modes = resolve_mode_slots(&modes);

    Some(ClimateState {
        entity_id: entity_id.to_string(),
        current_temp_tenths: (current * 10.0) as i32,
        target_tenths,
        current_mode: state.clone(),
        pending_mode: state,
        current_fan: current_fan.clone(),
        pending_fan: current_fan,
        fans,
        min_temp_tenths: (min * 10.0) as i32,
        max_temp_tenths: (max * 10.0) as i32,
        step_tenths: ((step * 10.0) as i32).max(1),
        range_spread_tenths: spread_tenths,
        unit,
        slot_modes,
        has_range,
    })
}

fn resolve_mode_slots(modes: &[String]) -> [Option<String>; 3] {
    let mut slots: [Option<String>; 3] = [Some("off".to_string()), None, None];

    if modes.iter().any(|m| m == "heat") {
        slots[1] = Some("heat".to_string());
    } else {
        for fb in ["heat_cool", "auto", "dry", "fan_only"].iter() {
            if modes.iter().any(|m| m.as_str() == *fb) {
                slots[1] = Some((*fb).to_string());
                break;
            }
        }
    }

    if modes.iter().any(|m| m == "cool") {
        slots[2] = Some("cool".to_string());
    } else {
        for fb in ["auto", "heat_cool", "dry", "fan_only"].iter() {
            if modes.iter().any(|m| m.as_str() == *fb) && slots[1].as_deref() != Some(*fb) {
                slots[2] = Some((*fb).to_string());
                break;
            }
        }
    }
    slots
}

fn climate_open(e: &Entity) -> Result<()> {
    let body = match http_get(&state_path(&e.id)) {
        Some(b) => b,
        None => {
            return ui::push_toast(i18n::tr_key("ha_unreachable"), ui::UI_ICON_ERROR, 1500);
        }
    };
    let mut st = match parse_climate_state(&e.id, &body) {
        Some(s) => s,
        None => {
            return ui::push_toast(i18n::tr_key("ha_error"), ui::UI_ICON_ERROR, 1500);
        }
    };

    let (lo, hi) = if st.has_range {
        (
            st.min_temp_tenths + st.range_spread_tenths / 2,
            st.max_temp_tenths - st.range_spread_tenths / 2,
        )
    } else {
        (st.min_temp_tenths, st.max_temp_tenths)
    };
    st.target_tenths = clamp_ordered(st.target_tenths, lo, hi);
    let target_tenths = st.target_tenths;

    canvas::push(&e.name, ACT_CLIMATE_KEY, ACT_CLIMATE_WIDGET)?;
    *CLIMATE_ALT.borrow_mut() = describe::Committed::new();
    canvas::add_slider(
        W_CLIMATE_SLIDER,
        st.min_temp_tenths,
        st.max_temp_tenths,
        target_tenths,
        st.step_tenths,
    )?;
    canvas::set_focus(W_CLIMATE_SLIDER)?;
    canvas::set_key_repeat(400, 120)?;
    canvas::set_footer(i18n::tr_key("climate_footer"))?;

    *CLIMATE.borrow_mut() = Some(st);
    climate_render()
}

fn climate_render() -> Result<()> {
    let st_ref = CLIMATE.borrow();
    let st = match st_ref.as_ref() {
        Some(s) => s,
        None => return Ok(()),
    };
    let (w, _h) = canvas::body_size()?;
    let target = canvas::get_value(W_CLIMATE_SLIDER)?;

    canvas::clear()?;
    canvas::set_text_inverted(false)?;

    canvas::set_text_size(1)?;
    let cur_label = format_temp(st.current_temp_tenths, &st.unit);
    let cur_hdr = format!("{}  {}", i18n::tr_key("climate_current"), cur_label);
    canvas::draw_text_aligned(0, 2, w as i16, &cur_hdr, canvas::ALIGN_RIGHT)?;

    canvas::set_text_size(2)?;
    let target_label = format_temp(target, &st.unit);
    canvas::draw_text_aligned(0, 14, w as i16, &target_label, canvas::ALIGN_CENTER)?;

    let bar_y = 32;
    let bar_h = 8;
    let bar_x = 20;
    let bar_w = (w as i16) - 40;
    canvas::draw_rect(bar_x, bar_y, bar_w, bar_h, false)?;
    let range = (st.max_temp_tenths - st.min_temp_tenths).max(1);
    let fill = ((target - st.min_temp_tenths) as i32 * (bar_w as i32 - 4) / range) as i16;
    canvas::draw_rect(bar_x + 2, bar_y + 2, fill.max(0), bar_h - 4, true)?;

    canvas::set_text_size(1)?;
    canvas::draw_text(2, bar_y + 1, "[4]")?;
    canvas::draw_text(w as i16 - 18, bar_y + 1, "[6]")?;

    let btn_y = 46;
    let btn_h = 14;
    let btn_w = (w as i16 - 8) / 3;
    for i in 0..3 {
        let x = 4 + i as i16 * btn_w;
        let mode = &st.slot_modes[i];
        let active = mode
            .as_deref()
            .map(|m| m == st.pending_mode)
            .unwrap_or(false);
        let key_label = format!("[{}]", i + 1);
        if let Some(m) = mode {
            canvas::draw_rect(x, btn_y, btn_w - 4, btn_h, active)?;
            canvas::set_text_inverted(active)?;
            let label = mode_label(m);
            let lbl = format!("{} {}", key_label, label);
            canvas::draw_text_aligned(x + 2, btn_y + 3, btn_w - 8, &lbl, canvas::ALIGN_CENTER)?;
        } else {
            canvas::draw_rect(x, btn_y, btn_w - 4, btn_h, false)?;
            canvas::set_text_inverted(false)?;
            canvas::draw_text_aligned(
                x + 2,
                btn_y + 3,
                btn_w - 8,
                key_label.as_str(),
                canvas::ALIGN_CENTER,
            )?;
        }
    }
    canvas::set_text_inverted(false)?;

    if !st.fans.is_empty() {
        let fan_y = 64;
        let fan_label = st.pending_fan.as_deref().unwrap_or("-");
        let label = format!("[5] {}: < {} >", i18n::tr_key("climate_fan"), fan_label);
        canvas::draw_text(2, fan_y, &label)?;
    }

    let active_mode = i18n::fill(
        i18n::tr_key("a11y_mode"),
        &[("mode", mode_label(&st.pending_mode))],
    );
    drop(st_ref);
    canvas::commit(false)?;
    describe_climate(active_mode);
    Ok(())
}

/// \brief Speech output reads the active mode, which the climate view shows
///        only as an inverted button, as alt text.
fn describe_climate(active_mode: String) {
    let committed = CLIMATE_ALT.borrow_mut().set_alt(Some(active_mode));
    log::if_err(TAG, committed);
}

fn mode_label(mode: &str) -> &str {
    match mode {
        "off" => i18n::tr_key("mode_off"),
        "heat" => i18n::tr_key("mode_heat"),
        "cool" => i18n::tr_key("mode_cool"),
        "auto" | "heat_cool" => i18n::tr_key("mode_auto"),
        "dry" => i18n::tr_key("mode_dry"),
        "fan_only" => i18n::tr_key("mode_fan"),
        _ => mode,
    }
}

/// `i32::clamp` panics on inverted bounds; device-reported limits can be.
fn clamp_ordered(v: i32, a: i32, b: i32) -> i32 {
    v.clamp(a.min(b), a.max(b))
}

fn format_temp(tenths: i32, unit: &str) -> String {
    let int_part = tenths / 10;
    let frac = (tenths.abs() % 10) as u32;
    if tenths < 0 && int_part == 0 {
        format!("-0.{}{}", frac, unit)
    } else {
        format!("{}.{}{}", int_part, frac, unit)
    }
}

fn climate_handle_key(key: char) -> Result<()> {
    let mut st_ref = CLIMATE.borrow_mut();
    let st = match st_ref.as_mut() {
        Some(s) => s,
        None => return Ok(()),
    };
    match key {
        '1' | '2' | '3' => {
            let slot = (key as u8 - b'1') as usize;
            if let Some(mode) = st.slot_modes[slot].clone() {
                st.pending_mode = mode;
            }
        }
        '5' => {
            if st.fans.is_empty() {
                return Ok(());
            }
            let cur = st.pending_fan.clone().unwrap_or_default();
            let idx = st.fans.iter().position(|f| f == &cur).unwrap_or(0);
            let next = (idx + 1) % st.fans.len();
            st.pending_fan = Some(st.fans[next].clone());
        }
        'Y' => {
            drop(st_ref);
            return climate_commit();
        }
        'N' => {
            drop(st_ref);
            return climate_close();
        }
        _ => return Ok(()),
    }
    drop(st_ref);
    climate_render()
}

/// Leave the climate canvas for the home list.
fn climate_close() -> Result<()> {
    *CLIMATE.borrow_mut() = None;
    ui::pop()?;
    home_render()
}

fn climate_commit() -> Result<()> {
    let st = match CLIMATE.borrow().as_ref() {
        Some(s) => ClimateSnapshot::from(s),
        None => return Ok(()),
    };

    let target_tenths = canvas::get_value(W_CLIMATE_SLIDER)?;

    let mut any_err = false;

    if st.pending_mode != st.current_mode {
        let extra = format!("\"hvac_mode\":{}", json_string(&st.pending_mode));
        if call_service("climate", "set_hvac_mode", &st.entity_id, Some(&extra)).is_err() {
            any_err = true;
        }
    }
    if st.pending_mode != "off" {
        let target_changed = (target_tenths - st.start_target_tenths).abs() >= 1;
        if target_changed {
            let extra = if st.has_range && st.range_spread_tenths > 0 {
                let low = target_tenths - st.range_spread_tenths / 2;
                let high = target_tenths + st.range_spread_tenths / 2;
                format!(
                    "\"target_temp_low\":{}.{},\"target_temp_high\":{}.{}",
                    low / 10,
                    (low.abs() % 10),
                    high / 10,
                    (high.abs() % 10)
                )
            } else {
                format!(
                    "\"temperature\":{}.{}",
                    target_tenths / 10,
                    (target_tenths.abs() % 10)
                )
            };
            if call_service("climate", "set_temperature", &st.entity_id, Some(&extra)).is_err() {
                any_err = true;
            }
        }
    }
    if st.pending_fan != st.current_fan {
        if let Some(fan) = st.pending_fan.as_ref() {
            let extra = format!("\"fan_mode\":{}", json_string(fan));
            if call_service("climate", "set_fan_mode", &st.entity_id, Some(&extra)).is_err() {
                any_err = true;
            }
        }
    }

    if any_err {
        ui::push_toast(i18n::tr_key("save_failed"), ui::UI_ICON_ERROR, 1500)?;
    } else {
        ui::push_toast(i18n::tr_core("core.saved"), ui::UI_ICON_SUCCESS, 800)?;
    }

    climate_close()
}

struct ClimateSnapshot {
    entity_id: String,
    current_mode: String,
    pending_mode: String,
    current_fan: Option<String>,
    pending_fan: Option<String>,
    range_spread_tenths: i32,
    has_range: bool,
    start_target_tenths: i32,
}

impl From<&ClimateState> for ClimateSnapshot {
    fn from(s: &ClimateState) -> Self {
        Self {
            entity_id: s.entity_id.clone(),
            current_mode: s.current_mode.clone(),
            pending_mode: s.pending_mode.clone(),
            current_fan: s.current_fan.clone(),
            pending_fan: s.pending_fan.clone(),
            range_spread_tenths: s.range_spread_tenths,
            has_range: s.has_range,
            start_target_tenths: s.target_tenths,
        }
    }
}

// =================== Reset ===================

fn reset_all() -> Result<()> {
    for key in [NVS_HOST, NVS_PORT, NVS_HTTPS, NVS_FAVS] {
        match nvs::erase(key) {
            Ok(()) | Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
    }
    match rmem::erase(TOKEN_NAME) {
        Ok(()) | Err(Error::NotFound) => {}
        Err(e) => return Err(e),
    }
    FAVS.borrow_mut().clear();
    FAVS_LOADED.set(true);
    TEMPLATE_DENIED.set(false);
    ENTITIES.borrow_mut().clear();
    BROWSE.borrow_mut().all.clear();
    BROWSE.borrow_mut().visible.clear();
    SELECTED.borrow_mut().take();
    Ok(())
}

// =================== Plugin entry points ===================

#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    log::info(TAG, "init");
    log::if_err(TAG, favs_load());
    0
}

#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    log::info(TAG, "deinit");
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    log::info(TAG, "enter");
    log::if_err(TAG, favs_load());
    log::if_err(TAG, home_render());
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    SELECTED.borrow_mut().take();
    PENDING_REMOVE.borrow_mut().take();
    BROWSE.borrow_mut().all.clear();
    BROWSE.borrow_mut().visible.clear();
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
    log::if_err(TAG, on_action(action_id, user_data));
    0
}

fn on_action(action_id: u32, user_data: u32) -> Result<()> {
    match action_id {
        ACT_HOME_SELECT => {
            let picked = ENTITIES.borrow().get(user_data as usize).cloned();
            *SELECTED.borrow_mut() = picked;
            home_handle_select(user_data)?;
        }
        ACT_HOME_MENU => {
            let picked = ENTITIES.borrow().get(user_data as usize).cloned();
            *SELECTED.borrow_mut() = picked;
            home_open_menu()?;
        }
        ACT_HOME_CTX_PICK => home_ctx_pick(user_data)?,

        ACT_BROWSE_SELECT => browse_select(user_data)?,
        ACT_BROWSE_MENU => browse_open_filter_menu()?,
        ACT_BROWSE_FILTER_PICK => browse_filter_pick(user_data)?,
        ACT_BROWSE_SEARCH_DONE => {
            let text = if user_data == 1 {
                ui::consume_input_text(48)?
            } else {
                None
            };
            browse_search_done(text)?;
        }

        ACT_SETUP_HOST_DONE => {
            if user_data == 1 {
                if let Some(t) = ui::consume_input_text(96)? {
                    let raw = t.trim();
                    if raw.is_empty() {
                        ui::push_toast(i18n::tr_key("host_required"), ui::UI_ICON_ERROR, 1500)?;
                        return home_render();
                    }
                    let Some(server) = parse_server(raw) else {
                        ui::push_toast(i18n::tr_key("host_invalid"), ui::UI_ICON_ERROR, 2000)?;
                        return home_render();
                    };
                    *WIZARD.borrow_mut() = server;
                    wizard_finalize_with_probe()?;
                }
            } else {
                home_render()?;
            }
        }
        ACT_SETUP_HTTP_CONFIRM => {
            if user_data == 1 {
                wizard_probe_http()?;
            } else {
                home_render()?;
            }
        }
        ACT_SETUP_TOKEN_DONE => {
            if user_data == 1 {
                if let Some(t) = ui::consume_input_text(320)? {
                    let trimmed = t.trim();
                    if !trimmed.is_empty() {
                        if rmem::write(TOKEN_NAME, trimmed.as_bytes()).is_ok() {
                            TEMPLATE_DENIED.set(false);
                            ui::push_toast(i18n::tr_key("token_ok"), ui::UI_ICON_SUCCESS, 1000)?;
                        } else {
                            ui::push_toast(i18n::tr_key("save_failed"), ui::UI_ICON_ERROR, 1500)?;
                        }
                    }
                }
            }
            home_render()?;
        }

        ACT_LIGHT_BRIGHT_DONE => {
            if user_data == 1 {
                if let Some(v) = ui::consume_input_int()? {
                    light_brightness_done(v)?;
                }
            } else {
                home_render()?;
            }
        }
        ACT_LIGHT_COLOR_PICK => {
            if user_data == 1 {
                if let Some(v) = ui::consume_input_int()? {
                    light_color_done(v as u32)?;
                }
            } else {
                home_render()?;
            }
        }

        ACT_COVER_POS_DONE => {
            if user_data == 1 {
                if let Some(v) = ui::consume_input_int()? {
                    cover_position_done(v)?;
                }
            } else {
                home_render()?;
            }
        }

        ACT_REMOVE_FAV_CONFIRM => {
            if user_data == 1 {
                if let Some(i) = PENDING_REMOVE.borrow_mut().take() {
                    let mut favs = FAVS.borrow_mut();
                    if i < favs.len() {
                        favs.remove(i);
                    }
                    drop(favs);
                    SELECTED.borrow_mut().take();
                    if favs_save()? {
                        ui::push_toast(i18n::tr_key("removed"), ui::UI_ICON_SUCCESS, 800)?;
                    }
                }
            } else {
                PENDING_REMOVE.borrow_mut().take();
            }
            home_render()?;
        }
        ACT_CLIMATE_KEY => {
            // Canvas key callback: user_data carries the ASCII key code.
            climate_handle_key(user_data as u8 as char)?;
        }
        ACT_CLIMATE_WIDGET => {
            let event = user_data;
            if event == canvas::WIDGET_COMMITTED {
                climate_commit()?;
            } else if event == canvas::WIDGET_CANCELLED {
                climate_close()?;
            } else {
                climate_render()?;
            }
        }

        ACT_RESET_CONFIRM => {
            if user_data == 1 {
                match reset_all() {
                    Ok(()) => {
                        ui::push_toast(i18n::tr_key("reset_done"), ui::UI_ICON_SUCCESS, 1000)?
                    }
                    Err(e) => {
                        log::warn(TAG, &format!("reset failed: {:?}", e));
                        ui::push_toast(i18n::tr_key("reset_failed"), ui::UI_ICON_ERROR, 1500)?;
                    }
                }
            }
            home_render()?;
        }

        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_address_forms() {
        let s = parse_server(" HTTPS://ha.local:8123/ ").unwrap();
        assert_eq!(
            (s.host.as_str(), s.port.as_str(), s.https),
            ("ha.local", "8123", true)
        );
        let s = parse_server("192.168.1.5").unwrap();
        assert_eq!(
            (s.host.as_str(), s.port.as_str(), s.https),
            ("192.168.1.5", "", false)
        );
        for bad in [
            "", "ftp://ha", "user@ha", "ha/api", "ha:0", "ha:65536", "ha:+80", "[::1]", "ha local",
        ] {
            assert!(parse_server(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn entity_ids() {
        assert!(valid_entity_id("light.kitchen_2"));
        for bad in [
            "light",
            "light.",
            ".x",
            "Light.x",
            "light.a.b",
            "light.a-b",
            "light.a|b",
        ] {
            assert!(!valid_entity_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn path_and_body_encoding() {
        assert_eq!(state_path("a.b/../c d"), "/api/states/a.b%2F..%2Fc%20d");
        assert_eq!(json_string("a\"\\\n\u{1}"), "\"a\\\"\\\\\\n\\u0001\"");
    }

    #[test]
    fn template_rows() {
        let e = parse_row(br#"["light.k", "Kitchen", "on", null, 255, null]"#).unwrap();
        assert_eq!(
            (e.name.as_str(), e.state.as_str(), e.brightness_pct),
            ("Kitchen", "on", 100)
        );
        assert_eq!(e.domain, Domain::Light);
        let e = parse_row(br#"["sensor.t", null, null, "C", null, null]"#).unwrap();
        assert_eq!(
            (e.name.as_str(), e.state.as_str(), e.unit.as_str()),
            ("sensor.t", "?", "C")
        );
        // A name or state with a separator stays one field; a bad id is no row.
        let e = parse_row(br#"["switch.a", "x|y\nz", "on", null, null, null]"#).unwrap();
        assert_eq!(e.name, "x|y\nz");
        assert!(parse_row(br#"["Bad Id", null, null, null, null, null]"#).is_none());
        assert!(parse_row(b"not json").is_none());
    }

    #[test]
    fn state_answer() {
        let body =
            br#"{"state":"open","attributes":{"current_position":250,"friendly_name":"Door"}}"#;
        let e = parse_state_json("cover.door", body).unwrap();
        assert_eq!(
            (e.name.as_str(), e.state.as_str(), e.position),
            ("Door", "open", 100)
        );
        let e = parse_state_json("light.x", br#"{"attributes":{"brightness":128}}"#).unwrap();
        assert_eq!((e.state.as_str(), e.brightness_pct), ("?", 50));
        assert!(parse_state_json("light.x", b"[1]").is_none());
    }

    #[test]
    fn climate_answer() {
        let body = br#"{"state":"heat_cool","attributes":{"current_temperature":21.5,
            "target_temp_low":19.0,"target_temp_high":23.0,"target_temp_step":0.01,
            "hvac_modes":["off","heat_cool","cool"],"fan_mode":"low"}}"#;
        let c = parse_climate_state("climate.x", body).unwrap();
        assert!(c.has_range);
        assert_eq!((c.target_tenths, c.range_spread_tenths), (210, 40));
        assert_eq!((c.current_temp_tenths, c.step_tenths), (215, 1));
        assert_eq!((c.min_temp_tenths, c.max_temp_tenths), (50, 300));
        assert_eq!(c.current_fan.as_deref(), Some("low"));
        assert_eq!(
            c.slot_modes,
            [
                Some("off".into()),
                Some("heat_cool".into()),
                Some("cool".into())
            ]
        );
        assert!(parse_climate_state("climate.x", br#"{"state":"off"}"#).is_none());
    }

    #[test]
    fn mode_slots_never_repeat_a_fallback() {
        let modes = ["off".to_string(), "auto".to_string()];
        assert_eq!(
            resolve_mode_slots(&modes),
            [Some("off".into()), Some("auto".into()), None]
        );
    }

    #[test]
    fn temperatures() {
        assert_eq!(format_temp(215, "C"), "21.5C");
        assert_eq!(format_temp(-5, "C"), "-0.5C");
        assert_eq!(format_temp(-15, "C"), "-1.5C");
        assert_eq!(clamp_ordered(50, 30, 10), 30);
    }
}
