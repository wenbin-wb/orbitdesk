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

test("window resize geometry supports all eight directions and viewport bounds", () => {
  const helpers = loadDesktopModule().__test;
  const origin = { x: 100, y: 100, w: 500, h: 400 };
  const viewport = { width: 1440, height: 900, dock: 84 };
  const resize = (direction, dx, dy) =>
    helpers.resizeWindowRect(origin, direction, dx, dy, 420, 280, viewport);

  assert.deepEqual({ ...resize("se", 50, 30) }, { x: 100, y: 100, w: 550, h: 430 });
  assert.deepEqual({ ...resize("nw", 50, 30) }, { x: 150, y: 130, w: 450, h: 370 });
  assert.deepEqual({ ...resize("ne", 50, 30) }, { x: 100, y: 130, w: 550, h: 370 });
  assert.deepEqual({ ...resize("sw", 50, 30) }, { x: 150, y: 100, w: 450, h: 430 });
  assert.deepEqual({ ...resize("w", 100, 0) }, { x: 180, y: 100, w: 420, h: 400 });
  assert.equal(resize("n", 0, -100).y, 56);
  assert.equal(resize("n", 0, -100).h, 444);
  assert.equal(resize("e", 2000, 0).w, 1332);
  assert.equal(resize("s", 0, 2000).h, 716);
  assert.equal(resize("nw", -2000, -2000).x, 8);
  assert.equal(resize("nw", -2000, -2000).w, 592);
  assert.equal(resize("nw", -2000, -2000).y, 56);
  assert.equal(resize("nw", -2000, -2000).h, 444);
});

test("workspace tab reorder and notification retention helpers are deterministic", () => {
  const helpers = loadDesktopModule().__test;
  assert.deepEqual(
    Array.from(helpers.reorderWorkspaceTabs(["a", "b", "c"], "c", "a", true)),
    ["c", "a", "b"]
  );
  assert.deepEqual(
    Array.from(helpers.reorderWorkspaceTabs(["a", "b", "c"], "a", "c", false)),
    ["b", "c", "a"]
  );
  assert.equal(helpers.reorderWorkspaceTabs(["a", "b"], "a", "a", true), null);
  assert.equal(helpers.reorderWorkspaceTabs(["a", "b"], "x", "a", true), null);

  assert.equal(helpers.normalizeNotificationRetentionDays(7), 7);
  assert.equal(helpers.normalizeNotificationRetentionDays("90"), 90);
  assert.equal(helpers.normalizeNotificationRetentionDays(10), 30);
  assert.equal(helpers.normalizeNotificationRetentionDays("bad"), 30);

  const now = 1_800_000_000_000;
  const day = 24 * 60 * 60 * 1000;
  const entries = [
    { id: "fresh", at: now - day / 2 },
    { id: "week", at: now - 10 * day },
    { id: "old", at: now - 40 * day },
    { id: "missing", at: 0 }
  ];
  assert.deepEqual(
    Array.from(helpers.pruneDesktopNotifications(entries, 30, now), (entry) => entry.id),
    ["fresh", "week"]
  );
  assert.deepEqual(
    Array.from(helpers.pruneDesktopNotifications(entries, 7, now), (entry) => entry.id),
    ["fresh"]
  );
});

test("recycle bin filtering matches name, original path and type", () => {
  const helpers = loadDesktopModule().__test;
  const entries = [
    { id: "1", name: "app.log", originalPath: "/var/log/app.log", type: "file" },
    { id: "2", name: "logs", originalPath: "/srv/logs", type: "directory" },
    { id: "3", name: "latest", originalPath: "/srv/latest", type: "symlink" }
  ];
  assert.deepEqual(
    Array.from(helpers.filterRecycleEntries(entries, "log", ""), (entry) => entry.id),
    ["1", "2"]
  );
  assert.deepEqual(
    Array.from(helpers.filterRecycleEntries(entries, "", "directory"), (entry) => entry.id),
    ["2"]
  );
  assert.deepEqual(
    Array.from(helpers.filterRecycleEntries(entries, "latest", "symlink"), (entry) => entry.id),
    ["3"]
  );
  assert.equal(helpers.filterRecycleEntries(entries, "missing", "").length, 0);
});

