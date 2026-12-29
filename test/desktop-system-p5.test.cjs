const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

function loadSystemModule(storage = new Map()) {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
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
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "desktop-system.js" });
  return context.window.OrbitDesktopSystem;
}

function createHost() {
  const listeners = new Map();
  return {
    innerHTML: "",
    isConnected: true,
    addEventListener(type, handler) {
      listeners.set(type, handler);
    },
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
    listeners
  };
}

function baseContext(api, overrides = {}) {
  return {
    api,
    icon: () => "",
    t: (zh) => zh,
    notify: () => {},
    machineId: "node-1",
    confirm: () => true,
    isCurrent: () => true,
    ...overrides
  };
}

test("desktop system P5 helpers format GPU thermal and mount thresholds", () => {
  const system = loadSystemModule();
  assert.equal(
    system.gpuThermalText({ temperatureC: 67, fanPercent: 42 }),
    "温度 67°C · 风扇 42%"
  );
  assert.equal(
    system.gpuThermalText({ temperatureC: null, fanPercent: 0 }),
    "风扇 0%"
  );
  assert.equal(system.gpuThermalText({ temperatureC: null, fanPercent: null }), "");
  assert.equal(system.normalizeStorageAlertThreshold("80"), 80);
  assert.equal(system.normalizeStorageAlertThreshold("95"), 95);
  assert.equal(system.normalizeStorageAlertThreshold("bad"), 90);
  assert.equal(system.mountUsePercent({ usePercent: 85 }), 85);
  assert.equal(system.mountUsePercent({ usedBytes: 50, totalBytes: 100 }), 50);
  assert.equal(system.mountUsePercent({ usePercent: null, usedBytes: 0, totalBytes: 0 }), null);
  const summary = system.storageSummary({
    mounts: [{ mountpoint: "/", usePercent: 92 }]
  }, 90);
  assert.match(summary, /容量告警: 1 个（阈值 90%）/);
});

test("storage alert transitions and history helpers normalize and cap safely", () => {
  const system = loadSystemModule();
  const mounts = [
    { mountpoint: "/", usePercent: 85 },
    { mountpoint: "/data", usePercent: 91 },
    { mountpoint: "/var", usePercent: 93 }
  ];
  const first = system.storageAlertTransition(mounts, 90, "", 1000);
  assert.equal(first.event.type, "triggered");
  assert.equal(first.snapshot.signature, "90|/data|/var");
  assert.deepEqual(
    JSON.parse(JSON.stringify(first.event.mounts)),
    [
      { mountpoint: "/data", usePercent: 91 },
      { mountpoint: "/var", usePercent: 93 }
    ]
  );
  assert.equal(
    system.storageAlertTransition(mounts, 90, "90|/data|/var", 2000).event,
    null
  );
  const changed = system.storageAlertTransition(
    [...mounts, { mountpoint: "/srv", usePercent: 96 }],
    90,
    "90|/data|/var",
    3000
  );
  assert.equal(changed.event.type, "changed");
  assert.equal(changed.snapshot.signature, "90|/data|/srv|/var");

  const recovered = system.storageAlertTransition(
    mounts,
    95,
    "90|/data|/var",
    4000
  );
  assert.equal(recovered.event.type, "recovered");
  assert.equal(recovered.snapshot.signature, "");
  assert.equal(recovered.event.mounts.length, 0);

  let history = [];
  for (let index = 0; index < 210; index += 1) {
    history = system.appendStorageAlertHistory(history, {
      at: 5000 + index,
      type: "triggered",
      threshold: 90,
      mounts: [{ mountpoint: `/${index}`, usePercent: 99 }]
    });
  }
  assert.equal(history.length, 200);
  assert.equal(history[0].mounts[0].mountpoint, "/209");
  assert.match(system.storageAlertHistoryText(history.slice(0, 2)), /triggered/);
  assert.equal(
    system.normalizeStorageAlertHistory([{ at: 0, type: "bad" }]).length,
    0
  );
});

