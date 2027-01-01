# CDC Badge Plugins

**Install plugins in the browser: [krim404.github.io/cdc-badge-plugins](https://krim404.github.io/cdc-badge-plugins/)**
(Chrome, Edge or another Chromium browser with Web Serial; connect the badge over USB).

WebAssembly plugins for [CDC Badge OS](https://github.com/krim404/cdc-badge-os) - the hardware security key based on ESP32-S3 and TROPIC01.

Plugins run inside a sandboxed WAMR runtime on the badge and interact with the firmware through a C-ABI host API. They are installed as `.wasm` files through the web installer or `tools/upload.py` of the firmware repo, without a firmware rebuild. On its first start, and again after the file changed, a plugin shows the permissions it requests once on the badge; <kbd>Y</kbd> confirms.

## Status

Pre-alpha. Host API level `0.9`, Rust SDK `cdc-badge-plugin` 0.9.0 (git tag `v0.9.0`). Breaking changes between minor versions until `1.0`. The firmware still loads a plugin built for an older level and shows a warning on its permissions page; a plugin that does not work any more has to be rebuilt against the current SDK.

## Repository Layout

```
sdk/
  host_api.h               Canonical C ABI header (mirrored from cdc-badge-os)
  plugin_lifecycle.h       Plugin lifecycle export contract
  cdc-badge-plugin/        Rust crate with safe wrappers
  plugin_template_rust/    Starting point for a new Rust plugin
  plugin_template_c/       Starting point for a new C plugin
examples/                  Demo plugins kept short for learning
plugins/                   Shipped plugins (web installer catalog, except sdk_probe)
webflasher/                WebSerial-based plugin installer, hosted at https://krim404.github.io/cdc-badge-plugins/
docs/                      Getting started, API reference, manifest schema
conferences.json           Conferences the schedule plugin offers, served with the web installer (see CONTRIBUTING.md)
tools/
  build_all.sh             Builds every plugin into dist/
  generate_catalog.py      Builds catalog.json from plugins/ meta.json, with SHA-256 and size per file
  validate_conferences.py  Checks conferences.json (fields, https addresses, ids, sizes, dates)
  validate_manifest.py     Manifest checks (fields, ids, capabilities, pins)
  print_cmd.py             Sends print jobs to the thermo_printer plugin over the network or serial
  gen_gfx_fonts.py         Generates the firmware font tables of the congress preview build
  tests/                   pytest suite for the tools
.github/workflows/         CI for tests, builds, releases, drift checks (GitHub)
.gitlab-ci.yml             CI for tests, builds, releases and pages (GitLab)
```

## Plugins

### `examples/` - learning material

Compact plugins focused on one or two host API areas each. Read these first
when porting your own plugin. They are built and published with every release
but are not in the web installer; install them with `tools/upload.py` from the
firmware repo.

| Plugin | Capabilities | What it shows |
|--------|--------------|---------------|
| `hello_world` | (none) | Lifecycle skeleton, toast output, i18n string lookup. The smallest possible plugin. |
| `battery_widget` | (none) | Reading the Power API once and showing the battery state in an info view. |
| `grove_blink` | `grove` | GPIO output on the Grove port, a simple ListView toggle driven by key events, and a button that also opens the closed plugin (`gpio_trigger`). |
| `gpio_mqtt` | `wifi`, `socket`, `grove`, `sao`, `gpio_pins` (header pins 4, 5, 6, 7, 9, 14, 40), `prevent_sleep`, `rmem`, `nvs_namespace` | GPIO input polling, MQTT 3.1.1 publish over generic TCP sockets, Canvas status view, NVS-persisted settings and the broker password in secure memory. |
| `news_feed` | `wifi`, `http`, `nvs_namespace` | Wi-Fi prerequisite handling, HTTP fetch, Atom/RSS parsing, NVS-persisted feed URL with T9 editing, reload on key press. |
| `sci_calc` | `vfat`, `nvs_namespace` | Calculator engine with host tests, canvas long-press keys, a categorized function menu and a tape export to the vFAT folder. |
| `canvas_demo` | (none) | Canvas primitives, bitmaps, CP437 symbols, shades, elements, host-driven tweens, sprites, z-order layers and a frame sequence, one page per Y. |
| `mini_messenger` | `ble`, `message_types`, `nvs_namespace` | Sending and receiving short text to and from nearby badges through the firmware's message transfer. Each message shows its sender as **Name: text** (`msg::sender`), and the reading view marks a known (paired) badge. The inbox is stored in NVS and survives unload and reboot: the newest 16 messages within 12 KiB, the oldest dropped beyond either limit. A received message stays unread until it is opened with Y; the inbox marks unread messages with a filled box (◘) and read ones with an empty circle (○) and lists unread first, each group newest first, and the plugin's count bubble (`ui::set_count`, firmware 0.9.1 and newer) shows how many are unread. Key 3 in the inbox opens a menu: **Delete message** and **Clear inbox**, each after a confirmation, **Mark as read** or **Mark as unread**, and **Mark all as read**. |
| `print_counter` | `wifi`, `http`, `background`, `nvs_namespace` | Fetching a URL, printing the response through the `thermo_print` external feature and advancing a counter in the URL after each print. |

### `plugins/` - shipped in the default catalog

Full-UX plugins with persistence, settings menus, and i18n. Heavier than the
examples but still framed as reference implementations. All of them except
`sdk_probe` are in the web installer's catalog; `sdk_probe` is installed with
`tools/upload.py` like the examples.

| Plugin | Capabilities | What it does |
|--------|--------------|--------------|
| `grove_led` | `background`, `autoload`, `prevent_sleep`, `pixel_strip`, `grove`, `nvs_namespace` | Controls a WS2812/WS2813/SK6812 strip on the Grove port. Settings menu for count, brightness, color, effect (rainbow, static, blink, breathing, random, CPU load) and speed, plus a lock-screen toggle. Loads at boot and stays in the background only while the LEDs are switched on; with the LEDs off it sends nothing on the pin. |
| `home_assistant` | `wifi`, `http`, `rmem` (token), `nvs_namespace` | Home Assistant favorites (lights, switches, scenes, scripts, buttons, covers, climate, sensors) via the REST API, with browse, light, cover and climate editors. Token stored in secure memory. Long-lived access tokens are unpleasant to type on T9, so paste them over serial with `PASTE <token>` while the API-key input field is open on the badge. |
| `congress` | `wifi`, `http`, `vfat`, `alarm`, `ble`, `message_types`, `rmem` (feed URLs), `nvs_namespace` | **Schedule**: conference schedules from iCal feeds. Settings > Conference offers the 40C3 (default), FOSDEM 2027 and the other entries of [`conferences.json`](conferences.json), which the plugin loads from `https://krim404.github.io/cdc-badge-plugins/conferences.json` at most once a day, or an iCal address of your own (https; `PASTE` over USB serial fills the field). Favorites and alarms are kept per conference; only the schedule of the selected one is stored. Start menu with My plan (favorites, hub favorites, alarms; the count is the number of items of the day My plan opens on), the schedule of each day opened at the current time (key 5 goes to a typed hour), a search by title, track and room (key 0), talk details, alarms before talks (setting an alarm also makes the talk a favorite, removing the alarm keeps the favorite) and favorite exchange with friends' badges. The 40C3 also has weather, countdown, infodesk posts, hub favorites, an extra iCal feed (for example shifts) and "Main programme only", which leaves out assembly and self-organized events and loads about a third of the data. Feeds over 1 MiB load in parts when the server supports HTTP ranges. Without room on the badge the schedule stays in memory until the plugin is left. Agent commands through `PLUGIN CMD congress` (see `plugins/congress/AGENT.md`). |
| `ble_scanner` | `ble`, `prevent_sleep`, `vfat` | Scans for BLE devices for 2 s every 60 s with a per-device sighting counter; leaving writes an export file and keeps the newest 20 (see `plugins/ble_scanner/EXPORT.md`). |
| `badge_finder` | `ble`, `wifi`, `prevent_sleep`, `message_types` | Finds a nearby badge: proximity bar, warmer/colder (flame, snowflake) and a guided bearing over WiFi FTM, or over Bluetooth for any badge with its beacon on. Find me makes this badge findable for everyone (public code and name); a Bluetooth-only target can be asked to start Find me. Never shows distances, only proximity. Needs firmware 0.9.1 and newer. |
| `matrix` | `wifi`, `http`, `prevent_sleep`, `rmem` (credentials, keys), `nvs_namespace` | Matrix chat client for text messages, also in end-to-end-encrypted rooms. Devices are not verified, so the homeserver has to be trusted (see `plugins/matrix/README.md`). |
| `ssh` | `wifi`, `socket`, `key_access`, `background`, `nvs_namespace` | Demonstration only: SSH client with saved profiles, login by password or with a key the badge already has (OpenPGP AUT, FIDO2 `ssh:` credential), and a host key check on first connect. Using it defeats two-factor authentication; an emergency fallback for non-critical systems only (see `plugins/ssh/README.md`). Line terminal: type a line by T9, special keys on the keypad. Serial-to-SSH gateway through `PLUGIN CMD ssh` and `tools/ssh_gateway.py`. Needs firmware 0.9.2 and newer. |
| `llm_chat` | `wifi`, `http`, `vfat`, `rmem` (API key), `nvs_namespace` | Chat with an OpenAI-compatible endpoint (OpenAI, Ollama, LM Studio, ...): several chats with history sent along, model list from the server, system prompt, max tokens, temperature, regenerate, edit the last question, answers in the Markdown viewer. Commands through `PLUGIN CMD llm_chat` (see `plugins/llm_chat/AGENT.md`). No streaming; a request ends after 60 s (see `plugins/llm_chat/README.md`). |
| `thermo_printer` | `ble`, `vcard`, `vfat`, `wifi`, `net_listen`, `background`, `autoload`, `message_types`, `provides` (`thermo_print`), `nvs_namespace` | Prints vCards, QR codes and files on BLE thermal cat printers and provides the `thermo_print` feature to other plugins. Optional TCP print server (port 9100), off until switched on in the plugin (see `plugins/thermo_printer/README.md`). |
| `webserver` | `net_listen`, `wifi`, `vfat`, `background`, `autoload`, `nvs_namespace` | Serves the files of its vFAT folder over HTTP on port 80, off until switched on in the plugin. |
| `qr_totp` | `grove`, `uart`, `key_access`, `vcard`, `provides` (`qr_scan`) | Reader for QR, Data Matrix, PDF417 and barcodes with a GM60 or GM6x UART scanner on the Grove pins (GV0/GV1): list of the last 50 codes with text view and QR display, import of vCard and MECARD contacts, `otpauth://totp/` codes into the 2FA store through the firmware's consent screen (Y and badge PIN), scanner settings with LED ring animations (see `plugins/qr_totp/README.md`). |
| `rfid` | `grove`, `i2c_bus` (1), `vfat`, `vcard` | Reader for RFID and NFC tags of ISO 14443 A with an MFRC522 reader such as the M5Stack RFID unit on the Grove or SAO port: kind, NDEF content and raw data of a tag, stored dumps, and writing of the own contact, links, texts and dumps to NTAG, Ultralight and MIFARE Classic tags (see `plugins/rfid/README.md`). |
| `creatures` | `grove`, `sao`, `uart`, `i2c_bus` (1), `vfat`, `ble`, `wifi`, `http`, `prevent_sleep`, `message_types`, `nvs_namespace` | Journal for the creature cards of [creaturecards.de](https://creaturecards.de), read with an MFRC522 reader on the Grove or SAO port: pictures, date of each find, favourites, search, an overview of the collection, full card data and copies on blank NTAG216 tags. Daily battles, also against creatures loaded from creaturecards.de, training, battles and swapped copies with another badge over Bluetooth, and battles and trades with an original 40C3 Creature Companion Badge over a cable at the SAO port come on top. An independent rebuild with the rules of the original, not made or endorsed by the makers MysteryHack (see `plugins/creatures/README.md`). |
| `wallet` | `vfat`, `provides` (`wallet_add`) | Shows passes and tickets (`.pkpass`) and scanned codes as drawn cards with their QR, Aztec, PDF417 or Code 128 code; takes codes from `qr_totp` and has commands for `PLUGIN CMD` (see `plugins/wallet/README.md`). |
| `name_badge` | `prevent_sleep`, `nvs_namespace` | Animated name tag: one line of text with eight rotating e-paper effects. |
| `snake` | `nvs_namespace` | Snake with animated sprites, 5 speed levels and a high score per level. |
| `c3_countdown` | `wifi`, `http`, `background` | **C3 Countdown**: big canvas day countdown for the next or currently running events of the [CCC calendar](https://events.ccc.de/calendar/events.ics). Events are cached in NVS, so the countdown still shows offline; a background refresh over WiFi runs on the preset interval (12 h, 24 h, 7 days, 30 days or Never) and on "Refresh now" in the `[3]` menu, releasing WiFi right after the fetch. `[Y]` lists all cached running and upcoming events with details, `[N]` leaves the plugin (stays resident in the background). Serial diagnostics through `PLUGIN CMD c3_countdown` (`status`, `refresh`); see `plugins/c3_countdown/README.md`. |
| `sdk_probe` | (many) | Serial diagnostic that exercises every SDK binding once. Reference for the full capability surface. |

#### A note on `home_assistant`

The `home_assistant` plugin is intentionally **only an example**. It is too
large and feature-rich to belong in `examples/`, so it lives in `plugins/`, but
it is not a full Home Assistant client and never will be. Home Assistant
exposes hundreds of integrations, entity types, and dashboard concepts; porting
all of that onto a monochrome badge with a few hundred KB of WASM memory is
neither practical nor the point. The plugin implements a small, opinionated
slice (a handful of switchable entities, REST authentication, persistent
favorites) to demonstrate how a real-world networked plugin is structured.
Treat it as a recipe to adapt, not a product.

## Build

`rust-toolchain.toml` pins Rust 1.100.1 with the `wasm32-unknown-unknown` target;
rustup installs it on first use. Crate versions come from `Cargo.lock`, so every build
uses `--locked`.

```bash
./tools/build_all.sh                       # every plugin into dist/, plus the template check
cargo build --locked --release --target wasm32-unknown-unknown -p hello_world
cargo test --locked --workspace --exclude matrix
cargo test --locked -p matrix
cargo test --locked -p congress --features preview
python -m pytest -q tools/tests
```

`matrix` is a `std` crate and builds and tests on its own; the other plugins are
`no_std`. `tools/generate_catalog.py` writes the web installer's `catalog.json` from
`plugins/*/meta.json`, with SHA-256 and size per file, and leaves out `sdk_probe`.

## Quickstart

Copy `sdk/plugin_template_rust/` to a new directory, rename `my_plugin`, edit
`meta.json`, then build and install. The template depends on the SDK at git tag
`v0.9.0`. The full build and install flow lives in
[docs/getting_started.md](docs/getting_started.md).

## Host API Reference

The canonical contract between plugin and firmware is
[`sdk/host_api.h`](sdk/host_api.h), a byte-identical copy of
[the firmware repo's source](https://github.com/krim404/cdc-badge-os/blob/release/components/plugin_manager/include/plugin_manager/host_api.h).
A CI drift check compares the two and fails on any difference or when the
firmware header cannot be fetched. The Rust SDK generates its constants and
host function declarations from this file in `build.rs` and checks every
struct layout against it at compile time, so there is one source of truth. The compatibility rule and
return codes are documented in [docs/host_api_reference.md](docs/host_api_reference.md).

The curated reference is at **https://krim404.github.io/cdc-badge-os/dev/host-api/**,
with the full Doxygen rendering of `host_api.h` (refreshed on every firmware push)
at **https://krim404.github.io/cdc-badge-os/api/host__api_8h.html**.

## Third-party licenses

The published `.wasm` files contain the Rust crates below (versions from `Cargo.lock`; build-time
crates such as proc macros are not part of them). Each crate ships its license text in its source
package on crates.io.

| Crate | Version | License | Used by |
|---|---|---|---|
| `aead` | 0.6.1 | MIT OR Apache-2.0 | matrix |
| `aes` | 0.9.4 | MIT OR Apache-2.0 | matrix, ssh |
| `arrayvec` | 0.7.9 | MIT OR Apache-2.0 | matrix |
| `ascii` | 1.1.0 | Apache-2.0 OR MIT | ssh |
| `base16ct` | 1.0.0 | Apache-2.0 OR MIT | creatures, matrix |
| `base64` | 0.23.1 | MIT OR Apache-2.0 | matrix |
| `base64ct` | 1.8.3 | Apache-2.0 OR MIT | matrix |
| `block-buffer` | 0.12.2 | MIT OR Apache-2.0 | creatures, matrix, ssh |
| `block-padding` | 0.4.2 | MIT OR Apache-2.0 | matrix |
| `byteorder` | 1.5.1 | Unlicense OR MIT | ssh |
| `bytes` | 1.12.2 | MIT | matrix |
| `cbc` | 0.2.1 | MIT OR Apache-2.0 | matrix |
| `cfg-if` | 1.0.5 | MIT OR Apache-2.0 | all plugins (SDK allocator), matrix |
| `chacha20` | 0.9.1 | Apache-2.0 OR MIT | ssh |
| `chacha20` | 0.10.2 | MIT OR Apache-2.0 | matrix |
| `chacha20poly1305` | 0.11.0 | Apache-2.0 OR MIT | matrix |
| `cipher` | 0.4.4 | MIT OR Apache-2.0 | ssh |
| `cipher` | 0.5.2 | MIT OR Apache-2.0 | matrix, ssh |
| `cmov` | 0.5.4 | Apache-2.0 OR MIT | creatures, matrix, ssh |
| `const-oid` | 0.10.3 | Apache-2.0 OR MIT | creatures, matrix |
| `cpubits` | 0.1.1 | MIT OR Apache-2.0 | creatures, matrix, ssh |
| `crypto-bigint` | 0.7.12 | Apache-2.0 OR MIT | creatures |
| `crypto-common` | 0.1.7 | MIT OR Apache-2.0 | ssh |
| `crypto-common` | 0.2.2 | MIT OR Apache-2.0 | creatures, matrix, ssh |
| `ctr` | 0.10.1 | MIT OR Apache-2.0 | matrix, ssh |
| `ctutils` | 0.4.9 | Apache-2.0 OR MIT | creatures, matrix, ssh |
| `curve25519-dalek` | 5.1.0 | BSD-3-Clause | matrix, ssh |
| `der` | 0.8.3 | Apache-2.0 OR MIT | creatures |
| `digest` | 0.11.3 | MIT OR Apache-2.0 | creatures, matrix, ssh |
| `dlmalloc` | 0.2.14 | MIT OR Apache-2.0 | all plugins (SDK allocator) |
| `ecdsa` | 0.17.1 | Apache-2.0 OR MIT | creatures |
| `ed25519` | 3.0.0 | Apache-2.0 OR MIT | matrix, ssh |
| `ed25519-dalek` | 3.0.0 | BSD-3-Clause | matrix, ssh |
| `elliptic-curve` | 0.14.3 | Apache-2.0 OR MIT | creatures |
| `ff` | 0.14.0 | MIT OR Apache-2.0 | creatures |
| `generic-array` | 0.14.7 | MIT | ssh |
| `getrandom` | 0.4.4 | MIT OR Apache-2.0 | matrix, ssh |
| `group` | 0.14.0 | MIT OR Apache-2.0 | creatures |
| `hash32` | 0.3.1 | MIT OR Apache-2.0 | ssh |
| `heapless` | 0.9.4 | MIT OR Apache-2.0 | ssh |
| `hkdf` | 0.13.0 | MIT OR Apache-2.0 | matrix |
| `hmac` | 0.13.0 | MIT OR Apache-2.0 | creatures, matrix, ssh |
| `hpke` | 0.15.2 | MIT OR Apache-2.0 | matrix |
| `hybrid-array` | 0.4.16 | MIT OR Apache-2.0 | creatures, matrix, ssh |
| `inout` | 0.1.4 | MIT OR Apache-2.0 | ssh |
| `inout` | 0.2.6 | MIT OR Apache-2.0 | matrix, ssh |
| `itoa` | 1.0.19 | MIT OR Apache-2.0 | congress, creatures, home_assistant, llm_chat, matrix |
| `libm` | 0.2.16 | MIT | sci_calc |
| `log` | 0.4.35 | MIT OR Apache-2.0 | ssh |
| `matrix-pickle` | 0.2.3 | Apache-2.0 | matrix |
| `memchr` | 2.8.4 | Unlicense OR MIT | congress, creatures, home_assistant, llm_chat, matrix |
| `num-traits` | 0.2.19 | MIT OR Apache-2.0 | creatures |
| `p192` | 0.14.0-rc.15 | Apache-2.0 OR MIT | creatures |
| `poly1305` | 0.9.1 | Apache-2.0 OR MIT | matrix, ssh |
| `primefield` | 0.14.0 | Apache-2.0 OR MIT | creatures |
| `primeorder` | 0.14.0 | Apache-2.0 OR MIT | creatures |
| `prost` | 0.14.6 | Apache-2.0 | matrix |
| `rand` | 0.10.5 | MIT OR Apache-2.0 | matrix |
| `rand_core` | 0.10.1 | MIT OR Apache-2.0 | creatures, matrix, ssh |
| `rfc6979` | 0.6.0 | Apache-2.0 OR MIT | creatures |
| `sec1` | 0.8.1 | Apache-2.0 OR MIT | creatures |
| `serde` | 1.0.230 | MIT OR Apache-2.0 | congress, creatures, home_assistant, llm_chat, matrix |
| `serde_bytes` | 0.11.19 | MIT OR Apache-2.0 | matrix |
| `serde_core` | 1.0.230 | MIT OR Apache-2.0 | congress, creatures, home_assistant, llm_chat, matrix |
| `serde_json` | 1.0.157 | MIT OR Apache-2.0 | congress, creatures, home_assistant, llm_chat, matrix |
| `serdect` | 0.4.3 | Apache-2.0 OR MIT | matrix |
| `sha2` | 0.11.3 | MIT OR Apache-2.0 | creatures, matrix, ssh |
| `signature` | 3.0.0 | Apache-2.0 OR MIT | creatures, matrix, ssh |
| `snafu` | 0.9.2 | MIT OR Apache-2.0 | ssh |
| `stable_deref_trait` | 1.2.1 | MIT OR Apache-2.0 | ssh |
| `subtle` | 2.6.1 | BSD-3-Clause | creatures, matrix, ssh |
| `sunset` | 0.6.0 | 0BSD | ssh |
| `thiserror` | 2.0.21 | MIT OR Apache-2.0 | matrix |
| `typenum` | 1.20.1 | MIT OR Apache-2.0 | creatures, matrix, ssh |
| `universal-hash` | 0.6.1 | MIT OR Apache-2.0 | matrix, ssh |
| `vodozemac` | 0.12.0 | Apache-2.0 | matrix |
| `wnaf` | 0.14.1 | Apache-2.0 OR MIT | creatures |
| `x25519-dalek` | 3.0.0 | BSD-3-Clause | matrix, ssh |
| `zeroize` | 1.9.2 | Apache-2.0 OR MIT | creatures, matrix, ssh |
| `zmij` | 1.0.23 | MIT | congress, creatures, home_assistant, llm_chat, matrix |

`creatures` also contains the card format, type names, palettes and public key of
[creature-code](https://codeberg.org/Mysteryhack/creature-code), MIT, Copyright (c) 2026 Mysteryhack;
the license text is in [`plugins/creatures/README.md`](plugins/creatures/README.md#license).
Its rules and the protocol of its cable are ported from
[creature-fw](https://codeberg.org/Mysteryhack/creature-fw) (commit 6d56a14), GPL-3.0-or-later,
Copyright (C) 2026 MysteryHack.

The firmware and the web flasher of CDC Badge OS list their own third-party code on the
[Third-party licenses](https://krim404.github.io/cdc-badge-os/dev/third-party-licenses/) page.

## License

GPL-3.0 - see [LICENSE.md](LICENSE.md).
