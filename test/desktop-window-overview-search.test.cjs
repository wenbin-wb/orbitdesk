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

test("pinned window apps normalize safely and filter overview entries", () => {
  const helpers = loadDesktopModule().__test;
  assert.deepEqual(
    Array.from(helpers.normalizePinnedWindowApps([
      "files",
      "files",
      "unknown",
      "settings",
      null
    ])),
    ["files", "settings"]
  );
  const many = Array.from({ length: 60 }, (_, index) =>
    index % 2 === 0 ? `files` : `unknown-${index}`
  );
  assert.equal(helpers.normalizePinnedWindowApps(many).length, 1);

  const entries = [
    {
      id: "w1",
      title: "文件 · 生产环境",
      appId: "files",
      app: { nameZh: "文件", nameEn: "Files", descriptionZh: "浏览远程文件", descriptionEn: "Browse remote files" }
    },
    {
      id: "w2",
      title: "系统设置",
      appId: "settings",
      app: { nameZh: "系统设置", nameEn: "System Settings", descriptionZh: "网络与存储", descriptionEn: "Network and storage" }
    },
    {
      id: "w3",
      title: "任务管理器",
      appId: "sysmonitor",
      app: { nameZh: "任务管理器", nameEn: "Task Manager", descriptionZh: "进程列表", descriptionEn: "Process list" }
    }
  ];
  assert.deepEqual(
    Array.from(helpers.filterWindowOverviewEntries(entries, "")).map((item) => item.id),
    ["w1", "w2", "w3"]
  );
  assert.deepEqual(
    Array.from(helpers.filterWindowOverviewEntries(entries, "网络")).map((item) => item.id),
    ["w2"]
  );
  assert.deepEqual(
    Array.from(helpers.filterWindowOverviewEntries(entries, "task manager")).map((item) => item.id),
    ["w3"]
  );
  assert.deepEqual(
    Array.from(helpers.filterWindowOverviewEntries(entries, "不存在")),
    []
  );
});

test("window overview exposes search and pinned thumbnails with keyboard-safe input", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  assert.match(desktop, /pinnedWindowApps/);
  assert.match(desktop, /windowOverviewQuery/);
  assert.match(desktop, /filterWindowOverviewEntries/);
  assert.match(desktop, /applyWindowOverviewFilter/);
  assert.match(desktop, /data-od-window-overview-search/);
  assert.match(desktop, /data-od-wo-action="pin"/);
  assert.match(desktop, /data-od-wo-filter-reset/);
  assert.match(desktop, /!editable && \["ArrowLeft", "ArrowRight"/);
  assert.match(css, /\.od-wo-toolbar\s*\{/);
  assert.match(css, /\.od-wo-search-field\s*\{/);
  assert.match(css, /\.od-wo-card\.is-pinned\s*\{/);
  assert.match(css, /\.od-wo-card\[hidden\]/);
});
