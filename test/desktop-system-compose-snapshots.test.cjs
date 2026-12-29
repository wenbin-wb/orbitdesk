const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const SNAPSHOT_ID = "cs-20261225123456-abcdef12";
const PRE_RESTORE_ID = "cs-20261225123457-bcdef123";
const CREATED_ID = "cs-20261225130000-1234abcd";
const SECOND_SNAPSHOT_ID = "cs-20261225120000-fedcba98";
const SNAPSHOT_HASH = "a".repeat(64);
const SECOND_HASH = "b".repeat(64);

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
  const focusLog = [];
  const host = {
    innerHTML: "",
    isConnected: true,
    focusLog,
    addEventListener(type, handler) {
      listeners.set(type, handler);
    },
    querySelector(selector) {
      if (selector === "button[data-od-compose-snapshot-close]") {
        return { focus: () => focusLog.push("snapshot-close") };
      }
      return null;
    },
    querySelectorAll(selector) {
      if (selector === "[data-od-compose-snapshots]") {
        const projects = [];
        const pattern = /data-od-compose-snapshots="([^"]+)"/g;
        let match;
        while ((match = pattern.exec(host.innerHTML)) !== null) {
          if (!projects.includes(match[1])) projects.push(match[1]);
        }
        return projects.map((project) => ({
          dataset: {
            odComposeSnapshots: project,
            odComposeProject: project
          },
          focus: () => focusLog.push(`trigger:${project}`)
        }));
      }
      if (selector === "[data-od-compose-snapshot-select]") {
        const ids = [];
        const pattern = /data-od-compose-snapshot-select="([^"]+)"/g;
        let match;
        while ((match = pattern.exec(host.innerHTML)) !== null) {
          if (!ids.includes(match[1])) ids.push(match[1]);
        }
        return ids.map((id) => ({
          dataset: { odComposeSnapshotSelect: id },
          value: id,
          focus: () => focusLog.push(`select:${id}`)
        }));
      }
      return [];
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

function selectSnapshot(host, snapshotId) {
  host.listeners.get("change")({
    target: {
      matches(selector) {
        return selector === "[data-od-compose-snapshot-select]";
      },
      dataset: { odComposeSnapshotSelect: snapshotId },
      value: snapshotId
    }
  });
}

function escapeKey(host) {
  host.listeners.get("keydown")({
    key: "Escape",
    preventDefault() {}
  });
}

function flush() {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

function snapshotFixture(id, hash, extras = {}) {
  return {
    id,
    snapshotId: id,
    project: "orbit-stack",
    kind: "manual",
    createdAt: Date.parse("2026-12-25T12:34:56.000Z"),
    createdAtSeconds: 1798192496,
    fileCount: 1,
    totalBytes: 1234,
    sizeBytes: 1234,
    hash,
    contentHash: hash,
    files: [{
      path: "/srv/orbit/docker-compose.yml",
      state: "present",
      exists: true,
      sizeBytes: 1234,
      mode: "644",
      owner: "0:0",
      sha256: hash
    }],
    ...extras
  };
}

function baseApi(calls, options = {}) {
  const snapshots = options.snapshots || [
    snapshotFixture(SNAPSHOT_ID, SNAPSHOT_HASH),
    snapshotFixture(PRE_RESTORE_ID, "c".repeat(64), {
      kind: "pre-restore",
      createdAt: Date.parse("2026-12-25T12:34:57.000Z")
    })
  ];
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
          projects: options.projects || [{
            name: "orbit-stack",
            status: "running(1)",
            configFiles: ["/srv/orbit/docker-compose.yml"],
            workingDir: "/srv/orbit"
          }]
        };
      }
      if (route === "/node/system/composeSnapshotList") {
        if (typeof options.list === "function") {
          return options.list(payload, snapshots);
        }
        return {
          ok: true,
          project: payload.project,
          snapshots,
          total: snapshots.length,
          empty: snapshots.length === 0
        };
      }
      if (route === "/node/system/composeSnapshotCreate") {
        if (typeof options.create === "function") {
          return options.create(payload, snapshots);
        }
        const created = snapshotFixture(CREATED_ID, "d".repeat(64));
        snapshots.unshift(created);
        return { ok: true, snapshotId: CREATED_ID, snapshot: created };
      }
      if (route === "/node/system/composeSnapshotDiff") {
        if (typeof options.diff === "function") {
          return options.diff(payload);
        }
        return {
          ok: true,
          project: payload.project,
          snapshotId: payload.snapshotId,
          direction: "current-to-snapshot",
          hasChanges: true,
          noChanges: false,
          summary: { added: 1, changed: 1, removed: 1, totalFiles: 3 },
          truncated: false,
          files: [
            {
              path: "/srv/orbit/docker-compose.yml",
              status: "changed",
              currentSha256: "1".repeat(64),
              snapshotSha256: "2".repeat(64),
              diff: "--- a/srv/orbit/docker-compose.yml\n+++ b/srv/orbit/docker-compose.yml\n@@ -1 +1 @@\n-old: 中文\n+new: <script>alert('x')</script> & 中文",
              truncated: false
            },
            {
              path: "/srv/orbit/added.yaml",
              status: "added",
              currentSha256: "",
              snapshotSha256: "3".repeat(64),
              diff: "--- /dev/null\n+++ b/srv/orbit/added.yaml\n@@ -0,0 +1 @@\n+restored: 快照",
              truncated: false
            },
            {
              path: "/srv/orbit/current-only.yml",
              status: "removed",
              snapshotTracked: false,
              currentSha256: "4".repeat(64),
              snapshotSha256: "",
              diff: "--- a/srv/orbit/current-only.yml\n+++ /dev/null\n@@ -1 +0,0 @@\n-only: 当前",
              truncated: false
            }
          ]
        };
      }
      if (route === "/node/system/composeSnapshotRestore") {
        if (typeof options.restore === "function") {
          return options.restore(payload, snapshots);
        }
        return {
          ok: true,
          restored: true,
          rolledBack: false,
          project: payload.project,
          snapshotId: payload.snapshotId,
          preRestoreSnapshotId: PRE_RESTORE_ID,
          preRestoreCreatedAt: Date.parse("2026-12-25T12:34:57.000Z"),
          fileCount: 1
        };
      }
      return {};
    }
  };
  return { api, snapshots };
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

