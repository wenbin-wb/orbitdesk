const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const CONFIG_FILE = "/srv/orbit/docker-compose.yml";

function loadSystemModule(overrides = {}) {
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
    Blob,
    ...overrides
  };
  context.window.window = context.window;
  if (overrides.window) {
    context.window = { ...context.window, ...overrides.window };
    context.window.window = context.window;
  }
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "desktop-system.js" });
  return context.window.OrbitDesktopSystem;
}

function flush() {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

function createHost() {
  const listeners = new Map();
  const host = {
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
  return host;
}

function scheduleFixture(overrides = {}) {
  return {
    id: "compose_schedule_11111111-1111-4111-8111-111111111111",
    nodeId: "node-1",
    name: "Cross-node restart",
    project: "orbit-stack",
    configFiles: [CONFIG_FILE],
    action: "restart",
    intervalMinutes: 30,
    maxRetries: 2,
    enabled: true,
    failurePolicy: "continue",
    targets: [
      {
        nodeId: "node-1",
        nodeName: "Node One",
        project: "orbit-stack",
        configFiles: [CONFIG_FILE]
      },
      {
        nodeId: "node-2",
        nodeName: "Node Two",
        project: "api-stack",
        configFiles: ["/srv/api/docker-compose.yml"]
      }
    ],
    targetCount: 2,
    running: false,
    lastRunAt: Date.parse("2026-12-25T12:00:00.000Z"),
    nextRunAt: Date.parse("2026-12-25T12:30:00.000Z"),
    lastStatus: "failed",
    lastError: "node one <script>alert(1)</script>",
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
    scheduleName: "Cross-node restart",
    nodeId: "node-1",
    project: "orbit-stack",
    configFiles: [CONFIG_FILE],
    action: "restart",
    trigger: "schedule",
    status: "failed",
    attempts: 3,
    durationMs: 555,
    error: "node one <script>alert(1)</script> failed",
    outputSummary: "combined <b>summary</b>",
    startedAt: Date.parse("2026-12-25T12:00:00.000Z"),
    finishedAt: Date.parse("2026-12-25T12:00:01.000Z"),
    targets: [
      {
        nodeId: "node-1",
        nodeName: "Node One",
        project: "orbit-stack",
        configFiles: [CONFIG_FILE],
        status: "failed",
        attempts: 3,
        durationMs: 520,
        error: "node one <script>alert(1)</script> failed",
        outputSummary: "A <b>output</b>"
      },
      {
        nodeId: "node-2",
        nodeName: "Node Two",
        project: "api-stack",
        configFiles: ["/srv/api/docker-compose.yml"],
        status: "success",
        attempts: 1,
        durationMs: 120,
        error: "",
        outputSummary: "api restarted"
      },
      {
        nodeId: "node-3",
        nodeName: "Node Three",
        project: "worker",
        configFiles: ["/srv/worker/docker-compose.yml"],
        status: "skipped",
        attempts: 0,
        durationMs: 0,
        error: "前序目标失败，已跳过",
        outputSummary: ""
      }
    ],
    targetCount: 3,
    succeededCount: 1,
    failedCount: 1,
    skippedCount: 1,
    ...overrides
  };
}

function baseApi(calls, options = {}) {
  const schedules = options.schedules || [scheduleFixture()];
  const history = options.history || [historyFixture()];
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
        return {
          available: true,
          projects: [{
            name: "orbit-stack",
            status: "running(1)",
            configFiles: [CONFIG_FILE]
          }, {
            name: "web-stack",
            status: "running(1)",
            configFiles: ["/srv/web/compose.yml"]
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
        const items = payload.scheduleId
          ? history.filter((entry) => entry.scheduleId === payload.scheduleId)
          : history;
        return {
          code: 200,
          data: { history: items, total: items.length, retentionLimit: 200 }
        };
      }
      if (route === "/node/system/composeSchedules/create") {
        return {
          code: 200,
          data: {
            schedule: scheduleFixture({
              ...payload,
              id: "compose_schedule_33333333-3333-4333-8333-333333333333"
            })
          }
        };
      }
      if (route === "/node/system/composeSchedules/update") {
        return {
          code: 200,
          data: { schedule: scheduleFixture(payload) }
        };
      }
      if (route === "/node/system/composeSchedules/export") {
        if (typeof options.exportCall === "function") {
          return options.exportCall(payload);
        }
        const format = payload.format === "csv" ? "csv" : "json";
        return {
          code: 200,
          data: {
            ok: true,
            format,
            filename: `orbitdesk-compose-schedules-2026-12-29.${format}`,
            mimeType: format === "csv"
              ? "text/csv;charset=utf-8"
              : "application/json;charset=utf-8",
            content: format === "csv"
              ? "\uFEFFscheduleId,name\r\nid,plan\r\n"
              : '{"exportVersion":1,"schedules":[]}',
            scheduleCount: 2
          }
        };
      }
      return {};
    }
  };
  return api;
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
    ]))
  };
  return {
    target: {
      matches: (selector) => selector === "[data-od-compose-schedule-form]",
      closest: (selector) => selector === "[data-od-compose-schedule-form]"
        ? { matches: () => true }
        : null,
      elements: form.elements
    },
    preventDefault() {}
  };
}

