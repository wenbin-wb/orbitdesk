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

function routeForm(values = {}) {
  return {
    elements: {
      action: { value: values.action || "add" },
      destination: { value: values.destination || "10.20.0.0/16" },
      gateway: { value: values.gateway || "10.0.0.1" },
      device: { value: values.device || "eth0" },
      metric: { value: values.metric ?? "100" },
      persist: { checked: values.persist !== false }
    }
  };
}

function vlanForm(values = {}) {
  return {
    elements: {
      parent: { value: values.parent || "eth0" },
      vlanId: { value: values.vlanId ?? "10" }
    }
  };
}

function networkApi(calls, options = {}) {
  return {
    multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/system/network") {
        return Promise.resolve({
          host: "node-a",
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
          vlans: options.vlans || [{ name: "eth0.10", id: 10, parent: "eth0", state: "up" }],
          routes: []
        });
      }
      if (route === "/node/system/networkConfig") {
        return Promise.resolve({
          backend: options.backend || "networkmanager",
          writable: options.backend !== "unsupported",
          interfaces: [{ name: "eth0", state: "up", addresses: ["10.0.0.2/24"] }],
          configFiles: [],
          backups: []
        });
      }
      if (route === "/node/system/route") {
        return options.routeHandler
          ? options.routeHandler(payload)
          : Promise.resolve({ ok: true, action: payload.action, backend: options.backend || "networkmanager" });
      }
      if (route === "/node/system/vlan") {
        return Promise.resolve({ ok: true, action: payload.action, backend: options.backend || "networkmanager" });
      }
      if (route === "/node/system/networkProfiles") {
        return Promise.resolve({
          ok: true,
          profiles: options.profiles || [],
          total: (options.profiles || []).length
        });
      }
      if (route === "/node/system/networkProfileCreate") {
        return Promise.resolve({
          ok: true,
          id: "np-test-profile-01",
          profile: {
            id: "np-test-profile-01",
            name: payload.name,
            interfaceName: payload.interface,
            mode: payload.mode,
            address: payload.address,
            prefix: payload.prefix,
            gateway: payload.gateway,
            dns: payload.dns
          }
        });
      }
      if (route === "/node/system/networkProfileDelete") {
        return Promise.resolve({ ok: true, profileId: payload.profileId });
      }
      if (route === "/node/system/networkConfig/apply") {
        return Promise.resolve({ ok: true, applied: true });
      }
      if (route === "/node/system/routeBatch") {
        return options.routeBatchHandler
          ? options.routeBatchHandler(payload)
          : Promise.resolve({
              ok: true,
              total: payload.routes.length,
              succeeded: payload.routes.length,
              failed: 0,
              results: payload.routes.map((route) => ({ ...route, ok: true }))
            });
      }
      return Promise.resolve({ ok: true });
    }
  };
}

test("route and VLAN payload builders validate inputs and backend persistence", () => {
  const system = loadSystemModule();
  const route = system.buildRouteSubmitPayload({
    action: "add",
    destination: "10.20.0.0/16",
    gateway: "10.0.0.1",
    device: "eth0",
    metric: "100",
    persist: true
  }, "networkmanager");
  assert.equal(route.ok, true);
  assert.deepEqual(JSON.parse(JSON.stringify(route.payload)), {
    action: "add",
    destination: "10.20.0.0/16",
    gateway: "10.0.0.1",
    device: "eth0",
    metric: 100,
    persist: true
  });
  const temporary = system.buildRouteSubmitPayload({
    action: "delete",
    destination: "default",
    gateway: "10.0.0.1",
    persist: true
  }, "unsupported");
  assert.equal(temporary.ok, true);
  assert.equal(temporary.payload.persist, false);
  assert.equal(system.buildRouteSubmitPayload({ action: "add", destination: "bad", gateway: "10.0.0.1" }, "netplan").ok, false);
  assert.equal(system.buildRouteSubmitPayload({ action: "add", destination: "10.0.0.0/8" }, "netplan").ok, false);
  assert.equal(system.buildRouteSubmitPayload({ action: "add", destination: "10.0.0.0/8", gateway: "10.0.0.1", metric: 70000 }, "netplan").ok, false);

  const vlan = system.buildVlanSubmitPayload({
    action: "create",
    parent: "eth0",
    vlanId: "10"
  }, "systemd-networkd");
  assert.equal(vlan.ok, true);
  assert.deepEqual(JSON.parse(JSON.stringify(vlan.payload)), {
    action: "create",
    parent: "eth0",
    vlanId: 10
  });
  assert.equal(system.buildVlanSubmitPayload({ action: "create", parent: "eth0", vlanId: 4095 }, "netplan").ok, false);
  const unsupported = system.buildVlanSubmitPayload({ action: "create", parent: "eth0", vlanId: 10 }, "unsupported");
  assert.equal(unsupported.ok, false);
  assert.match(unsupported.error, /未检测到受支持/);
});

