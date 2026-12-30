const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const { createLocalService } = require("../src/local-service.cjs");
const routeCompare = require("../src/route-compare.cjs");

async function request(port, token, route, body = {}, method = "POST") {
  let target = route;
  const init = {
    method,
    headers: {
      "Content-Type": "application/json",
      "X-Orbit-Token": token
    }
  };
  if (method === "GET") {
    const query = new URLSearchParams(
      Object.entries(body).map(([key, value]) => [key, String(value ?? "")])
    ).toString();
    if (query) target = `${route}?${query}`;
  } else {
    init.body = JSON.stringify(body);
  }
  const response = await fetch(`http://127.0.0.1:${port}${target}`, init);
  return response.json();
}

function routingOutput({
  backend = "networkmanager",
  routes = [],
  vlans = []
} = {}) {
  const lines = [
    "__OD_BACKEND__",
    backend,
    "__OD_VLANS__"
  ];
  vlans.forEach((vlan, index) => {
    const parent = vlan.parent || "eth0";
    const name = vlan.name || `${parent}.${vlan.id}`;
    const ifindex = vlan.ifindex ?? (100 + index);
    lines.push(
      `${ifindex}: ${name}@${parent}: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc noqueue state ${String(vlan.state || "up").toUpperCase()} mode DEFAULT group default`,
      `    link/ether 00:11:22:33:44:${String((index + 1) % 256).padStart(2, "0")} brd ff:ff:ff:ff:ff:ff promiscuity 0`,
      `    vlan protocol 802.1Q id ${vlan.id} <REORDER_HDR>`
    );
  });
  lines.push("__OD_ROUTES__");
  for (const route of routes) {
    if (typeof route === "string") {
      lines.push(route);
      continue;
    }
    const parts = [route.destination];
    if (route.via) parts.push("via", route.via);
    if (route.dev) parts.push("dev", route.dev);
    if (route.metric !== undefined && route.metric !== null) {
      parts.push("metric", String(route.metric));
    }
    lines.push(parts.join(" "));
  }
  return lines.join("\n");
}

function createRouteBackend(initial = {}) {
  const outputs = new Map();
  const calls = [];
  const set = (name, config) => {
    outputs.set(
      name,
      typeof config === "string" ? config : routingOutput(config)
    );
  };
  for (const [name, config] of Object.entries(initial)) set(name, config);
  return {
    calls,
    set,
    sshBackend: {
      async runCommand(machine, command) {
        calls.push({ name: machine.name, command });
        const stdout = outputs.get(machine.name) ??
          outputs.get(String(machine.id)) ??
          routingOutput({ backend: "unsupported" });
        return {
          ok: true,
          exitCode: 0,
          stdout,
          stderr: "",
          timedOut: false,
          durationMs: 3
        };
      }
    }
  };
}

function tempRouteDir(context, prefix = "orbitdesk-route-compare-") {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  context.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  return directory;
}