test("Compose schedule drawer builds cross-node targets and sends orchestration payload", async () => {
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
  assert.ok(drawer);
  assert.equal(calls.some((call) => call.route === "/node/list"), true);
  assert.match(host.innerHTML, /data-od-compose-schedule-targets/);

  click(host, "[data-od-compose-schedule-target-add]");
  assert.equal(drawer.form.targets.length, 2);
  assert.equal(drawer.form.targets[1].nodeId, "node-2");

  host.listeners.get("input")({
    target: {
      closest: (selector) => selector === "[data-od-compose-schedule-target-project]"
        ? { dataset: { odComposeScheduleTargetProject: "1" } }
        : null,
      value: "api-stack"
    }
  });
  host.listeners.get("input")({
    target: {
      closest: (selector) => selector === "[data-od-compose-schedule-target-files]"
        ? { dataset: { odComposeScheduleTargetFiles: "1" } }
        : null,
      value: "/srv/api/docker-compose.yml, /srv/api/override.yml"
    }
  });
  host.listeners.get("change")({
    target: {
      matches: (selector) => selector === "[data-od-compose-schedule-failure-policy]",
      value: "continue"
    }
  });
  host.listeners.get("submit")(submitPayload({
    name: "Multi-node restart",
    project: "orbit-stack",
    configFiles: JSON.stringify([CONFIG_FILE]),
    action: "restart",
    intervalMinutes: "20",
    maxRetries: "1",
    failurePolicy: "continue",
    enabled: true
  }));
  await flush();

  const createCall = calls.find((call) => call.route === "/node/system/composeSchedules/create");
  assert.ok(createCall);
  assert.equal(createCall.payload.confirm, true);
  assert.equal(createCall.payload.project, "orbit-stack");
  assert.equal(createCall.payload.failurePolicy, "continue");
  assert.equal(createCall.payload.targets.length, 2);
  assert.equal(createCall.payload.targets[0].nodeId, "node-1");
  assert.equal(createCall.payload.targets[0].project, "orbit-stack");
  assert.equal(createCall.payload.targets[1].nodeId, "node-2");
  assert.equal(createCall.payload.targets[1].project, "api-stack");
  assert.deepEqual(Array.from(createCall.payload.targets[1].configFiles), [
    "/srv/api/docker-compose.yml",
    "/srv/api/override.yml"
  ]);
  assert.match(confirmations[0], /编排目标/);
  assert.match(confirmations[0], /api-stack/);
  cleanup();
});

test("Compose schedule drawer moves and removes extra targets and renders target history", async () => {
  const system = loadSystemModule();
  const calls = [];
  const api = baseApi(calls);
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(win, host, baseContext(api, { tab: "services" }));
  await flush();
  click(host, "[data-od-compose-schedules]");
  await flush();

  click(host, "[data-od-compose-schedule-edit]", {
    odComposeScheduleEdit: scheduleFixture().id
  });
  const drawer = win.data.systemCenter.composeScheduleDrawer;
  assert.equal(drawer.form.targets.length, 2);
  assert.equal(drawer.form.failurePolicy, "continue");

  click(host, "[data-od-compose-schedule-target-add]");
  assert.equal(drawer.form.targets.length, 3);
  click(host, "[data-od-compose-schedule-target-move]", {
    odComposeScheduleTargetMove: "up",
    index: "2"
  });
  assert.equal(drawer.form.targets[1].nodeId, "node-3");
  assert.equal(drawer.form.targets[2].nodeId, "node-2");
  click(host, "[data-od-compose-schedule-target-remove]", {
    odComposeScheduleTargetRemove: "1"
  });
  assert.equal(drawer.form.targets.length, 2);
  assert.equal(drawer.form.targets[1].nodeId, "node-2");

  click(host, "[data-od-compose-schedule-history]", {
    odComposeScheduleHistory: scheduleFixture().id
  });
  await flush();
  assert.match(host.innerHTML, /od-compose-schedule-history-targets/);
  assert.match(host.innerHTML, /Node Two · api-stack/);
  assert.match(host.innerHTML, /已跳过/);
  assert.match(host.innerHTML, /前序目标失败，已跳过/);
  assert.match(host.innerHTML, /A &lt;b&gt;output&lt;\/b&gt;/);
  assert.equal(host.innerHTML.includes("<script>alert(1)</script>"), false);
  cleanup();
});

