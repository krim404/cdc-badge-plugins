# Matrix plugin

A minimal [Matrix](https://matrix.org) chat client for the CDC Badge: send and
receive plain-text messages, including in end-to-end-encrypted rooms.

## What it does

- Room list with a `[3]` context menu: **Join room** (room id, alias, or
  `@user:server` for a new encrypted direct chat), **New room**, **Leave room**,
  **System**; for a pending invitation **Accept invite** / **Reject invite**.
  In an open chat `[3]` offers **Invite**.
- Open a room to read its last 30 messages on a scrolling canvas.
- Reply: press **Y** in the chat view to open T9, then **Y** again to send.
- Senders on your own homeserver show by their localpart (`alice`), senders on
  any other server by their full id (`@alice:other.org`). The dialog for a
  pending invitation names the inviter's full id next to the room name. Line
  breaks and other control characters in names and messages show as spaces.
- E2EE: decrypts incoming encrypted messages and sends encrypted messages in
  encrypted rooms (see below). Devices are not verified, so the homeserver has
  to be trusted (see **What E2EE does not protect against**).

Text messages (`m.text`) only. No media, edits, or message deletion.

## Setup

1. Open the plugin, press `[3]` and choose **System**.
2. Fill in the fields (press **Y** on a row to edit):
   - **User** - your Matrix user (localpart or full `@user:server`).
   - **Password** - stored in the secure element (rmem) until the next
     successful login, then erased; the session continues with the access
     token. A new login asks for the password again.
   - **Server URL** - your homeserver, e.g. `https://matrix.org`.
   - **E2EE key** - your Matrix **recovery key** (security key). See below.
3. Choose **Login & save**.

The editors for **Password** and **E2EE key** open empty: a stored value is
never shown, only replaced.

The room list refreshes every 6 seconds; `[3] -> Sync now` syncs at once and asks
the key backup again for messages that are still encrypted. Rooms are joined by id or
alias via `[3] -> Join room`; `[3] -> New room` creates an encrypted room.

## E2EE key (recovery key)

The recovery key is the Matrix **security key** from your account's key backup
(in Element: *Settings -> Security & Privacy -> Secure Backup*). It looks like
`EsT? ???? ???? ???? ...` (base58, grouped in fours).

It is long and awkward to type on the T9 keypad. **Enter it via serial paste:**
open the **System -> E2EE key** field so the T9 input is active, then send

```
PASTE <your recovery key>
```

over the badge's USB serial console. The pasted text lands in the open T9 field;
press **Y** to confirm. The key is stored in the secure element (rmem slot
`mtx_reckey`).

### How E2EE works here

- **Receiving:** for an encrypted message whose room key the plugin does not
  hold, it fetches that one key from the server-side key backup
  (`m.megolm_backup.v1.curve25519-aes-sha2`,
  `GET /room_keys/keys/{roomId}/{sessionId}`), decrypts it with the recovery
  key, and decrypts the message. At most 4 keys are fetched per sync; the rest
  follow on the next syncs, the open room first. Each message asks the backup
  once (again after `[3] -> Sync now` or a new recovery key). Requires that key backup is
  enabled on your account and that the sending devices have uploaded their keys
  to it. Messages whose keys are not (yet) in the backup show as `(encrypted)`.
- **Sending:** the plugin uploads its device keys, creates a Megolm session per
  room, distributes the room key to member devices over Olm to-device messages,
  and sends `m.room.encrypted` events. The session of a room is replaced (and
  its new key distributed) after the number of messages or the time the room's
  `m.room.encryption` state names (`rotation_period_msgs`,
  `rotation_period_ms`; 100 messages and one week when absent), when a member
  leaves, and on every start of the plugin.
- **Key backup trust:** the backup is read and written only when its
  `auth_data.public_key` is the public half of the key the recovery key
  unlocks. A backup entry without `sender_key` is dropped; the others are bound
  to their room and `sender_key`. Anyone who knows the backup public key can
  write entries, so a room key that arrives over Olm always replaces a backup
  key of the same session.
- **One-time and fallback keys:** other devices open an Olm session to the
  badge with one of its published one-time keys. When the homeserver holds
  fewer than 20 of them, the next plugin start uploads up to 30 new ones. The
  account keeps at most 60 private one-time keys, published or not; a key a
  device claims but never uses stays held, so once 60 are held no new ones are
  generated. When the homeserver reports fallback keys and has no unused one of
  the badge, the plugin uploads a new fallback key (MSC2732); the account keeps
  the current and the previous one. A device that finds no one-time key on the
  homeserver gets the fallback key instead, so the badge stays reachable for
  new Olm sessions however many keys are claimed. Keys stay unpublished until
  an upload succeeds, and a failed upload resends them.
- **Encrypted rooms stay encrypted:** a joined room counts as encrypted once a
  sync shows its `m.room.encryption` state or an encrypted event, or once the
  plugin creates it (new room, direct chat). An invitation alone never marks a
  room. The plugin keeps these room ids in NVS and never sends plaintext into
  them; without an armed recovery key it refuses to send there at all. A room
  the plugin has never seen as encrypted counts as unencrypted, so on first use
  the room state comes from the homeserver. The stored set holds at most 40 KiB
  of room ids (several hundred rooms). When it is full, the oldest rooms the
  account has left make space; a room the account is still in is never
  dropped, and one that does not fit stays known until the plugin is closed.

### What E2EE does not protect against

End-to-end encryption here protects messages against anyone who reads the
network traffic and against a later leak of the homeserver's database. It does
not protect against the homeserver itself, or anyone who controls its answers:

- **Devices are not verified.** Room keys go to every device the homeserver
  lists for the room members. Device and one-time-key signatures are not
  checked, there is no cross-signing, and the plugin keeps no record of known
  devices. The homeserver can add a device of its own and read what the badge
  sends.
- **Senders are not checked against devices.** A message shows under the
  `sender` the homeserver reports. The plugin binds each room key to the room
  and the Curve25519 key of the device that sent it, but does not check that
  this device belongs to the named user, and does not compare the `sender`,
  `recipient` and key fields inside Olm messages. An unencrypted message in an
  encrypted room shows like any other message.
- **Replays are not detected.** The same encrypted message delivered again
  shows again as a new message.

**System -> E2EE limits** on the badge shows this in short form.

## Storage

- Secure element (rmem): `mtx_token`, `mtx_pass`, `mtx_reckey`, `mtx_pickle`
  (the Olm account and the Megolm/Olm session snapshot are sealed with a key
  derived from `mtx_pickle` and kept in NVS).
- NVS (`plg_matrix`): server URL, user, device id, ids of rooms known to be
  encrypted (`enc_rooms`, at most 40 KiB), the sealed account (`acct`) and
  inbound-key snapshot (`mg_state`, at most 48 KiB). Each value is written in a
  single NVS write. With two copies of `mg_state` during a rewrite, the
  namespace quota of 160 KiB holds these values with `acct` at up to 16 KiB,
  which 60 one-time keys and two fallback keys never exceed. The sync token
  stays in RAM; every start begins with a full sync.
- When the account or the session snapshot cannot be saved, the plugin shows
  "E2EE storage unavailable" and retries on the next save. New one-time keys
  are uploaded only after the account holding them is saved.
- Closing the plugin drops the session, including the access token, from RAM.
- Storage written by an earlier version of the plugin is not read; run
  **Reset module** once and log in again.

**Reset module** in the System menu wipes all of the above.

## Building

The badge plugins are built with `tools/build_all.sh`. This plugin links
[vodozemac](https://github.com/matrix-org/vodozemac) and is therefore a `std`
crate, unlike the other (`no_std`) plugins; the build script builds it in its own
`cargo` invocation so feature unification does not leak `std` into the others.

```
tools/build_all.sh        # produces dist/matrix.wasm + dist/matrix.meta.json
cargo test -p matrix      # host-side unit tests (parsing, crypto round-trips)
```

## Limitations

- Recovery-key receive relies on the server-side key backup; live messages whose
  keys are not yet backed up stay encrypted until `[3] -> Sync now` asks the
  backup again.
- No cross-signing or device verification.
- Received room keys are persisted (sealed) in NVS, so a key is fetched from the
  backup only once. Olm sessions
  are persisted with them (written before every key distribution); outbound
  Megolm sessions stay in RAM, so after a start the first message to a room
  creates and distributes a new room key.
- Held room keys are bounded. A key delivered over Olm is accepted only for a
  room the account has joined or is invited into. At most 4 keys per room and sender device and 32 keys in total
  are held; a new key replaces the oldest, while a key from the backup only
  takes a free place. Leaving a room drops its keys. When the sealed snapshot
  would exceed 48 KiB, the largest sessions (Olm or Megolm) are dropped. Older
  messages whose key was dropped show as `(encrypted)`.
- Server responses are read up to a cap: `/sync`, room members, message
  history and `/keys/query`/`/keys/claim` up to 256 KiB, every other call up to
  8 KiB. `/sync` asks for the last 10 timeline events per room; a response
  above 256 KiB is requested again with 3, then 1 event per room, and the
  events left out are skipped. Only a `/sync` above 256 KiB with 1 event per
  room (many rooms on the first sync after start) leaves the room list at its
  last state. Any other longer response is cut and not processed. Fields the
  plugin does not use are skipped while parsing, and a malformed event is
  dropped on its own.