async function startRouteService(context, dataDir, routeBackend) {
  const service = createLocalService({
    dataDir,
    composeScheduler: { autoStart: false },
    sshBackend: routeBackend.sshBackend
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  return { service, ports, token: ports.accessToken };
}

async function addRouteMachine(port, token, name, ip) {
  const added = await request(port, token, "/node/add", {
    name,
    ip,
    port: 22,
    userName: "root",
    authType: "password",
    authValue: "secret",
    statusState: "online",
    lastCheckedAt: Date.now()
  });
  assert.equal(added.code, 200, `add ${name}`);
  return added.data.id;
}

function delay(milliseconds = 5) {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}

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
  vm.runInContext(
    fs.readFileSync(
      path.join(__dirname, "..", "src", "renderer", "route-compare-summary.js"),
      "utf8"
    ),
    context,
    { filename: "route-compare-summary.js" }
  );
  vm.runInContext(source, context, { filename: "desktop-system.js" });
  return context.window.OrbitDesktopSystem;
}

function createHost() {
  const listeners = new Map();
  const region = { innerHTML: "" };
  const host = {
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
    listeners
  };
  return host;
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

test("route compare normalizes IDs, routes and VLANs with bounded input", () => {
  assert.equal(routeCompare.normalizeCompareNodeIds(["a"]).ok, false);
  assert.equal(routeCompare.normalizeCompareNodeIds(["a", "a"]).ok, false);
  assert.equal(routeCompare.normalizeCompareNodeIds("a").ok, false);
  assert.equal(routeCompare.normalizeCompareNodeIds(
    ["a", "b", "c", "d", "e", "f", "g", "h", "i"]
  ).ok, false);
  assert.deepEqual(
    routeCompare.normalizeCompareNodeIds([" a ", "b", "a", "c"]),
    { ok: true, ids: ["a", "b", "c"] }
  );

  assert.deepEqual(
    routeCompare.normalizeRouteForCompare(
      "10.0.0.0/8 via 192.168.1.1 dev eth0 metric 100"
    ),
    {
      destination: "10.0.0.0/8",
      gateway: "192.168.1.1",
      device: "eth0",
      metric: 100
    }
  );
  assert.equal(
    routeCompare.routeCompareKey({
      destination: "0.0.0.0/0",
      via: "192.168.1.1",
      dev: "ETH0",
      metric: "100"
    }),
    "default|192.168.1.1|eth0|100"
  );
  assert.equal(
    routeCompare.vlanCompareKey({ id: 10, parent: "eth0", name: "eth0.10" }),
    "10|eth0|eth0.10"
  );
});

test("route compare snapshot helpers summarize results and diff key sets", () => {
  const comparison = routeCompare.buildRouteComparison([
    {
      nodeId: "a",
      ok: true,
      routes: [
        { destination: "default", via: "10.0.0.1", dev: "eth0" },
        { destination: "10.10.0.0/16", via: "10.0.0.1", dev: "eth0" }
      ],
      vlans: [{ id: 10, parent: "eth0", name: "eth0.10" }]
    },
    {
      nodeId: "b",
      ok: true,
      routes: [
        { destination: "default", via: "10.0.0.1", dev: "eth0" },
        { destination: "10.20.0.0/16", via: "10.0.0.2", dev: "eth1" }
      ],
      vlans: [
        { id: 10, parent: "eth0", name: "eth0.10" },
        { id: 20, parent: "eth1", name: "eth1.20" }
      ]
    }
  ]);
  assert.deepEqual(routeCompare.comparisonSummary(comparison), {
    activeCount: 2,
    comparable: true,
    truncated: false,
    routes: {
      common: 1,
      different: 2,
      missing: 2,
      total: 3,
      truncated: false
    },
    vlans: {
      common: 1,
      different: 1,
      missing: 1,
      total: 2,
      truncated: false
    }
  });

  const keys = routeCompare.comparisonKeySets({
    routes: {
      rows: [
        { key: " default|10.0.0.1|eth0|100 " },
        { key: "10.10.0.0/16|10.0.0.1|eth0|50" },
        { key: "default|10.0.0.1|eth0|100" },
        { key: "" }
      ]
    },
    vlans: {
      rows: [
        { key: "10|eth0|eth0.10" },
        { key: "10|eth0|eth0.10" },
        { key: "20|eth1|eth1.20" }
      ]
    }
  });
  assert.deepEqual(keys, {
    routeKeys: [
      "default|10.0.0.1|eth0|100",
      "10.10.0.0/16|10.0.0.1|eth0|50"
    ],
    vlanKeys: ["10|eth0|eth0.10", "20|eth1|eth1.20"],
    truncated: false
  });

  const delta = routeCompare.compareComparisonKeys(
    {
      routeKeys: ["default|10.0.0.1|eth0|100", "10.10.0.0/16|10.0.0.1|eth0|50"],
      vlanKeys: ["10|eth0|eth0.10", "20|eth1|eth1.20"]
    },
    {
      routeKeys: [
        "default|10.0.0.1|eth0|100",
        "10.30.0.0/16|10.0.0.3|eth2|70",
        "10.40.0.0/16|10.0.0.3|eth2|80"
      ],
      vlanKeys: [
        "20|eth1|eth1.20",
        "30|eth2|eth2.30",
        "40|eth3|eth3.40",
        "50|eth4|eth4.50"
      ]
    }
  );
  assert.deepEqual(delta, {
    addedRoutes: 2,
    removedRoutes: 1,
    addedVlans: 3,
    removedVlans: 1,
    changed: true
  });
  assert.deepEqual(
    routeCompare.compareComparisonKeys(
      { routeKeys: ["a"], vlanKeys: ["10|eth0|vlan10"] },
      { routeKeys: ["a"], vlanKeys: ["10|eth0|vlan10"] }
    ),
    {
      addedRoutes: 0,
      removedRoutes: 0,
      addedVlans: 0,
      removedVlans: 0,
      changed: false
    }
  );
  assert.deepEqual(
    routeCompare.comparisonSummary({
      activeCount: -4,
      comparable: "yes",
      routes: { common: -2, different: Number.NaN }
    }),
    {
      activeCount: 0,
      comparable: false,
      truncated: false,
      routes: {
        common: 0,
        different: 0,
        missing: 0,
        total: 0,
        truncated: false
      },
      vlans: {
        common: 0,
        different: 0,
        missing: 0,
        total: 0,
        truncated: false
      }
    }
  );
});

test("route compare computes common, different, missing and failed nodes", () => {
  const result = routeCompare.buildRouteComparison([
    {
      nodeId: "a",
      name: "Node A",
      ok: true,
      backend: "netplan",
      routes: [
        { destination: "default", via: "10.0.0.1", dev: "eth0" },
        { destination: "10.0.0.0/8", via: "10.0.0.1", dev: "eth0", metric: 100 }
      ],
      vlans: [{ id: 10, parent: "eth0", name: "eth0.10" }]
    },
    {
      nodeId: "b",
      name: "Node B",
      ok: true,
      backend: "networkmanager",
      routes: [
        { destination: "10.0.0.0/8", gateway: "10.0.0.1", device: "eth0", metric: 100 },
        { destination: "172.16.0.0/12", via: "10.0.0.2", dev: "eth1" }
      ],
      vlans: [{ id: 10, parent: "eth0", name: "eth0.10" }]
    },
    { nodeId: "c", name: "Node C", ok: false, error: "timeout" }
  ]);
  assert.equal(result.ok, true);
  assert.equal(result.nodes.length, 3);
  assert.equal(result.nodes[2].error, "timeout");
  assert.equal(result.activeCount, 2);
  assert.equal(result.comparable, true);
  assert.equal(result.routes.common, 1);
  assert.equal(result.routes.different, 2);
  assert.equal(result.routes.missing, 2);
  assert.equal(result.vlans.common, 1);
  const different = result.routes.rows.filter((row) => row.kind === "different");
  assert.equal(different.length, 2);
  assert.equal(different[0].presence.c, null);
  assert.equal(
    different.some((row) => row.presence.a === true && row.presence.b === false),
    true
  );

  const single = routeCompare.buildRouteComparison([
    {
      nodeId: "a",
      ok: true,
      routes: [{ destination: "default", via: "10.0.0.1", dev: "eth0" }]
    },
    { nodeId: "b", ok: false, error: "offline" }
  ]);
  assert.equal(single.comparable, false);
  assert.equal(single.routes.rows[0].kind, "single");
  assert.match(routeCompare.formatRouteCompareSummary(result), /路由：共同 1 · 差异 2 · 缺失 2/);
});

test("route compare truncates deterministically and prioritizes differences", () => {
  const routes = [];
  for (let index = 0; index < 10; index += 1) {
    routes.push({
      destination: `10.${index}.0.0/16`,
      via: "10.0.0.1",
      dev: "eth0"
    });
  }
  const result = routeCompare.buildRouteComparison([
    {
      nodeId: "a",
      ok: true,
      routes: [{ destination: "192.168.0.0/16", via: "10.0.0.9", dev: "eth9" }, ...routes]
    },
    { nodeId: "b", ok: true, routes }
  ], { maxItems: 3 });
  assert.equal(result.routes.total, 11);
  assert.equal(result.routes.rows.length, 3);
  assert.equal(result.routes.truncated, true);
  assert.equal(result.truncated, true);
  assert.equal(result.routes.rows[0].kind, "different");
});

test("local service exposes multi-node route comparison route", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-route-compare-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const calls = [];
  const outputFor = (name) => {
    const common = [
      "__OD_BACKEND__",
      name === "Node A" ? "netplan" : "networkmanager",
      "__OD_VLANS__",
      "5: eth0.10@eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc noqueue state UP mode DEFAULT group default",
      "    link/ether 00:11:22:33:44:55 brd ff:ff:ff:ff:ff:ff promiscuity 0",
      "    vlan protocol 802.1Q id 10 <REORDER_HDR>",
      "__OD_ROUTES__",
      "default via 10.0.0.1 dev eth0 proto dhcp metric 100",
      "10.20.0.0/16 via 10.0.0.1 dev eth0 metric 50"
    ];
    if (name === "Node A") {
      common.push("10.10.0.0/16 via 10.0.0.1 dev eth0");
    } else {
      common.push("10.30.0.0/16 via 10.0.0.2 dev eth1");
    }
    return common.join("\n");
  };
  const service = createLocalService({
    dataDir,
    composeScheduler: { autoStart: false },
    sshBackend: {
      async runCommand(machine, command) {
        calls.push({ name: machine.name, command });
        if (machine.name === "Node C") {
          return {
            ok: false,
            exitCode: 1,
            stdout: "",
            stderr: "ssh connection timed out",
            timedOut: false,
            durationMs: 5
          };
        }
        return {
          ok: true,
          exitCode: 0,
          stdout: outputFor(machine.name),
          stderr: "",
          timedOut: false,
          durationMs: 7
        };
      }
    }
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  const token = ports.accessToken;
  const addNode = async (name, ip) => {
    const added = await request(ports.multiPort, token, "/node/add", {
      name,
      ip,
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret",
      statusState: "online",
      lastCheckedAt: Date.now()
    });
    assert.equal(added.code, 200);
    return added.data.id;
  };
  const nodeA = await addNode("Node A", "192.0.2.101");
  const nodeB = await addNode("Node B", "192.0.2.102");
  const nodeC = await addNode("Node C", "192.0.2.103");

  const invalid = await request(ports.multiPort, token, "/node/system/routeCompare", {
    ids: [nodeA]
  });
  assert.equal(invalid.code, 400);

  const missing = await request(ports.multiPort, token, "/node/system/routeCompare", {
    ids: [nodeA, "missing-node"]
  });
  assert.equal(missing.code, 404);

  const compared = await request(ports.multiPort, token, "/node/system/routeCompare", {
    ids: [nodeA, nodeB, nodeC]
  });
  assert.equal(compared.code, 200);
  const data = compared.data;
  assert.equal(data.ok, true);
  assert.equal(data.nodes.length, 3);
  assert.equal(data.activeCount, 2);
  assert.equal(data.nodes.find((node) => node.nodeId === nodeC).ok, false);
  assert.match(data.nodes.find((node) => node.nodeId === nodeC).error, /timed out/);
  assert.equal(data.routes.common, 2);
  assert.equal(data.routes.different, 2);
  assert.equal(data.vlans.common, 1);
  assert.equal(calls.filter((call) => call.command.includes("__OD_ROUTES__")).length, 3);
});

test("route compare saves initial, duplicate and changed snapshots with trends", async (context) => {
  const dataDir = tempRouteDir(context);
  const routeBackend = createRouteBackend({
    "Node A": {
      backend: "netplan",
      routes: [
        "default via 10.0.0.1 dev eth0 metric 100",
        "10.10.0.0/16 via 10.0.0.1 dev eth0 metric 50"
      ],
      vlans: [{ id: 10, parent: "eth0", name: "eth0.10" }]
    },
    "Node B": {
      backend: "networkmanager",
      routes: [
        "default via 10.0.0.1 dev eth0 metric 100",
        "10.20.0.0/16 via 10.0.0.2 dev eth1 metric 60"
      ],
      vlans: [{ id: 20, parent: "eth1", name: "eth1.20" }]
    },
    "Node C": {
      backend: "networkmanager",
      routes: ["192.168.50.0/24 via 10.0.0.3 dev eth2"]
    }
  });
  const { ports, token } = await startRouteService(
    context,
    dataDir,
    routeBackend
  );
  const nodeA = await addRouteMachine(ports.multiPort, token, "Node A", "192.0.2.101");
  const nodeB = await addRouteMachine(ports.multiPort, token, "Node B", "192.0.2.102");
  const nodeC = await addRouteMachine(ports.multiPort, token, "Node C", "192.0.2.103");
  const dataFile = path.join(dataDir, "orbit-data.json");

  const initial = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompare",
    { ids: [nodeB, nodeA], save: true }
  );
  assert.equal(initial.code, 200);
  assert.equal(initial.data.snapshotCreated, true);
  assert.equal(initial.data.snapshotDuplicate, false);
  assert.deepEqual(initial.data.snapshot.nodeIds, [nodeA, nodeB].sort());
  assert.deepEqual(initial.data.trend, {
    hasPrevious: false,
    previousId: "",
    previousAt: null,
    addedRoutes: 0,
    removedRoutes: 0,
    addedVlans: 0,
    removedVlans: 0,
    changed: false
  });
  const firstSnapshot = initial.data.snapshot;
  assert.match(firstSnapshot.id, /^route_compare_[0-9a-f-]{36}$/);
  assert.match(firstSnapshot.signature, /^[0-9a-f]{64}$/);
  assert.equal(Object.hasOwn(firstSnapshot, "routeKeys"), false);
  assert.equal(Object.hasOwn(firstSnapshot, "vlanKeys"), false);
  assert.deepEqual(
    Object.keys(firstSnapshot).sort(),
    ["createdAt", "delta", "id", "nodeIds", "nodes", "signature", "summary"]
  );
  assert.deepEqual(firstSnapshot.delta, {
    addedRoutes: 0,
    removedRoutes: 0,
    addedVlans: 0,
    removedVlans: 0,
    changed: false
  });
  assert.deepEqual(firstSnapshot.summary, {
    activeCount: 2,
    comparable: true,
    truncated: false,
    routes: {
      common: 1,
      different: 2,
      missing: 2,
      total: 3,
      truncated: false
    },
    vlans: {
      common: 0,
      different: 2,
      missing: 2,
      total: 2,
      truncated: false
    }
  });
  assert.equal(firstSnapshot.nodes.length, 2);
  for (const node of firstSnapshot.nodes) {
    assert.deepEqual(
      Object.keys(node).sort(),
      [
        "backend", "error", "name", "nodeId", "ok", "routeCount",
        "status", "vlanCount"
      ]
    );
    assert.equal(node.ok, true);
    assert.equal(node.routeCount, 2);
    assert.equal(node.vlanCount, 1);
  }
  assert.equal(
    firstSnapshot.nodes.find((node) => node.nodeId === nodeA).backend,
    "netplan"
  );
  let raw = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  assert.equal(raw.routeCompareSnapshots.length, 1);
  assert.equal(raw.routeCompareSnapshots[0].routeKeys.length, 3);
  assert.equal(raw.routeCompareSnapshots[0].vlanKeys.length, 2);

  const duplicate = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompare",
    { ids: [nodeA, nodeB], save: true }
  );
  assert.equal(duplicate.code, 200);
  assert.equal(duplicate.data.snapshotCreated, false);
  assert.equal(duplicate.data.snapshotDuplicate, true);
  assert.deepEqual(duplicate.data.snapshot, firstSnapshot);
  assert.deepEqual(duplicate.data.trend, {
    hasPrevious: true,
    previousId: firstSnapshot.id,
    previousAt: firstSnapshot.createdAt,
    addedRoutes: 0,
    removedRoutes: 0,
    addedVlans: 0,
    removedVlans: 0,
    changed: false
  });
  raw = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  assert.equal(raw.routeCompareSnapshots.length, 1);

  routeBackend.set("Node A", {
    backend: "netplan",
    routes: [
      "default via 10.0.0.1 dev eth0 metric 100",
      "10.30.0.0/16 via 10.0.0.3 dev eth2 metric 70"
    ],
    vlans: [{ id: 30, parent: "eth2", name: "eth2.30" }]
  });
  await delay();
  const changed = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompare",
    { ids: [nodeA, nodeB], save: true }
  );
  assert.equal(changed.code, 200);
  assert.equal(changed.data.snapshotCreated, true);
  assert.equal(changed.data.snapshotDuplicate, false);
  assert.notEqual(changed.data.snapshot.id, firstSnapshot.id);
  assert.notEqual(changed.data.snapshot.signature, firstSnapshot.signature);
  assert.match(changed.data.snapshot.signature, /^[0-9a-f]{64}$/);
  assert.deepEqual(changed.data.trend, {
    hasPrevious: true,
    previousId: firstSnapshot.id,
    previousAt: firstSnapshot.createdAt,
    addedRoutes: 1,
    removedRoutes: 1,
    addedVlans: 1,
    removedVlans: 1,
    changed: true
  });
  assert.deepEqual(changed.data.snapshot.delta, {
    addedRoutes: 1,
    removedRoutes: 1,
    addedVlans: 1,
    removedVlans: 1,
    changed: true
  });
  assert.equal(Object.hasOwn(changed.data.snapshot, "routeKeys"), false);
  assert.equal(Object.hasOwn(changed.data.snapshot, "vlanKeys"), false);

  raw = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  assert.deepEqual(
    raw.routeCompareSnapshots.map((snapshot) => snapshot.id),
    [changed.data.snapshot.id, firstSnapshot.id]
  );
  assert.deepEqual(raw.routeCompareSnapshots[1].delta, {
    addedRoutes: 0,
    removedRoutes: 0,
    addedVlans: 0,
    removedVlans: 0,
    changed: false
  });
  assert.equal(raw.routeCompareSnapshots[0].routeKeys.length, 3);
  assert.equal(raw.routeCompareSnapshots[0].vlanKeys.length, 2);

  const listed = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "list" }
  );
  assert.equal(listed.code, 200);
  assert.equal(listed.data.limit, 40);
  assert.equal(listed.data.machineId, nodeA);
  assert.deepEqual(
    listed.data.snapshots.map((snapshot) => snapshot.id),
    [changed.data.snapshot.id, firstSnapshot.id]
  );
  assert.deepEqual(listed.data.snapshots[1], firstSnapshot);
  for (const snapshot of listed.data.snapshots) {
    assert.equal(Object.hasOwn(snapshot, "routeKeys"), false);
    assert.equal(Object.hasOwn(snapshot, "vlanKeys"), false);
  }

  const sameSet = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompare",
    { ids: [nodeB, nodeA] }
  );
  assert.equal(sameSet.data.trend.hasPrevious, true);
  assert.equal(sameSet.data.trend.previousId, changed.data.snapshot.id);
  assert.equal(sameSet.data.trend.changed, false);

  const otherSet = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompare",
    { ids: [nodeB, nodeC], save: true }
  );
  assert.equal(otherSet.code, 200);
  assert.equal(otherSet.data.trend.hasPrevious, false);
  assert.equal(otherSet.data.snapshotCreated, true);
  assert.equal(otherSet.data.snapshotDuplicate, false);
  assert.notEqual(otherSet.data.snapshot.id, changed.data.snapshot.id);
  assert.deepEqual(otherSet.data.snapshot.nodeIds, [nodeB, nodeC].sort());
  assert.deepEqual(otherSet.data.snapshot.delta, {
    addedRoutes: 0,
    removedRoutes: 0,
    addedVlans: 0,
    removedVlans: 0,
    changed: false
  });

  const listedAfterOtherSet = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "list" }
  );
  assert.deepEqual(
    listedAfterOtherSet.data.snapshots.map((snapshot) => snapshot.id),
    [changed.data.snapshot.id, firstSnapshot.id]
  );
});