test("desktop system P5 renders GPU temperature/fan and storage alerts", async () => {
  const storage = new Map();
  const system = loadSystemModule(storage);
  const calls = [];
  const api = {
    multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/system/overview") {
        return Promise.resolve({
          host: "node-a",
          kernel: "Linux 6.8",
          architecture: "x86_64",
          cpuModel: "Test CPU",
          cores: 8,
          load: { one: 0.5, five: 0.4, fifteen: 0.3 },
          memory: { usedBytes: 1024, totalBytes: 4096, availableBytes: 3072 },
          swap: { usedBytes: 0, totalBytes: 2048, freeBytes: 2048 },
          gpu: [
            {
              name: "NVIDIA A10",
              memoryUsedBytes: 128,
              memoryTotalBytes: 1024,
              driver: "535",
              temperatureC: 67,
              fanPercent: 42
            },
            {
              name: "Integrated GPU",
              memoryUsedBytes: 0,
              memoryTotalBytes: 0,
              driver: "iGPU",
              temperatureC: null,
              fanPercent: null
            }
          ],
          hardware: { manufacturer: "OrbitLab" }
        });
      }
      if (route === "/node/system/storage") {
        return Promise.resolve({
          mounts: [
            {
              device: "/dev/sda1",
              mountpoint: "/",
              fstype: "ext4",
              totalBytes: 1000,
              usedBytes: 850,
              availableBytes: 150,
              usePercent: 85,
              inodeUsePercent: 12,
              readOnly: false
            },
            {
              device: "/dev/sdb1",
              mountpoint: "/mnt/data",
              fstype: "xfs",
              totalBytes: 1000,
              usedBytes: 400,
              availableBytes: 600,
              usePercent: 40,
              inodeUsePercent: 4,
              readOnly: false
            }
          ],
          swap: { totalBytes: 1024, usedBytes: 0, freeBytes: 1024 },
          swapDevices: [],
          backups: []
        });
      }
      return Promise.resolve({});
    }
  };

  const overviewHost = createHost();
  const overviewCleanup = system.mountPanel(
    { data: {} },
    overviewHost,
    baseContext(api, { tab: "overview" })
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(overviewHost.innerHTML, /温度 67°C/);
  assert.match(overviewHost.innerHTML, /风扇 42%/);
  assert.equal(overviewHost.innerHTML.includes("温度 0°C"), false);
  overviewCleanup();

  const storageHost = createHost();
  const storageWin = { data: {} };
  const storageCleanup = system.mountPanel(
    storageWin,
    storageHost,
    baseContext(api, { tab: "storage" })
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(storageHost.innerHTML, /data-od-storage-alert-threshold/);
  assert.equal(storageHost.innerHTML.includes("is-alert"), false);
  const change = storageHost.listeners.get("change");
  change({
    target: {
      matches(selector) {
        return selector === "[data-od-storage-alert-threshold]";
      },
      value: "80"
    }
  });
  assert.equal(storageWin.data.systemCenter.storageAlertThreshold, 80);
  assert.equal(storage.get("orbitdesk:desktop:storage-alert-threshold:v1"), "80");
  assert.equal(storage.get("orbitdesk:desktop:storage-alert-threshold:v1:node-1"), "80");
  assert.match(storageHost.innerHTML, /is-alert/);
  assert.match(storageHost.innerHTML, /1 个挂载点使用率达到或超过 80%/);
  assert.match(storageHost.innerHTML, /告警/);
  assert.match(storageHost.innerHTML, /data-od-storage-alert-history/);
  assert.match(storageHost.innerHTML, /容量告警历史/);
  const alertState = JSON.parse(
    storage.get("orbitdesk:desktop:storage-alert-state:v1:node-1")
  );
  assert.equal(alertState.lastSignature, "80|/");
  assert.equal(alertState.events[0].type, "triggered");
  assert.equal(alertState.events[0].threshold, 80);
  storageCleanup();
});

test("desktop system P5 batch container selection and partial failure", async () => {
  const system = loadSystemModule();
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
              { id: "abc123", name: "api", image: "nginx", status: "Up 2 hours", ports: "80->80" },
              { id: "def456", name: "worker", image: "worker", status: "Exited (0)", ports: "" }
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
        return Promise.resolve({ available: false, projects: [], error: "" });
      }
      if (route === "/node/system/containerBatch") {
        return Promise.resolve({
          ok: false,
          action: payload.action,
          total: 2,
          succeeded: 1,
          failed: 1,
          results: [
            { containerId: "abc123", ok: true },
            { containerId: "def456", ok: false, error: "permission denied" }
          ]
        });
      }
      return Promise.resolve({});
    }
  };
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(
    win,
    host,
    baseContext(api, { tab: "services" })
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(host.innerHTML, /data-od-container-select="abc123"/);
  assert.match(host.innerHTML, /data-od-container-select-all/);
  assert.match(host.innerHTML, /data-od-container-batch-action="restart"/);

  const change = host.listeners.get("change");
  change({
    target: {
      matches(selector) {
        return selector === "[data-od-container-select-all]";
      },
      checked: true
    }
  });
  assert.deepEqual(
    Array.from(win.data.systemCenter.containerSelection).sort(),
    ["abc123", "def456"]
  );

  const click = host.listeners.get("click");
  click({
    target: {
      closest(selector) {
        if (selector === "[data-od-container-batch-action]") {
          return { dataset: { odContainerBatchAction: "restart" } };
        }
        return null;
      }
    }
  });
  await new Promise((resolve) => setTimeout(resolve, 10));
  const batchCall = calls.find((call) => call.route === "/node/system/containerBatch");
  assert.ok(batchCall);
  assert.equal(batchCall.payload.confirm, true);
  assert.deepEqual(Array.from(batchCall.payload.containerIds).sort(), ["abc123", "def456"]);
  assert.equal(batchCall.payload.action, "restart");
  assert.match(win.data.systemCenter.containerBatchResult, /成功 1 个，失败 1 个/);
  assert.match(win.data.systemCenter.containerBatchResult, /permission denied/);
  assert.deepEqual(Array.from(win.data.systemCenter.containerSelection), ["def456"]);
  assert.match(host.innerHTML, /permission denied/);
  cleanup();
});
