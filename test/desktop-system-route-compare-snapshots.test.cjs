const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const routeCompare = require("../src/route-compare.cjs");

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
  const region = { innerHTML: "" };
  return {
    innerHTML: "",
    isConnected: true,
    querySelector(selector) {
      if (selector === "[data-od-route-compare-region]") return region;
      return null;
    },
    querySelectorAll() {
      return [];
    },
    addEventListener(type, handler) {
      listeners.set(type, handler);
    },
    listeners,
    region
  };
}

function comparison(overrides = {}) {
  return {
    ...routeCompare.buildRouteComparison([
      {
        nodeId: "node-a",
        name: "Node A",
        status: "online",
        ok: true,
        routes: [{ destination: "10.0.0.0/8", via: "192.0.2.1", dev: "eth0" }],
        vlans: [{ id: 10, parent: "eth0", name: "eth0.10" }]
      },
      {
        nodeId: "node-b",
        name: "Node B",
        status: "online",
        ok: true,
        routes: [{ destination: "10.0.0.0/8", via: "192.0.2.2", dev: "eth1" }],
        vlans: [{ id: 20, parent: "eth1", name: "eth1.20" }]
      }
    ]),
    generatedAt: Date.parse("2026-12-29T10:00:00.000Z"),
    trend: {
      hasPrevious: true,
      previousId: "route_compare_11111111-1111-4111-8111-111111111111",
      previousAt: Date.parse("2026-12-29T09:00:00.000Z"),
      addedRoutes: 2,
      removedRoutes: 1,
      addedVlans: 1,
      removedVlans: 0,
      changed: true
    },
    ...overrides
  };
}

function snapshot(overrides = {}) {
  return {
    id: "route_compare_11111111-1111-4111-8111-111111111111",
    createdAt: Date.parse("2026-12-29T09:00:00.000Z"),
    nodeIds: ["node-a", "node-b"],
    nodes: [
      { nodeId: "node-a", name: "Node A", ok: true },
      { nodeId: "node-b", name: "Node B", ok: true }
    ],
    summary: {
      activeCount: 2,
      comparable: true,
      routes: { common: 0, different: 2, missing: 0, total: 2 },
      vlans: { common: 0, different: 2, missing: 0, total: 2 }
    },
    delta: {
      addedRoutes: 2,
      removedRoutes: 1,
      addedVlans: 1,
      removedVlans: 0,
      changed: true
    },
    signature: "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789",
    ...overrides
  };
}

function baseContext(api, overrides = {}) {
  return {
    api,
    icon: () => "",
    t: (zh) => zh,
    notify: () => {},
    machineId: "node-a",
    confirm: () => true,
    isCurrent: () => true,
    ...overrides
  };
}

