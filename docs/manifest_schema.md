# Manifest Schema (`meta.json`)

Every plugin ships a JSON manifest next to its `.wasm`. The host parses it at load time, registers the i18n strings, validates the capabilities, then satisfies the prerequisites before running the plugin.

The firmware rejects a manifest that repeats a key within one object, gives a field of the table below the wrong JSON type (for example `"wifi": "true"`), or holds a number that is not an integer in range. Unknown keys are ignored by the firmware; `tools/validate_manifest.py` rejects unknown capability names and applies every firmware rule, so a manifest it accepts loads on the badge.

## Fields

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `id` | string | yes | Used as filename stem, NVS namespace prefix and secure-element slot owner. `[a-z][a-z0-9_]{1,31}` (2-32 chars); the firmware refuses any other id. |
| `version` | string | yes | SemVer `MAJOR.MINOR.PATCH`. |
| `author` | string | no | Free text. |
| `icon` | string | no | Built-in icon: a bitmap icon name or `glyph:XX`. See [Icon](#icon). |
| `icon_bitmap` | string | no | Own 16x16 icon, 64 hex digits. See [Icon](#icon). |
| `host_api_level_min` | string | yes | Minimum host API level required, `MAJOR.MINOR` or `MAJOR.MINOR.PATCH` (a missing patch is 0). The firmware loads the plugin if the major matches its own and (minor, patch) is not higher. |
| `linear_memory_kb` | int | no | Linear memory limit, 16-4096 KB, default 64. The firmware rounds it up to whole 64 KB WebAssembly pages and caps the plugin's linear memory with it: `memory.grow` beyond it returns -1, and a module whose initial memory is larger does not load. See [Choosing `linear_memory_kb`](#choosing-linear_memory_kb). |
| `i18n` | object | no | Localised strings (see below). |
| `capabilities` | object | no | What the plugin is allowed to do. |
| `prerequisites` | object | no | What the host must establish before running the plugin. |

## Icon

The badge shows a plugin with a 16x16 icon. A manifest sets it with at most one of two fields; a manifest with both does not load. Without either, the badge shows the built-in `plugin` icon.

- `icon`: a built-in icon by name, spelled exactly as in the table below. An unknown name does not load.
- `icon_bitmap`: an own icon as exactly 64 hex digits (upper or lower case), 32 bytes: 16 rows top to bottom, 2 bytes per row, the most significant bit of the first byte is the leftmost pixel, a set bit is black.

The built-in icons share one id space. The ids and names are a stable public contract; new icons are only appended.

| Id | Name |
|----|------|
| `0x001`-`0x0FF` | `glyph:XX` |
| `0x100` | `sun` |
| `0x101` | `alarm` |
| `0x102` | `calendar` |
| `0x103` | `key` |
| `0x104` | `mail` |
| `0x105` | `wifi` |
| `0x106` | `bluetooth` |
| `0x107` | `beacon` |
| `0x108` | `usb` |
| `0x109` | `lock` |
| `0x10A` | `gear` |
| `0x10B` | `star` |
| `0x10C` | `heart` |
| `0x10D` | `info` |
| `0x10E` | `sensor` |
| `0x10F` | `camera` |
| `0x110` | `music` |
| `0x111` | `game` |
| `0x112` | `chat` |
| `0x113` | `user` |
| `0x114` | `card` |
| `0x115` | `printer` |
| `0x116` | `home` |
| `0x117` | `globe` |
| `0x118` | `plugin` |

`glyph:XX` is the CP437 glyph with code `0xXX` of the badge's built-in font: `glyph:` followed by exactly two hex digits, case-insensitive, upper case canonical (`glyph:03` is a heart). The empty glyphs `glyph:00`, `glyph:20` and `glyph:FF` are no icon and do not load. A glyph shows at text size 2, its 10x14 visible pixels centered in the 16x16 cell.

```json
"icon": "gear"
```

```json
"icon_bitmap": "030003601B601B6D1B6E1B6CDB6CDFFC6FFC3FFC3FFC1FF81FF80FF007E007E0"
```

The icon shows black on white and inverted when focused, so it must read both ways.

## Choosing `linear_memory_kb`

A plugin's linear memory is its initial memory plus everything the allocator grows at runtime:

- **Initial memory**: the shadow stack, then the static data, rounded up to 64 KB pages. The workspace (`.cargo/config.toml`) and both templates link a 32 KiB stack (`-zstack-size=32768`), placed below the data so an overflow traps. A typical plugin then starts with one page (64 KB). Without the setting, Rust links a 1 MiB stack and the module starts with 1088 KB.
- **Heap**: `dlmalloc` grows memory in 64 KB steps and never returns it. Any allocation costs at least one page. Buffers sized by input (HTTP bodies, files, parsed JSON) dominate: a 64 KB body read into a `Vec` and then copied or parsed needs two to three times its size.

To pick the value:

1. Build and read the initial memory: `wasm-objdump -x <plugin>.wasm | grep pages` (`initial` times 64 KB). `tools/build_all.sh` refuses a module whose initial memory does not fit its manifest (`tools/validate_manifest.py --wasm`).
2. Find the peak: run the plugin's largest legitimate input (biggest body, file or job its caps allow) and read the module's memory size afterwards, for example by running the `.wasm` in node with stubbed `cdc` imports and reading `memory.buffer.byteLength`.
3. Declare the peak plus about 50 percent, at least one spare page, rounded up to a multiple of 64.

A plugin that hits its limit gets a failed allocation and traps; the firmware keeps running. Bound every input-sized buffer with an explicit cap so the peak is known. The no_std plugins of this repository need at most about 4 KiB of stack without recursion, and `serde_json` input nested to its depth limit of 128 still fits in 32 KiB (`home_assistant`). A plugin with larger frames raises its stack in a `build.rs` (`plugins/matrix/build.rs` sets 256 KiB for vodozemac) and adds the difference to `linear_memory_kb`.

## i18n

```json
"i18n": {
  "default_language": "en",
  "meta": {
    "name":        { "en": "My Plugin", "de": "Mein Plugin" },
    "description": { "en": "...", "de": "..." }
  },
  "strings": {
    "save":   { "en": "Save",   "de": "Speichern" },
    "cancel": { "en": "Cancel", "de": "Abbrechen" }
  }
}
```

Plugin code looks them up with `host_i18n_tr_key("save")` or `host_i18n_tr_meta("name")`.

## capabilities

The `capabilities` object is a flat map. See [Capabilities](capabilities.md)
for what each one allows, how it is enforced, and the behavioral flags
(`background`, `autoload`, `prevent_sleep`).

```json
"capabilities": {
  "wifi": true,
  "ble": false,
  "http": true,
  "socket": false,
  "ui_exclusive": true,
  "display_lowlevel": false,
  "usb_cdc": false,
  "vfat": false,
  "pixel_strip": false,
  "uart": false,
  "spi": false,
  "background": true,
  "autoload": false,
  "prevent_sleep": true,
  "grove": false,
  "sao": false,
  "rmem": ["ha_token"],
  "ecc": ["signing_key"],
  "ble_service_uuids": [],
  "message_types": ["text/plain"],
  "gpio_pins": [],
  "pwm_pins": [],
  "adc_pins": [],
  "i2c_bus": [],
  "nvs_namespace": "plg_home_assist"
}
```

| Field | Type | Meaning |
|-------|------|---------|
| `wifi`, `ble`, `http`, `socket`, `net_listen`, `display_lowlevel`, `usb_cdc`, `vfat`, `vcard`, `alarm`, `key_access`, `pixel_strip`, `uart`, `spi`, `ui_exclusive` | bool | Gate the matching host API family. `pixel_strip`, `uart` and `spi` also need their pins granted (`grove`, `sao` or a pin list). |
| `background`, `autoload`, `prevent_sleep` | bool | Behavioral flags. |
| `grove`, `sao` | bool | Hardware port shortcuts. |
| `rmem` | string[] | Named secure-memory slots (1-15 chars). Requires `nvs_namespace`. |
| `ecc` | string[] | Named ECC key slots (1-15 chars). |
| `ble_service_uuids` | string[] | 128-bit lowercase UUIDs for GATT services. |
| `message_types` | string[] | MIME types handled for badge-to-badge message transfer. A non-empty list implies messaging; sending also requires `ble`. |
| `provides` | string[] | External features this plugin provides to other plugins (`[a-z][a-z0-9_]*`, max 4). See [capabilities.md](capabilities.md#provided-external-features). |
| `gpio_pins`, `pwm_pins`, `adc_pins`, `i2c_bus` | int[] | Hardware pins / buses the plugin may use, integers 0-255. Pins must be on the plugin pin whitelist (see [Capabilities](capabilities.md#static-checks-at-load)); I2C bus 0 (charger and IO expander) is reserved. |
| `nvs_namespace` | string | `plg_<id>` cut to 15 chars, or a name that starts with it; `[a-z0-9_]` only; max 15 chars. Without it the plugin uses `plg_<id>` cut to 15 chars. |

## prerequisites

```json
"prerequisites": {
  "wifi_connected": { "timeout_ms": 15000, "on_fail": "abort" },
  "time_synced":    { "on_fail": "warn" },
  "battery_min":    { "min_pct": 10, "on_fail": "abort" }
}
```

Known names: `wifi_connected` (needs the `wifi` capability), `time_synced`,
`battery_min` (`min_pct`), `usb_connected`, `not_charging`, `min_free_psram`
(`kb`), `min_free_dram` (`kb`), `unlocked`. Any other name stops the start.

`on_fail` is one of `abort` (default), `warn`, `callback`. See [Plugin Lifecycle](plugin_lifecycle.md) for the order in which the host evaluates them.
