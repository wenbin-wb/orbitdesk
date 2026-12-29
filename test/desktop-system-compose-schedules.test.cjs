const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const CONFIG_FILE = "/srv/orbit/docker-compose.yml";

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

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

function artifactHasData(result) {
  return Object.prototype.hasOwnProperty.call(result, "data");
}

function normalizeScheduleListResult(result) {
  if (result && typeof result.code === "number" && !artifactHasData(result)) {
    return {
      code: result.code,
      msg: result.msg || "",
      data: result.schedules ? result : null
    };
  }
  return result;
}

function valueOfListResult(result) {
  if (result && result.code === 200 && artifactHasData(result)) return result.data;
  if (result && typeof result.code === "number") return result.data;
  return result;
}

function normalizeScheduleHistoryResult(result) {
  if (result && typeof result.code === "number" && !artifactHasData(result)) {
    return {
      code: result.code,
      msg: result.msg || "",
      data: result.history ? result : null
    };
  }
  return result;
}

function flush() {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

function createHost() {
  const listeners = new Map();
  const focusLog = [];
  const host = {
    innerHTML: "",
    isConnected: true,
    focusLog,
    addEventListener(type, handler) {
      listeners.set(type, handler);
    },
    querySelector(selector) {
      if (selector === "button[data-od-compose-schedule-close]") {
        return { focus: () => focusLog.push("schedule-close") };
      }
      if (selector === "[data-od-compose-schedule-drawer]") {
        return {
          contains: () => false,
          focus: () => focusLog.push("schedule-panel"),
          querySelectorAll: () => []
        };
      }
      if (selector === "[data-od-compose-schedules]") {
        return { focus: () => focusLog.push("schedule-trigger") };
      }
      if (selector === "[data-od-compose-schedule-project]") {
        return { focus: () => focusLog.push("project-select") };
      }
      if (selector === "[data-od-compose-schedule-form] input[name='name']") {
        return { focus: () => focusLog.push("name-input") };
      }
      return null;
    },
    querySelectorAll() {
      return [];
    },
    listeners
  };
  return host;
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

function submit(host, payload) {
  host.listeners.get("submit")(payload);
}

function scheduleFixture(overrides = {}) {
  return {
    id: "compose_schedule_11111111-1111-4111-8111-111111111111",
    nodeId: "node-1",
    name: "Nightly restart",
    project: "orbit-stack",
    configFiles: [CONFIG_FILE],
    action: "restart",
    intervalMinutes: 30,
    maxRetries: 2,
    enabled: true,
    running: false,
    lastRunAt: Date.parse("2026-12-25T12:00:00.000Z"),
    nextRunAt: Date.parse("2026-12-25T12:30:00.000Z"),
    lastStatus: "failed",
    lastError: "compose <script>alert(1)</script>",
    lastDurationMs: 321,
    createdAt: Date.parse("2026-12-25T11:00:00.000Z"),
    updatedAt: Date.parse("2026-12-25T12:00:00.000Z"),
    ...overrides
  };
}

function historyFixture(overrides = {}) {
  return {
    id: "compose_history_22222222-2222-4222-8222-222222222222",
    scheduleId: scheduleFixture().id,
    scheduleName: "Nightly restart",
    nodeId: "node-1",
    project: "orbit-stack",
    configFiles: [CONFIG_FILE],
    action: "restart",
    trigger: "schedule",
    status: "failed",
    attempts: 3,
    durationMs: 555,
    error: "temporary <img src=x onerror=alert(1)> failure",
    outputSummary: "output <b>summary</b> & details",
    startedAt: Date.parse("2026-12-25T12:00:00.000Z"),
    finishedAt: Date.parse("2026-12-25T12:00:01.000Z"),
    ...overrides
  };
}

function baseApi(calls, options = {}) {
  let schedules = options.schedules || [scheduleFixture()];
  let history = options.history || [historyFixture()];
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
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
        if (typeof options.compose === "function") return options.compose(payload);
        return {
          available: true,
          projects: options.projects || [{
            name: "orbit-stack",
            status: "running(2)",
            configFiles: [CONFIG_FILE],
            workingDir: "/srv/orbit"
          }, {
            name: "web-stack",
            status: "running(1)",
            configFiles: ["/srv/web/compose.yml"],
            workingDir: "/srv/web"
          }]
        };
      }
      if (route === "/node/system/composeSchedules/list") {
        if (typeof options.list === "function") {
          return Promise.resolve(options.list(payload, schedules)).then(normalizeScheduleListResult);
        }
        return {
          code: 200,
          data: { schedules, retentionLimit: 200 }
        };
      }
      if (route === "/node/system/composeSchedules/history") {
        if (typeof options.historyCall === "function") {
          return Promise.resolve(options.historyCall(payload, history))
            .then(normalizeScheduleHistoryResult);
        }
        const items = payload.scheduleId
          ? history.filter((entry) => entry.scheduleId === payload.scheduleId)
          : history;
        return {
          code: 200,
          data: { history: items, total: items.length, retentionLimit: 200 }
        };
      }
      if (route === "/node/system/composeSchedules/create") {
        if (typeof options.create === "function") return options.create(payload);
        const created = scheduleFixture({
          id: "compose_schedule_33333333-3333-4333-8333-333333333333",
          ...payload
        });
        schedules = [created, ...schedules];
        return {
          code: 200,
          data: {
            schedule: {
              ...created,
              enabled: payload.enabled !== false,
              intervalMinutes: Number(payload.intervalMinutes)
            }
          }
        };
      }
      if (route === "/node/system/composeSchedules/update") {
        if (typeof options.update === "function") return options.update(payload);
        const updated = scheduleFixture({ ...payload });
        schedules = schedules.map((item) => item.id === payload.scheduleId ? { ...item, ...updated } : item);
        return { code: 200, data: { schedule: updated } };
      }
      if (route === "/node/system/composeSchedules/toggle") {
        if (typeof options.toggle === "function") return options.toggle(payload);
        const updated = scheduleFixture({ enabled: payload.enabled });
        schedules = schedules.map((item) => item.id === payload.scheduleId ? { ...item, enabled: payload.enabled } : item);
        return { code: 200, data: { schedule: updated } };
      }
      if (route === "/node/system/composeSchedules/runNow") {
        if (typeof options.runNow === "function") return options.runNow(payload);
        return {
          code: 200,
          data: {
            ok: true,
            scheduleId: payload.scheduleId,
            historyId: historyFixture().id,
            status: "success",
            durationMs: 120,
            error: "",
            runHistory: historyFixture({ status: "success", error: "", outputSummary: "restarted" }),
            schedule: scheduleFixture({ lastStatus: "success", lastError: "" })
          }
        };
      }
      if (route === "/node/system/composeSchedules/delete") {
        if (typeof options.delete === "function") return options.delete(payload);
        schedules = schedules.filter((item) => item.id !== payload.scheduleId);
        return { code: 200, data: { deleted: true, scheduleId: payload.scheduleId } };
      }
      return {};
    }
  };
  return { api, setSchedules: (items) => { schedules = items; }, setHistory: (items) => { history = items; } };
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

