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
      OrbitIcons: { get: () => "" }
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
    listeners
  };
}

test("desktop system P2 helpers format percentages, DNS lists and summaries", () => {
  const system = loadSystemModule();
  assert.equal(system.formatPercent(42.345), "42.3%");
  assert.equal(system.formatPercent(140), "100.0%");
  assert.equal(system.formatPercent("bad"), "—");
  assert.equal(system.percentOf(25, 100), 25);
  assert.equal(system.percentOf(1, 0), null);
  assert.deepEqual(
    Array.from(system.parseDnsList("1.1.1.1, 8.8.8.8\n1.1.1.1; 9.9.9.9")),
    ["1.1.1.1", "8.8.8.8", "9.9.9.9"]
  );
  const overview = system.overviewSummary({
    host: "node-a",
    kernel: "Linux 6.8",
    architecture: "x86_64",
    cpuModel: "Test CPU",
    cores: 8,
    load: { one: 0.5, five: 0.4, fifteen: 0.3 },
    memory: { usedBytes: 1024, totalBytes: 4096 },
    swap: { usedBytes: 0, totalBytes: 2048 },
    gpu: [{ name: "Test GPU" }],
    hardware: { manufacturer: "OrbitLab", serial: "ABC" }
  });
  assert.match(overview, /node-a/);
  assert.match(overview, /Load Average: 0\.50 \/ 0\.40 \/ 0\.30/);
  assert.match(overview, /Test GPU/);
  assert.match(overview, /manufacturer: OrbitLab/);
  const storage = system.storageSummary({
    mounts: [{ mountpoint: "/", device: "/dev/sda1", fstype: "ext4", usePercent: 42, readOnly: false }],
    swap: { usedBytes: 0, totalBytes: 1024 },
    swapDevices: [{ name: "/swapfile", type: "file", sizeBytes: 1024 }],
    backups: [{ id: "backup-1" }]
  });
  assert.match(storage, /挂载点: 1/);
  assert.match(storage, /42\.0%/);
  assert.match(storage, /\/swapfile/);
  const network = system.networkConfigSummary({
    backend: "netplan",
    writable: true,
    interfaces: [{ name: "eth0" }],
    backups: [{ id: "net-1" }]
  });
  assert.match(network, /netplan/);
  assert.match(network, /eth0/);
});

test("storageCapacityTotals deduplicates APFS volumes and excludes virtual mounts", () => {
  const system = loadSystemModule();
  const apfs = system.storageCapacityTotals([
    {
      device: "/dev/disk1s1s1",
      fstype: "apfs",
      mountpoint: "/",
      totalBytes: 1000,
      usedBytes: 100,
      availableBytes: 400
    },
    {
      device: "/dev/disk1s4",
      fstype: "apfs",
      mountpoint: "/System/Volumes/Data",
      totalBytes: 1000,
      usedBytes: 500,
      availableBytes: 400
    },
    {
      device: "devfs",
      fstype: "devfs",
      mountpoint: "/dev",
      totalBytes: 190,
      usedBytes: 190,
      availableBytes: 0
    }
  ]);
  assert.equal(apfs.totalBytes, 1000);
  assert.equal(apfs.usedBytes, 600);
  assert.equal(apfs.availableBytes, 400);
  assert.equal(apfs.deviceCount, 1);

  const linux = system.storageCapacityTotals([
    {
      device: "/dev/sda1",
      fstype: "ext4",
      mountpoint: "/",
      totalBytes: 1000,
      usedBytes: 200,
      availableBytes: 700
    },
    {
      device: "/dev/sda1",
      fstype: "ext4",
      mountpoint: "/srv/bind",
      totalBytes: 1000,
      usedBytes: 200,
      availableBytes: 700
    },
    {
      device: "tmpfs",
      fstype: "tmpfs",
      mountpoint: "/run",
      totalBytes: 500,
      usedBytes: 50,
      availableBytes: 450
    },
    {
      device: "overlay",
      fstype: "overlay",
      mountpoint: "/var/lib/docker/overlay2/demo",
      totalBytes: 900,
      usedBytes: 100,
      availableBytes: 800
    },
    {
      device: "/dev/sdb1",
      fstype: "ext4",
      mountpoint: "/data",
      totalBytes: 2000,
      usedBytes: 500,
      availableBytes: 1500
    }
  ]);
  assert.equal(linux.totalBytes, 3000);
  assert.equal(linux.usedBytes, 700);
  assert.equal(linux.availableBytes, 2200);
  assert.equal(linux.deviceCount, 2);
});

