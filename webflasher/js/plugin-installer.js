import { SerialLink } from "./webserial.js";
import { uploadPlugin, authenticate, readVersion } from "./chunk-protocol.js";
import { apiLevelSupported } from "./api-level.js";

const link = new SerialLink();
// { firmware, apiLevel } of the connected badge (readVersion); null while none is connected.
let badge = null;
// { plugin, row } of every rendered catalog entry.
let catalogRows = [];
const logEl = document.getElementById("log");
const connectBtn = document.getElementById("connectBtn");
const connStatusEl = document.getElementById("connStatus");
const catalogEl = document.getElementById("catalog");
const pinInputEl = document.getElementById("pinInput");

const UINT8_MAX = 0xFF;

// Boolean capabilities the firmware's manifest reader knows, with their meaning
// (docs/capabilities.md). Only `true` grants one.
const BOOL_CAPABILITIES = {
  wifi: "Use Wi-Fi",
  ble: "Use Bluetooth LE",
  http: "Make HTTP requests",
  socket: "Open network connections (TCP sockets)",
  net_listen: "Accept incoming network connections",
  ui_exclusive: "Take exclusive control of the screen",
  display_lowlevel: "Draw directly on the display",
  sao: "Use the SAO port (GPIO 15, 16 and the SAO EEPROM)",
  grove: "Use the Grove port (GPIO 2, 3)",
  pixel_strip: "Drive an LED pixel strip",
  uart: "Use a serial port (UART) on its pins",
  spi: "Use an SPI bus on its pins",
  background: "Keep running in the background",
  autoload: "Start automatically when the badge boots",
  usb_cdc: "Use the USB serial port",
  prevent_sleep: "Keep the badge from sleeping while loaded",
  vfat: "Store files on the badge",
  vcard: "Read and write vCards",
  alarm: "Set alarms",
  key_access: "Security risk: ask to use the badge keys (SSH login) and to add, change and delete its own 2FA entries; every request needs your Y and PIN on the badge",
};

const isUint8 = (v) => Number.isInteger(v) && v >= 0 && v <= UINT8_MAX;
const isString = (v) => typeof v === "string";
const isObject = (v) => typeof v === "object" && v !== null && !Array.isArray(v);

// List capabilities the firmware's manifest reader knows: meaning and the
// element type it accepts.
const LIST_CAPABILITIES = {
  rmem: ["Secure memory slots", isString],
  ecc: ["Secure element keys", isString],
  ble_service_uuids: ["Bluetooth LE services", isString],
  message_types: ["Badge-to-badge message types", isString],
  provides: ["Features offered to other plugins", isString],
  gpio_pins: ["GPIO pins", isUint8],
  pwm_pins: ["PWM pins", isUint8],
  adc_pins: ["Analog input pins", isUint8],
  i2c_bus: ["I2C buses", isUint8],
};

function rawEntry(name, value) {
  return `Unrecognized entry ${name}: ${JSON.stringify(value)}`;
}

// Returns one line per permission and start condition the manifest requests,
// read with the firmware's rules. An entry the firmware does not read as a
// valid capability or prerequisite is returned raw.
function describePermissions(manifest) {
  const lines = [];
  const caps = manifest.capabilities ?? {};
  if (!isObject(caps)) {
    lines.push(rawEntry("capabilities", caps));
  } else {
    for (const [name, value] of Object.entries(caps)) {
      const list = LIST_CAPABILITIES[name];
      if (name in BOOL_CAPABILITIES && typeof value === "boolean") {
        if (value) lines.push(BOOL_CAPABILITIES[name]);
      } else if (list && Array.isArray(value) && value.every(list[1])) {
        if (value.length) lines.push(`${list[0]}: ${value.join(", ")}`);
      } else if (name === "nvs_namespace" && isString(value)) {
        if (value) lines.push(`Settings storage namespace: ${value}`);
      } else {
        lines.push(rawEntry(name, value));
      }
    }
  }

  const prereqs = manifest.prerequisites ?? {};
  if (!isObject(prereqs)) {
    lines.push(rawEntry("prerequisites", prereqs));
  } else {
    for (const [name, spec] of Object.entries(prereqs)) {
      lines.push(isObject(spec)
        ? `Starts only if ${name} ${JSON.stringify(spec)}`
        : rawEntry(name, spec));
    }
  }
  return lines;
}

// Parses the meta bytes that will be uploaded; throws if the firmware would
// not read them as a manifest object.
function parseMeta(bytes) {
  const manifest = JSON.parse(new TextDecoder().decode(bytes));
  if (!isObject(manifest)) throw new Error("meta is not a JSON object");
  return manifest;
}

