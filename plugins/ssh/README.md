# ssh

SSH client for the badge: saved profiles, login by password or with a key the
badge already has, trust on first use for server host keys, a line terminal
on the e-paper canvas, and a serial-to-SSH gateway for a computer.

> [!WARNING]
> This plugin is a demonstration of what a badge plugin can do, not a
> recommended way to reach a server. Logging in from the badge undoes the
> idea of two-factor authentication: the badge holds the second factor (its
> GPG or FIDO2 key) and becomes the client that types the first one, so both
> factors sit in one device. Use it only as an emergency fallback for
> non-critical systems, never for production, administrative or otherwise
> sensitive accounts.
>
> The same holds for the command line and `tools/ssh_gateway.py`: the
> computer on the USB cable drives a session that the badge logged in with
> its own key or password, so that computer gets a shell on the server
> without ever holding the key. Run the gateway only on a computer you trust
> as much as the server account itself.

## Use

- Profile list: **Y** connects, **3** opens Edit, Delete and Forget host key.
  A profile shows `user@host`, and `:port` when the port is not 22.
- "+ New profile" asks for name, host, port and user, then "Login with":
  Password or one of the badge keys. An empty name takes the host; an empty
  host, port or user shows the error and asks again. Long **N** in a prompt
  discards the profile.
- A password profile asks for the password at each connect. It is never
  stored.
