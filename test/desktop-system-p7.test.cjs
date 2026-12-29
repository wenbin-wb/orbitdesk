const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

function loadSystemModule() {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
  const storage = new Map();
  const context = {
    window: {
      OrbitIcons: { get: () => "" },
      localStorage: {
        getItem: (key) => storage.get(key) ?? null,
        setItem: (key, value) => storage.set(key, String(value)),
        removeItem: (key) => storage.delete(key)
      }
    },
    document: {},
    navigator: {},
    console,
    setTimeout,
    clearTimeout,
    Date,
    Intl,
    URL,
    Blob
  };
  context.window.window = context.window;
  context.storage = storage;
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "desktop-system.js" });
  return {
    system: context.window.OrbitDesktopSystem,
    storage
  };
}

function createHost() {
  const listeners = new Map();
  return {
    innerHTML: "",
    isConnected: true,
    addEventListener(type, handler) {
      listeners.set(type, handler);
    },
    querySelector(selector) {
      if (String(selector).includes("data-od-container-batch-log-close")) {
        return { focus() {} };
      }
      return null;
    },
    querySelectorAll() {
      return [];
    },
    listeners
  };
}

function clickTarget(selector, dataset = {}) {
  return {
    target: {
      closest(candidate) {
        return candidate === selector ? { dataset } : null;
      }
    }
  };
}

test("mount favorite helpers normalize, sort and signature alerts deterministically", () => {
  const { system } = loadSystemModule();
  assert.deepEqual(
    Array.from(system.normalizeMountFavorites([
      "/mnt/data",
      " /mnt/data ",
      "/",
      "",
      "/var/log"
    ])),
    ["/mnt/data", "/", "/var/log"]
  );
  const mounts = [
    { mountpoint: "/", usePercent: 40 },
    { mountpoint: "/mnt/data", usePercent: 96 },
    { mountpoint: "/mnt/backup", usePercent: 92 }
  ];
  assert.deepEqual(
    Array.from(system.sortedMounts(mounts, ["/mnt/data"]).map((item) => item.mountpoint)),
    ["/mnt/data", "/", "/mnt/backup"]
  );
  assert.equal(
    system.storageAlertSignature(mounts, 90),
    "90|/mnt/backup|/mnt/data"
  );
  assert.equal(
    system.storageAlertSignature(mounts, 95),
    "95|/mnt/data"
  );
  assert.equal(system.storageAlertSignature([{ mountpoint: "/", usePercent: 10 }], 90), "");
});

