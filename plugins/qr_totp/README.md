# qr_totp

Adds TOTP accounts to the badge's 2FA store from `otpauth://totp/` QR codes,
read by a GM60 UART barcode scanner (Hangzhou Grow) on the Grove pins.

## Wiring

The scanner talks 3.3 V TTL UART, 9600 8N1, and draws less than 70 mA, so it
runs from the badge's 3.3 V. Either the Grove port J4 or the same signals on
the Raspberry Pi header J3:

| GM60 (MX1.0, 4 pin) | Badge                                  |
|---------------------|----------------------------------------|
| 1 GND               | GND (header pin 34, Grove pin 1)       |
| 2 RXD               | GV0 = GPIO 2 (header pin 32, Grove 4)  |
| 3 TXD               | GV1 = GPIO 3 (header pin 33, Grove 3)  |
| 4 VCC               | 3V3 (header pin 17, Grove 2 with JP1 at 3.3 V) |

The header pins labelled TX/RX (8/10) are the console UART, not the Grove
signals. If the byte counter stays at 0 while the scanner flashes green,
swap RXD and TXD.

The scanner needs no configuration: its factory settings (continuous mode,
9600 baud, CR after each code) work as they are.

## Use

Open the plugin and hold a TOTP QR code in front of the scanner. The view
shows the state, the number of bytes received and the account of the last
scan.

For an `otpauth://totp/` code the plugin calls `key_access::totp_add`. The
firmware then shows issuer and account on its own screen, asks for **Y** and
the badge PIN, and stores the account. The plugin shows "Account added", or
why it was not added: declined, PIN blocked, or "Exists already or failed"
(an account with the same issuer and name is stored already). After an add
that did not go through, the firmware refuses the next one for 10 s.

In continuous mode the scanner reads a code again and again while it stays
in front of it. The plugin ignores the account it handled last until the
scanner has not seen it for 5 s, so take the code away before scanning it
again.

Not imported, with a message instead:

- `otpauth://hotp/` codes: the badge stores TOTP only.
- `otpauth-migration://` codes (Google Authenticator export).
- Codes longer than 640 bytes.
- Any other code: the view shows its length, the first bytes in hex and the
  start as text, the text only when the code does not contain `secret`.

## Scanner quirks handled

- **ECI escape.** A QR code with an ECI segment (often ECI 26, UTF-8) comes
  out of the GM60 with the AIM escape `\000026` in front and every backslash
  doubled. The plugin removes the escape and undoes the doubling.
- **Missing "o".** With such a code the GM60 was seen to send `tpauth://`
  instead of `otpauth://`; the plugin puts the `o` back.
- Bytes before the scheme (for example a byte order mark) are skipped.
- A scan without a terminator ends after 500 ms without data.

## Security

- The plugin needs `key_access`. The firmware warns about it a second time
  when the plugin is started first, and asks for Y and the badge PIN at
  every single add. The plugin can add TOTP accounts only; it never sees a
  stored secret or a generated code.
- The plugin overwrites its receive buffer and its own copies of the URI
  and the secret after each scan. Diagnostics never show the secret:
  rejected URIs show their parameter names only.
- The scanner itself keeps nothing, but anyone who can photograph the QR
  code has the secret, as with any phone import.

## Capabilities

`grove`, `uart`, `key_access`. Needs firmware with host API level 0.9 and
the plugin UART and `host_key_totp_add` (krim404/cdc-badge-os release branch
from 9d1482f).
