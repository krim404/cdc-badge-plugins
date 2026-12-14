# hello_world

Smallest possible CDC Badge plugin. Logs to the serial console on init / enter / exit and pushes a localised toast when the user opens it.

Used as the smoke test for the plugin runtime: if this works, WAMR + the plugin manager + the basic host API are wired up correctly.

Build and install: see [Getting Started](../../docs/getting_started.md).

Open **Plugins -> Hello World** on the badge.

## Commands

The plugin answers `PLUGIN CMD` on the serial console (see `plugin_on_cmd` in
`src/lib.rs`):

```text
PLUGIN CMD hello_world echo hi there
| hi there
OK
PLUGIN CMD hello_world words alpha beta
| alpha
| beta
OK
PLUGIN CMD hello_world nope
| usage: echo <text> | words <text>
ERR handler -4
```
