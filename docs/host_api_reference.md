# Host API Reference

The canonical source of truth for the host API is [`sdk/host_api.h`](../sdk/host_api.h),
with the curated [host API reference](https://krim404.github.io/cdc-badge-os/dev/host-api/)
and a browsable [Doxygen HTML rendering](https://krim404.github.io/cdc-badge-os/api/host__api_8h.html).
This page is a thin index; the header has every function with its `\brief`,
parameters and return semantics.

## API Level

The current level constants and packed value live in
[`sdk/host_api.h`](../sdk/host_api.h) (`HOST_API_LEVEL_MAJOR/MINOR/PATCH/STR`,
currently 0.9.3). A plugin declares the minimum it needs in `meta.json` as
`MAJOR.MINOR` or `MAJOR.MINOR.PATCH` (a missing patch is 0):

```json
"host_api_level_min": "0.9.3"
```

The host loads the plugin only if `plugin_major == host_major` and
`(plugin_minor, plugin_patch) <= (host_minor, host_patch)`, minor first; the
refusal names the full level, e.g. "needs host API 0.9.4". The module's exports
`plugin_required_api_major`, `_minor` and the optional `_patch` (0 without it)
are checked the same way; the SDK's `plugin_main!` emits all three. A plugin
that uses a function of a patch level declares that level: the speech output
description (`host_ui_desc_*`, `host_ui_announce`, `host_ui_set_list_item_alt`) needs 0.9.3. A plugin with a lower level loads unchanged; the permission page before its first start warns that it targets an older level. Pre-1.0, treat any minor bump as potentially breaking - rebuild your plugin against the new SDK.

## Function families

- **Logging** - `host_log`, `host_log_hex`
- **Time** - `host_uptime_ms`, `host_unix_time`, `host_local_time`, `host_timezone_offset`
- **Alarms** - `host_alarm_add_once(unix_time, label)` and `host_alarm_add_repeat(hour, minute, day_mask, label)` return an alarm id; `host_alarm_remove(id)`, `host_alarm_clear()` and `host_alarm_list(out, count)` act on the plugin's own alarms only. The firmware stores the alarms and rings them (frontlight blinks, alarm view with time and label, also on the locked badge) whether the plugin is loaded or not; the plugin is not notified. The user and all plugins share one pool of 64 alarms (`HOST_ALARM_MAX`); adding to a full pool fails with `HOST_ERR_NO_MEMORY`. Labels keep 32 printable characters. Adding fails with `HOST_ERR_BUSY` while the clock is not set. Uninstalling the plugin deletes its alarms. Requires `alarm: true`.
- **Key access** - the badge's secrets with the user's consent (Y on a firmware screen, then the PIN). TOTP: `host_key_totp_add(name, issuer, secret_base32, digits, period, algorithm, action_id)` queues a new entry (`HOST_ERR_INVALID_ARG` for a bad field; an existing label and issuer ends the confirmed request as `HOST_KEY_STATUS_FAILED`), `host_key_totp_list(out, count)` returns the plugin's own entries without secrets (`host_key_totp_t`, `id` for edit and delete), `host_key_totp_edit(id, ...)` (empty secret keeps it) and `host_key_totp_delete(id, action_id)` queue a change or deletion (`HOST_ERR_NOT_FOUND` for an entry the plugin does not own); every add, change and delete asks for Y and the badge PIN and fires `plugin_on_action(action_id, 0, HOST_KEY_STATUS_*)`. SSH login: `host_key_list(out, count)` lists the usable keys (`host_key_t`: `source` `HOST_KEY_SRC_GPG_AUT` / `HOST_KEY_SRC_FIDO2`, `algo` `HOST_KEY_ALG_ED25519` / `HOST_KEY_ALG_SK_ED25519` / `HOST_KEY_ALG_SK_P256`, `pubkey` of `pub_len` bytes (Ed25519 32, P-256 `0x04 || X || Y` 65), FIDO2 `application`), OpenPGP AUT first, at most `HOST_KEY_LIST_MAX`. `host_key_sign(source, index, msg, len, action_id)` starts a signature with list entry `index`: `msg` must be exactly an SSH publickey userauth request for that key (string session_id 1-64 bytes, byte 50, string user 1-32 printable ASCII without space, string "ssh-connection", string "publickey", byte 1, string algorithm name, string public key blob; nothing after; at most `HOST_KEY_MSG_MAX` 512 bytes), else `HOST_ERR_INVALID_ARG`. The firmware asks the user (Y, then the PIN) and fires `plugin_on_action(action_id, 0, status)` with `HOST_KEY_STATUS_OK`, `_DECLINED`, `_CANCELLED`, `_PIN_BLOCKED`, `_TIMEOUT` (90 s per screen) or `_FAILED`; `host_key_sign_result(sig, &flags, &counter)` returns that status once and on OK writes the 64-byte signature (Ed25519, or P-256 `r || s`) and, for FIDO2, the flags byte and the signature counter. `host_key_sign` uses the plugin's last list (within 1 s `host_key_list` returns the same list again) and returns `HOST_ERR_BUSY` unless one of the plugin's own views is on top with no prompt, modal or exclusive screen open (a self-closing toast does not count: the request waits for it), while another request runs or a USB FIDO2 / OpenPGP touch request waits; it returns `HOST_ERR_COOLDOWN` for 10 s after the last request of a plugin with the same id ended without a signature (also across a restart); a USB FIDO2 / OpenPGP touch request closes an open login screen (`CANCELLED`). The screen binds user and key, not the server. Foreground plugin on the unlocked badge only. Firmware 0.9.2 and newer; a plugin that imports them does not load on older firmware. Requires `key_access: true`; see [capabilities.md](capabilities.md#key-access-key_access).
- **Power** - `host_battery_mv/pct`, `host_charge_status`, `host_is_*`
- **Crypto** - SHA256, HMAC-SHA256, AES-GCM, Base32/64/Hex, Random
- **SecureElement** - R-Memory, ECC keys, ECDSA / EdDSA signing
- **HTTP** - open/perform/read/close with the whole body (at most 1 MiB) buffered by the host; `host_http_perform` succeeds only for a complete response, `host_http_status` keeps the status after a failure, and redirects outside the same origin are returned (`host_http_location` gives their target)
- **Socket** - generic outbound TCP client connect/read/write/close
- **Net listener** - inbound TCP server (`host_net_listen/accept/close`, `net_listen` capability); accepted connections reuse the socket read/write/close API
- **WiFi** - request/release, info, scan
- **BLE** - GATT server registration, GATT client read/write/notify
- **NVS** - typed key/value, per-plugin namespace, within the [storage limits](capabilities.md#storage-limits)
- **vFAT files** - private folder `/vfat/data/<id>/` (`host_fs_*`, `vfat` capability), within the [storage limits](capabilities.md#storage-limits)
- **UI** - push pre-built views (toast, list, confirm, T9 input, ...); `host_ui_view_image` (PNG/JPEG, at most 512 KiB) and `host_ui_view_markdown` (first 64 KiB shown) need no capability, `host_fs_view_image` and `host_fs_view_markdown` show a file of the plugin folder (`vfat`), `host_browser_open` opens a URL in the badge browser (`http`). Markdown links follow the [link rule](capabilities.md#display-rules). `host_ui_set_count(count)` (Rust `ui::set_count`) sets the count bubble of the plugin on its favorite tile of the unlocked screen and in the plugin list ("99+" above 99, 0 hides it); the firmware keeps the count across unloads and restarts and removes it on uninstall. `host_ui_push_icon_picker(title, preselect, action_id)` (Rust `ui::push_icon_picker`) lets the user pick a built-in icon: on Y it fires `action_id` with `idx` = the icon id and `user_data = 1` (the id is also readable via `host_ui_consume_input_int`), on N with `user_data = 0`; the view pops itself first. `host_ui_icon_id(name)` (Rust `ui::icon_id`) returns the id of a built-in icon by its [manifest icon name](manifest_schema.md) (`"sun"`, `"glyph:03"`), or `HOST_ERR_NOT_FOUND`. Icon ids 0x001 to 0x0FF are CP437 glyphs, `HOST_ICON_BITMAP_BASE` (0x100) and up the 16x16 bitmap icons. All three need firmware 0.9.1 and newer; a plugin that imports one does not load on 0.9.0
- **Canvas** - plugin-drawn view (`host_view_canvas_*`): draw primitives, inline widgets, and named elements (`host_view_canvas_elem_begin/end/set_offset/move/show/remove`) that group draw calls so they can be moved, hidden or removed per frame for animations without rebuilding the display list; frame sequences (`host_frames_set/play/skip/stop/state`) play up to 16 1-bpp frames as a flip-book paced and refreshed by the firmware, with `EVENT_FRAMES_DONE` at the final frame; `host_view_canvas_draw_icon(x, y, icon_id)` (Rust `canvas::draw_icon`; firmware 0.9.1 and newer, a plugin that imports it does not load on 0.9.0) draws a built-in 16x16 icon in the current ink. No capability.
- **Speech output description** - with speech output on, the firmware describes every plugin view without any call: standard views by their own description, a canvas and low-level drawing by the text drawn on it (for `host_display_*` the text drawn up to `host_display_flush`). Only where that is not enough (a secret or code to read character by character, a graphic without text, a layout the drawn text does not explain): `host_ui_desc_begin()` records the default description of the plugin's top view or modal and returns its number of body lines, `host_ui_desc_get(part, index, out, cap)` reads `UI_DESC_TITLE`, `_VALUE`, `_TEXT`, `_LINE` (from 0) or `_KEYS`, `host_ui_desc_amend(part, index, op, text, label, group)` changes a part (`UI_DESC_REPLACE`, `_DROP`, `_SPELL`, `_SPELL_HEX`; `UI_DESC_ALT` adds an alt text after the body; a commit that changes it after a key announces it as the focus, e.g. the selected entry of a canvas list) and `host_ui_desc_commit()` binds the amendments to the view: they apply to what the view shows each time it is described, until the next commit for it or until it leaves the view stack. `host_ui_announce(text)` announces an event, at most once per second (`HOST_UI_ANNOUNCE_INTERVAL_MS`) and 160 bytes (`HOST_UI_ANNOUNCE_MAX`). A list entry reads what its icon says: the firmware names the icons with a meaning (`UI_ICON_HEART` favorite, `UI_ICON_ERROR` error, `UI_ICON_ALERT` warning, `*` active, a crossed-out icon disabled) and keeps every other icon silent; `host_ui_set_list_item_alt(index, text)` sets the text of row `index` of the plugin's top list instead ("unread"), `""` says nothing. `host_ui_update_list_item` and `host_ui_insert_list_item` start a row with the firmware's text, so set it after them. State markers in drawn text and labels read as words (`[x]` checked, `[ ]` unchecked, `[ON]` on, `[OFF]` off, `[SUSP]` suspended, `[--]` inactive, `[FAIL]` error, the CP437 check mark installed). Every call needs one of the plugin's own views or modals on top, or the image or Markdown viewer it opened (`HOST_ERR_NOT_FOUND` otherwise); a system view is never read or amended. Pass text from the plugin's i18n table; secrets go out only spelled. Rust: `describe`. Host API level 0.9.3: declare `"host_api_level_min": "0.9.3"`. No capability.
- **Low-level GFX** - opt-in via capability
- **I18n** - manifest-based lookups, runtime registration
- **EventBus** - subscribe, publish module events
- **Keypad** - poll/consume, primary input comes through `plugin_on_button`
- **System info** - feature flags, firmware version
- **Command channel** - `host_cmd_consume` pulls a host-forwarded command string (paired with the optional `plugin_on_cmd` export); `host_cmd_reply(data, len)` appends UTF-8 text to the reply the caller receives. Both work only inside `plugin_on_cmd` (`HOST_ERR_BUSY` elsewhere); the reply holds up to `HOST_CMD_REPLY_MAX` (4096) bytes per command (`HOST_ERR_NO_MEMORY` beyond, the reply is marked truncated). The return value of `plugin_on_cmd` is reported to the caller: `0` success, a negative `HOST_ERR_*` code failure. See [Command replies](plugin_lifecycle.md#command-replies).
- **Message transfer** - `host_msg_register_handler` / `host_msg_consume` receive a typed payload (MIME + bytes) from a nearby badge after the local user consents; `host_msg_send_interactive` pushes one via the firmware-owned peer picker. The `flags` argument takes `HOST_MSG_FLAG_PERSIST` to remember the peer for the session: this badge then accepts that peer's offers without its consent prompt while unlocked; every send still confirms the numeric comparison and no pairing key is stored. In the handler action, `host_msg_sender` (Rust `msg::sender()`; firmware 0.9.1 and newer, a plugin that imports it does not load on 0.9.0) names the sender: its name (the stored name of a known badge, else the offer's name; UTF-8, untrusted), its 6-byte address and type, and whether it is a known (paired) badge. A message for an installed plugin whose permissions were never confirmed is refused before the consent prompt; the receiver asks to open the plugin once. `host_msg_send_status` (Rust `msg::send_status()`; firmware 0.9.1 and newer) reports this plugin's most recent send: pending, delivered to the peer's handler action, or failed with a reason (declined, no handler, permissions unconfirmed, timeout, out of range, cancelled, ...). Requires `ble` + `message_types`.
- **External features** - `host_ext_feature_use(name, payload, status_action)` invokes a named feature (e.g. `thermo_print`) provided by another installed plugin: the provider is switched to the foreground ("Open with"), receives its registered handler action and pulls the payload with `host_ext_feature_consume`; it reports the outcome once via `host_ext_feature_result`, which fires the caller's status action - only while the caller is still loaded (declare `background: true` to survive the handoff). No provider installed shows a firmware modal and returns `HOST_ERR_NOT_FOUND`. Providers declare `provides: [...]` and register with `host_ext_feature_register_handler` in `plugin_init`. Payload cap 32 KiB.
- **vCard store** - `host_vcard_get_own` / `host_vcard_set_own` plus `host_vcard_received_{count,get,display,add,update,delete}` (sorted positions, re-sorted after writes). Requires `vcard: true`.
- **GPIO watch** - `host_gpio_watch(pin, edge, action_id)` fires `plugin_on_action(action_id, pin, level)` from the plugin tick after a rising, falling or any edge on a granted pin; edges between two ticks merge into one action.
- **UART** (`uart` capability) - one hardware UART (UART1) on granted pins: `host_uart_open(tx, rx, baud, data_bits, parity, stop_bits, rx_action_id)` (`HOST_PIN_NONE` for an unused line, TX equal to RX for a single-wire bus, open drain with pull-up), `host_uart_write(data, len, timeout_ms)` and `host_uart_read(buf, len, timeout_ms)` return byte counts (waits at most `HOST_UART_TIMEOUT_MAX_MS`), `host_uart_close()`. The RX action fires every tick while bytes wait.
- **SPI** (`spi` capability) - one SPI master bus (SPI3, separate from the display and secure element bus) on granted pins: `host_spi_open(sclk, mosi, miso, cs, mode, freq_hz)`, `host_spi_transfer(tx, tx_len, rx, rx_len)` (full duplex, at most `HOST_SPI_TRANSFER_MAX` bytes), `host_spi_close()`.
- **QR encoding** - `host_qr_measure` / `host_qr_render_bitmap` encode text into a packed 1-bpp raster (MSB-first, set bit = black). No capability.
- **Image decoding** - `host_image_info` / `host_image_render` decode PNG/JPEG bytes, scale to a target width and dither to the same packed 1-bpp layout. No capability.
- **Offscreen surfaces** - `host_surface_create` + `host_surface_draw_*` compose 1-bpp images of arbitrary size (up to 64 KiB pixel data, 2 per plugin) with the canvas primitives incl. `host_surface_measure_text`; export packed rows via `host_surface_export` or a grayscale JPEG via `host_surface_export_jpg`. No capability.
- **BLE central additions** - `host_ble_get_mtu` (usable ATT payload), `host_ble_on_write_complete` (per-write completion action for chunk pacing), `host_ble_subscribe_char` (subscribe by value handle; the host resolves the CCCD via descriptor discovery).
- **WiFi FTM ranging** (firmware 0.9.1 and newer; a plugin that imports them does not load on older firmware) - `host_wifi_request_radio` (Rust `wifi::RadioHold`) takes a WiFi hold that switches the radio on without joining a network; `host_wifi_start_scan_channel` scans one channel. `host_wifi_ftm_responder_start/stop` (Rust `wifi::FtmResponder`) opens a soft-AP with a visible SSID and a random BSSID that answers WiFi FTM (IEEE 802.11mc) requests from any badge; one per badge, stopped when the plugin unloads. `host_wifi_ftm_start` + `host_wifi_ftm_result` (Rust `wifi::ftm_start`, `wifi::ftm_result`) run one ranging session of about one second without association. The distance estimate reads long, never short, when a body or wall is in the way. Requires `wifi`.
- **BLE tracking** (firmware 0.9.1 and newer; a plugin that imports them does not load on older firmware) - `host_ble_track_start/stop/samples` (Rust `ble::Track`) record the RSSI of every advertising packet from one address during any scan, also when the scan result list is full; `host_ble_scan_is_badge` (Rust `ble::scan_is_badge`) tells whether a scanned device advertises the badge-to-badge transfer service. Requires `ble`.
- **Lifecycle** - `host_set_resident(bool)` opts a `background`/`autoload` plugin into staying resident (the capability alone is only permission: call it in `plugin_init` for autoload, or while running for background, or the plugin is unloaded). Resident background plugins are stoppable from the plugin list `[3]` menu.

## Not exported

No host function exists for the badge PIN and its counters, BLE bond
management, charger control, deep sleep or HID report emission, whatever a
manifest declares. Related plugin functions stay on the safe side of these
areas: `host_ui_push_pin_entry` is a PIN entry the plugin checks itself, the
power functions only read the battery and charge state, and
`host_set_sleep_inhibit` only holds off light sleep.

## Return codes

```c
#define HOST_OK                  0
#define HOST_ERR_GENERIC        -1
#define HOST_ERR_INVALID_ARG    -2
#define HOST_ERR_NO_CAPABILITY  -3
#define HOST_ERR_NOT_FOUND      -4
#define HOST_ERR_TIMEOUT        -5
#define HOST_ERR_NO_MEMORY      -6
#define HOST_ERR_BUSY           -7
#define HOST_ERR_NOT_SUPPORTED  -8
#define HOST_ERR_RMEM_FULL      -9
#define HOST_ERR_COOLDOWN      -10
```

## Capability vs prerequisite

Both come from `meta.json`. Capabilities are **what the plugin may do** (checked on every call). Prerequisites are **what the host establishes before the plugin runs** (WiFi, BLE, time sync, battery level). See [capabilities.md](capabilities.md) and [plugin_lifecycle.md](plugin_lifecycle.md).