test("route compare snapshot lists, deletes and clears only the selected node scope", async (context) => {
  const dataDir = tempRouteDir(context);
  const routeBackend = createRouteBackend({
    "Node A": { routes: ["default via 10.0.0.1 dev eth0"] },
    "Node B": { routes: ["default via 10.0.0.1 dev eth0"] },
    "Node C": { routes: ["default via 10.0.0.1 dev eth0"] }
  });
  const { ports, token } = await startRouteService(
    context,
    dataDir,
    routeBackend
  );
  const nodeA = await addRouteMachine(ports.multiPort, token, "Node A", "192.0.2.111");
  const nodeB = await addRouteMachine(ports.multiPort, token, "Node B", "192.0.2.112");
  const nodeC = await addRouteMachine(ports.multiPort, token, "Node C", "192.0.2.113");
  const saveSet = async (ids) => {
    const result = await request(
      ports.multiPort,
      token,
      "/node/system/routeCompare",
      { ids, save: true }
    );
    assert.equal(result.code, 200);
    assert.equal(result.data.snapshotCreated, true);
    return result.data.snapshot;
  };

  const snapshotAB = await saveSet([nodeA, nodeB]);
  await delay();
  const snapshotAC = await saveSet([nodeA, nodeC]);
  await delay();
  const snapshotBC = await saveSet([nodeB, nodeC]);

  const listedA = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "list" }
  );
  assert.equal(listedA.code, 200);
  assert.equal(listedA.data.ok, true);
  assert.equal(listedA.data.limit, 40);
  assert.equal(listedA.data.machineId, nodeA);
  assert.deepEqual(
    listedA.data.snapshots.map((snapshot) => snapshot.id),
    [snapshotAC.id, snapshotAB.id]
  );
  assert.deepEqual(
    listedA.data.snapshots.map((snapshot) => snapshot.createdAt),
    [snapshotAC.createdAt, snapshotAB.createdAt]
  );
  assert.equal(
    listedA.data.snapshots[0].createdAt > listedA.data.snapshots[1].createdAt,
    true
  );
  for (const snapshot of listedA.data.snapshots) {
    assert.equal(Object.hasOwn(snapshot, "routeKeys"), false);
    assert.equal(Object.hasOwn(snapshot, "vlanKeys"), false);
  }

  const getListedA = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "list" },
    "GET"
  );
  assert.equal(getListedA.code, 200);
  assert.deepEqual(getListedA.data, listedA.data);
  const defaultActionA = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA }
  );
  assert.deepEqual(defaultActionA.data, listedA.data);

  const listedB = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeB, action: "list" }
  );
  assert.deepEqual(
    listedB.data.snapshots.map((snapshot) => snapshot.id),
    [snapshotBC.id, snapshotAB.id]
  );
  const listedC = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeC, action: "list" }
  );
  assert.deepEqual(
    listedC.data.snapshots.map((snapshot) => snapshot.id),
    [snapshotBC.id, snapshotAC.id]
  );

  const missingConfirm = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "delete", snapshotId: snapshotAB.id }
  );
  assert.equal(missingConfirm.code, 400);
  const invalidSnapshotId = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "delete", snapshotId: "route_compare_invalid", confirm: true }
  );
  assert.equal(invalidSnapshotId.code, 400);
  const missingSnapshot = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    {
      id: nodeA,
      action: "delete",
      snapshotId: "route_compare_00000000-0000-4000-8000-000000000000",
      confirm: true
    }
  );
  assert.equal(missingSnapshot.code, 404);
  const foreignSnapshot = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "delete", snapshotId: snapshotBC.id, confirm: true }
  );
  assert.equal(foreignSnapshot.code, 404);
  assert.equal(
    (await request(
      ports.multiPort,
      token,
      "/node/system/routeCompareSnapshots",
      { id: nodeA, action: "list" }
    )).data.snapshots.length,
    2
  );

  const deleted = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "delete", snapshotId: snapshotAB.id, confirm: true }
  );
  assert.equal(deleted.code, 200);
  assert.deepEqual(deleted.data, {
    ok: true,
    deleted: true,
    snapshotId: snapshotAB.id,
    machineId: nodeA
  });
  assert.deepEqual(
    (await request(
      ports.multiPort,
      token,
      "/node/system/routeCompareSnapshots",
      { id: nodeA, action: "list" }
    )).data.snapshots.map((snapshot) => snapshot.id),
    [snapshotAC.id]
  );

  const unconfirmedClear = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "clear" }
  );
  assert.equal(unconfirmedClear.code, 400);
  const cleared = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "clear", confirm: true }
  );
  assert.equal(cleared.code, 200);
  assert.deepEqual(cleared.data, {
    ok: true,
    cleared: 1,
    remaining: 1,
    machineId: nodeA
  });
  assert.deepEqual(
    (await request(
      ports.multiPort,
      token,
      "/node/system/routeCompareSnapshots",
      { id: nodeA, action: "list" }
    )).data.snapshots,
    []
  );
  assert.deepEqual(
    (await request(
      ports.multiPort,
      token,
      "/node/system/routeCompareSnapshots",
      { id: nodeB, action: "list" }
    )).data.snapshots.map((snapshot) => snapshot.id),
    [snapshotBC.id]
  );
  const invalidAction = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "unknown" }
  );
  assert.equal(invalidAction.code, 400);
  const persisted = JSON.parse(
    fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8")
  );
  assert.deepEqual(
    persisted.routeCompareSnapshots.map((snapshot) => snapshot.id),
    [snapshotBC.id]
  );
});