function flush() {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

test("route compare trend and snapshot history helpers escape hostile content", () => {
  const system = loadSystemModule();
  const markup = system.routeCompareMarkup(comparison(), {
    view: "routes",
    onlyDifferences: false
  });
  assert.match(markup, /data-od-route-compare-trend/);
  assert.match(markup, /data-state="changed"/);
  assert.match(markup, /新增 2 条路由/);
  assert.match(markup, /移除 1 条路由/);
  assert.match(markup, /新增 1 个 VLAN/);

  const baseline = system.routeCompareTrendMarkup({
    snapshotCreated: true,
    snapshot: { createdAt: Date.parse("2026-12-29T10:00:00.000Z") },
    trend: { hasPrevious: false, changed: false }
  });
  assert.match(baseline, /data-state="baseline"/);
  assert.match(baseline, /首个对比快照/);

  const duplicate = system.routeCompareTrendMarkup({
    snapshotDuplicate: true,
    trend: {
      hasPrevious: true,
      previousAt: Date.parse("2026-12-29T09:00:00.000Z"),
      changed: false
    }
  });
  assert.match(duplicate, /data-state="unchanged"/);
  assert.match(duplicate, /未重复创建快照/);
  assert.equal(system.routeCompareTrendMarkup({ ok: true }), "");

  const hostile = snapshot({
    nodes: [{ nodeId: "node-a", name: '<img src=x onerror="alert(1)">' }],
    signature: '<script>alert(2)</script>'
  });
  const list = system.routeCompareSnapshotsMarkup({
    snapshots: [hostile],
    selectedIds: ["node-a", "node-b"],
    loaded: true,
    limit: 40
  });
  assert.match(list, /data-od-route-compare-snapshot="route_compare_/);
  assert.match(list, /当前选择/);
  assert.match(list, /data-od-route-compare-snapshot-delete=/);
  assert.equal(list.includes("<img"), false);
  assert.equal(list.includes("<script>"), false);
  assert.match(list, /&lt;img src=x onerror=/);
  assert.equal(
    system.routeCompareSnapshotsMarkup({
      snapshots: [],
      selectedIds: [],
      loaded: true
    }).includes("<img"),
    false
  );
  const empty = system.routeCompareSnapshotsMarkup({
    snapshots: [],
    selectedIds: [],
    loaded: true
  });
  assert.match(empty, /还没有历史快照/);
  const error = system.routeCompareSnapshotsMarkup({
    snapshots: [],
    error: "<b>boom</b>",
    loaded: true
  });
  assert.match(error, /&lt;b&gt;boom&lt;\/b&gt;/);
});

test("route compare mount saves snapshots, shows trends, deletes and clears history", async () => {
  const system = loadSystemModule();
  const calls = [];
  const confirmations = [];
  const snapshots = [snapshot()];
  let comparisonResult = comparison();
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload: JSON.parse(JSON.stringify(payload)) });
      if (route === "/node/system/network") {
        return {
          host: "node-a",
          kernel: "Linux",
          interfaces: [],
          dns: { servers: [], search: [], options: [] },
          listeners: [],
          routes: [],
          defaultGateways: []
        };
      }
      if (route === "/node/system/routing") {
        return { ok: true, backend: "netplan", vlans: [], routes: [] };
      }
      if (route === "/node/system/networkConfig") {
        return {
          backend: "netplan",
          writable: true,
          interfaces: [],
          configFiles: [],
          backups: []
        };
      }
      if (route === "/node/system/networkProfiles") {
        return { ok: true, profiles: [], total: 0 };
      }
      if (route === "/node/list") {
        return {
          list: [
            { id: "node-a", name: "Node A", statusState: "online" },
            { id: "node-b", name: "Node B", statusState: "online" },
            { id: "node-c", name: "Node C", statusState: "offline" }
          ],
          total: 3
        };
      }
      if (route === "/node/system/routeCompare") {
        return payload.save
          ? comparison({
              snapshot: snapshot(),
              snapshotCreated: true,
              snapshotDuplicate: false
            })
          : comparisonResult;
      }
      if (route === "/node/system/routeCompareSnapshots") {
        if (payload.action === "list") {
          return { ok: true, snapshots: snapshots.slice(), limit: 40, machineId: "node-a" };
        }
        if (payload.action === "delete") {
          const index = snapshots.findIndex((item) => item.id === payload.snapshotId);
          if (index >= 0) snapshots.splice(index, 1);
          return { ok: true, deleted: true, snapshotId: payload.snapshotId };
        }
        if (payload.action === "clear") {
          const cleared = snapshots.length;
          snapshots.length = 0;
          return { ok: true, cleared, remaining: 0 };
        }
      }
      return { ok: true };
    }
  };
  const host = createHost();
  const win = { data: { systemCenter: {} } };
  const cleanup = system.mountPanel(win, host, baseContext(api, {
    confirm: (message) => {
      confirmations.push(message);
      return true;
    }
  }));
  for (let attempt = 0; attempt < 30; attempt += 1) {
    await flush();
    if (host.region.innerHTML.includes("data-od-route-compare-snapshot=") &&
        host.region.innerHTML.includes('data-od-route-compare-node="node-b"')) {
      break;
    }
  }
  assert.match(host.region.innerHTML, /data-od-route-compare-snapshots/);
  assert.match(host.region.innerHTML, /data-od-route-compare-save/);
  assert.match(host.region.innerHTML, /data-od-route-compare-snapshot-delete=/);

  host.listeners.get("click")({
    target: {
      closest: (selector) => selector === "[data-od-route-compare-save]" ? {} : null
    }
  });
  for (let attempt = 0; attempt < 30; attempt += 1) {
    await flush();
    if (calls.some((call) => call.route === "/node/system/routeCompare" &&
        host.region.innerHTML.includes("data-od-route-compare-trend"))) {
      break;
    }
  }
  const saveCall = calls.find((call) => call.route === "/node/system/routeCompare");
  assert.ok(saveCall);
  assert.equal(saveCall.payload.save, true);
  assert.deepEqual(saveCall.payload.ids, ["node-a", "node-b"]);
  assert.match(host.region.innerHTML, /data-state="changed"/);
  assert.match(host.region.innerHTML, /新增 2 条路由/);
  assert.match(host.region.innerHTML, /已保存新的对比快照/);

  host.listeners.get("click")({
    target: {
      closest: (selector) => selector === "[data-od-route-compare-snapshot-delete]"
        ? { dataset: { odRouteCompareSnapshotDelete: snapshot().id } }
        : null
    }
  });
  for (let attempt = 0; attempt < 30; attempt += 1) {
    await flush();
    if (calls.some((call) => call.route === "/node/system/routeCompareSnapshots" &&
        call.payload.action === "delete")) {
      break;
    }
  }
  const deleteCall = calls.find((call) =>
    call.route === "/node/system/routeCompareSnapshots" &&
    call.payload.action === "delete"
  );
  assert.ok(deleteCall);
  assert.equal(deleteCall.payload.confirm, true);
  assert.equal(deleteCall.payload.id, "node-a");
  assert.equal(deleteCall.payload.snapshotId, snapshot().id);
  assert.match(confirmations.at(-1), /仅删除本地保存的摘要/);
  await flush();
  assert.match(host.region.innerHTML, /还没有历史快照/);
  assert.match(host.region.innerHTML, /快照已删除/);

  snapshots.push(snapshot({ id: "route_compare_33333333-3333-4333-8333-333333333333" }));
  host.listeners.get("click")({
    target: {
      closest: (selector) => selector === "[data-od-route-compare-snapshots-refresh]"
        ? {}
        : null
    }
  });
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await flush();
    if (host.region.innerHTML.includes("route_compare_33333333-3333-4333-8333-333333333333")) {
      break;
    }
  }
  host.listeners.get("click")({
    target: {
      closest: (selector) => selector === "[data-od-route-compare-snapshots-clear]"
        ? {}
        : null
    }
  });
  for (let attempt = 0; attempt < 30; attempt += 1) {
    await flush();
    if (calls.some((call) => call.route === "/node/system/routeCompareSnapshots" &&
        call.payload.action === "clear")) {
      break;
    }
  }
  const clearCall = calls.find((call) =>
    call.route === "/node/system/routeCompareSnapshots" &&
    call.payload.action === "clear"
  );
  assert.ok(clearCall);
  assert.equal(clearCall.payload.confirm, true);
  await flush();
  assert.match(host.region.innerHTML, /已清空 1 个快照/);
  cleanup();
});

test("route compare snapshot UI is statically wired", () => {
  const js = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.css"),
    "utf8"
  );
  for (const token of [
    "/node/system/routeCompareSnapshots",
    "data-od-route-compare-save",
    "data-od-route-compare-trend",
    "data-od-route-compare-snapshots",
    "data-od-route-compare-snapshot-delete",
    "data-od-route-compare-snapshots-clear"
  ]) {
    assert.match(js, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(css, /\.od-route-compare-trend\s*\{/);
  assert.match(css, /\.od-route-compare-snapshots\s*\{/);
  assert.match(css, /\.od-route-compare-snapshot\s*\{/);
});
