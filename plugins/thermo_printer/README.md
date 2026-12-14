# Thermo Printer

Prints vCards, QR codes and files on BLE thermal "cat printers", and provides
the `thermo_print` external feature so any other installed plugin can print
through it. Print width is fixed at 384 px (48 bytes per row).

## Supported printers

Matched by the advertised name prefix during the BLE scan:

| Model | Model | Model | Model |
|-------|-------|-------|-------|
| GB01  | GT01  | MX06  | X6    |
| GB02  | YT01  | MX08  | X6h   |
| GB03  | MX05  | MX10  | SC05  |
|       |       | MXTP  |       |

All share the same GATT service (`0000ae30-…`) and the packet protocol below,
so any printer whose name begins with one of these prefixes works. To add a
model, extend `MODELS` in `src/proto.rs`. The `LX-D02`/`LX-D2` family speaks a
different protocol and is not supported.

The protocol subset follows [printable](https://github.com/cicloid/printable)
(validated on an X6h and an MX06). It has not been verified on badge hardware
yet.

## Menu

A multi-level menu: a top menu opens the **Print**, **Printer** and **Settings**
submenus (back = the plugin list key) and offers **Cancel print** while a print
runs.

- **Print**
  - **Own vCard** / **Received vCard**: as Text, QR or Text + QR (the QR carries
    the full vCard).
  - **QR code**: free T9 text or URL (max 128 chars). `http(s)://` inputs stay
    unchanged, a bare `example.org/path` becomes `https://example.org/path`,
    anything else is plain text. The composed image can also be saved to vFAT as
    JPG or sent to another badge (`image/jpeg`, ≤ 4 KiB).
  - **File**: PNG/JPG (host-decoded, scaled to 384 px, dithered) and .txt/.md
    (word-wrapped with the on-device fonts, printed page by page) from the
    plugin's vFAT folder.
- **Printer**
  - **Scan printers**: see [Discovery](#discovery) below.
  - **Print server**: toggle the network print server (opt-in background; shows
    the badge URL and port when enabled). See [Print server](#print-server).
- **Settings**: thermal energy, feed speed (the dominant darkness knob: a
  smaller divisor feeds faster and prints lighter), BLE chunk size, paper feed,
  server port, body font (FreeMonoBold 9pt or compact 6x8), row compression
  (0xBF RLE, off by default because it is unverified on hardware), forget
  printer.
- **Cancel print**: listed while a print runs (scan for its printer, connect
  or transfer, also a network, serial or `thermo_print` job): stops it, drops
  the printer link and the rest of the job. A `thermo_print` job reports an
  error to its caller.

A JPEG received over the badge message bus (`image/jpeg`) is scaled to the
print width and offered for printing (print, save or send on) while the plugin
is open. When the transfer reaches the plugin in the background, the JPEG is
saved as `received_<seconds>.jpg` in the vFAT folder and listed under
**Print → File**. Data that does not start with the JPEG marker is refused.

Toasts and messages show only while the plugin is open. A print that runs in
the background (network, serial or `thermo_print` job, or one you left) shows
nothing; its result goes to the network client, the serial reply or the
calling plugin. While a transfer runs the plugin stays loaded, so leaving it
does not cut the page.

## Print server

Enable **Printer → Print server** to accept print jobs over the network (TCP,
default port 9100, configurable in Settings). Serial jobs (below) do not need
the server. WiFi is optional; the listener binds regardless; connect WiFi for network clients.
The server is off until you switch it on here. Enabling it stores the setting
once the listener runs, holds WiFi and opts the plugin into background
residency (`host_set_resident`), so it keeps serving after you leave the view;
disabling it gives up the WiFi hold and the residency ("Stop background" in the
plugin list `[3]` menu stops it until the next boot). Only with the server
enabled does the plugin stay loaded after a reboot (`autoload` capability) and
bring the listener back up; otherwise the boot load ends right after
`plugin_init` without a listener or WiFi hold. The badge does all rendering.

Network print jobs use the **PJ wire frame**:

```text
"PJ" | u8 type | u8 flags | u32 LE len | payload
type 0 = text/plain UTF-8   1 = image PNG/JPEG (scaled+dithered)   2 = raster (TP body)
```

The server answers `OK\n` once the job is parsed and queued (not when the
print has finished), and `ERR\n` on a malformed or oversized job or one that
cannot be rendered, while a print or a printer scan runs, or when no printer
is saved (a network job never scans for one). Jobs are capped at 128 KiB; raster and image jobs at 2048 rows, text jobs
at the limits below. One connection is served at a time with a 1 s budget,
and the next one is taken 1 s later, so a stream of connections leaves the
other plugins time to run; a client that cannot send its job within 1 s gets
`ERR` and sends again. The
listener is unauthenticated: anyone on the network can print, and image job
payloads go unchecked to the firmware image decoder.

Serial is line-based (`PLUGIN CMD`, text only, no PJ frame):
`PLUGIN CMD thermo_printer text <your text>` or, after staging a file via
`VFAT RECEIVE`, `PLUGIN CMD thermo_printer file <name>`. The plugin replies
`| queued` and `OK` once the job is queued (not printed), or
`| rejected: ...` and `ERR handler -7` (`HOST_ERR_BUSY`) when the printer is
busy, no printer is saved while the plugin is not open, the file is unreadable
or there is nothing to print. An empty or unknown command replies
`| usage: text <text> | file <name>` and `ERR handler -2` and prints nothing.
A `.txt`/`.md` file prints from its first 16 KiB.

Text jobs (network, serial, files, `thermo_print`) print at most two pages of
1200 rows each (about 30 cm): at most 16 KiB of text and 200 lines are laid
out, and what does not fit on two pages is cut. Blank lines at the bottom of a
page are dropped, a NUL byte prints as a space.

The companion client is [`tools/print_cmd.py`](../../tools/print_cmd.py):

```sh
echo "hello" | tools/print_cmd.py --host <badge-ip>
tools/print_cmd.py --host <badge-ip> --image photo.jpg      # always scaled to 384 px
tools/print_cmd.py --serial --text "Ticket 42" --pin 0000
```

## Discovery

No BLE bonding or pairing: the cat printers expose an open GATT service. A
printer is found in one of two ways:

- **Scan printers** runs a repeating background scan while the screen is open:
  the list starts empty ("scanning…") and grows as printers are discovered,
  re-scanning every few seconds. Selecting one stores its address in NVS
  (`plg_thermo_prin`); the scan stops on selection, on leaving the screen, or when
  another menu action is chosen.
- **Printing without a saved printer** from the badge while the plugin is open
  (menu, file, serial command, a `thermo_print` job) runs a one-shot scan,
  connects to the strongest known printer, saves it and names it in a toast
  ("Printer: GB01 A1B2"). Network jobs and prints while the plugin is in the
  background never scan: they need a saved printer.

Later prints connect straight to the saved address (no re-scan). Each print
connects afresh and drops the link when it is done. The saved
printer is never replaced automatically: when it cannot be reached the print
fails ("Print failed"). After changing printers use **Scan printers** or
**Forget printer**. After
connecting, the plugin discovers the service (`0000ae30`), resolves the TX
(`0000ae01`, write without response) and RX (`0000ae02`, notify)
characteristics, subscribes to RX, then streams the job. A failed print drops
the link so the next print reconnects. **Forget printer** in Settings clears
the saved address.

## The `thermo_print` feature (for other plugins)

```rust
use cdc_badge_plugin::feature;

// raster: packed 1-bpp rows, MSB-first, a set bit prints black.
let payload = build_job_payload(384, height, stride, &rows);
feature::use_ext_feature("thermo_print", &payload, ACT_PRINT_STATUS)?;
```

A job payload is either a raster or plain text (max 32 KiB total). Text jobs
follow the page and length limits of the serial section.

Raster job v1:

| Offset | Type   | Value                          |
|--------|--------|--------------------------------|
| 0      | u16 LE | magic `0x5450` ("TP")          |
| 2      | u8     | version = 1                    |
| 3      | u8     | flags = 0                      |
| 4      | u16 LE | width_px (≤ 384)               |
| 6      | u16 LE | height_px (≤ 2048)             |
| 8      | u16 LE | stride_bytes (≥ (w+7)/8)       |
| 10     | u16 LE | reserved = 0                   |
| 12     | bytes  | rows[height][stride], MSB-first, set bit = black |

Text job v1: this plugin word-wraps against the configured body font and
prints page by page, so a caller needs no surface, font or layout code:

| Offset | Type   | Value                          |
|--------|--------|--------------------------------|
| 0      | u16 LE | magic `0x5854` ("TX")          |
| 2      | u8     | version = 1                    |
| 3      | u8     | reserved = 0                   |
| 4      | bytes  | UTF-8 text, `\n` = line break  |

```rust
let mut payload = vec![0x54, 0x58, 1, 0];
payload.extend_from_slice(text.as_bytes());
feature::use_ext_feature("thermo_print", &payload, ACT_PRINT_STATUS)?;
```

The status action fires with `HOST_EXT_FEATURE_STATUS_DONE` (0) on success or
an error code ≥ 1, for a text job only after its last page. Callers that want
that status must declare `background: true` and hold residency
(`lifecycle::set_resident(true)`) while the job runs: the print switches this
plugin to the foreground, which unloads a non-resident caller. Compose rasters
with the SDK `surface` module and `qr::render_bitmap` / `image::render`, then
`surface.export()`.

`examples/print_counter` is a minimal caller.

## Protocol

Clean-room implementation of the cat-printer BLE protocol, following the
subset printable validated (NaitLee/Cat-Printer served as the UUID reference):
service `0000ae30-…`, TX write `0000ae01`, RX notify `0000ae02`, frames
`51 78 <cmd> 00 <len_lo> <len_hi> <payload> <crc8> ff` (CRC8 poly `0x07`,
init `0x00`). A job is `0xBD` speed, `0xAF` energy, `0xBE 01` apply, one blank
lead row, the rows as `0xA2` (48 bytes, LSB-first; `0xBF` RLE only when
enabled in Settings), then `0xA1` feed. Rows are framed on the fly and go out in MTU-sized chunks, one
per tick; the printer's `0xAE` BufferFull/Ready notifications on the RX
characteristic pause and resume the stream (notifications from other handles
are ignored), and a write with response gates every 8 chunks when the
characteristic supports it. A transfer that has no accepted write for 30 s
fails ("Print failed") and frees the printer for the next job.

## Capabilities

`ble`, `vcard`, `vfat`, `wifi`, `net_listen`, `background`, `autoload`,
`provides: ["thermo_print"]`, `message_types: ["image/jpeg"]`,
`nvs_namespace: "plg_thermo_prin"`. Requires host API level 0.9.

## Building

```sh
cargo build -p thermo_printer --release --target wasm32-unknown-unknown
cargo test -p thermo_printer          # CRC8, frame encoding, RLE, URL, layout, job format
```

`tools/build_all.sh` builds it into `dist/` alongside the other plugins.
