# home_assistant

Home Assistant controller for the badge, using the Home Assistant REST API.

## What it does

- The start list shows your favorites in their stored order with their current state. Opening the
  plugin fetches all favorites with one `POST /api/template` request; a favorite the server does not
  report shows `?`. Home Assistant answers `/api/template` for administrator tokens only. When it
  refuses the token (401 or 403), the plugin reads each favorite with `GET /api/states/<id>` instead
  and keeps doing so until the token changes or the plugin is unloaded.
- **Y** on a favorite acts at once, without a confirm dialog: lights, switches and input booleans
  toggle, scenes, scripts and automations turn on, buttons are pressed. The plugin then reads the
  entity again and shows its new state. Sensors show their value, covers open the position slider,
  climate entities open the climate screen (mode, target temperature, fan).
- **3** opens the menu: brightness and color for lights, position for covers, "Browse all", remove
  favorite, server URL, API token and reset.
- "Browse all" lists the entities of the server (at most 2048, read from at most 64 KiB of answer),
  sorted by name, with a domain filter and a search. A `+` in the title means the server has more.
  **Y** adds the entity as a favorite (at most 24).

## Configuration

Press `3` on the badge and set:

- **Server URL**: `host` or `host:port`, optionally with `http://` or `https://`. No path, no user
  name, no IPv6 literal. The plugin first tries HTTPS with certificate checking. When that fails and
  you did not type `https://`, it asks whether to use plain HTTP. With plain HTTP the token travels in
  clear text over every network the badge uses, and anyone on such a network can read it.
- **API token**: a long-lived access token from your Home Assistant profile. The input opens empty;
  the title says whether a token is stored, and an empty input keeps it. A token of a user without
  administrator rights is enough for the start list and its actions; "Browse all" needs an
  administrator token.

Storage:

- The server is stored in NVS namespace `plg_home_assist`: keys `url` (host), `port` and `https`.
  Favorites are stored there under `favs`.
- The token is stored in the named rmem slot `ha_token` in the secure element. The slot belongs to
  this plugin and is erased when the plugin is uninstalled.
- "Reset module" erases server, favorites and token and reports a failure when one of them cannot be
  erased.

Build and install: see [Getting Started](../../docs/getting_started.md). The plugin lives in
`plugins/home_assistant/`. Open **Plugins -> Home Assistant** on the badge.

## Capabilities used

```json
"capabilities": {
  "wifi":           true,
  "http":           true,
  "rmem":           ["ha_token"],
  "nvs_namespace":  "plg_home_assist"
}
```

The manifest also declares `prerequisites.wifi_connected` with a 15 s timeout: the host connects WiFi
before `plugin_on_enter` runs and releases it again on exit. That prerequisite needs the `wifi`
capability.