function log(msg) {
  const ts = new Date().toLocaleTimeString();
  logEl.textContent += `[${ts}] ${msg}\n`;
  logEl.scrollTop = logEl.scrollHeight;
}

function setConnStatus(text, cls) {
  connStatusEl.textContent = text;
  connStatusEl.className = `status ${cls}`;
  connStatusEl.style.display = "block";
}

// Shows `text` in the row's note with status class `cls`; hides the note if `text` is null.
function setRowNote(row, text, cls) {
  const note = row.querySelector(".plugin-note");
  note.textContent = text ?? "";
  note.className = `plugin-note status ${cls}`;
  note.style.display = text ? "block" : "none";
}

// Why the connected badge cannot run `plugin`; null if it can or no badge is connected.
function compatProblem(plugin) {
  if (!badge) return null;
  if (!badge.apiLevel) {
    return "This badge does not report its plugin API level; update its firmware.";
  }
  if (apiLevelSupported(plugin.host_api_level_min, badge.apiLevel)) return null;
  return `Needs badge firmware with plugin API ${plugin.host_api_level_min}; this badge has ${badge.apiLevel}.`;
}

// Marks every catalog entry the connected badge cannot run and disables its install.
function applyCompatibility() {
  for (const { plugin, row } of catalogRows) {
    const problem = compatProblem(plugin);
    row.querySelector("button.install").disabled = problem !== null;
    if (problem) row.querySelector(".plugin-perms").style.display = "none";
    setRowNote(row, problem, "warn");
  }
}

function hex(buffer) {
  return Array.from(new Uint8Array(buffer), (b) => b.toString(16).padStart(2, "0")).join("");
}

// Downloads the plugin's `kind` file (wasm, meta or lang) and checks it against
// the byte size and SHA-256 the catalog lists for it.
async function fetchVerified(plugin, kind) {
  const url = plugin[`${kind}_url`];
  log(`Fetching ${url}`);
  const res = await fetch(url, { cache: "no-store" });
  if (!res.ok) throw new Error(`${kind} HTTP ${res.status}`);
  const bytes = new Uint8Array(await res.arrayBuffer());
  const size = plugin[`${kind}_size`];
  if (bytes.length !== size) {
    throw new Error(`${kind} has ${bytes.length} bytes, the catalog lists ${size}`);
  }
  if (hex(await crypto.subtle.digest("SHA-256", bytes)) !== plugin[`${kind}_sha256`]) {
    throw new Error(`${kind} does not match the catalog's SHA-256`);
  }
  return bytes;
}

async function loadCatalog() {
  try {
    const res = await fetch("./catalog.json", { cache: "no-store" });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return await res.json();
  } catch (e) {
    log(`Failed to load catalog: ${e.message}`);
    return { plugins: [] };
  }
}

function renderCatalog(catalog) {
  while (catalogEl.firstChild) catalogEl.removeChild(catalogEl.firstChild);
  catalogRows = [];

  if (!catalog.plugins || catalog.plugins.length === 0) {
    const note = document.createElement("p");
    note.style.color = "var(--text-muted)";
    note.textContent = "No plugins published yet.";
    catalogEl.appendChild(note);
    return;
  }

  for (const p of catalog.plugins) {
    const row = document.createElement("div");
    row.className = "plugin";

    const info = document.createElement("div");
    info.className = "plugin-info";

    const name = document.createElement("div");
    name.className = "plugin-name";
    name.textContent = p.name;

    const desc = document.createElement("div");
    desc.className = "plugin-desc";
    desc.textContent = p.description || "";

    const meta = document.createElement("div");
    meta.className = "plugin-meta";
    const sizeKb = Math.ceil(p.wasm_size / 1024);
    meta.textContent = `v${p.version} - ${sizeKb} KB - by ${p.author || "unknown"}`;

    const progress = document.createElement("div");
    progress.className = "progress";
    progress.style.display = "none";
    const bar = document.createElement("div");
    bar.className = "progress-bar";
    progress.appendChild(bar);

    const perms = document.createElement("div");
    perms.className = "plugin-perms";
    perms.style.display = "none";

    const note = document.createElement("div");
    note.className = "plugin-note";
    note.setAttribute("role", "status");
    note.style.display = "none";

    info.appendChild(name);
    info.appendChild(desc);
    info.appendChild(meta);
    info.appendChild(note);
    info.appendChild(perms);
    info.appendChild(progress);

    const installBtn = document.createElement("button");
    installBtn.className = "install";
    installBtn.dataset.id = p.id;
    installBtn.textContent = "Install";
    installBtn.addEventListener("click", () => reviewPlugin(p, row));

    row.appendChild(info);
    row.appendChild(installBtn);
    catalogEl.appendChild(row);
    catalogRows.push({ plugin: p, row });
  }
  applyCompatibility();
}

