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
  const dom = {
    innerHTML: "",
    isConnected: true,
    routeDiffNode: { innerHTML: "" },
    vlanDiffNode: { innerHTML: "" },
    addEventListener(type, handler) {
      listeners.set(type, handler);
    },
    querySelector(selector) {
      if (selector === "[data-od-route-policy-diff]") return dom.routeDiffNode;
      if (selector === "[data-od-vlan-diff]") return dom.vlanDiffNode;
      return null;
    },
    querySelectorAll() {
      return [];
    },
    listeners
  };
  return dom;
}

function baseContext(api, overrides = {}) {
  return {
    api,
    icon: () => "",
    t: (zh) => zh,
    notify: () => {},
    machineId: "node-route-diff",
    confirm: () => true,
    isCurrent: () => true,
    ...overrides
  };
}

function routeApi(calls, options = {}) {
  return {
    multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/system/network") {
        return Promise.resolve({
          host: "route-node",
          kernel: "Linux 6.8",
          interfaces: [
            { name: "lo", state: "up", addresses: [] },
            { name: "eth0", state: "up", addresses: [{ family: "ipv4", cidr: "10.0.0.2/24" }] }
          ],
          dns: { servers: ["1.1.1.1"], search: [], options: [] },
          listeners: [],
          routes: [],
          defaultGateways: [{ gateway: "10.0.0.1", interface: "eth0" }]
        });
      }
      if (route === "/node/system/routing") {
        return Promise.resolve({
          ok: true,
          backend: options.backend || "networkmanager",
          vlans: options.vlans || [
            { name: "eth0.10", id: 10, parent: "eth0", state: "up" }
          ],
          routes: options.routes || []
        });
      }
      if (route === "/node/system/networkConfig") {
        return Promise.resolve({
          backend: options.backend || "networkmanager",
          writable: true,
          interfaces: [{ name: "eth0", state: "up", addresses: ["10.0.0.2/24"] }],
          configFiles: [],
          backups: []
        });
      }
      if (route === "/node/system/networkProfiles") {
        return Promise.resolve({ ok: true, profiles: [], total: 0 });
      }
      if (route === "/node/system/routeBatch") {
        return Promise.resolve({
          ok: true,
          total: payload.routes.length,
          succeeded: payload.routes.length,
          failed: 0,
          results: payload.routes.map((item) => ({ ...item, ok: true }))
        });
      }
      return Promise.resolve({ ok: true });
    }
  };
}

function findItem(diff, kind, line) {
  return diff.items.find((item) =>
    item.kind === kind && (line === undefined || item.line === line)
  );
}