test("desktop system P2 mounts overview, storage, network config and services panels", async () => {
  const system = loadSystemModule();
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
          gpu: [{ name: "Test GPU", memoryUsedBytes: 128, memoryTotalBytes: 1024, driver: "test" }],
          hardware: { manufacturer: "OrbitLab" }
        });
      }
      if (route === "/node/system/storage") {
        return Promise.resolve({
          mounts: [{
            device: "/dev/sda1",
            mountpoint: "/",
            fstype: "ext4",
            totalBytes: 1000,
            usedBytes: 420,
            availableBytes: 580,
            usePercent: 42,
            inodeUsePercent: 12,
            readOnly: false
          }],
          swap: { totalBytes: 1024, usedBytes: 0, freeBytes: 1024 },
          swapDevices: [{ name: "/swapfile", type: "file", sizeBytes: 1024, usedBytes: 0 }],
          backups: [{ id: "storage-1", createdAt: Date.now(), backend: "fstab", interface: "/", size: 128 }]
        });
      }
      if (route === "/node/system/network") {
        return Promise.resolve({
          host: "node-a",
          kernel: "Linux 6.8",
          interfaces: [{ name: "eth0", state: "up", addresses: [{ family: "ipv4", cidr: "10.0.0.2/24" }] }],
          dns: { servers: ["1.1.1.1"], search: [], options: [] },
          listeners: [],
          routes: [],
          defaultGateways: []
        });
      }
      if (route === "/node/system/networkConfig") {
        return Promise.resolve({
          backend: "netplan",
          writable: true,
          interfaces: [{ name: "eth0", state: "up", addresses: ["10.0.0.2/24"] }],
          configFiles: ["/etc/netplan/90-orbitdesk-eth0.yaml"],
          backups: [{ id: "net-1", createdAt: Date.now(), backend: "netplan", interface: "eth0", size: 256 }]
        });
      }
      if (route === "/node/system/services") {
        return Promise.resolve({
          systemdAvailable: true,
          failed: [{ unit: "broken.service", active: "failed", sub: "failed", description: "Broken" }],
          running: [{ unit: "nginx.service", active: "active", sub: "running", description: "Nginx" }],
          docker: {
            available: true,
            containers: [{ id: "abc123", name: "web", image: "nginx", status: "Up 2 hours", ports: "80->80" }]
          }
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
      if (route === "/node/system/containerInspect") {
        return Promise.resolve({
          ok: true,
          containerId: "abc123",
          name: "web",
          status: "running",
          running: true,
          image: "nginx",
          restartCount: 1,
          restartPolicy: "unless-stopped",
          ipAddress: "172.18.0.5",
          workingDir: "/usr/share/nginx/html",
          startedAt: "2026-12-27T10:00:00Z",
          finishedAt: ""
        });
      }
      if (route === "/node/system/composeAction") {
        return Promise.resolve({
          ok: true,
          project: payload.project,
          action: payload.action,
          stdout: "compose action ok",
          stderr: "",
          durationMs: 5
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

  const overviewHost = createHost();
  const overviewCleanup = system.mountPanel({ data: {} }, overviewHost, { ...context, tab: "overview" });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(calls.some((call) => call.route === "/node/system/overview"), true);
  assert.match(overviewHost.innerHTML, /系统概览/);
  assert.match(overviewHost.innerHTML, /Test GPU/);
  assert.match(overviewHost.innerHTML, /Load Average/);
  overviewCleanup();

  const storageHost = createHost();
  const storageWin = { data: {} };
  const storageCleanup = system.mountPanel(storageWin, storageHost, { ...context, tab: "storage" });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(calls.some((call) => call.route === "/node/system/storage"), true);
  assert.match(storageHost.innerHTML, /存储与交换/);
  assert.match(storageHost.innerHTML, /tmpfs/);
  assert.match(storageHost.innerHTML, /data-od-storage-mount-form/);
  assert.match(storageHost.innerHTML, /data-od-swap-form/);
  const storageChange = storageHost.listeners.get("change");
  const hint = { hidden: true };
  const mountForm = {
    elements: {
      device: { value: "" },
      mountpoint: { value: "/mnt/ram" },
      fstype: { value: "tmpfs" },
      options: { value: "defaults" },
      persist: { checked: false },
      confirm: { checked: true }
    },
    querySelector(selector) {
      return selector === "[data-od-tmpfs-hint]" ? hint : null;
    }
  };
  storageChange({
    target: {
      closest(selector) {
        return selector === "[data-od-storage-mount-form]" ? mountForm : null;
      },
      matches(selector) {
        return selector === "[data-od-storage-fstype]";
      }
    }
  });
  assert.equal(mountForm.elements.device.value, "tmpfs");
  assert.equal(mountForm.elements.options.value, "size=512M");
  assert.equal(hint.hidden, false);
  assert.equal(storageWin.data.systemCenter.storageForm.device, "tmpfs");
  assert.equal(storageWin.data.systemCenter.storageForm.fstype, "tmpfs");
  storageCleanup();

  const networkHost = createHost();
  const networkCleanup = system.mountPanel({ data: {} }, networkHost, { ...context, tab: "network" });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(calls.some((call) => call.route === "/node/system/networkConfig"), true);
  assert.match(networkHost.innerHTML, /网络配置写入与回滚/);
  assert.match(networkHost.innerHTML, /data-od-network-config-form/);
  assert.match(networkHost.innerHTML, /data-od-network-config-rollback/);
  networkCleanup();

  const servicesHost = createHost();
  const servicesCleanup = system.mountPanel({ data: {} }, servicesHost, { ...context, tab: "services" });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(servicesHost.innerHTML, /data-od-service-action="restart"/);
  assert.match(servicesHost.innerHTML, /data-od-container-action="stop"/);
  assert.match(servicesHost.innerHTML, /data-od-container-logs="abc123"/);
  assert.match(servicesHost.innerHTML, /data-od-container-inspect="abc123"/);
  assert.match(servicesHost.innerHTML, /data-od-container-terminal="abc123"/);
  assert.match(servicesHost.innerHTML, /Docker Compose 项目/);
  assert.match(servicesHost.innerHTML, /orbit-stack/);
  assert.match(servicesHost.innerHTML, /data-od-compose-action="down"/);
  assert.match(servicesHost.innerHTML, /data-od-compose-action="up"/);
  assert.match(servicesHost.innerHTML, /data-od-compose-action="pull"/);
  const servicesClick = servicesHost.listeners.get("click");
  servicesClick({
    target: {
      closest(selector) {
        return selector === "[data-od-compose-action]"
          ? { dataset: { odComposeAction: "restart", odComposeProject: "orbit-stack" } }
          : null;
      }
    }
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(
    calls.some((call) =>
      call.route === "/node/system/composeAction" &&
      call.payload.project === "orbit-stack" &&
      call.payload.action === "restart" &&
      call.payload.confirm === true
    ),
    true
  );
  servicesCleanup();
});

test("desktop system P2 source wires all guarded write endpoints and UI controls", () => {
  const js = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.css"),
    "utf8"
  );
  for (const endpoint of [
    "/node/system/overview",
    "/node/system/storage",
    "/node/system/mount",
    "/node/system/unmount",
    "/node/system/swap/create",
    "/node/system/swap/remove",
    "/node/system/storage/rollback",
    "/node/system/networkConfig",
    "/node/system/networkConfig/apply",
    "/node/system/networkConfig/rollback",
    "/node/system/serviceAction",
    "/node/system/containerAction",
    "/node/system/containerLogs"
  ]) {
    assert.match(js, new RegExp(endpoint.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(js, /function mountOverview/);
  assert.match(js, /function mountStorage/);
  assert.match(js, /data-od-storage-fstype/);
  assert.match(js, /tmpfs/);
  assert.match(js, /size=512M/);
  assert.match(js, /data-od-network-config-form/);
  assert.match(js, /data-od-container-log-drawer|od-sys-log-drawer/);
  assert.match(js, /containerLogsReturnId/);
  assert.match(js, /querySelector\("button\[data-od-container-log-close\]"\)/);
  assert.match(js, /\/node\/system\/compose/);
  assert.match(js, /\/node\/system\/containerInspect/);
  assert.match(js, /data-od-container-inspect/);
  assert.match(js, /data-od-container-terminal/);
  assert.match(js, /od-container-detail-list/);
  assert.match(js, /\/node\/system\/composeAction/);
  assert.match(js, /runComposeAction/);
  assert.match(js, /composeActionButtons/);
  assert.match(js, /od-compose-actions/);
  assert.match(js, /停止并移除/);
  assert.match(js, /默认保留数据卷/);
  assert.match(js, /confirmAction/);
  assert.match(js, /actionResultError/);
  assert.match(css, /\.od-sys-progress/);
  assert.match(css, /\.od-gpu-grid/);
  assert.match(css, /\.od-sys-log-drawer/);
  assert.match(css, /\.od-sys-form-row/);
});