test("desktop P2 interactions, recycle batch UI and notification settings are wired", () => {
  const root = path.join(__dirname, "..");
  const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");
  const desktop = read("src/renderer/desktop.js");
  const css = read("src/renderer/desktop.css");

  assert.match(desktop, /data-od-window-overview-layer/);
  assert.match(desktop, /function renderWindowOverview/);
  assert.match(desktop, /function sanitizeThumbnailClone/);
  assert.match(desktop, /data-od-wo-card/);
  assert.match(desktop, /data-od-wo-action="tile"/);
  assert.match(desktop, /data-od-wo-action="minimize-all"/);
  assert.match(desktop, /aria-modal="true" aria-labelledby="od-wo-title"/);
  assert.match(desktop, /function closeWindowOverview/);
  assert.match(desktop, /trapModalFocus\(event, panel\)/);

  assert.match(desktop, /draggable="true" data-od-workspace-tab=/);
  assert.match(desktop, /function reorderWorkspaceTabs/);
  assert.match(desktop, /function moveWorkspaceTabByKeyboard/);
  assert.match(desktop, /root\.addEventListener\("dragstart", onDragStart\)/);
  assert.match(desktop, /root\.addEventListener\("dragover", onDragOver\)/);
  assert.match(desktop, /root\.addEventListener\("drop", onDrop\)/);
  assert.match(desktop, /event\.altKey[\s\S]*arrowleft/);

  assert.match(desktop, /WINDOW_RESIZE_DIRECTIONS/);
  assert.match(desktop, /data-od-resize="\$\{direction\}"/);
  assert.match(desktop, /function resizeWindowRect/);
  assert.match(desktop, /snapState/);
  assert.match(desktop, /restoreRect/);
  assert.match(desktop, /wasSnapped/);
  assert.match(desktop, /win\.snapState = \{[\s\S]*zone/);

  assert.match(desktop, /data-od-recycle-search/);
  assert.match(desktop, /data-od-recycle-kind/);
  assert.match(desktop, /data-od-recycle-select-all/);
  assert.match(desktop, /data-od-recycle-batch-restore/);
  assert.match(desktop, /data-od-recycle-batch-purge/);
  assert.match(desktop, /data-od-recycle-cleanup/);
  assert.match(desktop, /\/node\/files\/trash\/restoreBatch/);
  assert.match(desktop, /\/node\/files\/trash\/purgeBatch/);
  assert.match(desktop, /\/node\/files\/trash\/cleanup/);
  assert.match(desktop, /olderThanDays: days/);

  assert.match(desktop, /data-od-pref-notification-retention/);
  assert.match(desktop, /data-od-pref-system-notifications/);
  assert.match(desktop, /data-od-pref-system-notifications-background/);
  assert.match(desktop, /window\.orbit\?\.notifications/);
  assert.match(desktop, /requestSystemNotificationPermission/);
  assert.match(desktop, /pruneDesktopNotifications/);
  assert.match(desktop, /system: true/);

  assert.match(desktop, /id: "overview", icon: "activity"/);
  assert.match(desktop, /id: "storage", icon: "disk"/);

  assert.match(css, /\.od-window-overview\s*\{/);
  assert.match(css, /\.od-wo-card\s*\{/);
  assert.match(css, /\.od-wo-preview-scale\s*\{/);
  assert.match(css, /\.od-window-resize\.is-nw\s*\{/);
  assert.match(css, /\.od-window-resize\.is-se\s*\{/);
  assert.match(css, /\.od-workspace-tab\.is-dragging\s*\{/);
  assert.match(css, /\.od-workspace-tab\.is-drop-before\s*\{/);
  assert.match(css, /\.od-recycle-controls\s*\{/);
  assert.match(css, /\.od-recycle-notice\s*\{/);
  assert.match(css, /\.od-recycle-item\.is-selected\s*\{/);
});