test("Compose snapshot drawer creates, previews escaped diff and restores with confirmation", async () => {
  const system = loadSystemModule();
  const calls = [];
  const confirmations = [];
  const notifications = [];
  const { api } = baseApi(calls);
  const host = createHost();
  const cleanup = system.mountPanel(
    { data: {} },
    host,
    baseContext(api, {
      tab: "services",
      confirm: (message) => {
        confirmations.push(message);
        return true;
      },
      notify: (message, kind) => notifications.push({ message, kind })
    })
  );
  await flush();

  assert.match(host.innerHTML, /data-od-compose-snapshots="orbit-stack"/);
  assert.match(host.innerHTML, /配置快照\/回滚/);
  click(host, "[data-od-compose-snapshots]", {
    odComposeSnapshots: "orbit-stack",
    odComposeProject: "orbit-stack"
  });
  await flush();

  assert.equal(calls.some((call) => call.route === "/node/system/composeSnapshotList"), true);
  assert.match(host.innerHTML, /data-od-compose-snapshot-drawer/);
  assert.match(host.innerHTML, new RegExp(SNAPSHOT_ID));
  assert.match(host.innerHTML, new RegExp(SNAPSHOT_HASH));
  const expectedTime = new Intl.DateTimeFormat("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false
  }).format(new Date("2026-12-25T12:34:56.000Z"));
  assert.equal(host.innerHTML.includes(expectedTime), true);
  assert.match(host.innerHTML, /恢复前自动快照/);
  assert.equal(host.focusLog.includes("snapshot-close"), true);

  selectSnapshot(host, PRE_RESTORE_ID);
  assert.equal(host.focusLog.includes(`select:${PRE_RESTORE_ID}`), true);
  selectSnapshot(host, SNAPSHOT_ID);
  assert.equal(host.focusLog.includes(`select:${SNAPSHOT_ID}`), true);

  click(host, "[data-od-compose-snapshot-create]");
  await flush();
  const createCall = calls.find((call) => call.route === "/node/system/composeSnapshotCreate");
  assert.ok(createCall);
  assert.equal(createCall.payload.confirm, true);
  assert.equal(createCall.payload.project, "orbit-stack");
  assert.deepEqual(Array.from(createCall.payload.configFiles), ["/srv/orbit/docker-compose.yml"]);
  assert.match(host.innerHTML, new RegExp(CREATED_ID));
  assert.equal(confirmations.length, 1);
  assert.equal(notifications.some((item) => /已创建配置快照/.test(item.message)), true);

  selectSnapshot(host, SNAPSHOT_ID);
  click(host, "[data-od-compose-snapshot-diff]");
  await flush();
  const diffCall = calls.find((call) => call.route === "/node/system/composeSnapshotDiff");
  assert.ok(diffCall);
  assert.equal(diffCall.payload.snapshotId, SNAPSHOT_ID);
  assert.equal(diffCall.payload.confirm, undefined);
  assert.match(host.innerHTML, /恢复差异预览/);
  assert.match(host.innerHTML, /当前配置 → 所选快照/);
  assert.match(host.innerHTML, /内容变更/);
  assert.match(host.innerHTML, /恢复后新增/);
  assert.match(host.innerHTML, /仅当前配置存在/);
  assert.match(host.innerHTML, /中文/);
  assert.match(host.innerHTML, /&lt;script&gt;alert\(&#39;x&#39;\)&lt;\/script&gt; &amp; 中文/);
  assert.equal(host.innerHTML.includes("<script>alert('x')</script>"), false);

  click(host, "[data-od-compose-snapshot-refresh]");
  await flush();
  assert.doesNotMatch(host.innerHTML, /恢复差异预览/);
  assert.doesNotMatch(host.innerHTML, /仅当前配置存在/);
  assert.match(host.innerHTML, new RegExp(SNAPSHOT_ID));

  click(host, "[data-od-compose-snapshot-restore]");
  await flush();
  const restoreCall = calls.find((call) => call.route === "/node/system/composeSnapshotRestore");
  assert.ok(restoreCall);
  assert.equal(restoreCall.payload.confirm, true);
  assert.equal(restoreCall.payload.snapshotId, SNAPSHOT_ID);
  assert.equal(restoreCall.payload.project, "orbit-stack");
  assert.equal(confirmations.length, 2);
  assert.match(confirmations[1], /pre-restore/);
  assert.match(confirmations[1], /\/srv\/orbit\/docker-compose\.yml/);
  assert.match(host.innerHTML, /已恢复配置快照/);
  assert.match(host.innerHTML, new RegExp(`恢复前快照为 ${PRE_RESTORE_ID}`));
  assert.equal(calls.filter((call) => call.route === "/node/system/composeSnapshotCreate").length, 1);
  assert.equal(calls.filter((call) => call.route === "/node/system/composeSnapshotRestore").length, 1);
  assert.equal(calls.filter((call) => call.route === "/node/system/composeSnapshotList").length >= 3, true);

  escapeKey(host);
  assert.equal(host.innerHTML.includes("data-od-compose-snapshot-drawer"), false);
  assert.equal(host.focusLog.at(-1), "trigger:orbit-stack");
  cleanup();
});

test("Compose snapshot write confirmation cancellation prevents create and restore", async () => {
  const system = loadSystemModule();
  const calls = [];
  const { api } = baseApi(calls);
  const host = createHost();
  const cleanup = system.mountPanel(
    { data: {} },
    host,
    baseContext(api, { tab: "services", confirm: () => false })
  );
  await flush();
  click(host, "[data-od-compose-snapshots]", {
    odComposeSnapshots: "orbit-stack",
    odComposeProject: "orbit-stack"
  });
  await flush();

  click(host, "[data-od-compose-snapshot-create]");
  click(host, "[data-od-compose-snapshot-restore]");
  await flush();
  assert.equal(calls.some((call) => call.route === "/node/system/composeSnapshotCreate"), false);
  assert.equal(calls.some((call) => call.route === "/node/system/composeSnapshotRestore"), false);
  assert.match(host.innerHTML, new RegExp(SNAPSHOT_ID));
  cleanup();
});

test("Compose snapshot drawer shows loading, empty and error states", async () => {
  const system = loadSystemModule();
  const calls = [];
  const pending = deferred();
  let listAttempt = 0;
  const { api } = baseApi(calls, {
    list: async () => {
      listAttempt += 1;
      if (listAttempt === 1) return pending.promise;
      throw new Error("snapshot list failed");
    }
  });
  const host = createHost();
  const cleanup = system.mountPanel(
    { data: {} },
    host,
    baseContext(api, { tab: "services" })
  );
  await flush();
  click(host, "[data-od-compose-snapshots]", {
    odComposeSnapshots: "orbit-stack",
    odComposeProject: "orbit-stack"
  });
  assert.match(host.innerHTML, /data-od-compose-snapshot-drawer/);
  assert.match(host.innerHTML, /正在读取 Compose 配置快照/);
  assert.match(host.innerHTML, /data-od-compose-snapshot-create[^>]*disabled/);
  assert.match(host.innerHTML, /data-od-compose-snapshot-refresh[^>]*disabled/);
  assert.match(host.innerHTML, /data-od-compose-snapshot-diff[^>]*disabled/);
  assert.match(host.innerHTML, /data-od-compose-snapshot-restore[^>]*disabled/);

  pending.resolve({ ok: true, project: "orbit-stack", snapshots: [], total: 0, empty: true });
  await flush();
  assert.match(host.innerHTML, /暂无配置快照/);

  click(host, "[data-od-compose-snapshot-refresh]");
  await flush();
  assert.match(host.innerHTML, /snapshot list failed/);
  assert.doesNotMatch(host.innerHTML, /data-od-compose-snapshot-refresh[^>]*disabled/);
  cleanup();
});

test("Compose snapshot drawer renders an explicit no-difference result", async () => {
  const system = loadSystemModule();
  const calls = [];
  const { api } = baseApi(calls, {
    snapshots: [snapshotFixture(SNAPSHOT_ID, SNAPSHOT_HASH)],
    diff: (payload) => Promise.resolve({
      ok: true,
      project: payload.project,
      snapshotId: payload.snapshotId,
      hasChanges: false,
      noChanges: true,
      message: "当前配置与所选快照一致",
      summary: { added: 0, changed: 0, removed: 0, totalFiles: 1 },
      files: [],
      truncated: false
    })
  });
  const host = createHost();
  const cleanup = system.mountPanel(
    { data: {} },
    host,
    baseContext(api, { tab: "services" })
  );
  await flush();
  click(host, "[data-od-compose-snapshots]", {
    odComposeSnapshots: "orbit-stack",
    odComposeProject: "orbit-stack"
  });
  await flush();
  click(host, "[data-od-compose-snapshot-diff]");
  await flush();
  assert.match(host.innerHTML, /当前配置与所选快照一致/);
  assert.match(host.innerHTML, /没有需要恢复的文件差异/);
  assert.equal(host.innerHTML.includes("od-compose-diff-card"), false);
  cleanup();
});

test("Compose snapshot create is serialized while a request is pending", async () => {
  const system = loadSystemModule();
  const calls = [];
  const pendingCreate = deferred();
  const { api, snapshots } = baseApi(calls, {
    create: async () => pendingCreate.promise
  });
  const host = createHost();
  const cleanup = system.mountPanel(
    { data: {} },
    host,
    baseContext(api, { tab: "services" })
  );
  await flush();
  click(host, "[data-od-compose-snapshots]", {
    odComposeSnapshots: "orbit-stack",
    odComposeProject: "orbit-stack"
  });
  await flush();

  click(host, "[data-od-compose-snapshot-create]");
  click(host, "[data-od-compose-snapshot-create]");
  await flush();
  assert.equal(calls.filter((call) => call.route === "/node/system/composeSnapshotCreate").length, 1);
  assert.match(host.innerHTML, /创建中…/);
  assert.match(host.innerHTML, /data-od-compose-snapshot-create[^>]*disabled/);
  assert.match(host.innerHTML, /data-od-compose-snapshot-restore[^>]*disabled/);

  const created = snapshotFixture(CREATED_ID, "d".repeat(64));
  snapshots.unshift(created);
  pendingCreate.resolve({ ok: true, snapshotId: CREATED_ID, snapshot: created });
  await flush();
  assert.equal(calls.filter((call) => call.route === "/node/system/composeSnapshotCreate").length, 1);
  assert.match(host.innerHTML, new RegExp(CREATED_ID));
  assert.match(host.innerHTML, /已创建配置快照/);
  cleanup();
});

test("Compose snapshot drawer discards stale project and node responses", async () => {
  const system = loadSystemModule();
  const calls = [];
  const pendingByProject = new Map();
  const projects = [
    {
      name: "orbit-stack",
      status: "running(1)",
      configFiles: ["/srv/orbit/docker-compose.yml"]
    },
    {
      name: "web-stack",
      status: "running(1)",
      configFiles: ["/srv/web/compose.yml"]
    }
  ];
  const { api } = baseApi(calls, {
    projects,
    list: (payload) => {
      const pending = deferred();
      pendingByProject.set(payload.project, pending);
      return pending.promise;
    }
  });
  let currentNode = true;
  const host = createHost();
  const cleanup = system.mountPanel(
    { data: {} },
    host,
    baseContext(api, {
      tab: "services",
      isCurrent: () => currentNode
    })
  );
  await flush();

  click(host, "[data-od-compose-snapshots]", {
    odComposeSnapshots: "orbit-stack",
    odComposeProject: "orbit-stack"
  });
  click(host, "[data-od-compose-snapshots]", {
    odComposeSnapshots: "web-stack",
    odComposeProject: "web-stack"
  });
  assert.equal(host.innerHTML.includes("web-stack"), true);
  const orbitPending = pendingByProject.get("orbit-stack");
  const webPending = pendingByProject.get("web-stack");
  assert.ok(orbitPending);
  assert.ok(webPending);

  orbitPending.resolve({
    ok: true,
    project: "orbit-stack",
    snapshots: [snapshotFixture(SNAPSHOT_ID, SNAPSHOT_HASH)]
  });
  await flush();
  assert.equal(host.innerHTML.includes(SNAPSHOT_ID), false);

  webPending.resolve({
    ok: true,
    project: "web-stack",
    snapshots: [snapshotFixture(SECOND_SNAPSHOT_ID, SECOND_HASH)]
  });
  await flush();
  assert.equal(host.innerHTML.includes(SECOND_SNAPSHOT_ID), true);
  assert.equal(host.innerHTML.includes(SNAPSHOT_HASH), false);

  currentNode = false;
  click(host, "[data-od-compose-snapshots]", {
    odComposeSnapshots: "orbit-stack",
    odComposeProject: "orbit-stack"
  });
  const staleNodePending = pendingByProject.get("orbit-stack");
  staleNodePending.resolve({
    ok: true,
    project: "orbit-stack",
    snapshots: [snapshotFixture("cs-20261225150000-deadbeef", "e".repeat(64))]
  });
  await flush();
  assert.equal(host.innerHTML.includes("cs-20261225150000-deadbeef"), false);
  cleanup();
});

test("Compose snapshot drawer stays open and rejects close while restore is running", async () => {
  const system = loadSystemModule();
  const calls = [];
  const notifications = [];
  const pendingRestore = deferred();
  const { api } = baseApi(calls, {
    restore: async () => pendingRestore.promise
  });
  const host = createHost();
  const cleanup = system.mountPanel(
    { data: {} },
    host,
    baseContext(api, {
      tab: "services",
      confirm: () => true,
      notify: (message, kind) => notifications.push({ message, kind })
    })
  );
  await flush();
  click(host, "[data-od-compose-snapshots]", {
    odComposeSnapshots: "orbit-stack",
    odComposeProject: "orbit-stack"
  });
  await flush();
  click(host, "[data-od-compose-snapshot-restore]");
  await flush();
  assert.match(host.innerHTML, /恢复中/);
  assert.match(host.innerHTML, /data-od-compose-snapshot-close[^>]*disabled/);

  escapeKey(host);
  assert.match(host.innerHTML, /data-od-compose-snapshot-drawer/);
  assert.equal(
    notifications.some((item) => /正在恢复 Compose 配置快照/.test(item.message)),
    true
  );

  pendingRestore.resolve({
    ok: true,
    restored: true,
    rolledBack: false,
    project: "orbit-stack",
    snapshotId: SNAPSHOT_ID,
    preRestoreSnapshotId: PRE_RESTORE_ID,
    preRestoreCreatedAt: Date.parse("2026-12-25T12:34:57.000Z"),
    fileCount: 1
  });
  await flush();
  escapeKey(host);
  assert.equal(host.innerHTML.includes("data-od-compose-snapshot-drawer"), false);
  cleanup();
});

test("Compose snapshot UI source includes bilingual controls and drawer styles", () => {
  const js = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.css"),
    "utf8"
  );
  for (const endpoint of [
    "/node/system/composeSnapshotCreate",
    "/node/system/composeSnapshotList",
    "/node/system/composeSnapshotDiff",
    "/node/system/composeSnapshotRestore"
  ]) {
    assert.match(js, new RegExp(endpoint.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(js, /data-od-compose-snapshots/);
  assert.match(js, /data-od-compose-snapshot-drawer/);
  assert.match(js, /t\("配置快照\/回滚", "Config snapshots \/ rollback"\)/);
  assert.match(js, /关闭 Compose 配置快照/);
  assert.match(js, /snapshotId/);
  assert.match(js, /composeSnapshotDiffSeq/);
  assert.match(js, /composeSnapshotSessionSeq/);
  assert.match(js, /trapComposeSnapshotFocus/);
  assert.match(js, /完成前无法关闭/);
  assert.match(css, /\.od-compose-snapshot-drawer\s*\{/);
  assert.match(css, /\.od-compose-snapshot-toolbar\s*\{/);
  assert.match(css, /\.od-compose-diff-card\s*\{/);
  assert.match(css, /\.od-compose-snapshot-no-diff\s*\{/);
});