function submitPayload(payload) {
  const form = {
    elements: Object.fromEntries(Object.entries(payload).map(([name, value]) => [
      name,
      {
        name,
        value: typeof value === "boolean" ? "" : String(value),
        checked: Boolean(value),
        type: typeof value === "boolean" ? "checkbox" : "text"
      }
    ])),
    ...payload
  };
  return {
    target: {
      matches: (selector) => selector === "[data-od-compose-schedule-form]",
      closest: (selector) => selector === "[data-od-compose-schedule-form]"
        ? { matches: () => true }
        : null,
      elements: form.elements,
      form
    },
    preventDefault() {},
    form
  };
}

test("Compose schedule drawer creates schedules and wires toggle, history, run and delete", async () => {
  const system = loadSystemModule();
  const calls = [];
  const confirmations = [];
  const notifications = [];
  const runHistory = historyFixture({ status: "success", error: "", outputSummary: "restarted" });
  const { api } = baseApi(calls, {
    runNow: async (payload) => ({
      code: 200,
      data: {
        ok: true,
        scheduleId: payload.scheduleId,
        historyId: runHistory.id,
        status: "success",
        durationMs: 120,
        error: "",
        history: runHistory,
        schedule: scheduleFixture({ lastStatus: "success", lastError: "" })
      }
    })
  });
  const host = createHost();
  const cleanup = system.mountPanel({ data: {} }, host, baseContext(api, {
    tab: "services",
    confirm: (message) => {
      confirmations.push(message);
      return true;
    },
    notify: (message, kind) => notifications.push({ message, kind })
  }));
  await flush();

  assert.match(host.innerHTML, /data-od-compose-schedules/);
  click(host, "[data-od-compose-schedules]");
  await flush();
  assert.match(host.innerHTML, /data-od-compose-schedule-drawer/);
  assert.equal(calls.some((call) => call.route === "/node/system/composeSchedules/list"), true);
  assert.match(host.innerHTML, /Nightly restart/);
  assert.match(host.innerHTML, /已启用/);
  assert.equal(host.focusLog.includes("schedule-close"), true);
  assert.match(host.innerHTML, /compose &lt;script&gt;alert\(1\)&lt;\/script&gt;/);

  submit(host, submitPayload({
    name: "Weekend rebuild",
    project: "web-stack",
    configFiles: ["/srv/web/compose.yml"],
    action: "recreate",
    intervalMinutes: "15",
    maxRetries: "1",
    enabled: true
  }));
  await flush();
  const createCall = calls.find((call) => call.route === "/node/system/composeSchedules/create");
  assert.ok(createCall);
  assert.equal(createCall.payload.confirm, true);
  assert.equal(createCall.payload.project, "web-stack");
  assert.deepEqual(Array.from(createCall.payload.configFiles), ["/srv/web/compose.yml"]);
  assert.equal(createCall.payload.intervalMinutes, 15);
  assert.equal(createCall.payload.maxRetries, 1);
  assert.equal(confirmations.length, 1);
  assert.equal(notifications.some((item) => /已创建/.test(item.message)), true);

  click(host, "[data-od-compose-schedule-toggle]", {
    odComposeScheduleToggle: scheduleFixture().id
  });
  await flush();
  const toggleCall = calls.find((call) => call.route === "/node/system/composeSchedules/toggle");
  assert.equal(toggleCall.payload.confirm, true);
  assert.equal(toggleCall.payload.enabled, false);

  const historyCallsBefore = calls.filter((call) => call.route === "/node/system/composeSchedules/history").length;
  click(host, "[data-od-compose-schedule-history]", {
    odComposeScheduleHistory: scheduleFixture().id
  });
  await flush();
  assert.equal(
    calls.filter((call) => call.route === "/node/system/composeSchedules/history").length,
    historyCallsBefore + 1
  );
  assert.match(host.innerHTML, /运行历史/);
  assert.match(host.innerHTML, /temporary &lt;img src=x onerror=alert\(1\)&gt; failure/);
  assert.match(host.innerHTML, /output &lt;b&gt;summary&lt;\/b&gt; &amp; details/);

  click(host, "[data-od-compose-schedule-run]", {
    odComposeScheduleRun: scheduleFixture().id
  });
  await flush();
  const runCall = calls.find((call) => call.route === "/node/system/composeSchedules/runNow");
  assert.equal(runCall.payload.confirm, true);
  assert.equal(runCall.payload.scheduleId, scheduleFixture().id);
  assert.equal(notifications.some((item) => /执行成功/.test(item.message)), true);

  click(host, "[data-od-compose-schedule-delete]", {
    odComposeScheduleDelete: scheduleFixture().id
  });
  await flush();
  const deleteCall = calls.find((call) => call.route === "/node/system/composeSchedules/delete");
  assert.equal(deleteCall.payload.confirm, true);
  assert.equal(deleteCall.payload.scheduleId, scheduleFixture().id);
  assert.equal(notifications.some((item) => /已删除/.test(item.message)), true);
  cleanup();
});

