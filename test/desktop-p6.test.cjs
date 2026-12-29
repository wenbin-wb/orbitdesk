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

test("normalizeContainerTerminals filters invalid ids, deduplicates and caps tabs", () => {
  const helpers = loadDesktopModule().__test;
  const normalized = helpers.normalizeContainerTerminals([
      { containerId: "abc123", containerName: "api" },
      { containerId: "abc123", containerName: "duplicate" },
      { containerId: "../evil", containerName: "bad" },
      { containerId: "bad;rm", containerName: "bad2" },
      { containerId: "worker-2", containerName: "worker\nname" }
    ]);
  assert.deepEqual(
    Array.from(normalized, (item) => ({
      containerId: item.containerId,
      containerName: item.containerName
    })),
    [
      { containerId: "abc123", containerName: "api" },
      { containerId: "worker-2", containerName: "workername" }
    ]
  );
  const many = helpers.normalizeContainerTerminals(
    Array.from({ length: 20 }, (_, index) => ({
      containerId: `container_${index}`,
      containerName: `c${index}`
    }))
  );
  assert.equal(many.length, 12);
  assert.equal(many[0].containerId, "container_0");
  assert.equal(many[11].containerId, "container_11");
  assert.equal(helpers.normalizeContainerTerminals(null).length, 0);
});

test("batch container terminal wiring creates per-container panes and opens from settings", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  assert.match(desktop, /function normalizeContainerTerminals/);
  assert.match(desktop, /options\.containerTerminals/);
  assert.match(desktop, /const createPane = \(initialPath = "", overrides = \{\}\)/);
  assert.match(desktop, /\.\.\.overrides/);
  assert.match(desktop, /delete paneOptions\.containerTerminals/);
  assert.match(desktop, /for \(const terminal of containerTerminals\)/);
  assert.match(desktop, /openContainerTerminals: \(items\) =>/);
  assert.match(desktop, /containerTerminals: normalized/);
  assert.match(desktop, /title: t\("容器终端", "Container terminals"\)/);
  assert.match(desktop, /openContainerTerminal: \(info\) =>/);
});
