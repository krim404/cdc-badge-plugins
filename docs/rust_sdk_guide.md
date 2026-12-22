# Rust SDK Guide

The `cdc-badge-plugin` crate provides safe Rust wrappers over the host API. A
plugin is a `cdylib` with `#[no_mangle]` lifecycle exports, not a binary. For
the build and install flow see [getting_started.md](getting_started.md).

## Cargo dependency

```toml
[dependencies]
cdc-badge-plugin = { git = "https://github.com/krim404/cdc-badge-plugins", tag = "v0.9.0", features = ["panic_handler"] }
```

The `panic_handler` feature pulls in a `#[panic_handler]` that logs the panic message via `host_log` and then traps the WASM module. Disable it if your plugin provides its own handler.

## Lifecycle skeleton

```rust
#![no_std]
extern crate alloc;

use cdc_badge_plugin::{plugin_main, ui, log};

plugin_main!();

#[no_mangle] pub extern "C" fn plugin_init()   -> i32 { 0 }
#[no_mangle] pub extern "C" fn plugin_deinit() -> i32 { 0 }
#[no_mangle] pub extern "C" fn plugin_on_exit()-> i32 { 0 }

#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    log::if_err("hello", ui::push_toast("Hello!", ui::UI_ICON_SUCCESS, 1500));
    0
}
```

`plugin_main!()` expands to the two API-level exports that the host checks at load time. It also
fails the build unless the same module defines the four required lifecycle exports with the type
the host checks at load (`extern "C" fn() -> i32`).

## Modules in the crate

Highlights below. The crate also has `canvas`, `crypto`, `display`,
`fs`, `gpio`, `i2c`, `keypad`, `lockscreen`, `pixel_strip`, `random`,
`rmem`, `sao`, `secure_element`, `socket`, `spi`, `sysinfo`, `uart`, `usb`,
and `wifi`. See the
generated crate docs (`cargo doc -p cdc-badge-plugin --open`) for the full API.

