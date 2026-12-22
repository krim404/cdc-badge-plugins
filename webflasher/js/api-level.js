// Plugin host API levels, read and compared with the firmware's rules
// (PluginManifest parse_api_level, CapabilityChecker hostApiLevelSupported).

// "MAJOR.MINOR" or "MAJOR.MINOR.PATCH", each part 1-5 ASCII digits.
const API_LEVEL_RE = /^(\d{1,5})\.(\d{1,5})(?:\.(\d{1,5}))?$/;
const API_LEVEL_PART_MAX = 0xFFFF;

/**
 * True if a firmware with plugin API level `provided` runs a plugin whose
 * host_api_level_min is `required`. Both are "MAJOR.MINOR[.PATCH]" with a
 * missing PATCH of 0; the MAJOR parts must be equal and the plugin's
 * (MINOR, PATCH) must not be above the firmware's. An unreadable level is
 * never supported.
 */
export function apiLevelSupported(required, provided) {
  const parse = (text) => {
    const m = typeof text === "string" ? API_LEVEL_RE.exec(text) : null;
    const parts = m ? [m[1], m[2], m[3] ?? "0"].map(Number) : null;
    return parts && parts.every((p) => p <= API_LEVEL_PART_MAX) ? parts : null;
  };
  const req = parse(required);
  const fw = parse(provided);
  if (!req || !fw || req[0] !== fw[0]) return false;
  return req[1] < fw[1] || (req[1] === fw[1] && req[2] <= fw[2]);
}