test("route policy diff normalizes fields and classifies added, changed, removed, unchanged and missing", () => {
  const system = loadSystemModule();
  const currentRoutes = [
    {
      destination: "default",
      via: "10.0.0.1",
      device: "eth0",
      metric: 100,
      protocol: "DHCP",
      scope: "GLOBAL"
    },
    {
      destination: "10.10.0.0/16",
      via: "10.0.1.1",
      device: "eth0",
      metric: null,
      protocol: "STATIC",
      scope: "GLOBAL",
      source: "10.10.0.2"
    },
    {
      destination: "10.20.0.0/24",
      device: "eth0",
      metric: null,
      protocol: "KERNEL",
      scope: "LINK",
      source: "10.20.0.2"
    },
    {
      destination: "10.40.0.0/24",
      via: "10.0.0.9",
      device: "eth1",
      metric: 200
    }
  ];
  const text = [
    "default via 10.0.0.254 dev eth0 metric 100",
    "10.10.0.0/16 via 10.0.1.1",
    "10.30.0.0/16 via 10.0.0.1 dev eth0 metric 50",
    "delete 10.20.0.0/24 dev eth0",
    "delete 10.99.0.0/24 via 10.0.0.1"
  ].join("\n");
  const diff = system.buildRoutePolicyDiff({
    text,
    mode: "replace",
    persist: false,
    backend: "networkmanager",
    currentRoutes
  });
  assert.equal(diff.ok, true);
  assert.equal(diff.empty, false);
  assert.deepEqual({ ...diff.summary }, {
    added: 1,
    changed: 1,
    removed: 1,
    unchanged: 1,
    missing: 1
  });
  assert.equal(diff.plannedCount, 5);
  assert.equal(diff.currentCount, 4);
  assert.equal(diff.untouchedCurrent, 1);
  assert.equal(diff.backendSupported, true);

  const changed = findItem(diff, "changed", 1);
  assert.ok(changed);
  assert.equal(changed.from.gateway, "10.0.0.1");
  assert.equal(changed.to.gateway, "10.0.0.254");
  assert.equal(changed.from.protocol, "dhcp");
  assert.equal(changed.from.scope, "global");
  assert.deepEqual(Array.from(changed.fields, (item) => item.field), ["gateway"]);

  const unchanged = findItem(diff, "unchanged", 2);
  assert.ok(unchanged);
  assert.equal(unchanged.from.device, "eth0");
  assert.equal(unchanged.from.protocol, "static");
  assert.equal(unchanged.from.source, "10.10.0.2");

  const added = findItem(diff, "added", 3);
  assert.ok(added);
  assert.equal(added.to.destination, "10.30.0.0/16");
  assert.equal(added.to.metric, 50);

  const removed = findItem(diff, "removed", 4);
  assert.ok(removed);
  assert.equal(removed.from.protocol, "kernel");
  assert.equal(removed.from.scope, "link");
  assert.equal(removed.from.source, "10.20.0.2");

  const missing = findItem(diff, "missing", 5);
  assert.ok(missing);
  assert.equal(missing.to.destination, "10.99.0.0/24");
  assert.equal(missing.from, null);
});

test("route policy diff handles aliases, IPv6 normalization, wildcard delete and delete mode", () => {
  const system = loadSystemModule();
  const aliased = system.buildRoutePolicyDiff({
    text: "0.0.0.0/0 via 10.0.0.1 dev eth0\n2001:DB8::/32 via 2001:DB8::1 dev eth0",
    mode: "replace",
    backend: "netplan",
    currentRoutes: [
      {
        destination: "default",
        via: "10.0.0.1",
        device: "eth0",
        metric: null,
        protocol: "STATIC",
        scope: "GLOBAL"
      },
      {
        destination: "2001:db8::/32",
        via: "2001:db8::1",
        device: "eth0",
        metric: null,
        protocol: "STATIC",
        scope: "GLOBAL"
      }
    ]
  });
  assert.equal(aliased.ok, true);
  assert.equal(aliased.summary.unchanged, 2);
  assert.equal(aliased.summary.added, 0);

  const wildcard = system.buildRoutePolicyDiff({
    text: "delete default",
    mode: "replace",
    backend: "networkmanager",
    currentRoutes: [
      { destination: "default", via: "10.0.0.1", device: "eth0", metric: 100 },
      { destination: "default", via: "10.0.0.2", device: "eth1", metric: 200 }
    ]
  });
  assert.equal(wildcard.summary.removed, 2);
  assert.equal(wildcard.untouchedCurrent, 0);

  const forcedDelete = system.buildRoutePolicyDiff({
    text: "10.20.0.0/24 dev eth0",
    mode: "delete",
    backend: "networkmanager",
    currentRoutes: [{
      destination: "10.20.0.0/24",
      via: "",
      device: "eth0",
      metric: null,
      protocol: "kernel",
      scope: "link"
    }]
  });
  assert.equal(forcedDelete.ok, true);
  assert.equal(forcedDelete.mode, "delete");
  assert.equal(forcedDelete.summary.removed, 1);
});