test("batch route policy parser and payload builder validate text and mode safely", () => {
  const system = loadSystemModule();
  const parsed = system.normalizeRoutePolicyText(
    "# comment\n10.10.0.0/16 via 10.0.0.1 dev eth0 metric 100\ndelete default via 10.0.0.254\n"
  );
  assert.equal(parsed.ok, true);
  assert.equal(parsed.routes.length, 2);
  assert.equal(parsed.routes[0].action, "add");
  assert.equal(parsed.routes[1].action, "delete");
  assert.equal(
    system.formatRoutePolicyText(parsed.routes),
    "10.10.0.0/16 via 10.0.0.1 dev eth0 metric 100\ndelete default via 10.0.0.254"
  );
  const payload = system.buildRoutePolicyPayload({
    text: "10.10.0.0/16 via 10.0.0.1 dev eth0",
    mode: "delete",
    persist: true
  }, "networkmanager");
  assert.equal(payload.ok, true);
  assert.equal(payload.payload.mode, "delete");
  assert.equal(payload.payload.routes[0].action, "delete");
  assert.equal(payload.payload.persist, true);
  assert.equal(system.buildRoutePolicyPayload({ text: "" }, "networkmanager").ok, false);
  assert.match(system.buildRoutePolicyPayload({
    text: "10.10.0.0/16 via 10.0.0.1\n10.10.0.0/16 via 10.0.0.1"
  }, "networkmanager").error, /重复路由/);
  assert.equal(system.buildRoutePolicyPayload({
    text: "10.10.0.0/16 via 10.0.0.1",
    persist: true
  }, "unsupported").payload.persist, false);
});

test("network panel renders static route and VLAN management and submits confirmed payloads", async () => {
  const system = loadSystemModule();
  const calls = [];
  const notifications = [];
  const api = networkApi(calls);
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(win, host, baseContext(api, {
    tab: "network",
    notify: (message, kind) => notifications.push({ message, kind })
  }));
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(host.innerHTML, /静态路由与 VLAN 管理/);
  assert.match(host.innerHTML, /data-od-route-form/);
  assert.match(host.innerHTML, /data-od-vlan-form/);
  assert.match(host.innerHTML, /data-od-vlan-submit="create"/);
  assert.match(host.innerHTML, /data-od-vlan-submit="delete"/);
  assert.match(host.innerHTML, /od-route-device-options/);

  const submit = host.listeners.get("submit");
  await submit({
    target: {
      closest(selector) {
        return selector === "[data-od-route-form]" ? routeForm() : null;
      }
    },
    preventDefault() {}
  });
  const routeCall = calls.find((call) => call.route === "/node/system/route");
  assert.ok(routeCall);
  assert.equal(routeCall.payload.confirm, true);
  assert.equal(routeCall.payload.destination, "10.20.0.0/16");
  assert.equal(routeCall.payload.metric, 100);
  assert.equal(routeCall.payload.device, "eth0");
  assert.equal(routeCall.payload.persist, true);
  assert.equal(notifications.some((item) => /已添加静态路由/.test(item.message)), true);
  assert.equal(calls.filter((call) => call.route === "/node/system/network").length >= 2, true);

  await submit({
    target: {
      closest(selector) {
        return selector === "[data-od-vlan-form]" ? vlanForm() : null;
      }
    },
    submitter: { dataset: { odVlanSubmit: "create" } },
    preventDefault() {}
  });
  const vlanCall = calls.find((call) => call.route === "/node/system/vlan");
  assert.ok(vlanCall);
  assert.equal(vlanCall.payload.confirm, true);
  assert.equal(vlanCall.payload.action, "create");
  assert.equal(vlanCall.payload.parent, "eth0");
  assert.equal(vlanCall.payload.vlanId, 10);
  assert.equal(notifications.some((item) => /已创建 VLAN/.test(item.message)), true);
  cleanup();
});