test("route compare snapshots retain signatures, deltas and history after restart", async (context) => {
  const dataDir = tempRouteDir(context);
  const routeBackend = createRouteBackend({
    "Node A": {
      backend: "netplan",
      routes: [
        "default via 10.0.0.1 dev eth0 metric 100",
        "10.10.0.0/16 via 10.0.0.1 dev eth0 metric 50"
      ],
      vlans: [{ id: 10, parent: "eth0", name: "eth0.10" }]
    },
    "Node B": {
      backend: "networkmanager",
      routes: [
        "default via 10.0.0.1 dev eth0 metric 100",
        "10.20.0.0/16 via 10.0.0.2 dev eth1 metric 60"
      ],
      vlans: [{ id: 20, parent: "eth1", name: "eth1.20" }]
    }
  });
  const firstService = await startRouteService(context, dataDir, routeBackend);
  const nodeA = await addRouteMachine(
    firstService.ports.multiPort,
    firstService.token,
    "Node A",
    "192.0.2.121"
  );
  const nodeB = await addRouteMachine(
    firstService.ports.multiPort,
    firstService.token,
    "Node B",
    "192.0.2.122"
  );
  const first = await request(
    firstService.ports.multiPort,
    firstService.token,
    "/node/system/routeCompare",
    { ids: [nodeA, nodeB], save: true }
  );
  assert.equal(first.code, 200);

  routeBackend.set("Node A", {
    backend: "netplan",
    routes: [
      "default via 10.0.0.1 dev eth0 metric 100",
      "10.10.0.0/16 via 10.0.0.1 dev eth0 metric 50",
      "10.30.0.0/16 via 10.0.0.3 dev eth2 metric 70"
    ],
    vlans: [
      { id: 10, parent: "eth0", name: "eth0.10" },
      { id: 30, parent: "eth2", name: "eth2.30" }
    ]
  });
  await delay();
  const second = await request(
    firstService.ports.multiPort,
    firstService.token,
    "/node/system/routeCompare",
    { ids: [nodeA, nodeB], save: true }
  );
  assert.equal(second.code, 200);
  assert.deepEqual(second.data.snapshot.delta, {
    addedRoutes: 1,
    removedRoutes: 0,
    addedVlans: 1,
    removedVlans: 0,
    changed: true
  });
  const beforeRestart = await request(
    firstService.ports.multiPort,
    firstService.token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "list" }
  );
  assert.equal(beforeRestart.data.snapshots.length, 2);
  await firstService.ports.close();

  const restarted = await startRouteService(context, dataDir, routeBackend);
  const afterRestart = await request(
    restarted.ports.multiPort,
    restarted.token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "list" }
  );
  assert.equal(afterRestart.code, 200);
  assert.deepEqual(afterRestart.data, beforeRestart.data);
  assert.equal(
    afterRestart.data.snapshots[0].signature,
    second.data.snapshot.signature
  );
  assert.deepEqual(afterRestart.data.snapshots[0].delta, {
    addedRoutes: 1,
    removedRoutes: 0,
    addedVlans: 1,
    removedVlans: 0,
    changed: true
  });
  assert.equal(
    afterRestart.data.snapshots[1].signature,
    first.data.snapshot.signature
  );

  const comparedAfterRestart = await request(
    restarted.ports.multiPort,
    restarted.token,
    "/node/system/routeCompare",
    { ids: [nodeB, nodeA] }
  );
  assert.equal(comparedAfterRestart.code, 200);
  assert.equal(comparedAfterRestart.data.trend.hasPrevious, true);
  assert.equal(
    comparedAfterRestart.data.trend.previousId,
    second.data.snapshot.id
  );
  assert.equal(comparedAfterRestart.data.trend.changed, false);
  assert.equal(comparedAfterRestart.data.trend.addedRoutes, 0);
  assert.equal(comparedAfterRestart.data.trend.removedRoutes, 0);
  assert.equal(comparedAfterRestart.data.trend.addedVlans, 0);
  assert.equal(comparedAfterRestart.data.trend.removedVlans, 0);

  const persisted = JSON.parse(
    fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8")
  );
  assert.equal(persisted.routeCompareSnapshots.length, 2);
  assert.equal(persisted.routeCompareSnapshots[0].routeKeys.length, 4);
  assert.equal(persisted.routeCompareSnapshots[0].vlanKeys.length, 3);
  assert.match(persisted.routeCompareSnapshots[0].signature, /^[0-9a-f]{64}$/);
});