test("route policy diff handles raw route lines, empty input and invalid policies", () => {
  const system = loadSystemModule();
  const raw = system.buildRoutePolicyDiff({
    text: "default via 10.0.0.1 dev eth0 metric 100",
    backend: "networkmanager",
    currentRoutes: [
      "default via 10.0.0.1 dev eth0 metric 100 proto dhcp scope global"
    ]
  });
  assert.equal(raw.ok, true);
  assert.equal(raw.summary.unchanged, 1);
  assert.equal(raw.items[0].from.protocol, "dhcp");
  assert.equal(raw.items[0].from.scope, "global");

  const empty = system.buildRoutePolicyDiff({
    text: "# only a comment\n\n",
    currentRoutes: []
  });
  assert.equal(empty.ok, true);
  assert.equal(empty.empty, true);
  assert.equal(empty.items.length, 0);

  const invalid = system.buildRoutePolicyDiff({
    text: "10.10.0.0/16 via 10.0.0.1\n10.20.0.0/16 nonsense field",
    currentRoutes: []
  });
  assert.equal(invalid.ok, false);
  assert.equal(invalid.line, 2);
  assert.match(invalid.error, /不支持|unsupported/);

  const duplicate = system.buildRoutePolicyDiff({
    text: "10.10.0.0/16 via 10.0.0.1\n10.10.0.0/16 via 10.0.0.1",
    currentRoutes: []
  });
  assert.equal(duplicate.ok, false);
  assert.match(duplicate.error, /重复路由/);

  const temporary = system.buildRoutePolicyDiff({
    text: "10.10.0.0/16 via 10.0.0.1 dev eth0",
    persist: true,
    backend: "unsupported",
    currentRoutes: []
  });
  assert.equal(temporary.ok, true);
  assert.equal(temporary.persistRequested, true);
  assert.equal(temporary.persist, false);
  assert.equal(temporary.backendSupported, false);
});

test("VLAN policy diff previews create conflicts and delete matches", () => {
  const system = loadSystemModule();
  const vlans = [
    { name: "eth0.10", id: 10, parent: "eth0", state: "up" },
    { name: "eth0.20", id: 20, parent: "eth0", state: "down" }
  ];
  const existing = system.buildVlanPolicyDiff({
    parent: "eth0",
    vlanId: "10",
    vlans
  });
  assert.equal(existing.ok, true);
  assert.equal(existing.create.kind, "conflict");
  assert.equal(existing.remove.kind, "removed");
  assert.equal(existing.matches[0].name, "eth0.10");

  const fresh = system.buildVlanPolicyDiff({
    parent: "eth0",
    vlanId: "30",
    vlans
  });
  assert.equal(fresh.create.kind, "added");
  assert.equal(fresh.create.target.name, "odv30");
  assert.equal(fresh.remove.kind, "missing");

  assert.equal(system.buildVlanPolicyDiff({
    parent: "",
    vlanId: "",
    vlans
  }).empty, true);
  assert.equal(system.buildVlanPolicyDiff({
    parent: "bad interface",
    vlanId: "10",
    vlans
  }).ok, false);
  assert.equal(system.buildVlanPolicyDiff({
    parent: "eth0",
    vlanId: "4095",
    vlans
  }).ok, false);
});