test("network management honors confirmation, unsupported backend and prevents overlap", async () => {
  const system = loadSystemModule();
  const calls = [];
  const api = networkApi(calls, { backend: "unsupported", vlans: [] });
  const host = createHost();
  const cleanup = system.mountPanel({ data: {} }, host, baseContext(api, {
    tab: "network",
    confirm: () => false
  }));
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(host.innerHTML, /未检测到 NetworkManager、netplan 或 systemd-networkd/);
  assert.match(host.innerHTML, /name="persist"\s+disabled/);
  assert.match(host.innerHTML, /data-od-vlan-submit="create"[^>]*disabled/);

  const submit = host.listeners.get("submit");
  await submit({
    target: {
      closest(selector) {
        return selector === "[data-od-route-form]" ? routeForm({ persist: true }) : null;
      }
    },
    preventDefault() {}
  });
  assert.equal(calls.some((call) => call.route === "/node/system/route"), false);
  await submit({
    target: {
      closest(selector) {
        return selector === "[data-od-vlan-form]" ? vlanForm() : null;
      }
    },
    submitter: { dataset: { odVlanSubmit: "create" } },
    preventDefault() {}
  });
  assert.equal(calls.some((call) => call.route === "/node/system/vlan"), false);
  assert.match(host.innerHTML, /未检测到受支持/);
  cleanup();
});

test("static route submission prevents duplicate concurrent requests", async () => {
  const system = loadSystemModule();
  const calls = [];
  let release;
  const pending = new Promise((resolve) => {
    release = resolve;
  });
  const api = networkApi(calls, {
    routeHandler: () => pending
  });
  const host = createHost();
  const cleanup = system.mountPanel({ data: {} }, host, baseContext(api, { tab: "network" }));
  await new Promise((resolve) => setTimeout(resolve, 0));
  const submit = host.listeners.get("submit");
  const event = {
    target: {
      closest(selector) {
        return selector === "[data-od-route-form]" ? routeForm() : null;
      }
    },
    preventDefault() {}
  };
  const first = submit(event);
  const second = submit(event);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(calls.filter((call) => call.route === "/node/system/route").length, 1);
  release({ ok: true, action: "add" });
  await Promise.all([first, second]);
  cleanup();
});