| Module | Use |
|--------|-----|
| `ffi` | Raw `extern "C"` declarations. Stick to the safe wrappers above this unless you really need it. |
| `log` | `log::info(tag, msg)`, etc. |
| `ui` | Toast/message/confirm/list/info builders. `ui::ListBuilder` makes lists ergonomic. `ui::view_image(bytes)` and `ui::view_markdown(text)` open the image and Markdown viewers (no capability); `fs::view_image(name)` and `fs::view_markdown(name)` show a file of the plugin folder (`vfat`). Markdown links follow the [link rule](capabilities.md#display-rules). `ui::set_count(n)` sets the count bubble on the plugin's favorite tile and in the plugin list, `ui::push_icon_picker` and `ui::icon_id(name)` pick and look up built-in icons, `canvas::draw_icon` draws one (all firmware 0.9.1 and newer; a plugin that uses one does not load on 0.9.0). |
| `describe` | Speech output for blind users. Every view is described without any code; amend it only where that is not enough: `describe::amend(|edit| ...)` starts from the default description of the plugin's top view, applies the amendments and commits them. `Edit::spell` / `Edit::spell_shown` read a secret or code character by character, `Edit::alt` adds an alt text for a graphic (a changed alt text committed after a key is announced as the focus), `Edit::replace` / `Edit::remove` change a part. `describe::set_alt(text)` sets an alt text alone; `describe::Committed` keeps what a view that is redrawn often was amended with last, so it is amended only when that changes. `describe::announce(text)` reports an event such as "Game over". `ui::ListBuilder::alt(text)` says what the icon of the list item added last shows ("unread") where the firmware does not name it; `describe::item_alt(index, text)` does so for a row after `ui::update_list_item` / `ui::insert_list_item`. Pass text from the plugin's i18n table. Needs host API level 0.9.3: declare `"host_api_level_min": "0.9.3"`. |
| `http` | `http::Request` for HTTP requests, `http::open_in_browser(url)` opens a URL in the badge browser. Needs `http: true`. |
| `time` | `time::uptime_ms()`, `time::local_time()`, ... |
| `alarm` | Alarms the firmware rings for the plugin, also while it is not loaded: `alarm::add_once(unix_time, label)`, `alarm::add_repeat(hour, minute, days, label)`, `alarm::remove(id)`, `alarm::clear()`, `alarm::list()`. Needs `alarm: true`. |
| `key_access` | The badge's secrets with the user's consent. SSH login: `key_access::list()` returns `Key`s (`ssh_public_key_blob()` for `authorized_keys` and the login request), `key_access::sign(&key, msg, action_id)` queues a signature, `key_access::sign_result()` takes it. TOTP: `TotpEntry::from_otpauth(uri)` parses a scanned QR code, `totp_add`, `totp_list`, `totp_edit` and `totp_delete` manage the plugin's own entries; the outcome arrives as an action, read it with `Outcome::from_status`. |
| `power` | Battery level, USB state, charge status. |
| `nvs` | Per-plugin namespaced key/value. `get_blob/set_blob/get_str/set_str/get_u32/set_u32`. Writes past the [storage limits](capabilities.md#storage-limits) return `Error::NoMemory`. |
| `i18n` | `i18n::tr_key(...)`, `i18n::current_language()`, `i18n::fill(template, &[("n", value)])` fills the `{n}` placeholders of a translated text |
| `event` | Subscribe to EventBus events with an action id. |
| `cmd` | Commands from the host (`PLUGIN CMD <id> <args>`): in `plugin_on_cmd`, `cmd::handle(len, \|command\| { ... })` passes the command to the closure, `cmd::reply_line(text)` / `cmd::reply(text)` send text back to the caller, and the closure's `Result` becomes the return code the caller sees. See [Command replies](plugin_lifecycle.md#command-replies). |
| `ble` | GATT peripheral (publish a service with characteristics) and central (scan/connect/discover/read/write/subscribe). Inbound events fire an action id; pull the payload with the matching `consume_*`. Needs `ble: true`. |

## Error handling

Every fallible host call returns `cdc_badge_plugin::Result<T>`, i.e.
`core::result::Result<T, cdc_badge_plugin::Error>`. `Error` is one enum across
all modules, mapping the `HOST_ERR_*` codes (`InvalidArg`, `NoCapability`,
`NotFound`, `Timeout`, `NoMemory`, `Busy`, `NotSupported`, `RmemFull`,
`Cooldown`, `Generic`, and `Other(code)` for anything else). Use `?` to
propagate:

```rust
use cdc_badge_plugin::{nvs, Result};

fn save(count: u32) -> Result<()> {
    nvs::set_u32("count", count)?;
    Ok(())
}
```

Push, draw and setter calls (`ui::push_*`, `canvas::draw_*`, ...) return
`Result<()>` as well: a push that fails shows nothing and never fires its
action, so check the result instead of waiting for the action.

Lookups that may legitimately have no value return `Result<Option<T>>`
(`nvs::get_*`, `fs::read`, `ui::consume_input_text`, `keypad::consume_next`,
...). `Ok(None)` means only "missing" or "nothing pending"; a failed read,
or a value larger than the requested maximum, is an `Err`. Never treat that
`Err` as "no value yet" and store a fresh value over the old one. Infallible
reads (`time::uptime_ms`, `power::battery_pct`, `display::width`, ...)
return the value directly.

Entry points such as `plugin_on_action` have no caller to hand an error to;
`log::if_err(TAG, result)` writes it to the serial log:

```rust
#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    log::if_err(TAG, render());
    0
}
```

## Plugin state

State that outlives one call lives in a `static` of type
`cdc_badge_plugin::PluginCell<T>`: `get`/`set` for small `Copy` values,
`borrow()`/`borrow_mut()` for the rest. The host calls into a plugin only
while none of its calls runs (view hooks, events and timers arrive after the
running call returned), so a borrow lasts within one call. The exception is
`feature::report_result` for a job the plugin gave itself: the status action
runs inside that call, so hold no borrow across it.

```rust
use cdc_badge_plugin::PluginCell;

static COUNT: PluginCell<u32> = PluginCell::new(0);

fn bump() {
    COUNT.set(COUNT.get() + 1);
}
```

## Things to know

- Allocation: `alloc::String` and `alloc::Vec` are available via `extern crate alloc;`. The crate bundles `dlmalloc` as `#[global_allocator]` behind the default-on `allocator` feature - disable the feature only if you wire up your own.
- Stack and memory limit: link a small shadow stack. The workspace `.cargo/config.toml` and the template's `.cargo/config.toml` pass `-C link-arg=-zstack-size=32768` for `wasm32-unknown-unknown`; without it Rust links 1 MiB and the module starts with 1088 KB of linear memory. The firmware caps linear memory at `linear_memory_kb` from `meta.json` and refuses a module whose initial memory is larger; how to choose the value is in [manifest_schema.md](manifest_schema.md#choosing-linear_memory_kb).
- Strings crossing into host calls go through `CString`. Avoid storing them in static state unless you `Box::leak` them.
- Don't unwrap on host calls in production - the host can return `HOST_ERR_NO_CAPABILITY` even for things you think your manifest covers.