test("route compare legacy state migrates to an empty snapshot array", async (context) => {
  const dataDir = tempRouteDir(
    context,
    "orbitdesk-route-compare-migrate-"
  );
  const routeBackend = createRouteBackend();
  const initial = await startRouteService(context, dataDir, routeBackend);
  const legacyNodeId = await addRouteMachine(
    initial.ports.multiPort,
    initial.token,
    "Legacy Node",
    "192.0.2.125"
  );
  await initial.ports.close();
  const dataFile = path.join(dataDir, "orbit-data.json");
  const legacy = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  delete legacy.routeCompareSnapshots;
  fs.writeFileSync(dataFile, JSON.stringify(legacy, null, 2));
  const restarted = await startRouteService(context, dataDir, routeBackend);
  const listed = await request(
    restarted.ports.multiPort,
    restarted.token,
    "/node/system/routeCompareSnapshots",
    { id: legacyNodeId, action: "list" }
  );
  assert.equal(listed.code, 200);
  assert.deepEqual(listed.data.snapshots, []);
  const cleared = await request(
    restarted.ports.multiPort,
    restarted.token,
    "/node/system/routeCompareSnapshots",
    { id: legacyNodeId, action: "clear", confirm: true }
  );
  assert.equal(cleared.code, 200);
  assert.equal(cleared.data.cleared, 0);
  assert.equal(cleared.data.remaining, 0);
  const persisted = JSON.parse(
    fs.readFileSync(dataFile, "utf8")
  );
  assert.deepEqual(persisted.routeCompareSnapshots, []);
});

