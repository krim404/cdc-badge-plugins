# c3_countdown

Big canvas day countdown for the next or currently running events of the public
[CCC calendar](https://events.ccc.de/calendar/events.ics). The feed is fixed and not
configurable. Events are cached in NVS, so the countdown still shows offline; a
background refresh over WiFi runs on a preset interval and on "Refresh now".

## What it does

- The main screen with one selected event shows the event title, a large day
  number followed by just the unit and preposition ("days to go", "day to go",
  "days left", "day left"; German "Tage bis dahin", "Tag bis dahin", "Tage übrig",
  "Tag übrig"), the dates and a short location; the list, the detail view and the
  speech output say the full phrase ("78 days to go"). When that event has a URL,
  the single-event main screen and the detail view draw a QR code of it on the
  left with the countdown and fields in the column beside it (no URL: centred /
  full-width layout; several selected events on the main screen are drawn as
  stacked blocks with the full phrase and no QR). Calendar days use the
  badge's local date (configured timezone and DST via `time::local_time()`), falling
  back to Europe/Berlin only when the host reports no local time; `DTEND` is
  exclusive and an event whose last day is before today is dropped.
- Running events take precedence. When several events run, or several start on the
  same next start date, each shows its own countdown. Up to three blocks fit on the
  main screen; the rest appear as "+M more" and in the list.
- One-day events show singular "1 day". Running events show `ends <last day>`.
  Overlapping events from the feed are all shown.

## Keys

| Screen | Keys | Action |
|--------|------|--------|
| Main | `Y` | list of cached running and upcoming events |
| Main | `3` | settings menu: refresh interval, reminder and "Refresh now" |
| Main | `N` | leave the plugin (it stays resident in the background) |
| List | `2`, `8` | select previous, next event (scrolls a 4-row page) |
| List | `Y` | details of the selected event |
| List | `N` | back to main |
| Detail | `2`, `8` | scroll the details |
| Detail | `N` | back to the list |
| Settings | `2`, `8` | select previous, next entry |
| Settings | `Y` | open "Refresh interval" or "Reminder", or start "Refresh now" |
| Settings | `N` | back to main |
| Refresh interval | `2`, `8` | select previous, next preset |
| Refresh interval | `Y` | apply the preset and return to settings |
| Refresh interval | `N` | back to settings |
| Reminder | `2`, `8` | select previous, next lead preset |
| Reminder | `Y` | apply the lead and schedule the reminder alarms |
| Reminder | `N` | back to settings |

- Opening the plugin while a cached event is running blinks the backlight twice
  briefly (`ui::wink(2, 150)`: two blinks, 150 ms per on/off phase) as a
  "happening now" cue.

## Refresh interval

Presets are 12 h, 24 h, 7 days, 30 days and Never (12, 24, 168, 720 hours, or `0`
for Never); the default is 12 h. The selection is stored in NVS key `iv` and
clamped on read (values above 720 h clamp to 720). Never disables automatic
refreshes (the age rule for staleness is off too; a missing or age-unknown cache
still counts as stale) and leaves manual "Refresh now" working. "Refresh now"
starts the same refresh as the interval and shows "Syncing...".

## Reminder

The settings menu entry "Reminder" selects a lead time before upcoming events: Off, 1 day,
7 days or 30 days (stored in NVS key `ld`). The plugin then schedules firmware
one-shot alarms (`alarm` capability) at local midnight of an event's start minus the
lead, up to 8 for the soonest upcoming events, labelled with the event title. An
alarm rings even while the plugin is not loaded and the badge is locked: the
frontlight blinks and the alarm view shows the time and label; Y stops it, N snoozes
it, and the user can disable or delete it in Main Menu -> Alarms. The alarms are
re-synchronised on every successful refresh, when the lead changes and on plugin
load/open; a reminder whose lead already passed but whose event has not started yet
rings one minute later. Without a set clock no alarm can be added; event reminder
alarms are skipped then. The plugin cannot bring its own view to the foreground from
the background; the alarm view is the firmware's reminder screen.

## Offline, clock and residency

- The cache is stale when there is none, the clock is unset, the saved fetch time is
  `0` (saved without a set clock), or its age reached the interval (with Never the
  age rule is off). Staleness is derived, never stored; the header marks a stale
  cache.
- A refresh runs on the plugin tick task in three steps, one per tick: join WiFi
  (`wifi::Hold`, 10 s timeout), HTTP GET with a 15 s operation timeout and at most
  256 KiB body, then parse, filter active/future events, save and redraw. The WiFi
  hold is dropped right after the HTTP exchange. Nothing touches the network on the
  main task, and no UI calls happen while the canvas is not foreground.
- A failed refresh leaves the cache and `at` untouched, marks the last error and
  backs off 15 minutes before the next automatic attempt (RAM only; "Refresh now" and
  `refresh` are not blocked by the backoff). There is no toast from a background
  refresh.
- Without a set clock the main screen shows "Clock not set"; cached titles and dates
  still render. The plugin fetches once per load and again when the uptime since the
  last successful fetch in this session reaches the interval.
- NVS namespace `plg_c3_countdow` (default, no `nvs_namespace` in the manifest):
  `ev` (versioned cache blob, at most 150 entries / 56 KiB, soonest events kept),
  `at` (unix time of the last save, `0` when saved without a clock), `iv` (interval
  hours). A missing or corrupt blob counts as no cache.
- The plugin stays resident after the first open (`background` capability,
  `set_resident(true)`). `N` on the main screen hides the view; the tick task keeps
  refreshing on the interval while the badge is awake. It can be stopped from the
  plugin list's `3` menu. Without `autoload` it is loaded again after a reboot only
  when opened (and then refreshes if stale).

## Serial diagnostics

`PLUGIN CMD c3_countdown <command>`, short on the main task (no network, no parse, no
NVS write):

`status` replies one `key=value` line per field:

| Key | Meaning |
|-----|---------|
| `clock_set` | `true` / `false` |
| `cache_events` | number of cached events |
| `cache_at` | unix time of the cached fetch, `0` when saved without a clock |
| `cache_age_s` | seconds since `cache_at`, `-1` when unknown (no cache, clock unset or `cache_at` = 0) |
| `interval_h` | refresh interval in hours (12, 24, 168, 720, or 0 for Never) |
| `lead_s` | reminder lead in seconds (0 for Off, 86400, 604800 or 2592000) |
| `alarm_count` | reminder alarms currently scheduled by the plugin |
| `stale` | `true` / `false` (derived as above) |
| `syncing` | `true` while a refresh attempt is in progress |
| `manual` | `true` when the current attempt was started by "Refresh now" or `refresh` |
| `last_result` | `none`, `ok` or `failed` |
| `last_error` | `none`, `wifi`, `http`, `parse`, `save` or `unknown` |
| `last_parsed` | events parsed from the last fetched feed |
| `selected_count` | events the main screen selects |
| `selected_more` | remainder that did not fit (`+M more`) |
| `event` | one line per selected event: `event=<start_day>:<end_day>:<days>:<status>:<summary>` |

For `event=` lines `start_day` and `end_day` are day numbers since 1970-01-01 (`end`
exclusive), `days` is the countdown (`DTEND - today` while running, `DTSTART - today`
while upcoming, `-1` without a clock), `status` is `running`, `upcoming` or
`clock_unset`, and `summary` is the sanitised event title last. The summary may
itself contain `:`, so split only the first four `:`-separated fields.

`refresh` starts a refresh and replies `started` or `busy` at once. If the plugin is
not foreground it claims residency (`set_resident(true)`) so the tick task can run
it. Poll `status` until `syncing` is `false`, then read `last_result`, `last_error`
and `last_parsed`. Any other command replies `usage: status | refresh`.

While a refresh step is blocking the tick task (WiFi join up to 10 s, HTTP fetch up
to 15 s), a concurrent `status` or `refresh` can be answered with a host busy error
(`ERR start 10`); retry until the command answers, then poll `status` until
`syncing` is `false`.

## Install and verify

Build all plugins and validate manifests from the repository root:

```bash
./tools/build_all.sh
```

This writes `dist/c3_countdown.wasm`, `dist/c3_countdown.meta.json` and
`dist/c3_countdown.lang.json` (German) into this plugins repository. The upload
tool lives in the firmware repository (`cdc-badge-os`), so set both paths from any
directory:

```bash
PLUGINS=/path/to/cdc-badge-plugins
FIRMWARE=/path/to/cdc-badge-os
python3 "$FIRMWARE/tools/upload.py" \
  --wasm "$PLUGINS/dist/c3_countdown.wasm" \
  --meta "$PLUGINS/dist/c3_countdown.meta.json" \
  --lang "$PLUGINS/dist/c3_countdown.lang.json"
```

Confirm the plugin's permissions (WiFi, HTTP, background, alarm) on the badge once at first
start; there are no prerequisites and no autoload. Then open **Plugins -> C3
Countdown** and check the main screen against the live feed, `Y`, `3`, `N`, "Refresh
now", and the interval preset after a reboot. Over USB serial, verify
`PLUGIN CMD c3_countdown status` and `PLUGIN CMD c3_countdown refresh` as described
above. The manifest declares 384 KiB of linear memory; the module starts with 64 KiB.

## Capabilities used

```json
"capabilities": {
  "wifi":       true,
  "http":       true,
  "background": true,
  "alarm":      true
}
```

No `prerequisites`: WiFi is requested only when a refresh actually runs, so the
plugin starts offline from the cache. `host_api_level_min` is `0.9.3` (canvas alt
text for speech output).
