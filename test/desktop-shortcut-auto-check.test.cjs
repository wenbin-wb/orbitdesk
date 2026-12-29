const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

function loadDesktopModule() {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const storage = new Map();
  const context = {
    window: {
      OrbitIcons: { get: () => "" },
      OrbitApi: {},
      innerWidth: 1440,
      innerHeight: 900,
      localStorage: {
        getItem: (key) => storage.get(key) ?? null,
        setItem: (key, value) => storage.set(key, String(value)),
        removeItem: (key) => storage.delete(key)
      },
      addEventListener() {},
      removeEventListener() {},
      setInterval,
      clearInterval,
      setTimeout,
      clearTimeout,
      requestAnimationFrame: (callback) => setTimeout(callback, 0),
      confirm: () => true
    },
    document: {
      documentElement: { lang: "zh-CN" },
      getElementById: () => null,
      createElement: () => ({
        style: {},
        dataset: {},
        classList: { add() {}, remove() {}, toggle() {} },
        addEventListener() {},
        removeEventListener() {},
        querySelector: () => null,
        querySelectorAll: () => [],
        appendChild() {},
        remove() {}
      }),
      addEventListener() {},
      removeEventListener() {}
    },
    console,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    TextEncoder,
    Intl
  };
  context.window.window = context.window;
  context.window.document = context.document;
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "desktop.js" });
  return context.window.OrbitDesktop;
}

test("shortcut auto-check interval normalization accepts supported values only", () => {
  const { __test: helpers } = loadDesktopModule();
  assert.deepEqual(Array.from(helpers.SHORTCUT_CHECK_INTERVALS), [5, 15, 30, 60, 180]);
  assert.equal(helpers.normalizeShortcutCheckInterval(5), 5);
  assert.equal(helpers.normalizeShortcutCheckInterval("60"), 60);
  assert.equal(helpers.normalizeShortcutCheckInterval(180), 180);
  assert.equal(helpers.normalizeShortcutCheckInterval(7), 30);
  assert.equal(helpers.normalizeShortcutCheckInterval(""), 30);
  assert.equal(helpers.normalizeShortcutCheckInterval(null), 30);
});

test("desktop wires scheduled shortcut validation preferences, timer and settings controls", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  for (const token of [
    "shortcutAutoCheck",
    "shortcutCheckIntervalMinutes",
    "shortcutLastCheckAt",
    "scheduleShortcutAutoCheck",
    "clearShortcutAutoCheckTimer",
    "updateShortcutAutoCheckInfo",
    "SHORTCUT_CHECK_INTERVALS",
    "data-od-pref-shortcut-auto-check",
    "data-od-pref-shortcut-check-interval",
    "data-od-shortcut-auto-check-info",
    "scheduled: true"
  ]) {
    assert.match(desktop, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(desktop, /scheduleShortcutAutoCheck\(\);/);
  assert.match(desktop, /clearShortcutAutoCheckTimer\(\);/);
  assert.match(css, /\.od-shortcut-auto-check\s*\{/);
});
