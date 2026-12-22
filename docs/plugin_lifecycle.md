# Plugin Lifecycle

```
load → init → prerequisites → on_enter → [running] → on_exit → release → deinit → unload
```

## Required exports

- `plugin_required_api_major()` - returns `HOST_API_LEVEL_MAJOR`
- `plugin_required_api_minor()` - returns `HOST_API_LEVEL_MINOR`
- `plugin_required_api_patch()` - optional, returns `HOST_API_LEVEL_PATCH`; 0
  without it

The host reads them at load and refuses a plugin whose major differs from the
firmware's or whose (minor, patch) is above it, and one whose required exports
are missing or whose exports have the wrong type.
- `plugin_init()` - called once after the WASM instance is created
- `plugin_deinit()` - called once before the WASM instance is destroyed
- `plugin_on_enter()` - called when the user opens the plugin
- `plugin_on_exit()` - called when the user leaves the plugin

The Rust `plugin_main!()` macro generates the API-level exports for you and fails
the build when one of the four lifecycle exports above is missing or has another
type than `extern "C" fn() -> i32`.

## Optional exports

| Export | When the host calls it |
|--------|------------------------|
| `plugin_on_action(action_id, idx, user_data)` | A UI view fires its callback. |
| `plugin_on_button(button_code)` | A key was pressed while one of the plugin's views has the input focus; `button_code` is the key character. Delivered on the next tick. |
| `plugin_on_event(event_type, value)` | Once per event that matches one of the plugin's `host_event_subscribe` masks, after the subscription's `plugin_on_action`. |
| `plugin_on_tick(uptime_ms)` | Periodic tick - fires every ~50 ms (~20 Hz), **not** once per second. It is not a redraw signal: throttle e-paper updates to real changes (e.g. compare elapsed whole seconds before redrawing). |
| `plugin_on_cmd(len)` | The host forwarded a command string (e.g. `PLUGIN CMD <id> <args>`); pull it with `cmd::consume` / `host_cmd_consume` and answer with `cmd::reply` / `host_cmd_reply`. Return `0` for success or a negative `HOST_ERR_*` code for failure; the caller sees the reply and the result. `cmd::handle` does both for a Rust handler. See [Command replies](#command-replies). |
| `plugin_on_prerequisite_failed(prereq_id, error_code)` | A prerequisite with `on_fail=callback` failed: `prereq_id` is its index in the manifest list, `error_code` a negative `HOST_ERR_*`. Return `0` to start anyway, non-zero to abort the start. |

## Command replies

`plugin_on_cmd` is the only place a plugin can answer the caller of a command.
Inside it, `host_cmd_reply(data, len)` (Rust: `cmd::reply`, `cmd::reply_line`)
appends UTF-8 text to the reply; call it as often as needed, `\n` separates
lines, so a list is one call per entry. Outside `plugin_on_cmd` it returns
`HOST_ERR_BUSY`, as does `host_cmd_consume` (Rust: `cmd::consume` returns
`None`). Control characters other than TAB and LF and invalid UTF-8
bytes reach the caller as `?`. One reply holds `HOST_CMD_REPLY_MAX` (4096)
bytes; text beyond is dropped at a character boundary, the call returns
`HOST_ERR_NO_MEMORY` and the caller sees the reply marked as truncated.

The export's return value is the result: `0` is success, any other value (a
negative `HOST_ERR_*` code) is a failure reported to the caller with that code.
The reply is delivered in both cases.

```rust
#[no_mangle]
pub extern "C" fn plugin_on_cmd(len: u32) -> i32 {
    cmd::handle(len, |command| {
        for word in command.split_whitespace() {
            cmd::reply_line(word)?;
        }
        Ok(())
    })
}
```

Over the serial console every reply line arrives with the prefix `| `, followed
by one status line (`OK`, `ERR handler <code>`, `ERR trap`, each with
` truncated` appended when the reply was cut):

```text
PLUGIN CMD hello_world words alpha beta
| alpha
| beta
OK
```

The full framing is in the firmware's
[serial command reference](https://krim404.github.io/cdc-badge-os/dev/proto/serial-commands/#plugin-command-replies).

## Autoload (resident at boot)

A plugin with the `autoload` capability is loaded at badge boot: the host calls
`plugin_init` and walks the prerequisites, but does **not** call
`plugin_on_enter` (headless). `autoload` is orthogonal to `background` (survival
after the user leaves a foreground plugin).

Both `autoload` and `background` are *permission only*. The plugin must call `lifecycle::set_resident(true)` to
actually stay resident - in `plugin_init` for an autoload service, or while
running for a background one. Without it, an autoloaded plugin is unloaded right
after init, and a background plugin is torn down when the user leaves it. Pass
`false` to opt back out. A resident background plugin can be stopped from the
plugin list's `[3]` menu ("Stop background"). See [Capabilities](capabilities.md).

## Prerequisite-controlled startup

Before calling `plugin_on_enter()`, the host walks the `prerequisites` list from the manifest in order. For each entry:

1. Check the condition (e.g. WiFi is connected). An unknown prerequisite name
   stops the start, whatever `on_fail` says. The known names are listed in the
   [manifest schema](manifest_schema.md#prerequisites).
2. If satisfied, mark it as "acquired by the plugin" and continue.
3. If not, apply `on_fail`:
   - `abort` (default, also for an unknown value) - cancel the start.
   - `warn` - log the failure and start anyway.
   - `callback` - call `plugin_on_prerequisite_failed`; the plugin starts only
     when it returns `0`. A missing export or a trap aborts the start.

The same walk runs when a background or autoload plugin is loaded.

On exit the host releases acquired resources in reverse order. WiFi that was brought up by the host is disconnected again automatically.