test("Compose schedule drawer handles confirmation cancellation and serializes writes", async () => {
  const system = loadSystemModule();
  const calls = [];
  let allowConfirm = false;
  const pendingToggle = deferred();
  const { api } = baseApi(calls, {
    toggle: () => pendingToggle.promise
  });
  const host = createHost();
  const cleanup = system.mountPanel({ data: {} }, host, baseContext(api, {
    tab: "services",
    confirm: () => allowConfirm
  }));
  await flush();
  click(host, "[data-od-compose-schedules]");
  await flush();

  click(host, "[data-od-compose-schedule-toggle]", {
    odComposeScheduleToggle: scheduleFixture().id
  });
  await flush();
  assert.equal(calls.some((call) => call.route === "/node/system/composeSchedules/toggle"), false);

  allowConfirm = true;
  click(host, "[data-od-compose-schedule-toggle]", {
    odComposeScheduleToggle: scheduleFixture().id
  });
  await flush();
  assert.match(host.innerHTML, /停用|停用中|正在执行/);
  click(host, "[data-od-compose-schedule-toggle]", {
    odComposeScheduleToggle: scheduleFixture().id
  });
  await flush();
  assert.equal(
    calls.filter((call) => call.route === "/node/system/composeSchedules/toggle").length,
    1
  );
  pendingToggle.resolve({ code: 200, data: { schedule: scheduleFixture({ enabled: false }) } });
  await flush();
  assert.match(host.innerHTML, /已停用/);
  cleanup();
});

