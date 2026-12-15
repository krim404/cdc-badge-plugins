# Congress plugin: agent interface

The `congress` plugin shows the Chaos Communication Congress schedule on the CDC Badge. Its "My plan" view lists favorite talks and alarms. An agent can read and change that list through the badge command line, without opening the plugin.

## Schedule source

`https://api.events.ccc.de/congress/{year}/ical/events/` (iCal feed). Every event has a `UID`. All commands use the exact `UID` as `<id>`. Fetch the feed yourself to pick talks. Events from sources other than the feed (for example shifts) are addressed by their own UID too.

## Reaching the badge

- USB serial, or BLE with `tools/ble_serial.py` from the firmware repository. The BLE console uses the same command registry as USB serial (`mod_ble_serial` registers console hooks only). Replies go back to the transport that sent the command, so they arrive over BLE as well. This needs a firmware with the plugin command reply channel (AP-215).
- Authenticate first with `AUTH <pin>`; the session is per transport.
- A command line holds at most 255 bytes.

Send `PLUGIN CMD congress <command>`. The badge starts the plugin headless if needed and unloads it afterwards. Reply lines start with `| `, followed by exactly one status line: `OK` or `ERR handler <code>`. On failure the last reply line is `CG ERR <reason>`.

## Commands

| Command | Effect |
|---|---|
| `list [offset]` | List My plan and alarm events, one page per call. |
| `fav <id>` | Add a favorite. |
| `unfav <id>` | Remove a favorite. |
| `alarm <id> <travel_min>` | Set an alarm `travel_min` minutes (0 to 120) before the start and add the event to the favorites while they have room. Needs the event in the cached schedule and a set clock. |
| `unalarm <id>` | Remove the alarm. The favorite stays; remove it with `unfav`. |

Changing commands reply `CG OK`. `fav` and `unfav` are idempotent.

```
PLUGIN CMD congress fav 67fc59ed-a487-5e7c-97bf-1a508a460e10
PLUGIN CMD congress alarm 67fc59ed-a487-5e7c-97bf-1a508a460e10 15
PLUGIN CMD congress list
```

## List format

```
CG <uid> <YYYY-MM-DDTHH:MM local> <alarm travel min or -> <fav|hub|personal|-> <room or -> <title>
```

`<uid>` is `-` for an event without UID, with a UID longer than 64 bytes or with whitespace in it; `fav`, `unfav`, `alarm` and `unalarm` still accept the full UID of an event whose UID is only too long. `fav` is a local favorite, `hub` a favorite on the hub, `personal` a personal event, `-` an event that only has an alarm. Spaces in the room become `_`; the title is the rest of the line. Each line is cut to 200 bytes. A page holds at most 4096 bytes and ends with `CG MORE <next offset>` (call `list <next offset>`) or `CG END <total>`.

`list` and `alarm` need the schedule cached on the badge. It is loaded by opening the plugin once with WiFi.

## Workflow

1. Read the feed and pick talks that fit the user's interests.
2. Send `fav <uid>` for each talk.
3. Send `alarm <uid> <travel_min>` with a sensible walking time, for example 10 to 15 minutes between distant rooms. This also favorites the talk, so step 2 is optional for talks with an alarm.
4. Check with `list`.

The user sees the result in My plan, the first entry of the start menu, after opening the plugin.