test("route compare saves retain only the newest 40 snapshots", async (context) => {
  const dataDir = tempRouteDir(
    context,
    "orbitdesk-route-compare-limit-"
  );
  const routeBackend = createRouteBackend({
    "Node A": { routes: ["default via 10.0.0.1 dev eth0"] },
    "Node B": { routes: ["default via 10.0.0.1 dev eth0"] }
  });
  const { ports, token } = await startRouteService(
    context,
    dataDir,
    routeBackend
  );
  const nodeA = await addRouteMachine(ports.multiPort, token, "Node A", "192.0.2.131");
  const nodeB = await addRouteMachine(ports.multiPort, token, "Node B", "192.0.2.132");
  const createdIds = [];
  for (let index = 0; index < 43; index += 1) {
    routeBackend.set("Node A", {
      routes: [
        "default via 10.0.0.1 dev eth0",
        `10.${index + 1}.0.0/16 via 10.0.0.1 dev eth0 metric ${index + 10}`
      ]
    });
    const saved = await request(
      ports.multiPort,
      token,
      "/node/system/routeCompare",
      { ids: [nodeA, nodeB], save: true }
    );
    assert.equal(saved.code, 200);
    assert.equal(saved.data.snapshotCreated, true);
    assert.equal(saved.data.snapshotDuplicate, false);
    assert.equal(saved.data.trend.hasPrevious, index > 0);
    if (index > 0) {
      assert.equal(saved.data.trend.previousId, createdIds[index - 1]);
      assert.equal(saved.data.trend.addedRoutes, 1);
      assert.equal(saved.data.trend.removedRoutes, 1);
      assert.equal(saved.data.trend.changed, true);
    }
    createdIds.push(saved.data.snapshot.id);
  }

  const expectedIds = createdIds.slice(-40).reverse();
  const listed = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompareSnapshots",
    { id: nodeA, action: "list" }
  );
  assert.equal(listed.code, 200);
  assert.equal(listed.data.limit, 40);
  assert.deepEqual(
    listed.data.snapshots.map((snapshot) => snapshot.id),
    expectedIds
  );
  const persisted = JSON.parse(
    fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8")
  );
  assert.deepEqual(
    persisted.routeCompareSnapshots.map((snapshot) => snapshot.id),
    expectedIds
  );
});