test("Compose schedule drawer shows loading, empty and error states", async () => {
  const system = loadSystemModule();
  const calls = [];
  const pending = deferred();
  const { api } = baseApi(calls, {
    schedules: [],
    list: () => pending.promise
  });
  const host = createHost();
  const cleanup = system.mountPanel({ data: {} }, host, baseContext(api, { tab: "services" }));
  await flush();
  click(host, "[data-od-compose-schedules]");
  await flush();
  assert.match(host.innerHTML, /正在读取 Compose 计划任务/);
  pending.resolve({
    code: 200,
    data: { schedules: [], retentionLimit: 200 }
  });
  await flush();
  assert.match(host.innerHTML, /暂无 Compose 计划任务/);
  cleanup();

  const errorCalls = [];
  const errorApi = baseApi(errorCalls, {
    schedules: [],
    list: async () => ({ code: 500, msg: "计划接口失败", schedules: [] })
  }).api;
  const errorHost = createHost();
  const errorCleanup = system.mountPanel({ data: {} }, errorHost, baseContext(errorApi, {
    tab: "services"
  }));
  await flush();
  click(errorHost, "[data-od-compose-schedules]");
  await flush();
  assert.match(errorHost.innerHTML, /计划接口失败/);
  assert.match(errorHost.innerHTML, /重试/);
  errorCleanup();
});

test("Compose schedule drawer discards stale responses across node/project changes", async () => {
  const system = loadSystemModule();
  const calls = [];
  const pendingByProject = new Map();
  const projects = [
    { name: "orbit-stack", status: "running(1)", configFiles: [CONFIG_FILE] },
    { name: "web-stack", status: "running(1)", configFiles: ["/srv/web/compose.yml"] }
  ];
  let currentNode = true;
  const { api } = baseApi(calls, {
    projects,
    list: (payload) => {
      const pending = deferred();
      pendingByProject.set(payload.id, pending);
      return pending.promise;
    }
  });
  const host = createHost();
  const cleanup = system.mountPanel({ data: {} }, host, baseContext(api, {
    tab: "services",
    isCurrent: () => currentNode
  }));
  await flush();
  click(host, "[data-od-compose-schedules]");
  await flush();
  click(host, "[data-od-compose-schedule-close]");
  await flush();
  const first = pendingByProject.get("node-1");
  first.resolve({
    code: 200,
    data: { schedules: [scheduleFixture({ name: "STALE PLAN" })], retentionLimit: 200 }
  });
  await flush();
  assert.equal(host.innerHTML.includes("STALE PLAN"), false);

  currentNode = false;
  click(host, "[data-od-compose-schedules]");
  await flush();
  currentNode = true;
  click(host, "[data-od-compose-schedule-close]");
  await flush();
  cleanup();
});

test("Compose schedule drawer closes on Escape, traps focus and restores trigger focus", async () => {
  const system = loadSystemModule();
  const calls = [];
  const notifications = [];
  const { api } = baseApi(calls);
  const host = createHost();
  const cleanup = system.mountPanel({ data: {} }, host, baseContext(api, {
    tab: "services",
    notify: (message, kind) => notifications.push({ message, kind })
  }));
  await flush();
  click(host, "[data-od-compose-schedules]");
  await flush();
  assert.equal(typeof host.listeners.get("keydown"), "function");
  host.listeners.get("keydown")({
    key: "Tab",
    shiftKey: false,
    preventDefault() {}
  });
  host.listeners.get("keydown")({
    key: "Escape",
    preventDefault() {}
  });
  assert.equal(host.innerHTML.includes("data-od-compose-schedule-drawer"), false);
  assert.equal(host.focusLog.includes("schedule-trigger"), true);
  cleanup();
});

test("Compose schedule UI includes bilingual labels, endpoints, generation guards and styles", () => {
  const js = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.css"),
    "utf8"
  );
  for (const endpoint of [
    "/node/system/composeSchedules/list",
    "/node/system/composeSchedules/create",
    "/node/system/composeSchedules/update",
    "/node/system/composeSchedules/toggle",
    "/node/system/composeSchedules/delete",
    "/node/system/composeSchedules/runNow",
    "/node/system/composeSchedules/history"
  ]) {
    assert.match(js, new RegExp(endpoint.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(js, /data-od-compose-schedules/);
  assert.match(js, /data-od-compose-schedule-drawer/);
  assert.match(js, /t\("计划任务", "Scheduled tasks"\)/);
  assert.match(js, /t\("关闭 Compose 计划任务", "Close Compose schedules"\)/);
  assert.match(js, /composeScheduleSessionSeq/);
  assert.match(js, /composeScheduleListSeq/);
  assert.match(js, /composeScheduleHistorySeq/);
  assert.match(js, /trapComposeScheduleFocus/);
  assert.match(js, /完成前无法关闭/);
  assert.match(css, /\.od-compose-schedule-drawer\s*\{/);
  assert.match(css, /\.od-compose-schedule-form\s*\{/);
  assert.match(css, /\.od-compose-schedule-history-card\s*\{/);
});