test("network panel saves, applies and deletes profiles and submits batch route policy", async () => {
  const system = loadSystemModule();
  const calls = [];
  const notifications = [];
  const api = networkApi(calls, {
    profiles: [{
      id: "np-office-01",
      name: "Office LAN",
      description: "static office",
      backend: "networkmanager",
      interfaceName: "eth0",
      mode: "static",
      address: "10.0.0.20",
      prefix: 24,
      gateway: "10.0.0.1",
      dns: ["1.1.1.1"]
    }]
  });
  const host = createHost();
  const win = { data: {} };
  let profileName = "";
  let routeText = "10.10.0.0/16 via 10.0.0.1 dev eth0\ndelete default via 10.0.0.254";
  host.querySelector = (selector) => {
    if (selector === "[data-od-network-config-form]") {
      return {
        elements: {
          backend: { value: "networkmanager" },
          interface: { value: "eth0" },
          mode: { value: "static" },
          address: { value: "10.0.0.20" },
          prefix: { value: "24" },
          gateway: { value: "10.0.0.1" },
          dns: { value: "1.1.1.1, 8.8.8.8" },
          confirm: { checked: false }
        }
      };
    }
    if (selector === "[data-od-network-profile-save]") {
      return { disabled: false };
    }
    if (selector === "[data-od-network-profiles]") {
      return {
        querySelector: () => null
      };
    }
    return null;
  };
  const cleanup = system.mountPanel(win, host, baseContext(api, {
    tab: "network",
    notify: (message, kind) => notifications.push({ message, kind })
  }));
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(host.innerHTML, /多连接配置档案/);
  assert.match(host.innerHTML, /data-od-network-profiles/);
  assert.match(host.innerHTML, /data-od-network-profile-name/);
  assert.match(host.innerHTML, /data-od-route-policy-form/);
  assert.match(host.innerHTML, /Office LAN/);

  const input = host.listeners.get("input");
  input({
    target: {
      closest: () => null,
      matches: (selector) => selector === "[data-od-network-profile-name]",
      value: "Office Backup"
    }
  });
  await host.listeners.get("click")({
    target: {
      closest: (selector) => selector === "[data-od-network-profile-save]"
        ? { dataset: {} }
        : null
    }
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  const createCall = calls.find((call) => call.route === "/node/system/networkProfileCreate");
  assert.ok(createCall);
  assert.equal(createCall.payload.confirm, true);
  assert.equal(createCall.payload.name, "Office Backup");
  assert.deepEqual(Array.from(createCall.payload.dns), ["1.1.1.1", "8.8.8.8"]);

  await new Promise((resolve) => setTimeout(resolve, 0));
  await host.listeners.get("click")({
    target: {
      closest: (selector) => selector === "[data-od-network-profile-apply]"
        ? { dataset: { odNetworkProfileApply: "np-office-01" } }
        : null
    }
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  const applyCall = calls.find((call) => call.route === "/node/system/networkConfig/apply");
  assert.ok(applyCall);
  assert.equal(applyCall.payload.confirm, true);
  assert.equal(applyCall.payload.interface, "eth0");
  assert.equal(applyCall.payload.address, "10.0.0.20");

  await new Promise((resolve) => setTimeout(resolve, 0));
  await host.listeners.get("click")({
    target: {
      closest: (selector) => selector === "[data-od-network-profile-delete]"
        ? { dataset: { odNetworkProfileDelete: "np-office-01" } }
        : null
    }
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  const deleteCall = calls.find((call) => call.route === "/node/system/networkProfileDelete");
  assert.ok(deleteCall);
  assert.equal(deleteCall.payload.profileId, "np-office-01");
  assert.equal(deleteCall.payload.confirm, true);

  await new Promise((resolve) => setTimeout(resolve, 0));
  const policyForm = {
    elements: {
      routes: { value: routeText },
      mode: { value: "replace" },
      persist: { checked: false }
    }
  };
  await host.listeners.get("submit")({
    target: {
      closest: (selector) => selector === "[data-od-route-policy-form]"
        ? policyForm
        : null
    },
    preventDefault() {}
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  const batchCall = calls.find((call) => call.route === "/node/system/routeBatch");
  assert.ok(batchCall);
  assert.equal(batchCall.payload.confirm, true);
  assert.equal(batchCall.payload.mode, "replace");
  assert.equal(batchCall.payload.persist, false);
  assert.equal(batchCall.payload.routes.length, 2);
  assert.equal(batchCall.payload.routes[1].action, "delete");
  assert.equal(notifications.some((item) => /已批量应用/.test(item.message)), true);
  cleanup();
});
