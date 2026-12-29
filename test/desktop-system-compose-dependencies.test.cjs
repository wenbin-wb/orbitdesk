const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const CONFIG_FILE = "/srv/orbit/docker-compose.yml";
const API_FILE = "/srv/api/docker-compose.yml";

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

function flush() {
  return new Promise((resolve) => setTimeout(resolve, 0));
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

function scheduleFixture(overrides = {}) {
  return {
    id: "compose_schedule_11111111-1111-4111-8111-111111111111",
    nodeId: "node-1",
    name: "Dependency restart",
    project: "orbit-stack",
    configFiles: [CONFIG_FILE],
    action: "restart",
    intervalMinutes: 30,
    maxRetries: 1,
    enabled: true,
    failurePolicy: "stop",
    targets: [
      {
        nodeId: "node-1",
        nodeName: "Node One",
        project: "orbit-stack",
        configFiles: [CONFIG_FILE],
        dependsOn: ["node-2::api-stack"]
      },
      {
        nodeId: "node-2",
        nodeName: "Node Two",
        project: "api-stack",
        configFiles: [API_FILE],
        dependsOn: []
      }
    ],
    targetCount: 2,
    running: false,
    lastRunAt: null,
    nextRunAt: Date.parse("2026-12-29T12:30:00.000Z"),
    lastStatus: "",
    lastError: "",
    lastDurationMs: 0,
    createdAt: Date.parse("2026-12-29T11:00:00.000Z"),
    updatedAt: Date.parse("2026-12-29T12:00:00.000Z"),
    ...overrides
  };
}

function baseApi(calls, options = {}) {
  const schedules = options.schedules || [scheduleFixture()];
  let importFailure = false;
  return {
    setImportFailure(value) {
      importFailure = Boolean(value);
    },
    async multiPost(route, payload) {
      calls.push({ route, payload: JSON.parse(JSON.stringify(payload)) });
      if (route === "/node/system/services") {
        return {
          systemdAvailable: true,
          failed: [],
          running: [],
          docker: { available: true, error: "", containers: [] }
        };
      }
      if (route === "/node/system/network") {
        return {
          host: "node-a",
          interfaces: [],
          dns: { servers: [], search: [], options: [] },
          listeners: [],
          routes: [],
          defaultGateways: []
        };
      }
      if (route === "/node/system/compose") {
        return {
          available: true,
          projects: [{
            name: "orbit-stack",
            status: "running(1)",
            configFiles: [CONFIG_FILE]
          }]
        };
      }
      if (route === "/node/list") {
        return {
          list: [
            { id: "node-1", name: "Node One", statusState: "online" },
            { id: "node-2", name: "Node Two", statusState: "online" },
            { id: "node-3", name: "Node Three", statusState: "offline" }
          ],
          total: 3
        };
      }
      if (route === "/node/system/composeSchedules/list") {
        return { code: 200, data: { schedules, retentionLimit: 200 } };
      }
      if (route === "/node/system/composeSchedules/history") {
        return { code: 200, data: { history: [], total: 0, retentionLimit: 200 } };
      }
      if (route === "/node/system/composeSchedules/create") {
        return {
          code: 200,
          data: { schedule: scheduleFixture({ ...payload, id: "compose_schedule_33333333-3333-4333-8333-333333333333" }) }
        };
      }
      if (route === "/node/system/composeSchedules/update") {
        return { code: 200, data: { schedule: scheduleFixture(payload) } };
      }
      if (route === "/node/system/composeSchedules/import") {
        if (importFailure) {
          return { code: 400, msg: "模板 JSON 无效" };
        }
        return {
          code: 200,
          data: {
            ok: true,
            created: [scheduleFixture()],
            skipped: 1,
            skippedDuplicates: 1,
            count: 1,
            limit: 50,
            machineId: "node-1"
          }
        };
      }
      return {};
    }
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

function click(host, selector, dataset = {}) {
  host.listeners.get("click")({
    target: {
      closest(candidate) {
        return candidate === selector ? { dataset } : null;
      }
    }
  });
}

function change(host, selector, options = {}) {
  host.listeners.get("change")({
    target: {
      matches: (candidate) => candidate === selector,
      closest: (candidate) => candidate === selector ? {} : null,
      dataset: options.dataset || {},
      value: options.value ?? "",
      checked: options.checked === true,
      files: options.files
    }
  });
}

function input(host, selector, options = {}) {
  host.listeners.get("input")({
    target: {
      matches: (candidate) => candidate === selector,
      closest: (candidate) => candidate === selector
        ? { dataset: options.dataset || {} }
        : null,
      dataset: options.dataset || {},
      value: options.value ?? ""
    }
  });
}

function submitForm(host, payload) {
  host.listeners.get("submit")({
    target: {
      matches: (selector) => selector === "[data-od-compose-schedule-form]",
      closest: (selector) => selector === "[data-od-compose-schedule-form]" ? {} : null,
      elements: Object.fromEntries(Object.entries(payload).map(([name, value]) => [
        name,
        {
          name,
          value: typeof value === "boolean" ? "" : String(value),
          checked: Boolean(value),
          type: typeof value === "boolean" ? "checkbox" : "text"
        }
      ]))
    },
    preventDefault() {}
  });
}

test("Compose dependency validation returns stable topological order and rejects invalid graphs", () => {
  const system = loadSystemModule();
  const first = { nodeId: "node-1", project: "a" };
  const second = { nodeId: "node-2", project: "b" };
  const third = { nodeId: "node-3", project: "c" };
  assert.equal(system.composeScheduleTargetKey(first), "node-1::a");
  const ordered = system.validateComposeScheduleDependencies([
    { ...first, dependsOn: ["node-2::b"] },
    { ...second, dependsOn: ["node-3::c"] },
    third
  ]);
  assert.equal(ordered.ok, true);
  assert.deepEqual(
    Array.from(ordered.order, (target) => target.nodeId),
    ["node-3", "node-2", "node-1"]
  );
  assert.equal(system.validateComposeScheduleDependencies([
    { ...first, dependsOn: ["node-2::b"] },
    { ...second, dependsOn: ["node-1::a"] }
  ]).error, "cycle");
  assert.equal(system.validateComposeScheduleDependencies([
    { ...first, dependsOn: ["node-1::a"] }
  ]).error, "self");
  assert.equal(system.validateComposeScheduleDependencies([
    { ...first, dependsOn: ["node-2::missing"] }
  ]).error, "missing");
  assert.equal(system.validateComposeScheduleDependencies([
    first,
    first
  ]).error, "duplicate");
});

test("Compose dependency editor preserves, remaps and cleans dependency keys", async () => {
  const system = loadSystemModule();
  const calls = [];
  const api = baseApi(calls);
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(win, host, baseContext(api, { tab: "services" }));
  await flush();
  click(host, "[data-od-compose-schedules]");
  await flush();
  assert.match(host.innerHTML, /依赖 1 项/);

  click(host, "[data-od-compose-schedule-edit]", {
    odComposeScheduleEdit: scheduleFixture().id
  });
  const drawer = win.data.systemCenter.composeScheduleDrawer;
  assert.deepEqual(Array.from(drawer.form.targets[0].dependsOn), ["node-2::api-stack"]);
  assert.match(host.innerHTML, /node-2::api-stack/);
  assert.match(host.innerHTML, /data-od-compose-schedule-deps="0"/);
  assert.match(host.innerHTML, /data-od-compose-schedule-dep="0" value="node-2::api-stack" checked/);

  input(host, "[data-od-compose-schedule-target-project]", {
    dataset: { odComposeScheduleTargetProject: "1" },
    value: "web-stack"
  });
  assert.equal(drawer.form.targets[1].project, "web-stack");
  assert.deepEqual(Array.from(drawer.form.targets[0].dependsOn), ["node-2::web-stack"]);

  change(host, "[data-od-compose-schedule-target-node]", {
    dataset: { odComposeScheduleTargetNode: "1" },
    value: "node-3"
  });
  assert.equal(drawer.form.targets[1].nodeId, "node-3");
  assert.deepEqual(Array.from(drawer.form.targets[0].dependsOn), ["node-3::web-stack"]);

  click(host, "[data-od-compose-schedule-target-remove]", {
    odComposeScheduleTargetRemove: "1"
  });
  assert.equal(drawer.form.targets.length, 1);
  assert.deepEqual(Array.from(drawer.form.targets[0].dependsOn), []);
  assert.equal(host.innerHTML.includes("node-3::web-stack"), false);
  cleanup();
});

test("Compose schedule creation sends dependency payload and rejects cycles", async () => {
  const system = loadSystemModule();
  const calls = [];
  const confirmations = [];
  const api = baseApi(calls);
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(win, host, baseContext(api, {
    tab: "services",
    confirm: (message) => {
      confirmations.push(message);
      return true;
    }
  }));
  await flush();
  click(host, "[data-od-compose-schedules]");
  await flush();
  const drawer = win.data.systemCenter.composeScheduleDrawer;
  click(host, "[data-od-compose-schedule-target-add]");
  input(host, "[data-od-compose-schedule-target-project]", {
    dataset: { odComposeScheduleTargetProject: "1" },
    value: "api-stack"
  });
  input(host, "[data-od-compose-schedule-target-files]", {
    dataset: { odComposeScheduleTargetFiles: "1" },
    value: API_FILE
  });
  drawer.form = {
    ...drawer.form,
    name: "Ordered rollout",
    intervalMinutes: "20",
    maxRetries: "1",
    failurePolicy: "continue",
    enabled: true
  };
  change(host, "[data-od-compose-schedule-dep]", {
    dataset: { odComposeScheduleDep: "0" },
    value: "node-2::api-stack",
    checked: true
  });
  assert.deepEqual(Array.from(drawer.form.targets[0].dependsOn), ["node-2::api-stack"]);
  assert.match(host.innerHTML, /依赖 1 项|已选|1 项/);

  change(host, "[data-od-compose-schedule-dep]", {
    dataset: { odComposeScheduleDep: "1" },
    value: "node-1::orbit-stack",
    checked: true
  });
  submitForm(host, {
    name: "Ordered rollout",
    project: "orbit-stack",
    action: "restart",
    intervalMinutes: "20",
    maxRetries: "1",
    failurePolicy: "continue",
    enabled: true
  });
  await flush();
  assert.match(drawer.actionError, /循环/);
  assert.equal(calls.some((call) => call.route === "/node/system/composeSchedules/create"), false);

  change(host, "[data-od-compose-schedule-dep]", {
    dataset: { odComposeScheduleDep: "1" },
    value: "node-1::orbit-stack",
    checked: false
  });
  submitForm(host, {
    name: "Ordered rollout",
    project: "orbit-stack",
    action: "restart",
    intervalMinutes: "20",
    maxRetries: "1",
    failurePolicy: "continue",
    enabled: true
  });
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await flush();
    if (calls.some((call) => call.route === "/node/system/composeSchedules/create")) break;
  }
  const createCall = calls.find((call) =>
    call.route === "/node/system/composeSchedules/create"
  );
  assert.ok(createCall);
  assert.equal(createCall.payload.name, "Ordered rollout");
  assert.equal(createCall.payload.targets[0].nodeId, "node-1");
  assert.equal(createCall.payload.targets[0].project, "orbit-stack");
  assert.deepEqual(createCall.payload.targets[0].dependsOn, ["node-2::api-stack"]);
  assert.deepEqual(createCall.payload.targets[1].dependsOn, []);
  assert.match(confirmations[0], /拓扑顺序/);
  assert.match(confirmations[0], /依赖：Node Two\/api-stack/);
  cleanup();
});

test("Compose template import UI validates, reads files, imports and reports duplicates", async () => {
  const system = loadSystemModule();
  const calls = [];
  const confirmations = [];
  const api = baseApi(calls);
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(win, host, baseContext(api, {
    tab: "services",
    confirm: (message) => {
      confirmations.push(message);
      return true;
    }
  }));
  await flush();
  click(host, "[data-od-compose-schedules]");
  await flush();
  const drawer = win.data.systemCenter.composeScheduleDrawer;
  click(host, "[data-od-compose-schedule-import-toggle]");
  assert.equal(drawer.importOpen, true);
  assert.match(host.innerHTML, /data-od-compose-schedule-import-section/);
  assert.match(host.innerHTML, /data-od-compose-schedule-import-text/);

  click(host, "[data-od-compose-schedule-import-submit]");
  await flush();
  assert.match(drawer.importError, /请粘贴 JSON 模板内容/);
  assert.equal(calls.some((call) => call.route === "/node/system/composeSchedules/import"), false);

  const template = '{"schedules":[{"name":"Imported","targets":[]}]}';
  input(host, "[data-od-compose-schedule-import-text]", { value: template });
  assert.equal(drawer.importText, template);
  click(host, "[data-od-compose-schedule-import-submit]");
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await flush();
    if (calls.some((call) => call.route === "/node/system/composeSchedules/import")) break;
  }
  const importCall = calls.find((call) =>
    call.route === "/node/system/composeSchedules/import"
  );
  assert.ok(importCall);
  assert.equal(importCall.payload.id, "node-1");
  assert.equal(importCall.payload.confirm, true);
  assert.equal(importCall.payload.template, template);
  assert.equal(importCall.payload.allowDuplicates, false);
  assert.match(confirmations.at(-1), /忽略原始 ID/);
  assert.match(drawer.importResult, /已导入 1 个 Compose 计划，跳过 1 个重复计划/);
  assert.match(host.innerHTML, /已导入 1 个 Compose 计划/);
  assert.equal(drawer.importText, "");

  change(host, "[data-od-compose-schedule-import-allow-duplicates]", { checked: true });
  assert.equal(drawer.importAllowDuplicates, true);
  const fileContent = '[{"name":"From file","targets":[]}]';
  change(host, "[data-od-compose-schedule-import-file]", {
    files: [{
      size: fileContent.length,
      async text() {
        return fileContent;
      }
    }]
  });
  await flush();
  assert.equal(drawer.importText, fileContent);
  click(host, "[data-od-compose-schedule-import-submit]");
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await flush();
    if (calls.filter((call) =>
      call.route === "/node/system/composeSchedules/import"
    ).length >= 2) break;
  }
  const secondImport = calls.filter((call) =>
    call.route === "/node/system/composeSchedules/import"
  ).at(-1);
  assert.equal(secondImport.payload.allowDuplicates, true);
  assert.equal(secondImport.payload.template, fileContent);

  api.setImportFailure(true);
  input(host, "[data-od-compose-schedule-import-text]", { value: "bad json" });
  click(host, "[data-od-compose-schedule-import-submit]");
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await flush();
    if (drawer.importError) break;
  }
  assert.match(drawer.importError, /模板 JSON 无效/);
  assert.equal(drawer.importBusy, false);
  assert.match(host.innerHTML, /模板 JSON 无效/);
  cleanup();
});

test("Compose dependency and import UI is statically wired", () => {
  const js = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.css"),
    "utf8"
  );
  for (const token of [
    "/node/system/composeSchedules/import",
    "data-od-compose-schedule-dep",
    "data-od-compose-schedule-import-toggle",
    "data-od-compose-schedule-import-text",
    "data-od-compose-schedule-import-submit"
  ]) {
    assert.match(js, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(css, /\.od-compose-schedule-deps\s*\{/);
  assert.match(css, /\.od-compose-schedule-dep-option\s*\{/);
  assert.match(css, /\.od-compose-schedule-import-section\s*\{/);
});
