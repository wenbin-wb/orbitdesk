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

test("notification categories and per-node mute helpers normalize safely", () => {
  const helpers = loadDesktopModule().__test;
  assert.deepEqual(
    { ...helpers.normalizeNotificationCategories(null) },
    { transfers: true, errors: true, info: true }
  );
  assert.deepEqual(
    { ...helpers.normalizeNotificationCategories({ transfers: false, errors: 0 }) },
    { transfers: false, errors: true, info: true }
  );
  assert.equal(
    helpers.isNotificationCategoryEnabled({ transfers: false }, "transfers"),
    false
  );
  assert.equal(
    helpers.isNotificationCategoryEnabled({ transfers: false }, "errors"),
    true
  );
  assert.equal(
    helpers.isNotificationCategoryEnabled({ info: false }, "unknown"),
    false
  );
  assert.deepEqual(
    Array.from(helpers.normalizeMutedNotificationMachines([
      "node-a",
      " node-a ",
      "node-b",
      "",
      null
    ])),
    ["node-a", "node-b"]
  );
  const many = Array.from({ length: 240 }, (_, index) => `node-${index}`);
  assert.equal(helpers.normalizeMutedNotificationMachines(many).length, 200);
  assert.equal(helpers.isNotificationMachineMuted(["node-a"], "node-a"), true);
  assert.equal(helpers.isNotificationMachineMuted(["node-a"], "node-b"), false);
  assert.equal(helpers.isNotificationMachineMuted(["node-a"], ""), false);
});

test("stored notifications preserve category and machine metadata with legacy defaults", () => {
  const helpers = loadDesktopModule().__test;
  const normalized = helpers.normalizeDesktopNotifications([
    {
      id: "transfer-1",
      message: "上传完成",
      kind: "success",
      category: "transfers",
      machineId: "node-a",
      at: 20,
      read: false
    },
    {
      id: "legacy-1",
      message: "旧通知",
      kind: "warning",
      at: 10,
      read: true
    }
  ]);
  assert.equal(normalized[0].category, "transfers");
  assert.equal(normalized[0].machineId, "node-a");
  assert.equal(normalized[1].category, "info");
  assert.equal(normalized[1].machineId, "");
});

test("desktop P4 notification category and per-node mute UI are wired", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  assert.match(desktop, /notificationCategories/);
  assert.match(desktop, /mutedNotificationMachines/);
  assert.match(desktop, /isNotificationCategoryEnabled/);
  assert.match(desktop, /isNotificationMachineMuted/);
  assert.match(desktop, /category: "transfers"/);
  assert.match(desktop, /machineId: event\.machineId/);
  assert.match(desktop, /data-od-pref-notification-category="transfers"/);
  assert.match(desktop, /data-od-pref-notification-category="errors"/);
  assert.match(desktop, /data-od-pref-notification-category="info"/);
  assert.match(desktop, /data-od-pref-mute-machine/);
  assert.match(desktop, /od-notification-mute-list/);
  assert.match(css, /\.od-notification-category-grid\s*\{/);
  assert.match(css, /\.od-notification-mute-list\s*\{/);
  assert.match(css, /\.od-notification-mute-row\s*\{/);
});

test("process detail thread and connection helpers normalize and cap safely", () => {
  const helpers = loadDesktopModule().__test;
  const threads = helpers.normalizeProcessThreads([
    { tid: " 101 ", state: "S", command: "sshd -D" },
    { tid: "", state: "", command: "" },
    ...Array.from({ length: 230 }, (_, index) => ({
      tid: String(200 + index),
      state: "R",
      command: `worker-${index}`
    }))
  ]);
  assert.equal(threads.length, 200);
  assert.deepEqual(
    { ...threads[0] },
    { tid: "101", state: "S", command: "sshd -D" }
  );
  const connections = helpers.normalizeProcessConnections([
    {
      protocol: "tcp",
      state: "ESTAB",
      local: "10.0.0.2:22",
      remote: "10.0.0.5:54321",
      process: "sshd"
    },
    { protocol: "", state: "", local: "", remote: "", process: "" },
    ...Array.from({ length: 130 }, (_, index) => ({
      protocol: "tcp",
      state: "ESTAB",
      local: `127.0.0.1:${3000 + index}`,
      remote: `127.0.0.1:${4000 + index}`,
      process: "node"
    }))
  ]);
  assert.equal(connections.length, 100);
  assert.equal(connections[0].remote, "10.0.0.5:54321");
});

test("desktop P5 process detail wires threads, connections and refresh safely", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  assert.match(desktop, /\/node\/process\/threads/);
  assert.match(desktop, /\/node\/process\/connections/);
  assert.match(desktop, /data-od-process-detail-refresh/);
  assert.match(desktop, /data-od-process-threads/);
  assert.match(desktop, /data-od-process-connections/);
  assert.match(desktop, /Promise\.allSettled/);
  assert.match(desktop, /normalizeProcessThreads/);
  assert.match(desktop, /normalizeProcessConnections/);
  assert.match(desktop, /processDetailSeq/);
  assert.match(css, /\.od-process-detail-section/);
  assert.match(css, /\.od-process-detail-table/);
  assert.match(css, /\.od-process-detail-empty/);
});