test("Compose schedule drawer exports JSON and CSV through Blob download", async () => {
  const downloads = [];
  const anchors = [];
  const fakeDocument = {
    activeElement: null,
    body: {
      appendChild(node) {
        downloads.push(node);
      }
    },
    createElement(tag) {
      const node = {
        tag,
        style: {},
        click() {
          anchors.push({ href: node.href, download: node.download });
        },
        remove() {}
      };
      return node;
    }
  };
  const fakeUrlApi = {
    created: [],
    createObjectURL(blob) {
      const url = `blob:orbitdesk-${this.created.length}`;
      this.created.push({ url, blob });
      return url;
    },
    revokeObjectURL() {}
  };
  class FakeBlob {
    constructor(parts, options) {
      this.parts = parts;
      this.type = options?.type || "";
    }
  }
  const system = loadSystemModule({
    document: fakeDocument,
    URL: fakeUrlApi,
    Blob: FakeBlob
  });
  const calls = [];
  const notifications = [];
  const api = baseApi(calls);
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(win, host, baseContext(api, {
    tab: "services",
    notify: (message, kind) => notifications.push({ message, kind })
  }));
  await flush();
  click(host, "[data-od-compose-schedules]");
  await flush();

  click(host, "[data-od-compose-schedule-export]", {
    odComposeScheduleExport: "json"
  });
  await flush();
  const jsonCall = calls.find((call) =>
    call.route === "/node/system/composeSchedules/export" &&
    call.payload.format === "json"
  );
  assert.ok(jsonCall);
  assert.equal(jsonCall.payload.id, "node-1");
  assert.equal(anchors.length, 1);
  assert.equal(anchors[0].download, "orbitdesk-compose-schedules-2026-12-29.json");
  assert.equal(fakeUrlApi.created[0].blob.type, "application/json;charset=utf-8");
  assert.equal(notifications.some((item) => /已导出 2 个 Compose 计划/.test(item.message)), true);

  click(host, "[data-od-compose-schedule-export]", {
    odComposeScheduleExport: "csv"
  });
  await flush();
  const csvCall = calls.find((call) =>
    call.route === "/node/system/composeSchedules/export" &&
    call.payload.format === "csv"
  );
  assert.ok(csvCall);
  assert.equal(anchors[1].download, "orbitdesk-compose-schedules-2026-12-29.csv");
  assert.equal(fakeUrlApi.created[1].blob.type, "text/csv;charset=utf-8");
  assert.match(fakeUrlApi.created[1].blob.parts[0], /scheduleId,name/);
  cleanup();
});

test("Compose schedule orchestration and export UI is statically wired", () => {
  const js = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.css"),
    "utf8"
  );
  for (const endpoint of [
    "/node/system/composeSchedules/export",
    "/node/list"
  ]) {
    assert.match(js, new RegExp(endpoint.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(js, /data-od-compose-schedule-target-add/);
  assert.match(js, /data-od-compose-schedule-target-node/);
  assert.match(js, /data-od-compose-schedule-target-project/);
  assert.match(js, /data-od-compose-schedule-target-files/);
  assert.match(js, /data-od-compose-schedule-failure-policy/);
  assert.match(js, /data-od-compose-schedule-export="json"/);
  assert.match(js, /data-od-compose-schedule-export="csv"/);
  assert.match(js, /od-compose-schedule-history-targets/);
  assert.match(css, /\.od-compose-schedule-targets\s*\{/);
  assert.match(css, /\.od-compose-schedule-target\s*\{/);
  assert.match(css, /\.od-compose-schedule-history-target\s*\{/);
});
