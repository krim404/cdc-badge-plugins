# Capabilities

Capabilities answer the question **"what is this plugin allowed to do?"**. They are checked once at load time (slot conflicts, reserved resources) and then enforced at runtime on every host API call.

## Static checks at load

- `host_api_level_min` matches the firmware's level
- `linear_memory_kb` is within `[16, 4096]`; rounded up to whole 64 KB pages it caps the plugin's linear memory
- `i2c_bus` does not name bus 0 (charger and IO expander)
- `rmem` names are 1-15 chars (the on-chip name field holds 16 bytes incl. NUL); declaring `rmem` requires also declaring `nvs_namespace`
- `ecc` names are 1-15 chars; the host maps each to a slot in a reserved plugin ECC pool (plugins never name a physical slot)
- each `ble_service_uuids` entry is a 128-bit lowercase UUID (`8-4-4-4-12` hex with dashes); `host_ble_register_service` accepts only a listed UUID, never a Bluetooth SIG 16-bit UUID or a firmware service (BLE console, 2FA challenge-response, message transfer)
- `nvs_namespace` is `plg_<id>` cut to 15 chars, or starts with it, is `[a-z0-9_]` only, and is at most 15 chars. Without `nvs_namespace` the plugin uses `plg_<id>` cut to 15 chars. The prefix binds the namespace to the plugin: no plugin reaches system namespaces such as `nvs.net80211` (WiFi credentials) or another plugin's data. Two installed plugins with the same namespace both refuse to start. Uninstalling a plugin erases its namespace
- `gpio_pins`, `pwm_pins` and `adc_pins` name only pins of the plugin whitelist: 2, 3 (Grove), 4, 5, 6, 7, 9, 14, 40 (header), 15, 16 (SAO), 43, 44 (header, only while the firmware has no UART console). All other pins, including GPIO 38 (secure element interrupt), are reserved

## Runtime enforcement

When a plugin calls a host function whose access is gated by a capability, the host checks the declared list before performing the action. A denial returns `HOST_ERR_NO_CAPABILITY`. The plugin keeps running.

Examples:

