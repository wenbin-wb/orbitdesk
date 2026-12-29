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
  const context = {
    window: {
      OrbitIcons: { get: () => "" },
      localStorage: {
        getItem: () => null,
        setItem: () => {},
        removeItem: () => {}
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

test("desktop system P6 renders block devices LVM/LUKS and routing VLANs", async () => {
  const system = loadSystemModule();
  const calls = [];
  const api = {
    multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/system/storage") {
        return Promise.resolve({
          mounts: [],
          swap: { totalBytes: 0, usedBytes: 0, freeBytes: 0 },
          swapDevices: [],
          backups: []
        });
      }
      if (route === "/node/system/blockDevices") {
        return Promise.resolve({
          ok: true,
          devices: [
            {
              name: "/dev/sda",
              type: "disk",
              fstype: "",
              sizeBytes: 1024,
              mountpoint: "",
              isLvm: false,
              isEncrypted: false
            },
            {
              name: "/dev/mapper/vg-data",
              type: "lvm",
              fstype: "ext4",
              sizeBytes: 512,
              mountpoint: "/mnt/data",
              isLvm: true,
              isEncrypted: false
            },
            {
              name: "/dev/mapper/crypt-root",
              type: "crypt",
              fstype: "crypto_LUKS",
              sizeBytes: 256,
              mountpoint: "/",
              isLvm: false,
              isEncrypted: true
            }
          ]
        });
      }
      if (route === "/node/system/network") {
        return Promise.resolve({
          host: "node-a",
          kernel: "Linux 6.8",
          interfaces: [],
          dns: { servers: [], search: [], options: [] },
          listeners: [],
          routes: [],
          defaultGateways: []
        });
      }
      if (route === "/node/system/routing") {
        return Promise.resolve({
          ok: true,
          backend: "networkmanager",
          vlans: [
            { name: "eth0.10", id: 10, parent: "eth0", state: "up" },
            { name: "eth0.20", id: 20, parent: "eth0", state: "down" }
          ],
          routes: []
        });
      }
      return Promise.resolve({});
    }
  };

  const storageHost = createHost();
  const storageCleanup = system.mountPanel(
    { data: {} },
    storageHost,
    baseContext(api, { tab: "storage" })
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(calls.some((call) => call.route === "/node/system/blockDevices"), true);
  assert.match(storageHost.innerHTML, /块设备 \/ LVM \/ 加密卷/);
  assert.match(storageHost.innerHTML, /\/dev\/mapper\/vg-data/);
  assert.match(storageHost.innerHTML, /LVM/);
  assert.match(storageHost.innerHTML, /crypto_LUKS/);
  assert.match(storageHost.innerHTML, /LUKS/);
  storageCleanup();

  const networkHost = createHost();
  const networkCleanup = system.mountPanel(
    { data: {} },
    networkHost,
    baseContext(api, { tab: "network" })
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(calls.some((call) => call.route === "/node/system/routing"), true);
  assert.match(networkHost.innerHTML, /VLAN 接口/);
  assert.match(networkHost.innerHTML, /eth0\.10/);
  assert.match(networkHost.innerHTML, /NetworkManager/);
  networkCleanup();
});

test("desktop system P6 compose build/recreate and batch container terminal wiring", async () => {
  const system = loadSystemModule();
  const calls = [];
  const openedTerminals = [];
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
              { id: "abc123", name: "api", image: "nginx", status: "Up 1 hour", ports: "80->80" },
              { id: "def456", name: "worker", image: "worker", status: "Up 1 hour", ports: "" }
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
          projects: [{
            name: "orbit-stack",
            status: "running(2)",
            configFiles: ["/srv/orbit/docker-compose.yml"],
            workingDir: "/srv/orbit"
          }]
        });
      }
      if (route === "/node/system/composeAction") {
        return Promise.resolve({ ok: true, action: payload.action });
      }
      return Promise.resolve({});
    }
  };
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(
    win,
    host,
    baseContext(api, {
      tab: "services",
      openContainerTerminals: (items) => openedTerminals.push(items)
    })
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(host.innerHTML, /data-od-compose-action="build"/);
  assert.match(host.innerHTML, /data-od-compose-action="recreate"/);
  assert.match(host.innerHTML, /data-od-container-batch-terminal/);

  host.listeners.get("change")({
    target: {
      matches(selector) {
        return selector === "[data-od-container-select]";
      },
      dataset: { odContainerSelect: "abc123" },
      checked: true
    }
  });
  const terminalButton = {
    dataset: { odContainerBatchTerminal: "" },
    closest(selector) {
      return selector === "[data-od-container-batch-terminal]" ? this : null;
    }
  };
  host.listeners.get("click")({
    target: {
      closest(selector) {
        return selector === "[data-od-container-batch-terminal]" ? terminalButton : null;
      }
    }
  });
  assert.equal(openedTerminals.length, 1);
  assert.equal(openedTerminals[0].length, 1);
  assert.equal(openedTerminals[0][0].containerId, "abc123");
  assert.equal(openedTerminals[0][0].containerName, "api");

  const recreateButton = {
    dataset: { odComposeAction: "recreate", odComposeProject: "orbit-stack" },
    closest(selector) {
      return selector === "[data-od-compose-action]" ? this : null;
    }
  };
  host.listeners.get("click")({
    target: {
      closest(selector) {
        return selector === "[data-od-compose-action]" ? recreateButton : null;
      }
    }
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(
    calls.some((call) =>
      call.route === "/node/system/composeAction" &&
      call.payload.action === "recreate" &&
      call.payload.project === "orbit-stack"
    ),
    true
  );
  cleanup();
});

test("desktop system P6 source wires block devices routing and batch terminal UI", () => {
  const js = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.css"),
    "utf8"
  );
  for (const token of [
    "/node/system/blockDevices",
    "/node/system/routing",
    "data-od-container-batch-terminal",
    "data-od-compose-action",
    "openContainerTerminals",
    "od-vlan-grid",
    "od-block-flags"
  ]) {
    assert.match(js, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(js, /build: "构建镜像"/);
  assert.match(js, /recreate: "强制重建"/);
  assert.match(css, /\.od-vlan-grid\s*\{/);
  assert.match(css, /\.od-vlan-card\s*\{/);
  assert.match(css, /\.od-block-flags\s*\{/);
});

test("desktop system P6 handles block device and VLAN empty/error states", async () => {
  const system = loadSystemModule();
  const api = {
    multiPost(route) {
      if (route === "/node/system/storage") {
        return Promise.resolve({
          mounts: [],
          swap: { totalBytes: 0, usedBytes: 0, freeBytes: 0 },
          swapDevices: [],
          backups: []
        });
      }
      if (route === "/node/system/blockDevices") {
        return Promise.reject(new Error("block probe failed"));
      }
      if (route === "/node/system/network") {
        return Promise.resolve({
          host: "node-empty",
          interfaces: [],
          dns: { servers: [], search: [], options: [] },
          listeners: [],
          routes: [],
          defaultGateways: []
        });
      }
      if (route === "/node/system/routing") {
        return Promise.reject(new Error("routing probe failed"));
      }
      return Promise.resolve({});
    }
  };
  const storageHost = createHost();
  const storageCleanup = system.mountPanel(
    { data: {} },
    storageHost,
    baseContext(api, { tab: "storage" })
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(storageHost.innerHTML, /block probe failed/);
  storageCleanup();

  const networkHost = createHost();
  const networkCleanup = system.mountPanel(
    { data: {} },
    networkHost,
    baseContext(api, { tab: "network" })
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(networkHost.innerHTML, /routing probe failed/);
  networkCleanup();

  const emptyApi = {
    multiPost(route) {
      if (route === "/node/system/storage") {
        return Promise.resolve({
          mounts: [],
          swap: { totalBytes: 0, usedBytes: 0, freeBytes: 0 },
          swapDevices: [],
          backups: []
        });
      }
      if (route === "/node/system/blockDevices") {
        return Promise.resolve({ ok: true, devices: [] });
      }
      if (route === "/node/system/network") {
        return Promise.resolve({
          host: "node-empty",
          interfaces: [],
          dns: { servers: [], search: [], options: [] },
          listeners: [],
          routes: [],
          defaultGateways: []
        });
      }
      if (route === "/node/system/routing") {
        return Promise.resolve({ ok: true, vlans: [], routes: [], backend: "unsupported" });
      }
      return Promise.resolve({});
    }
  };
  const emptyStorageHost = createHost();
  const emptyStorageCleanup = system.mountPanel(
    { data: {} },
    emptyStorageHost,
    baseContext(emptyApi, { tab: "storage" })
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(emptyStorageHost.innerHTML, /未读取到块设备信息/);
  emptyStorageCleanup();

  const emptyNetworkHost = createHost();
  const emptyNetworkCleanup = system.mountPanel(
    { data: {} },
    emptyNetworkHost,
    baseContext(emptyApi, { tab: "network" })
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(emptyNetworkHost.innerHTML, /当前没有 VLAN 接口/);
  emptyNetworkCleanup();
});