test("route compare snapshot normalization caps node and key collections", async (context) => {
  const dataDir = tempRouteDir(
    context,
    "orbitdesk-route-compare-normalize-"
  );
  const makeId = (index) =>
    `route_compare_${String(index).padStart(8, "0")}-0000-4000-8000-000000000000`;
  const routeKeys = Array.from(
    { length: 520 },
    (_item, index) => `10.${index}.0.0/16|10.0.0.1|eth0|${index}`
  );
  const vlanKeys = Array.from(
    { length: 520 },
    (_item, index) => `${index % 4095}|eth0|eth0.${index % 4095}`
  );
  const nodes = Array.from({ length: 10 }, (_item, index) => ({
    nodeId: `node-${index}`,
    name: `Node ${index}`,
    status: "online",
    ok: true,
    backend: "netplan",
    error: "",
    routeCount: 520 - index,
    vlanCount: 510 - index
  }));
  const validSeed = {
    id: makeId(0),
    createdAt: 5000,
    nodeIds: ["node-0", "node-1"],
    nodes,
    summary: {
      activeCount: 2,
      comparable: true,
      truncated: false,
      routes: {
        common: 1,
        different: 2,
        missing: 2,
        total: 3,
        truncated: false
      },
      vlans: {
        common: 0,
        different: 2,
        missing: 2,
        total: 2,
        truncated: false
      }
    },
    routeKeys,
    vlanKeys,
    signature: "a".repeat(64),
    delta: {
      addedRoutes: 1,
      removedRoutes: 2,
      addedVlans: 3,
      removedVlans: 4,
      changed: false
    }
  };
  const secondValidSeed = {
    ...validSeed,
    id: makeId(1),
    createdAt: 4000,
    nodes: nodes.slice(0, 2),
    routeKeys: routeKeys.slice(0, 2),
    vlanKeys: vlanKeys.slice(0, 2),
    signature: "b".repeat(64),
    delta: {
      addedRoutes: 0,
      removedRoutes: 0,
      addedVlans: 0,
      removedVlans: 0,
      changed: false
    }
  };
  const invalidIdSeed = {
    ...secondValidSeed,
    id: "bad-snapshot-id",
    createdAt: 3000
  };
  const singleNodeSeed = {
    ...secondValidSeed,
    id: makeId(2),
    createdAt: 2000,
    nodeIds: ["node-0"]
  };
  const tooManyNodesSeed = {
    ...secondValidSeed,
    id: makeId(3),
    createdAt: 1000,
    nodeIds: Array.from({ length: 9 }, (_item, index) => `node-${index}`)
  };
  fs.writeFileSync(
    path.join(dataDir, "orbit-data.json"),
    JSON.stringify({
      schema: 1,
      machines: [],
      routeCompareSnapshots: [
        validSeed,
        invalidIdSeed,
        singleNodeSeed,
        tooManyNodesSeed,
        secondValidSeed
      ],
      settings: {
        autoRefresh: true,
        autoRefreshConfigured: true
      }
    })
  );

  const routeBackend = createRouteBackend();
  await startRouteService(context, dataDir, routeBackend);
  const persisted = JSON.parse(
    fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8")
  );
  assert.deepEqual(
    persisted.routeCompareSnapshots.map((snapshot) => snapshot.id),
    [validSeed.id, secondValidSeed.id]
  );
  const normalized = persisted.routeCompareSnapshots[0];
  assert.equal(normalized.nodes.length, 8);
  assert.equal(normalized.routeKeys.length, 500);
  assert.equal(normalized.vlanKeys.length, 500);
  assert.equal(normalized.routeKeys[0], routeKeys[0]);
  assert.equal(normalized.routeKeys[499], routeKeys[499]);
  assert.equal(normalized.vlanKeys[0], vlanKeys[0]);
  assert.equal(normalized.vlanKeys[499], vlanKeys[499]);
  assert.equal("routeKeys" in normalized, true);
  assert.equal("vlanKeys" in normalized, true);
  assert.deepEqual(normalized.delta, {
    addedRoutes: 1,
    removedRoutes: 2,
    addedVlans: 3,
    removedVlans: 4,
    changed: true
  });
});

test("route compare rejects invalid node sets without creating snapshots and caps save nodes at eight", async (context) => {
  const dataDir = tempRouteDir(
    context,
    "orbitdesk-route-compare-boundary-"
  );
  const routeBackend = createRouteBackend();
  const { ports, token } = await startRouteService(
    context,
    dataDir,
    routeBackend
  );
  const nodeIds = [];
  for (let index = 0; index < 9; index += 1) {
    nodeIds.push(await addRouteMachine(
      ports.multiPort,
      token,
      `Node ${index + 1}`,
      `192.0.2.${140 + index}`
    ));
  }
  const dataFile = path.join(dataDir, "orbit-data.json");
  const snapshotIds = () => JSON.parse(
    fs.readFileSync(dataFile, "utf8")
  ).routeCompareSnapshots.map((snapshot) => snapshot.id);

  const invalidCases = [
    [{ ids: [nodeIds[0]], save: true }, 400],
    [{ ids: [nodeIds[0], nodeIds[0]], save: true }, 400],
    [{ ids: [], save: true }, 400],
    [{ ids: [nodeIds[0], ""], save: true }, 400],
    [{ ids: nodeIds.slice(0, 9), save: true }, 400],
    [{ ids: [nodeIds[0], "missing-node"], save: true }, 404]
  ];
  for (const [payload, expectedCode] of invalidCases) {
    const result = await request(
      ports.multiPort,
      token,
      "/node/system/routeCompare",
      payload
    );
    assert.equal(result.code, expectedCode);
    assert.deepEqual(snapshotIds(), []);
  }

  const eightNodes = nodeIds.slice(0, 8);
  const saved = await request(
    ports.multiPort,
    token,
    "/node/system/routeCompare",
    { ids: eightNodes, save: true }
  );
  assert.equal(saved.code, 200);
  assert.equal(saved.data.snapshotCreated, true);
  assert.equal(saved.data.snapshotDuplicate, false);
  assert.equal(saved.data.snapshot.nodes.length, 8);
  assert.equal(saved.data.snapshot.nodeIds.length, 8);
  assert.deepEqual(saved.data.snapshot.nodeIds, eightNodes.slice().sort());
  assert.deepEqual(snapshotIds(), [saved.data.snapshot.id]);
});

