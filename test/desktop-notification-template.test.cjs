const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

function loadDesktopModule() {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const storage = new Map();
  const context = {
    window: {
      OrbitIcons: { get: () => "" },
      OrbitApi: {},
      innerWidth: 1440,
      innerHeight: 900,
      localStorage: {
        getItem: (key) => storage.get(key) ?? null,
        setItem: (key, value) => storage.set(key, String(value)),
        removeItem: (key) => storage.delete(key)
      },
      addEventListener() {},
      removeEventListener() {},
      setInterval,
      clearInterval,
      requestAnimationFrame: (callback) => setTimeout(callback, 0),
      confirm: () => true
    },
    document: {
      documentElement: { lang: "zh-CN" },
      getElementById: () => null,
      createElement: () => ({
        style: {},
        dataset: {},
        classList: { add() {}, remove() {}, toggle() {} },
        addEventListener() {},
        removeEventListener() {},
        querySelector: () => null,
        querySelectorAll: () => [],
        appendChild() {},
        remove() {}
      }),
      addEventListener() {},
      removeEventListener() {}
    },
    console,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    TextEncoder,
    Intl
  };
  context.window.window = context.window;
  context.window.document = context.document;
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "desktop.js" });
  return context.window.OrbitDesktop;
}

test("notification templates normalize defensively and render supported variables", () => {
  const helpers = loadDesktopModule().__test;
  assert.equal(
    helpers.normalizeNotificationTitleTemplate("  Orb\u0000itDesk\n  "),
    "Orb itDesk"
  );
  assert.equal(
    helpers.normalizeNotificationTitleTemplate(""),
    helpers.DEFAULT_NOTIFICATION_TITLE_TEMPLATE
  );
  assert.equal(
    helpers.normalizeNotificationTitleTemplate("x".repeat(200)).length,
    helpers.MAX_NOTIFICATION_TITLE_TEMPLATE
  );
  assert.equal(
    helpers.normalizeNotificationBodyTemplate(
      "  第一行  \r\n第二行\u0000\r\n\r\n\r\n\r\n第三行  "
    ),
    "第一行\n第二行\n\n\n第三行"
  );
  assert.equal(
    helpers.normalizeNotificationBodyTemplate("   "),
    helpers.DEFAULT_NOTIFICATION_BODY_TEMPLATE
  );

  const rendered = helpers.renderNotificationTemplate(
    "{app} · {category} · {missing} · {unknown}",
    {
      app: "OrbitDesk",
      category: "错误与警告",
      missing: undefined
    },
    120,
    true
  );
  assert.equal(rendered, "OrbitDesk · 错误与警告 · · {unknown}");
  assert.equal(
    helpers.renderNotificationTemplate("a\nb", {}, 10, true),
    "a b"
  );
  assert.equal(
    helpers.renderNotificationTemplate("{message}", { message: "x".repeat(30) }, 8),
    "xxxxxxxx"
  );
});

test("system notification payload preserves defaults and supports custom templates", () => {
  const helpers = loadDesktopModule().__test;
  const entry = {
    message: "上传完成：deploy.tar.gz",
    kind: "success",
    category: "transfers",
    machineId: "node-a"
  };
  const defaults = helpers.buildSystemNotificationPayload(entry, {}, {});
  assert.deepEqual(
    { ...defaults },
    {
      title: helpers.DEFAULT_NOTIFICATION_TITLE_TEMPLATE,
      body: "上传完成：deploy.tar.gz"
    }
  );

  const custom = helpers.buildSystemNotificationPayload(
    entry,
    {
      notificationTitleTemplate: "{app} · {category}",
      notificationBodyTemplate: "{machine}\n{message}\n时间：{time}"
    },
    {
      categoryLabel: "传输",
      machine: "生产节点",
      time: "12-28 21:30"
    }
  );
  assert.deepEqual(
    { ...custom },
    {
      title: "OrbitDesk · 传输",
      body: "生产节点\n上传完成：deploy.tar.gz\n时间：12-28 21:30"
    }
  );
});

test("quiet-hour exceptions support categories and nodes while disabled categories still win", () => {
  const helpers = loadDesktopModule().__test;
  assert.deepEqual(
    Array.from(helpers.normalizeNotificationQuietExceptions([
      "errors",
      "unknown",
      "transfers",
      "errors"
    ])),
    ["transfers", "errors"]
  );
  assert.deepEqual(
    Array.from(helpers.normalizeNotificationQuietExceptionMachines([
      "node-a",
      " node-a ",
      "node-b",
      ""
    ])),
    ["node-a", "node-b"]
  );

  const prefs = {
    notificationQuietHoursEnabled: true,
    notificationQuietStart: "22:00",
    notificationQuietEnd: "08:00",
    notificationQuietExceptions: ["errors"],
    notificationQuietExceptionMachines: ["node-b"]
  };
  const night = new Date(2026, 11, 28, 23, 30, 0);
  const noon = new Date(2026, 11, 28, 12, 0, 0);

  assert.equal(
    helpers.isNotificationQuietHoursBypassed(prefs, "errors", "node-a"),
    true
  );
  assert.equal(
    helpers.isNotificationQuietHoursBypassed(prefs, "info", "node-b"),
    true
  );
  assert.equal(
    helpers.isNotificationQuietHoursBypassed(prefs, "info", "node-a"),
    false
  );
  assert.equal(
    helpers.shouldSuppressForQuietHours(night, prefs, "transfers", "node-a"),
    true
  );
  assert.equal(
    helpers.shouldSuppressForQuietHours(night, prefs, "errors", "node-a"),
    false
  );
  assert.equal(
    helpers.shouldSuppressForQuietHours(night, prefs, "transfers", "node-b"),
    false
  );
  assert.equal(
    helpers.shouldSuppressForQuietHours(noon, prefs, "transfers", "node-a"),
    false
  );
  assert.equal(
    helpers.shouldSuppressForQuietHours(
      night,
      { ...prefs, notificationQuietHoursEnabled: false },
      "transfers",
      "node-a"
    ),
    false
  );
});