test("batch Compose actions and batch container logs are wired with partial failures", async () => {
  const { system } = loadSystemModule();
  const calls = [];
  const api = {
    multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/system/services") {
        return Promise.resolve({
          systemdAvailable: true,
          failed: [],
          running: [],
          docker: {
            available: true,
            error: "",
            containers: [
              { id: "abc123", name: "web", image: "nginx", status: "Up 2 hours", ports: "80->80" },
              { id: "def456", name: "api", image: "node", status: "Up 1 hour", ports: "3000->3000" }
            ]
          }
        });
      }
      if (route === "/node/system/network") {
        return Promise.resolve({
          host: "node-a",
          interfaces: [],
          dns: { servers: [], search: [], options: [] },
          listeners: [],
          routes: [],
          defaultGateways: []
        });
      }
      if (route === "/node/system/compose") {
        return Promise.resolve({
          available: true,
          projects: [
            { name: "orbit-stack", status: "running(2)", configFiles: ["/srv/orbit/docker-compose.yml"], workingDir: "/srv/orbit" },
            { name: "web-stack", status: "running(1)", configFiles: ["/srv/web/compose.yml"], workingDir: "/srv/web" }
          ]
        });
      }
      if (route === "/node/system/composeBatch") {
        return Promise.resolve({
          ok: false,
          action: payload.action,
          total: 2,
          succeeded: 1,
          failed: 1,
          results: [
            { project: "orbit-stack", ok: true, error: "", output: "" },
            { project: "web-stack", ok: false, error: "compose failed", output: "" }
          ]
        });
      }
      if (route === "/node/system/containerLogsBatch") {
        return Promise.resolve({
          ok: true,
          total: payload.containerIds.length,
          succeeded: payload.containerIds.length,
          failed: 0,
          results: payload.containerIds.map((containerId) => ({
            containerId,
            ok: true,
            logs: `log from ${containerId}`,
            truncated: containerId === "def456",
            error: ""
          }))
        });
      }
      return Promise.resolve({});
    }
  };
  const context = {
    api,
    icon: () => "",
    t: (zh) => zh,
    notify: () => {},
    machineId: "node-1",
    confirm: () => true,
    isCurrent: () => true
  };
  const host = createHost();
  const cleanup = system.mountPanel({ data: {} }, host, { ...context, tab: "services" });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(host.innerHTML, /data-od-compose-select="orbit-stack"/);
  assert.match(host.innerHTML, /data-od-compose-batch-action="recreate"/);
  assert.match(host.innerHTML, /data-od-container-batch-logs/);

  const change = host.listeners.get("change");
  change({
    target: {
      matches: (selector) => selector === "[data-od-compose-select-all]",
      checked: true
    }
  });
  assert.equal(host.innerHTML.includes("已选 2 个项目"), true);
  const click = host.listeners.get("click");
  click(clickTarget("[data-od-compose-batch-action]", { odComposeBatchAction: "restart" }));
  await new Promise((resolve) => setTimeout(resolve, 0));
  const composeCall = calls.find((item) => item.route === "/node/system/composeBatch");
  assert.equal(composeCall.payload.confirm, true);
  assert.equal(composeCall.payload.action, "restart");
  assert.deepEqual(composeCall.payload.projects.map((item) => item.project), ["orbit-stack", "web-stack"]);
  assert.match(host.innerHTML, /成功 1 个项目，失败 1 个/);
  assert.match(host.innerHTML, /compose failed/);

  change({
    target: {
      matches: (selector) => selector === "[data-od-container-select-all]",
      checked: true
    }
  });
  click(clickTarget("[data-od-container-batch-logs]"));
  await new Promise((resolve) => setTimeout(resolve, 0));
  const logsCall = calls.find((item) => item.route === "/node/system/containerLogsBatch");
  assert.deepEqual(logsCall.payload.containerIds, ["abc123", "def456"]);
  assert.match(host.innerHTML, /data-od-container-batch-logs-drawer/);
  assert.match(host.innerHTML, /log from abc123/);
  assert.match(host.innerHTML, /log from def456/);
  assert.match(host.innerHTML, /已截断/);
  const keydown = host.listeners.get("keydown");
  keydown({ key: "Escape", preventDefault() {} });
  assert.equal(host.innerHTML.includes("data-od-container-batch-logs-drawer"), false);
  cleanup();
});

test("mount favorites persist and capacity alert notifications deduplicate", async () => {
  const { system, storage } = loadSystemModule();
  const notifications = [];
  const api = {
    multiPost(route) {
      if (route === "/node/system/storage") {
        return Promise.resolve({
          mounts: [{
            device: "/dev/sdb1",
            mountpoint: "/mnt/data",
            fstype: "ext4",
            totalBytes: 1000,
            usedBytes: 960,
            availableBytes: 40,
            usePercent: 96,
            inodeUsePercent: 10,
            readOnly: false
          }, {
            device: "/dev/sda1",
            mountpoint: "/",
            fstype: "ext4",
            totalBytes: 1000,
            usedBytes: 300,
            availableBytes: 700,
            usePercent: 30,
            inodeUsePercent: 10,
            readOnly: false
          }],
          swap: { totalBytes: 0, usedBytes: 0, freeBytes: 0 },
          swapDevices: [],
          backups: []
        });
      }
      if (route === "/node/system/blockDevices") {
        return Promise.resolve({ ok: true, devices: [] });
      }
      return Promise.resolve({});
    }
  };
  const context = {
    api,
    icon: () => "",
    t: (zh) => zh,
    notify: (message, kind) => notifications.push({ message, kind }),
    machineId: "node-fav",
    confirm: () => true,
    isCurrent: () => true
  };
  const host = createHost();
  const cleanup = system.mountPanel({ data: {} }, host, { ...context, tab: "storage" });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(notifications.length, 1);
  assert.equal(notifications[0].kind, "warning");
  assert.match(notifications[0].message, /\/mnt\/data/);
  assert.match(host.innerHTML, /data-od-mount-favorite="\/mnt\/data"/);

  const click = host.listeners.get("click");
  click(clickTarget("[data-od-mount-favorite]", { odMountFavorite: "/mnt/data" }));
  assert.equal(
    storage.get("orbitdesk:desktop:mount-favorites:v1:node-fav"),
    JSON.stringify(["/mnt/data"])
  );
  assert.match(host.innerHTML, /is-favorite/);

  click(clickTarget("[data-od-sys-action]", { odSysAction: "refresh-storage" }));
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(notifications.length, 1);

  const change = host.listeners.get("change");
  change({
    target: {
      matches: (selector) => selector === "[data-od-storage-alert-threshold]",
      value: "80"
    }
  });
  assert.equal(notifications.length, 2);
  cleanup();
});