| Call | Required capability |
|------|---------------------|
| `host_rmem_{read,write,erase}_named(name, ...)` | `rmem` must contain `name` |
| `host_ecc_*(name, ...)` (`generate`/`pubkey`/`delete`/`ecdsa_sign`/`eddsa_sign`/...) | `ecc` must contain `name` |
| `host_wifi_request()` | `wifi: true` |
| `host_http_open(...)` | `http: true` |
| `host_browser_open(url)` | `http: true` |
| `host_socket_*` | `socket: true`; read, write and close of a connection taken with `host_net_accept` need only `net_listen: true` |
| `host_display_*` low-level GFX (only while one of the plugin's own views or modals is on top) | `display_lowlevel: true` |
| `host_ble_*` (GATT server + central) | `ble: true`; plugin characteristics need a paired, encrypted link; central functions act only on the link the plugin opened with `host_ble_connect` |
| `host_vcard_*` (own + received vCard store) | `vcard: true` |
| `host_alarm_*` (alarms of the plugin) | `alarm: true` |
| `host_key_*` (SSH login signatures with the badge's existing keys, the plugin's own TOTP entries) | `key_access: true` |
| `host_ext_feature_register_handler(name, ...)` | `provides` must contain `name` |
| `host_net_listen/accept/close` (inbound TCP server) | `net_listen: true` |
| `host_msg_*` (badge-to-badge message transfer) | `ble: true` **and** a non-empty `message_types` |
| `host_usb_cdc_*` | `usb_cdc: true` |
| vFAT file storage (`host_fs_*`) | `vfat: true`; within the [storage limits](#storage-limits) |
| `host_gpio_*` | pin in `gpio_pins`, `pwm_pins` or `adc_pins`, or `grove: true` for GPIO 2/3, or `sao: true` for GPIO 15/16 |
| `host_pixel_strip_*` | `pixel_strip: true`; the data pin is granted like a `host_gpio_*` pin and held by the strip owner |
| `host_uart_*` | `uart: true`; TX and RX are granted like `host_gpio_*` pins and held by the UART owner |
| `host_spi_*` | `spi: true`; every bus pin is granted like a `host_gpio_*` pin and held by the bus owner |
| `host_gpio_watch` | pin granted as for `host_gpio_*` |
| `host_gpio_pwm_*` | pin granted as for `host_gpio_*` |
| `host_adc_read(pin, ...)` | pin granted as for `host_gpio_*` |
| `host_i2c_*` | bus in `i2c_bus` (bus 0 is reserved) |
| `host_sao_eeprom_*` | `sao: true` (uses I2C1 0x50 transparently) |
| `host_nvs_*` | always permitted, but isolated to the declared `nvs_namespace`; within the [storage limits](#storage-limits) |

## Storage limits

NVS and file storage are limited per plugin. A write past a limit fails with
`HOST_ERR_NO_MEMORY` (`Error::NoMemory` in Rust) and writes nothing. There is no
rate limit.

| Store | Limits |
|-------|--------|
| NVS (`host_nvs_set_*`) | One value (blob or string) at most 64 KiB. The namespace at most 160 KiB, counted in 32-byte NVS entries. |
| Files in `/vfat/data/<id>/` (`host_fs_write`) | One file at most 128 KiB. The folder at most 512 KiB, counted in 4 KiB clusters with at least one cluster per file, so at most 128 files. |

- The NVS count is an estimate. An overwrite needs room for the old and the new
  copy, so a plugin at its NVS quota cannot overwrite even a `u32` until it
  erases a key.
- Files a user copies into the plugin's data folder over USB mass storage count
  toward the plugin's file quota.
- The limits apply to each plugin on its own. Several plugins together can still
  fill the shared NVS partition (about 284 KiB) or the 2 MiB vFAT partition, so
  a write can also fail when the partition is full.

## Behavioral capabilities

These capabilities change host behavior while the plugin is loaded instead of
gating a specific call:

| Capability | Effect |
|------------|--------|
| `background` | **Permission** to stay loaded and keep receiving `plugin_on_tick` after the user leaves it. The plugin must call `lifecycle::set_resident(true)` to actually stay resident; otherwise it is torn down on leave. |
| `autoload` | **Permission** to be loaded at boot (headless, runs `plugin_init`). The plugin must call `lifecycle::set_resident(true)` in `plugin_init` to remain resident afterward; otherwise it is unloaded right after init. Orthogonal to `background`. See [Plugin Lifecycle](plugin_lifecycle.md). |
| `net_listen` | Permission to run an inbound TCP listener with `net::listen(port, action)`; accepted connections use the normal `socket` read/write/close. There is one listener for all plugins: while one plugin listens (for example `thermo_printer` on port 9100), `net::listen` of another (for example `webserver`) fails with `Busy`, as does a port in use. A connection not accepted within 5 s is closed. |
| `prevent_sleep` | While the plugin is loaded (foreground or background), the badge skips the lock-screen light sleep. The host registers a sleep inhibitor for the plugin on load and releases it on unload, so the caffeinated icon shows on the lock screen. The plugin can release and take it again with `power::set_sleep_inhibit`; without `prevent_sleep` that call does nothing. Deep sleep triggered by the user is unaffected. |

`background` and `autoload` are permissions only: a plugin stays resident only after
it calls `lifecycle::set_resident(true)`. A resident background plugin can be stopped from
the plugin list's `[3]` context menu ("Stop background").

## Provided external features

`provides: ["thermo_print", ...]` declares that this plugin implements the
named features for other plugins. Names are `[a-z][a-z0-9_]*`, at most 32
chars, at most 4 entries. Each feature has one provider: the first enabled
installed plugin that declares it. A second plugin declaring the same feature
does not start. Provider duties:

- Register a handler for every entry in `plugin_init` via
  `feature::register_provider(name, action_id)` - the firmware starts the
  plugin into the foreground when a job arrives, so `plugin_init` always ran.
- Pull the job in the handler action with `feature::consume_job` (only the
  provider, and only during that action, before `feature::report_result`) and
  call `feature::report_result` exactly once per job.

Caller side needs **no** capability: `feature::use_ext_feature(name, payload,
status_action)` hands at most 32 KiB to the provider, which then runs in the
foreground ("Open with" semantics). A caller without `background: true` is
unloaded by that foreground switch and its status action is silently dropped;
declare `background: true` when the result matters. If no installed plugin
provides the feature, the firmware shows a "no plugin for this feature" modal
and the call returns `NotFound`.

The `thermo_print` feature (provided by the `thermo_printer` plugin) accepts the
raster and text job formats documented in
[plugins/thermo_printer](../plugins/thermo_printer/README.md).

## Hardware shortcuts

The shortcuts `grove` and `sao` unlock all pins of the corresponding port without listing them individually:

| Shortcut | Unlocks |
|----------|---------|
| `grove: true` | GPIO 2 (SIG0), GPIO 3 (SIG1) |
| `sao: true`   | GPIO 15, GPIO 16, I2C1 access at address `0x50` (SAO EEPROM) |

Two plugins may declare the same physical pin. The first one that uses it holds it until it releases the pin or unloads; the other plugin's calls on that pin return `HOST_ERR_BUSY`.

## Display rules

- UI, canvas and display calls (`host_ui_*`, `host_view_*`, `host_sprite_*`, `host_anim_*`, `host_frames_*`, `host_display_*`, `host_fs_view*`, `host_browser_open`) work only while the plugin is the foreground plugin and the badge is unlocked. Otherwise they change nothing on screen and return `HOST_ERR_BUSY`; canvas, sprite, animation and frame sequence calls find no canvas (`HOST_ERR_NOT_FOUND`), and `host_display_*` drawing returns `HOST_ERR_NO_CAPABILITY`.
- The one exception is the notification toast: a background plugin may call `host_ui_push_toast` or `host_ui_push_message` while the badge is unlocked. The badge then prefixes the text with the plugin's name ("Printer: Print done"), so the toast cannot pose as a system message. A background plugin shows no other UI.
- The image and Markdown viewers need no capability. `host_ui_view_image` takes at most 512 KiB of PNG or JPEG data (more returns `HOST_ERR_INVALID_ARG`); an image above about 1 megapixel that the decoder cannot scale down shows an error in the viewer. `host_ui_view_markdown` shows the first 64 KiB of the text. `host_fs_view_image` and `host_fs_view_markdown` read the same amounts from the file.
- Links in Markdown a plugin shows follow its capabilities. A URL link (`[text](url)`) opens in the browser only when the plugin holds `http`. An image link (`![text](file)`) opens only when the plugin holds `vfat` and the target is a bare file name of its own folder (`/vfat/data/<id>/`, for example `logo.png`). Any other link shows as plain text and cannot be selected.
- On the locked badge no plugin shows anything.
- Locking the badge closes the plugin UI: the foreground plugin is unloaded (or demoted, if it is a resident `background` plugin) and the plugin toast and lockscreen alert disappear. A pending `host_lockscreen_alert` is answered N.
- `host_lockscreen_alert` also works from a background plugin, but never on the locked badge (`HOST_ERR_BUSY`). Lock-screen quick actions (`host_lockscreen_register_action`) stay in the lock-screen menu; the plugin code they run cannot show anything.

## Forbidden APIs

A small set of APIs are simply not exported to plugins, regardless of capability declaration: anything that touches the badge PIN, BLE bond management, charger control, deep sleep, and direct HID report emission. The list lives in the [host API reference](host_api_reference.md#not-exported).

## Key access (`key_access`)

`key_access: true` lets a plugin use the badge's secrets in the secure element
with the user's consent: SSH login signatures with keys the badge already has
(the OpenPGP AUT key when it is Ed25519, and the FIDO2 resident credentials
whose application starts with `ssh:`), and adding TOTP entries to the 2FA store
and listing, changing and deleting the entries it added. The permission page
shows it as "Badge keys and 2FA"; the first start asks a second time with a
security warning.

- TOTP: `host_key_totp_add` queues a new entry, `host_key_totp_list` returns
  the plugin's own entries without secrets, `host_key_totp_edit` and
  `host_key_totp_delete` queue a change or deletion of one of them. Each add,
  change and delete needs Y on a firmware screen (account, issuer, plugin) and
  the badge PIN. The plugin cannot read a secret or a code, nor reach an entry
  it did not add; it owns an entry until the user changes or deletes it in the
  2FA menu or over USB, or uninstalls the plugin.

- The plugin gets public keys and signatures only. It cannot create, import,
  export, copy or change a key, and gets no credential id or user handle. The
  list needs no confirmation, so a `key_access` plugin can read the badge's SSH
  public keys and FIDO2 application names, which identify the user.
- It signs nothing but an SSH publickey login request (RFC 4252 section 7)
  naming the chosen key, checked strictly by the firmware; anything else is
  `HOST_ERR_INVALID_ARG` and shows nothing. There is no generic signing.
- Every signature needs Y on a firmware screen (the key, "SSH login as" the
  user, the plugin name and id; Y from the badge keypad only, accepted after
  the panel shows the screen), then the PIN the key needs on a firmware PIN
  screen: the OpenPGP user PIN (PW1) for the AUT key, the badge PIN for a FIDO2
  credential that needs user verification (credProtect
  userVerificationRequired or alwaysUv). The plugin never sees the PIN or a key
  press there, and cannot start a request's PIN entry without the user's Y;
  within a request the PIN screen comes back after a wrong PIN. Nothing can be
  drawn or opened over these screens, low-level drawing included, and the
  plugin has no input focus while they are shown. A USB FIDO2 or OpenPGP touch
  request closes them (`HOST_KEY_STATUS_CANCELLED`) and shows its own prompt.
- The screen binds the user and the key, not the server: the session id is an
  opaque hash.
- `host_key_sign` returns `HOST_ERR_BUSY` unless one of the plugin's own views
  is on top with no prompt, modal or exclusive screen open (a self-closing toast
  does not count: the request waits for it), and while another request runs or
  a USB FIDO2 or OpenPGP touch request waits for the user. It returns
  `HOST_ERR_COOLDOWN` for 10 s after the last request of a plugin with the same
  id ended without a signature (also across a restart).
- Shared state behaves like normal use over USB: PW1 counts on the same retry
  counter as the smart card (a correct PW1 authorizes this one signature and
  leaves no verified state; a wrong one ends a PW1 verification of a running
  USB card session); the FIDO2 signature counter goes up like for a
  getAssertion, so server-side counter checks stay valid. The keys keep working
  over USB exactly as before (`gpg-agent` ssh support, `ssh -i id_ed25519_sk`),
  and the badge holds no lock or session for the plugin between requests.
- With an active KDF-DO the OpenPGP key is not offered: its PIN is a hash `gpg`
  computes, which the keypad cannot enter.