test("notification center filtering matches text, unread state, category and machine label", () => {
  const helpers = loadDesktopModule().__test;
  const entries = [
    {
      id: "n1",
      message: "上传完成 deploy.tar.gz",
      kind: "success",
      category: "transfers",
      machineId: "node-a",
      read: false
    },
    {
      id: "n2",
      message: "磁盘空间不足",
      kind: "warning",
      category: "errors",
      machineId: "node-b",
      read: true
    },
    {
      id: "n3",
      message: "模板已保存",
      kind: "info",
      category: "info",
      machineId: "node-a",
      read: false
    }
  ];
  const options = {
    machineNames: { "node-a": "生产节点", "node-b": "备份节点" },
    categoryLabels: { transfers: "传输", errors: "错误与警告", info: "普通信息" }
  };
  assert.deepEqual(
    Array.from(helpers.filterDesktopNotifications(entries, { ...options, query: "生产" })).map((entry) => entry.id),
    ["n1", "n3"]
  );
  assert.deepEqual(
    Array.from(helpers.filterDesktopNotifications(entries, { ...options, filter: "unread" })).map((entry) => entry.id),
    ["n1", "n3"]
  );
  assert.deepEqual(
    Array.from(helpers.filterDesktopNotifications(entries, { ...options, filter: "errors" })).map((entry) => entry.id),
    ["n2"]
  );
  assert.deepEqual(
    Array.from(helpers.filterDesktopNotifications(entries, { ...options, query: "错误与警告", filter: "errors" })).map((entry) => entry.id),
    ["n2"]
  );
  assert.deepEqual(
    Array.from(helpers.filterDesktopNotifications(entries, { ...options, query: "不存在" })),
    []
  );
});

test("desktop settings expose notification template editor and quiet-hour exception controls", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  assert.match(desktop, /DEFAULT_NOTIFICATION_TITLE_TEMPLATE/);
  assert.match(desktop, /DEFAULT_NOTIFICATION_BODY_TEMPLATE/);
  assert.match(desktop, /notificationTitleTemplate/);
  assert.match(desktop, /notificationBodyTemplate/);
  assert.match(desktop, /notificationQuietExceptions/);
  assert.match(desktop, /notificationQuietExceptionMachines/);
  assert.match(desktop, /data-od-pref-notification-title-template/);
  assert.match(desktop, /data-od-pref-notification-body-template/);
  assert.match(desktop, /data-od-notification-variable="\$\{attr\(variable\.key\)\}"/);
  assert.match(desktop, /data-od-notification-template-preview-title/);
  assert.match(desktop, /data-od-notification-template-preview-body/);
  assert.match(desktop, /data-od-save-notification-template/);
  assert.match(desktop, /data-od-reset-notification-template/);
  assert.match(desktop, /data-od-pref-quiet-exception-category="transfers"/);
  assert.match(desktop, /data-od-pref-quiet-exception-category="errors"/);
  assert.match(desktop, /data-od-pref-quiet-exception-category="info"/);
  assert.match(desktop, /data-od-pref-quiet-exception-machine/);
  assert.match(desktop, /shouldSuppressForQuietHours\(/);
  assert.match(desktop, /buildSystemNotificationPayload\(/);
  assert.match(desktop, /previousScrollTop/);
  assert.match(desktop, /data-od-notification-search/);
  assert.match(desktop, /data-od-notification-filter/);
  assert.match(desktop, /data-od-notification-toggle-read/);
  assert.match(desktop, /data-od-notification-delete/);
  assert.match(desktop, /data-od-notification-mark-read/);
  assert.match(desktop, /applyNotificationCenterFilters/);
  assert.match(css, /\.od-notification-template-card\s*\{/);
  assert.match(css, /\.od-template-variable-btn\s*\{/);
  assert.match(css, /\.od-notification-template-preview\s*\{/);
  assert.match(css, /\.od-notification-quiet-exceptions\s*,/);
  assert.match(css, /\.od-nc-notification-tools\s*\{/);
  assert.match(css, /\.od-nc-icon-action\s*\{/);
  assert.match(css, /\.od-nc-notification\[hidden\]/);
});
