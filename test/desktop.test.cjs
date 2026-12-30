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

test("desktop environment exposes the expected apps and pure helpers", () => {
  const desktop = loadDesktopModule();
  assert.equal(typeof desktop.open, "function");
  assert.equal(typeof desktop.close, "function");
  assert.equal(typeof desktop.openApp, "function");
  const helpers = desktop.__test;
  assert.deepEqual(
    Array.from(helpers.APPS, (app) => app.id),
    [
      "computer",
      "recycle",
      "files",
      "terminal",
      "sysmonitor",
      "editor",
      "docker",
      "browser",
      "gmai",
      "settings",
      "store"
    ]
  );
  assert.equal(helpers.WALLPAPERS.length, 4);
  assert.equal(helpers.formatBytes(1024 * 1024), "1.00 MB");
  assert.equal(helpers.formatUptime(90061), "1 天 1 小时");
  assert.equal(helpers.formatDateTime(0), "—");
  assert.equal(helpers.normalizeDisks({
    disk: 42,
    disks: [
      { mount: "/", device: "/dev/sda1", percent: 42, totalBytes: 100, usedBytes: 42, availableBytes: 58 },
      { mount: "/data", device: "/dev/sdb1", percent: 70, totalBytes: 200, usedBytes: 140, availableBytes: 60 }
    ]
  }).length, 2);
  assert.equal(helpers.normalizeDisks({ disk: 42 }).length, 1);
  const rows = helpers.parseProcessList([
    "  101     1  12.5  1.2 /usr/bin/nginx",
    "  202   101   3.0  0.4 /usr/bin/python3 app.py",
    "invalid line"
  ].join("\n"));
  assert.equal(rows.length, 2);
  assert.equal(rows[0].pid, "101");
  assert.equal(rows[0].cpu, 12.5);
  assert.equal(rows[1].command, "/usr/bin/python3 app.py");
  const filtered = helpers.filterProcesses(rows, "python");
  assert.equal(filtered.length, 1);
  assert.equal(filtered[0].pid, "202");
  const sorted = helpers.sortProcesses(rows, "cpu", "asc");
  assert.equal(sorted[0].pid, "202");
  assert.equal(sorted[1].pid, "101");
  const assistantHtml = helpers.renderAssistantContent(
    "Run `uptime` **now**\n```bash\nprintf '<script>'\n```"
  );
  assert.match(assistantHtml, /<code>uptime<\/code>/);
  assert.match(assistantHtml, /<strong>now<\/strong>/);
  assert.match(assistantHtml, /od-ai-code/);
  assert.equal(assistantHtml.includes("<script>"), false);
  const text = "Alpha alpha ALPHA";
  assert.deepEqual(
    Array.from(helpers.findTextMatches(text, "alpha"), (match) => match.index),
    [0, 6, 12]
  );
  assert.equal(helpers.replaceAllText(text, "alpha", "x", true), "Alpha x ALPHA");
  assert.equal(helpers.replaceAllText(text, "alpha", "x", false), "x x x");
  assert.deepEqual(
    Array.from(helpers.normalizeDockApps(["terminal", "invalid", "terminal"])),
    ["terminal"]
  );
  assert.equal(helpers.normalizeDockApps([]).length, 0);
  assert.deepEqual({ ...helpers.computeSnapRect("left", 1440, 900) }, {
    x: 8,
    y: 60,
    w: 708,
    h: 748
  });
  assert.deepEqual({ ...helpers.computeSnapRect("right", 1440, 900) }, {
    x: 724,
    y: 60,
    w: 708,
    h: 748
  });
  assert.deepEqual({ ...helpers.computeSnapRect("max", 1440, 900) }, {
    x: 8,
    y: 60,
    w: 1424,
    h: 748
  });
  const launcherTerminal = helpers.launcherItems("terminal");
  assert.equal(launcherTerminal[0].id, "terminal");
  const launcherWallpaper = helpers.launcherItems("壁纸");
  assert.equal(launcherWallpaper.some((item) => item.id === "cycle-wallpaper"), true);
  const folderShortcut = helpers.normalizeShortcutDraft({
    type: "folder",
    name: "  运行日志  ",
    target: "/var//log/../log"
  });
  assert.equal(folderShortcut.name, "运行日志");
  assert.equal(folderShortcut.target, "/var/log");
  assert.equal(folderShortcut.icon, "folder");
  assert.match(folderShortcut.id, /^shortcut_/);
  const webShortcut = helpers.normalizeShortcutDraft({
    type: "web",
    name: "Docs",
    target: "https://docs.example.com/guide"
  });
  assert.match(webShortcut.target, /^https:\/\/docs\.example\.com/);
  assert.equal(webShortcut.icon, "globe");
  assert.equal(helpers.normalizeShortcutDraft({
    type: "web",
    name: "Unsafe",
    target: "javascript:alert(1)"
  }), null);
  assert.equal(helpers.normalizeShortcutDraft({
    type: "command",
    name: "Empty",
    target: "   "
  }), null);
  assert.equal(helpers.normalizeShortcutDraft({
    type: "folder",
    name: "Relative",
    target: "var/log"
  }), null);
  const rect = helpers.clampRect({ x: -100, y: -100, w: 5000, h: 5000 });
  assert.equal(rect.x, 8);
  assert.equal(rect.y, 56);
  assert.ok(rect.w <= 1424);
  assert.ok(rect.h <= 764);
});