test("network panel renders escaped live route and VLAN diffs and updates without applying", async () => {
  const system = loadSystemModule();
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.css"),
    "utf8"
  );
  const calls = [];
  const routes = [
    {
      destination: "default",
      via: "10.0.0.1",
      device: "eth0",
      metric: 100,
      protocol: "DHCP",
      scope: "GLOBAL"
    },
    {
      destination: "10.10.0.0/16",
      via: "10.0.1.1",
      device: "eth0",
      metric: null,
      protocol: "STATIC",
      scope: "GLOBAL",
      source: '<img src=x onerror="alert(1)">'
    }
  ];
  const vlans = [{ name: "eth0.10", id: 10, parent: "eth0", state: "up" }];
  const api = routeApi(calls, { routes, vlans });
  const host = createHost();
  const win = {
    data: {
      systemCenter: {
        routePolicyText: [
          "default via 10.0.0.254 dev eth0 metric 100",
          "10.10.0.0/16 via 10.0.1.1 dev eth0",
          "10.30.0.0/16 via 10.0.0.2 dev eth0",
          "delete 10.99.0.0/24 via 10.0.0.1"
        ].join("\n"),
        routePolicyMode: "replace",
        routePolicyPersist: false,
        vlanForm: { parent: "eth0", vlanId: "10" }
      }
    }
  };
  const cleanup = system.mountPanel(win, host, baseContext(api));
  await new Promise((resolve) => setTimeout(resolve, 0));

  assert.match(host.innerHTML, /data-od-route-policy-diff/);
  assert.match(host.innerHTML, /data-od-vlan-diff/);
  assert.match(host.innerHTML, /实时差异预览/);
  assert.match(host.innerHTML, /data-od-diff-count="changed"/);
  assert.match(host.innerHTML, /data-od-diff-count="added"/);
  assert.match(host.innerHTML, /data-od-diff-count="missing"/);
  assert.match(host.innerHTML, /data-od-diff-kind="changed"/);
  assert.match(host.innerHTML, /data-od-diff-kind="missing"/);
  assert.match(host.innerHTML, /10\.0\.0\.1 → 10\.0\.0\.254/);
  assert.match(host.innerHTML, /仅预览/);
  assert.match(host.innerHTML, /proto<\/b>dhcp|proto.*dhcp/);
  assert.match(host.innerHTML, /data-od-vlan-diff-kind="create-conflict"/);
  assert.match(host.innerHTML, /data-od-vlan-diff-kind="delete-removed"/);
  assert.equal(host.innerHTML.includes("<img"), false);
  assert.match(host.innerHTML, /&lt;img src=x onerror=/);
  assert.equal(calls.some((call) => call.route === "/node/system/routeBatch"), false);

  const policyForm = {
    elements: {
      routes: { value: "10.77.0.0/16 via 10.0.0.1 dev eth0" },
      mode: { value: "replace" },
      persist: { checked: true }
    }
  };
  host.listeners.get("input")({
    target: {
      closest: (selector) => selector === "[data-od-route-policy-form]"
        ? policyForm
        : null,
      matches: () => false
    }
  });
  assert.match(host.routeDiffNode.innerHTML, /data-od-diff-kind="added"/);
  assert.match(host.routeDiffNode.innerHTML, /未涉及 2 条/);
  assert.match(host.routeDiffNode.innerHTML, /持久化写入/);
  assert.equal(calls.some((call) => call.route === "/node/system/routeBatch"), false);

  policyForm.elements.mode.value = "delete";
  host.listeners.get("change")({
    target: {
      closest: (selector) => selector === "[data-od-route-policy-form]"
        ? policyForm
        : null,
      matches: () => false
    }
  });
  assert.match(host.routeDiffNode.innerHTML, /data-od-diff-kind="missing"/);
  assert.match(host.routeDiffNode.innerHTML, /删除/);

  const vlanForm = {
    elements: {
      parent: { value: "eth0" },
      vlanId: { value: "30" }
    }
  };
  host.listeners.get("input")({
    target: {
      closest: (selector) => selector === "[data-od-vlan-form]"
        ? vlanForm
        : null,
      matches: () => false
    }
  });
  assert.match(host.vlanDiffNode.innerHTML, /data-od-vlan-diff-kind="create-added"/);
  assert.match(host.vlanDiffNode.innerHTML, /data-od-vlan-diff-kind="delete-missing"/);

  policyForm.elements.mode.value = "replace";
  policyForm.elements.routes.value = "delete 10.99.0.0/24 via 10.0.0.1";
  await host.listeners.get("submit")({
    target: {
      closest: (selector) => selector === "[data-od-route-policy-form]"
        ? policyForm
        : null
    },
    preventDefault() {}
  });
  const applied = calls.find((call) => call.route === "/node/system/routeBatch");
  assert.ok(applied);
  assert.equal(applied.payload.confirm, true);
  assert.equal(applied.payload.routes.length, 1);
  assert.equal(applied.payload.routes[0].action, "delete");
  assert.match(source, /\.od-route-diff-item\.is-changed/);
  assert.match(source, /\.od-vlan-diff-pill\.is-conflict/);
  assert.match(source, /@media \(max-width: 860px\)/);
  cleanup();
});