- A key profile stores the key by its source and public key. When the badge
  no longer has that key, connecting shows "Key no longer on the badge". At
  login the firmware asks on its own screen ("<plugin> wants to log in over
  SSH as <user> with <key>?", Y) and then for the PIN the key needs: the
  OpenPGP user PIN for the GPG AUT key, the badge PIN for a FIDO2 credential
  that requires user verification. The plugin never sees the PIN. N, a
  cancelled PIN, a blocked PIN, 90 s without an answer or a key the server
  refuses each end the login with their own message. After such an end the
  badge refuses the next key login of the plugin for 10 s ("Wait a few
  seconds, then try again"). While another prompt is open or a USB key
  request waits, the plugin asks again for 5 s and then ends the login with
  "Badge busy or SSH not in front".
- "Badge keys" lists the keys usable for a login. **Y** on a key shows its
  `authorized_keys` line as QR code and text.
- First connect to a host shows the host key fingerprint (`SHA256:...`, as
  `ssh-keygen -l` prints it). Trusting it stores it per `host:port`. A changed
  key stops the login; use Forget host key only when you know why it changed.
- Locking the badge, also by the automatic lock after 5 minutes without a key
  press, ends a running session. Traffic over the gateway does not count as a
  key press. Keep USB unlocked does not change this: it keeps only the USB
  applets unlocked, the badge itself still locks, and the lock also ends the
  serial console login the gateway uses.

## Key login setup

The server needs the key's line in `~/.ssh/authorized_keys`. Get it from the
badge (Badge keys, or `PLUGIN CMD ssh keys`) or on the computer:

- FIDO2: create a resident credential whose application starts with `ssh:`,
  with the badge connected over USB:

  ```sh
  ssh-keygen -t ed25519-sk -O resident -O application=ssh:mylogin -f ~/.ssh/id_badge_sk
  ```

  Add `-O verify-required` to have the badge ask for its PIN at each login.
  `-t ecdsa-sk` works too. The line is in `~/.ssh/id_badge_sk.pub`.
- GPG: the OpenPGP authentication (AUT) key, when it is Ed25519. With the
  badge's card known to `gpg`:

  ```sh
  gpg --export-ssh-key <key id>
  ```

  A card with an active KDF-DO is not offered (its PIN cannot be typed on the
  keypad).

## Terminal keys

| Key | Short press | Long press |
|---|---|---|
| Y | type a line (T9 or BLE keyboard), sent with Enter | send the last line again |
| N | menu: Disconnect, Line without Enter, Ctrl-D, Ctrl-L, Ctrl-R, Ctrl-Z, More keys (PgUp, PgDn, F1-F12) | system cancel |
| 1 | modifier: Ctrl, Alt, Ctrl+Alt, off | menu |
| 2 / 8 | Up / Down | scroll output |
| 4 / 6 | Left / Right | Home / End |
| 5 | Enter | |
| 3 | Tab | Shift-Tab |
| 7 | Esc | |
| 9 | Ctrl-C | Ctrl-Z |
| 0 | Space | Backspace |

With a modifier set, **Y** asks for one character and sends it with the
modifier. "Line without Enter" sends the typed text alone, for example a
partial word before Tab completes it.

The screen redraws once output has been quiet for 300 ms, and at least every
2 s while output keeps coming.

## Command line

`PLUGIN CMD ssh <command>` on the serial console (after `AUTH`). Reply lines
start with `SSH`; a failure is `SSH ERR <reason>` and the status line
`ERR handler ...`.

| Command | Reply |
|---|---|
| `profiles` | `SSH <slot> <user@host[:port]> password\|gpg\|fido2 <name>` per profile, `SSH END <count>` |
| `keys` | `SSH KEY <index> gpg\|fido2 <authorized_keys line>` per key, `SSH END <count>` |
| `open <slot\|name> [<cols> <rows>]` | `SSH OK`: the login starts on the badge (password prompt, or the key confirmation); the session gets `TERM=xterm` and the size (default 80x24) |
| `status` | `SSH STATE idle\|password\|connecting\|hostkey\|signing\|login\|open\|closed`, with a session also `SSH PROFILE <slot> <name>`, `SSH TERM <term> <cols>x<rows>`, `SSH BUFFER <bytes> LOST <bytes>`, `SSH REASON <text>` when closed |
| `send <escaped>` | `SSH OK <bytes>`: the bytes go to the shell as they are, no Enter added |
| `key <name>` | `SSH OK <bytes>`: `enter`, `tab`, `shift-tab`, `esc`, `backspace`, `space`, `del`, `home`, `end`, `up`, `down`, `left`, `right`, `pgup`, `pgdn`, `f1`-`f12`, `ctrl-<char>`, `alt-<char>` |
| `out [max]` | `SSH LOST <bytes>` when output was dropped, `SSH OUT <escaped>` lines, then `SSH MORE <bytes left>` or `SSH END`; `SSH CLOSED <reason>` once the session ended and everything was read |
| `close` | `SSH OK`: ends the session |

Escapes in `send` and `out`: `\r`, `\n`, `\t`, `\\`, `\xNN`; `out` escapes
every byte outside printable ASCII. The console trims spaces at the ends of a
line, so send them as `\x20`. A console line holds 256 bytes.

- No command waits for the network. `open` starts the connect, the plugin
  reads and writes the socket on its tick, `send` and `key` queue bytes, `out`
  takes them from a 16 KiB buffer (the oldest bytes go first when it is full,
  counted in `LOST`).
- `open` and `keys` need the SSH app open on the badge: the firmware shows
  the password prompt and the key confirmation only for the foreground app,
  and lists keys only to it. Otherwise they answer `Open SSH on the badge
  first`, or `Badge busy or SSH not in front` where the key list is refused
  (it is also busy while a key serves USB). Start the app on the badge, then
  run `open`.
- While a session runs the plugin stays loaded in the background
  (`background`) and drops that residency when the session ends. A session
  opened with `open` keeps running when its terminal canvas closes (long N)
  or the user leaves the app; Y on a profile or starting the app shows it
  again. A session opened on the badge ends when its terminal closes; while it
  runs it also takes `send`, `key` and `out`, with `TERM=dumb` and the canvas
  size.
- A plugin that is not loaded starts headless for one command (after its
  WiFi prerequisite) and unloads after it, unless a session keeps it resident.

## Gateway

`tools/ssh_gateway.py` turns the local terminal into the session's keyboard
and screen (Python 3, `pyserial`):

```sh
BADGE_PIN=... python3 tools/ssh_gateway.py --list
BADGE_PIN=... python3 tools/ssh_gateway.py lab
```

It logs in with `AUTH` when `BADGE_PIN` is set, opens the profile with the
terminal's size, shows the login steps the badge asks for, then switches the
terminal to raw mode: keystrokes go out with `send`, output comes in with
`out`, polled every 20 ms while data flows and backing off to 500 ms when
idle. `~.` at the start of a line closes the session and exits, `~~` sends
one `~`. When a session is already open it attaches to it. The badge keeps
showing the session on its canvas.

A command the badge refuses with `ERR start 10` (the plugin is busy, for
example during the key exchange or heavy output) goes out again with a
growing pause for up to 15 s; it never reached the plugin, so no output is
lost or repeated. When the badge locks or the session is gone, the gateway
restores the terminal, prints `badge locked or shell session ended; SSH
session closed` and exits with 1.

## Limits

- Server host key must be Ed25519; key exchange is `curve25519-sha256`.
- Badge keys: `ssh-ed25519` (GPG AUT), `sk-ssh-ed25519@openssh.com` and
  `sk-ecdsa-sha2-nistp256@openssh.com` (FIDO2).
- A password profile against a server that offers no password login ends
  with "Server offers no password login", a key profile against a server
  without public key login with "Server offers no key login".
- On the canvas the PTY is `TERM=dumb`: escape sequences are removed,
  full-screen programs (vim, htop, less) do not work. Over the gateway the
  PTY is `xterm` and the computer's terminal renders it; its size stays the
  one `open` gave.
- 200 lines of scrollback.

## Protocol library

`third_party/sunset` is sunset 0.6.0 (0BSD) with these changes:

- `third_party/sunset-reemit.patch`: `Runner::progress()` emits a request
  that was not answered yet again instead of failing, so the plugin can
  answer the host key prompt and the key signature on a later tick.
- `third_party/sunset-sk-agent.patch`: the security key types of OpenSSH
  PROTOCOL.u2f, `sk-ssh-ed25519@openssh.com` and
  `sk-ecdsa-sha2-nistp256@openssh.com`: `PubKey` and `Signature` variants,
  agent sign keys `SignKey::AgentSkEd25519` / `AgentSkECDSA256` made by
  `SignKey::from_agent_pubkey`, and `OwnedSig` variants made from a decoded
  signature blob. sunset only sends these keys and signatures; it does not
  verify them.
- `third_party/sunset-window.patch`: the channel receive window is 16384
  bytes instead of 1000, so more than one packet is in flight per tick.

## Host test

`examples/native_connect.rs` runs the session code against a real sshd:

```sh
SSH_TEST_USER=me SSH_TEST_PASS=... cargo run -p ssh --example native_connect
```

With `SSH_TEST_KEY=<64 hex digits>` it logs in with that Ed25519 seed through
the same external signing path the badge keys use
(`SSH_TEST_KEY_ALGO=sk-ed25519` for a software stand-in of a FIDO2 key) and
prints the key's `authorized_keys` line first. `SSH_TEST_CMD` replaces the
shell line; the last line reports the bytes received and the time the session
code spent on them.
