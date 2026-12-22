// Plugin upload protocol over the badge's USB-CDC console.
//
//   > VERSION                             (needs no AUTH)
//   < Firmware: <version>
//   < API level: <MAJOR.MINOR[.PATCH]>
//   > AUTH <pin>                          (only if FEATURE_SECURE_SERIAL)
//   < OK: Authenticated
//   > PLUGIN UPLOAD[_META|_LANG] <id> <size> <crc32_hex>
//   < READY
//   > <size raw payload bytes>
//   < OK <size>     or     ERR <reason>
//
// The badge installs a byte interceptor as soon as `start_upload` runs, so
// raw payload bytes are NOT line-parsed and can contain any byte values.
// Command terminators are bare LF (\n); CRLF would be interpreted as a
// payload byte after the interceptor switch.

const CHUNK_SIZE = 4096;   // raw bytes per write; chosen for fast progress refresh
const READY_TIMEOUT_MS = 5000;
const OK_TIMEOUT_MS    = 30000;
const AUTH_TIMEOUT_MS  = 5000;
const VERSION_TIMEOUT_MS = 3000;
// Replies to a refused manifest upload; the rejected one carries the reason.
const MANIFEST_INVALID  = "ERR manifest_invalid";
const MANIFEST_REJECTED = "ERR manifest_rejected";
// The firmware's plugin id rule (PluginId.h). The id goes into a command line,
// so anything else is refused before a byte is sent.
const PLUGIN_ID_RE = /^[a-z][a-z0-9_]{1,31}$/;

function crc32(bytes) {
  let crc = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    crc = crc ^ bytes[i];
    for (let j = 0; j < 8; j++) {
      crc = (crc >>> 1) ^ (0xedb88320 & -(crc & 1));
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function hex8(n) {
  return n.toString(16).padStart(8, "0");
}

// Strip any leading "> " prompt fragments so a response like "> OK 504"
// still matches the `OK` prefix check.
function stripPrompt(line) {
  let s = line;
  while (s.startsWith(">")) s = s.slice(1).replace(/^\s+/, "");
  return s;
}

// Read response lines until one starts with any of the given prefixes,
// ignoring echoes, log lines and prompts.
async function waitFor(link, prefixes, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const remaining = deadline - Date.now();
    let line;
    try {
      line = await link.readLine(Math.max(250, remaining));
    } catch (e) {
      continue;
    }
    if (!line) continue;
    const s = stripPrompt(line.trim());
    for (const pref of prefixes) {
      if (s.startsWith(pref)) return s;
    }
  }
  return null;
}

/**
 * Authenticate the serial session. An empty `pin` sends a bare AUTH, which
 * opens the USB session of a badge without a PIN. Throws on failure.
 */
export async function authenticate(link, pin) {
  link.clearInput();
  await link.writeLine(pin ? `AUTH ${pin}` : "AUTH");
  const resp = await waitFor(link, ["OK", "ERROR", "Usage"], AUTH_TIMEOUT_MS);
  if (!resp) throw new Error("AUTH timed out");
  if (resp.startsWith("Usage")) throw new Error("this badge has a PIN, enter it");
  // A build without secure serial has no AUTH command and needs none.
  if (resp.startsWith("ERROR: Unknown command")) return;
  if (!resp.startsWith("OK")) throw new Error(`AUTH failed: ${resp}`);
}

/**
 * Send `data` (Uint8Array) via `PLUGIN <command> ...` and wait for the OK
 * acknowledgement. `command` is the subcommand suffix, e.g. "UPLOAD_META".
 */
async function uploadFile(link, command, data, onProgress = () => {}) {
  const total = data.length;
  const crc = crc32(data);

  // Only this command's reply counts, not lines left over from earlier output.
  link.clearInput();
  await link.writeLine(`PLUGIN ${command} ${total} ${hex8(crc)}`);

  const ready = await waitFor(link, ["READY", "ERR"], READY_TIMEOUT_MS);
  if (!ready) throw new Error("no READY response");
  if (ready.startsWith("ERR")) throw new Error(`badge refused upload: ${ready}`);

  // Stream payload. The badge consumes from its USB-CDC RX queue every
  // SerialCmd::process() tick (drains up to 4096 bytes), so writing in
  // CHUNK_SIZE blocks keeps progress smooth without backing up the queue.
  let sent = 0;
  while (sent < total) {
    const end = Math.min(sent + CHUNK_SIZE, total);
    await link.write(data.subarray(sent, end));
    sent = end;
    onProgress(sent / total);
  }

  const fin = await waitFor(link, ["OK", "ERR"], OK_TIMEOUT_MS);
  if (fin && fin.startsWith(MANIFEST_INVALID)) {
    throw new Error("the badge rejected the manifest: it is not a valid manifest");
  }
  if (fin && fin.startsWith(MANIFEST_REJECTED)) {
    throw new Error(`the badge rejected the manifest: ${fin.slice(MANIFEST_REJECTED.length).trim()}`);
  }
  if (!fin || !fin.startsWith("OK")) {
    throw new Error(`upload not finalised: ${fin}`);
  }
  return fin;
}

// Value of a "Key: value" reply line.
function lineValue(line) {
  return line.slice(line.indexOf(":") + 1).trim();
}

/**
 * Read the badge's firmware version and plugin API level with VERSION, which
 * needs no AUTH. Returns { firmware, apiLevel }; both are null on a firmware
 * without the VERSION command (before 0.7.3), and every firmware with it
 * prints both lines.
 */
export async function readVersion(link) {
  link.clearInput();
  await link.writeLine("VERSION");
  const fw = await waitFor(link, ["Firmware:", "ERROR"], VERSION_TIMEOUT_MS);
  if (!fw || fw.startsWith("ERROR")) return { firmware: null, apiLevel: null };
  const api = await waitFor(link, ["API level:"], VERSION_TIMEOUT_MS);
  return { firmware: lineValue(fw), apiLevel: api ? lineValue(api) : null };
}

/**
 * Install a plugin: meta, wasm and (optionally) lang in that order.
 * Aborts a stuck server-side session on failure so the next attempt has a
 * clean slate.
 */
export async function uploadPlugin(link, pluginId, wasmBytes, metaBytes, onProgress, langBytes = null) {
  if (typeof pluginId !== "string" || !PLUGIN_ID_RE.test(pluginId)) {
    throw new Error(`invalid plugin id: ${JSON.stringify(pluginId)}`);
  }
  try {
    await uploadFile(link, `UPLOAD_META ${pluginId}`, metaBytes, f => onProgress("meta", f));
    await uploadFile(link, `UPLOAD ${pluginId}`,     wasmBytes, f => onProgress("wasm", f));
    if (langBytes && langBytes.length > 0) {
      await uploadFile(link, `UPLOAD_LANG ${pluginId}`, langBytes, f => onProgress("lang", f));
    }
  } catch (err) {
    try { await link.writeLine("PLUGIN ABORT"); } catch {}
    throw err;
  }
}
