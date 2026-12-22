// Node test of the web installer's API level check (webflasher/js/api-level.js)
// against the firmware's rules. Run: node --test tools/tests/webflasher_api_level.test.mjs

import { test } from "node:test";
import assert from "node:assert/strict";
import { apiLevelSupported } from "../../webflasher/js/api-level.js";

test("same major, plugin level at or below the firmware's", () => {
  assert.equal(apiLevelSupported("0.9", "0.9"), true);
  assert.equal(apiLevelSupported("0.9", "0.9.3"), true);
  assert.equal(apiLevelSupported("0.9.0", "0.9"), true);
  assert.equal(apiLevelSupported("0.9.3", "0.9.3"), true);
  assert.equal(apiLevelSupported("0.8", "0.9"), true);
  assert.equal(apiLevelSupported("0.8.7", "0.9.0"), true);
});

test("plugin level above the firmware's", () => {
  assert.equal(apiLevelSupported("0.9.3", "0.9"), false);
  assert.equal(apiLevelSupported("0.9.1", "0.9.0"), false);
  assert.equal(apiLevelSupported("0.10", "0.9.3"), false);
});

test("different major", () => {
  assert.equal(apiLevelSupported("1.0", "0.9"), false);
  assert.equal(apiLevelSupported("0.9", "1.0"), false);
});

test("unreadable levels", () => {
  for (const bad of ["", "0", "9", "0.", ".9", "0.9.", "0.9.3.1", "a.b", "0.9a", " 0.9",
                     "0.9 ", "-0.9", "0.123456", "0.65536", "0x1.0", "０.9", null, undefined, 9]) {
    assert.equal(apiLevelSupported(bad, "0.9.3"), false, `required ${JSON.stringify(bad)}`);
    assert.equal(apiLevelSupported("0.9", bad), false, `provided ${JSON.stringify(bad)}`);
  }
});

test("parts compare numerically, not as strings or floats", () => {
  const cases = [
    ["0.10", "0.9.3", false],
    ["0.9.3", "0.10.0", true],
    ["0.9.4", "0.9.3", false],
    ["0.9.3", "0.9.3", true],
    ["0.9", "0.9.3", true],
    ["0.8.7", "0.9.3", true],
    ["0.9.10", "0.9.9", false],
    ["0.9.9", "0.9.10", true],
    ["0.100.0", "0.99.0", false],
    ["1.0", "0.9.3", false],
    ["0.9.", "0.9.3", false],
    ["0.9.x", "0.9.3", false],
    ["", "0.9.3", false],
    ["0.9.3.1", "0.9.3", false],
  ];
  for (const [plugin, firmware, want] of cases) {
    assert.equal(apiLevelSupported(plugin, firmware), want, `${plugin} on ${firmware}`);
  }
});

test("part bounds", () => {
  assert.equal(apiLevelSupported("0.65535", "0.65535"), true);
  assert.equal(apiLevelSupported("00000.00009", "0.9"), true);
});
