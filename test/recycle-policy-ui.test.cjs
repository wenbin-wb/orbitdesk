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

test("recycle policy helper normalizes values and validates strict saves", () => {
  const { normalizeRecyclePolicy } = loadDesktopModule().__test;
  const normalize = (value, strict = false) =>
    JSON.parse(JSON.stringify(normalizeRecyclePolicy(value, strict)));
  assert.deepEqual(normalize(null), {
    maxItems: 200,
    retentionDays: 30,
    autoTrim: true,
    maxBytes: 1024 * 1024 * 1024
  });
  assert.deepEqual(normalize({
    maxItems: "10",
    retentionDays: "3650",
    autoTrim: false
  }), {
    maxItems: 10,
    retentionDays: 3650,
    autoTrim: false,
    maxBytes: 1024 * 1024 * 1024
  });
  assert.deepEqual(normalize({
    maxItems: 5,
    retentionDays: 0,
    autoTrim: "yes"
  }), {
    maxItems: 200,
    retentionDays: 30,
    autoTrim: true,
    maxBytes: 1024 * 1024 * 1024
  });
  assert.equal(normalize({ maxBytes: 0 }).maxBytes, 0);
  assert.equal(normalize({ maxBytes: 16 * 1024 * 1024 }).maxBytes, 16 * 1024 * 1024);
  assert.throws(() => normalize({ maxItems: 5 }, true));
  assert.throws(() => normalize({ retentionDays: 0 }, true));
  assert.throws(() => normalize({ autoTrim: "yes" }, true));
  assert.throws(() => normalize({ maxBytes: 5 * 1024 * 1024 }, true));
});

test("recycle capacity usage computes warning and over-limit states", () => {
  const { normalizeRecycleUsage } = loadDesktopModule().__test;
  const policy = { maxBytes: 100 * 1024 * 1024 };
  const warning = normalizeRecycleUsage(
    { totalBytes: 84 * 1024 * 1024 },
    [{ size: 1 }],
    policy
  );
  assert.equal(warning.level, "warning");
  assert.equal(warning.percent, 84);
  const over = normalizeRecycleUsage(
    { totalBytes: 101 * 1024 * 1024 },
    [],
    policy
  );
  assert.equal(over.level, "over");
  const disabled = normalizeRecycleUsage(
    { totalBytes: 100 * 1024 * 1024 },
    [],
    { ...policy, maxBytes: 0 }
  );
  assert.equal(disabled.level, "disabled");
  assert.equal(disabled.percent, null);
});

test("recycle bin UI wires policy controls, save and bounded trim", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  for (const token of [
    "data-od-recycle-policy",
    "data-od-recycle-policy-max",
    "data-od-recycle-policy-days",
    "data-od-recycle-policy-max-mb",
    "data-od-recycle-policy-auto",
    "data-od-recycle-policy-save",
    "data-od-recycle-policy-trim",
    "/node/files/trash/policy",
    "/node/files/trash/policy/save",
    "/node/files/trash/trim"
  ]) {
    assert.match(desktop, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(css, /\.od-recycle-policy\s*\{/);
  assert.match(css, /\.od-recycle-policy-fields\s*\{/);
  assert.match(css, /\.od-recycle-policy-error\s*\{/);
  assert.match(css, /\.od-recycle-capacity-warning\s*\{/);
});