// Downloads and verifies the plugin's files, lists the permissions requested by
// the meta that will be uploaded and offers to confirm the install.
async function reviewPlugin(plugin, rowEl) {
  const installBtn = rowEl.querySelector("button.install");
  const permsEl = rowEl.querySelector(".plugin-perms");
  installBtn.disabled = true;
  permsEl.style.display = "none";

  try {
    const wasm = await fetchVerified(plugin, "wasm");
    const meta = await fetchVerified(plugin, "meta");
    const lang = plugin.lang_url ? await fetchVerified(plugin, "lang") : null;
    const lines = describePermissions(parseMeta(meta));

    const title = document.createElement("div");
    title.textContent = lines.length ? "Requested permissions:" : "Requests no permissions.";
    const list = document.createElement("ul");
    for (const line of lines) {
      const item = document.createElement("li");
      item.textContent = line;
      list.appendChild(item);
    }
    const confirmBtn = document.createElement("button");
    confirmBtn.textContent = "Confirm install";
    confirmBtn.addEventListener("click", () => installPlugin(plugin, rowEl, { wasm, meta, lang }));

    permsEl.replaceChildren(title, list, confirmBtn);
    permsEl.style.display = "block";
  } catch (e) {
    log(`Install check failed: ${e.message}`);
  } finally {
    installBtn.disabled = compatProblem(plugin) !== null;
  }
}

async function installPlugin(plugin, rowEl, { wasm, meta, lang }) {
  if (!badge) {
    setConnStatus("Connect to your badge first.", "err");
    return;
  }
  if (compatProblem(plugin)) return;
  const installBtn = rowEl.querySelector("button.install");
  installBtn.disabled = true;
  installBtn.textContent = "Installing...";
  rowEl.querySelector(".plugin-perms").style.display = "none";
  setRowNote(rowEl, null, "err");
  const progress = rowEl.querySelector(".progress");
  const bar = rowEl.querySelector(".progress-bar");
  progress.style.display = "block";

  try {
    const pin = (pinInputEl.value || "").trim();
    log("Authenticating...");
    await authenticate(link, pin);

    const sizeStr = lang
      ? `${wasm.length} B wasm, ${meta.length} B meta, ${lang.length} B lang`
      : `${wasm.length} B wasm, ${meta.length} B meta`;
    log(`Uploading ${plugin.id} (${sizeStr})`);

    await uploadPlugin(link, plugin.id, wasm, meta, (kind, frac) => {
      const pct = Math.round(frac * 100);
      bar.style.width = `${pct}%`;
      bar.title = `${kind}: ${pct} %`;
    }, lang);

    log(`Installed ${plugin.id}`);
    installBtn.textContent = "Installed";
  } catch (e) {
    const msg = `Install of ${plugin.name} failed: ${e.message}`;
    log(msg);
    setRowNote(rowEl, msg, "err");
    setConnStatus(msg, "err");
    installBtn.disabled = false;
    installBtn.textContent = "Install";
  } finally {
    setTimeout(() => { progress.style.display = "none"; bar.style.width = "0%"; }, 1200);
  }
}

connectBtn.addEventListener("click", async () => {
  try {
    if (link.isConnected()) {
      try { await link.writeLine("LOGOUT"); } catch {}
      await link.disconnect();
      badge = null;
      applyCompatibility();
      connectBtn.textContent = "Connect via Serial";
      setConnStatus("Disconnected", "info");
      return;
    }
    await link.connect();
    connectBtn.textContent = "Disconnect";
    log("Serial connected");
    badge = await readVersion(link);
    applyCompatibility();
    if (badge.apiLevel) {
      log(`Badge firmware ${badge.firmware}, plugin API ${badge.apiLevel}`);
      setConnStatus(`Connected to badge (firmware ${badge.firmware}, plugin API ${badge.apiLevel})`, "ok");
    } else {
      log("Badge did not report its plugin API level");
      setConnStatus("Connected, but the badge does not report its plugin API level; update its firmware.", "err");
    }
  } catch (e) {
    setConnStatus(`Connect failed: ${e.message}`, "err");
    log(`Connect failed: ${e.message}`);
  }
});

document.addEventListener("DOMContentLoaded", async () => {
  const catalog = await loadCatalog();
  renderCatalog(catalog);
  log(`Loaded catalog (${catalog.plugins?.length || 0} plugins, release ${catalog.release_version || "?"})`);
});