test("route compare renderer helpers escape content and mount updates the matrix", async () => {
  const system = loadSystemModule();
  assert.deepEqual(
    Array.from(system.normalizeRouteCompareSelection(
      ["node-a", "node-x", "node-b", "node-a"],
      ["node-a", "node-b", "node-c"]
    )),
    ["node-a", "node-b"]
  );
  assert.deepEqual(
    Array.from(system.defaultRouteCompareSelection([
      { id: "node-a", status: "offline" },
      { id: "node-b", status: "online" },
      { id: "node-c", status: "online" }
    ], "node-a")),
    ["node-a", "node-b"]
  );
  const hostile = routeCompare.buildRouteComparison([
    {
      nodeId: "a",
      name: '<img src=x onerror="alert(1)">',
      ok: true,
      routes: [{ destination: "<script>alert(2)</script>", via: "10.0.0.1", dev: "eth0" }],
      vlans: [{ id: 10, parent: "eth0", name: "<b>vlan</b>" }]
    },
    {
      nodeId: "b",
      name: "Node B",
      ok: true,
      routes: [{ destination: "10.0.0.0/8", via: "10.0.0.2", dev: "eth1" }],
      vlans: [{ id: 20, parent: "eth1", name: "eth1.20" }]
    }
  ]);
  const markup = system.routeCompareMarkup(hostile, {
    view: "routes",
    onlyDifferences: false
  });
  assert.match(markup, /data-od-route-compare-result/);
  assert.match(markup, /data-od-route-compare-kind="different"/);
  assert.equal(markup.includes("<img"), false);
  assert.equal(markup.includes("<script>"), false);
  assert.match(markup, /&lt;img src=x onerror=/);
  assert.match(markup, /&lt;script&gt;alert\(2\)&lt;\/script&gt;/);
  assert.match(system.formatRouteCompareSummary(hostile), /路由：共同 0 · 差异 2/);

  const calls = [];
  const network = {
    host: "node-a",
    kernel: "Linux",
    interfaces: [{ name: "eth0", state: "up", addresses: [] }],
    dns: { servers: ["1.1.1.1"], search: [], options: [] },
    listeners: [],
    routes: [],
    defaultGateways: []
  };
  const api = {
    multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/system/network") return Promise.resolve(network);
      if (route === "/node/system/routing") {
        return Promise.resolve({ ok: true, backend: "netplan", vlans: [], routes: [] });
      }
      if (route === "/node/system/networkConfig") {
        return Promise.resolve({
          backend: "netplan",
          writable: true,
          interfaces: [],
          configFiles: [],
          backups: []
        });
      }
      if (route === "/node/system/networkProfiles") {
        return Promise.resolve({ ok: true, profiles: [], total: 0 });
      }
      if (route === "/node/list") {
        return Promise.resolve({
          list: [
            { id: "node-a", name: "Node A", statusState: "online" },
            { id: "node-b", name: "Node B", statusState: "online" },
            { id: "node-c", name: "Node C", statusState: "offline" }
          ],
          total: 3
        });
      }
      if (route === "/node/system/routeCompare") {
        return Promise.resolve(hostile);
      }
      return Promise.resolve({ ok: true });
    }
  };
  const host = createHost();
  const win = { data: { systemCenter: {} } };
  const cleanup = system.mountPanel(win, host, baseContext(api));
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await new Promise((resolve) => setTimeout(resolve, 0));
    if (host.innerHTML.includes('data-od-route-compare-node="node-b"')) break;
  }
  assert.match(host.innerHTML, /data-od-route-compare/);
  assert.match(host.innerHTML, /data-od-route-compare-node="node-a"/);
  assert.match(host.innerHTML, /data-od-route-compare-node="node-b"/);
  assert.equal(calls.some((call) => call.route === "/node/system/routeCompare"), false);

  host.listeners.get("click")({
    target: {
      closest: (selector) => selector === "[data-od-route-compare-run]"
        ? {}
        : null
    }
  });
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await new Promise((resolve) => setTimeout(resolve, 0));
    if (host.querySelector("[data-od-route-compare-region]").innerHTML.includes("data-od-route-compare-result")) {
      break;
    }
  }
  const compareCall = calls.find((call) => call.route === "/node/system/routeCompare");
  assert.ok(compareCall);
  assert.deepEqual(Array.from(compareCall.payload.ids), ["node-a", "node-b"]);
  const region = host.querySelector("[data-od-route-compare-region]");
  assert.match(region.innerHTML, /data-od-route-compare-kind="different"/);
  assert.match(region.innerHTML, /data-od-route-compare-result/);
  assert.equal(region.innerHTML.includes("<img"), false);

  host.listeners.get("change")({
    target: {
      matches: (selector) => selector === "[data-od-route-compare-only-diff]",
      checked: true
    }
  });
  assert.equal(
    region.innerHTML.includes('data-od-route-compare-kind="common"'),
    false
  );
  host.listeners.get("click")({
    target: {
      closest: (selector) => selector === "[data-od-route-compare-view]"
        ? { dataset: { odRouteCompareView: "vlans" } }
        : null
    }
  });
  assert.match(region.innerHTML, /data-view="vlans"/);
  cleanup();
});
