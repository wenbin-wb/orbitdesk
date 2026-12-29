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
    Intl,
    URL
  };
  context.window.window = context.window;
  context.window.document = context.document;
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "desktop.js" });
  return context.window.OrbitDesktop;
}

test("shortcut groups normalize names, ids, collapsed state and group membership", () => {
  const helpers = loadDesktopModule().__test;
  assert.equal(helpers.normalizeShortcutGroupName("  日常\u0000  巡检  "), "日常 巡检");
  assert.equal(helpers.normalizeShortcutGroupName("a".repeat(80)).length, 30);
  const groups = helpers.normalizeShortcutGroups([
    { id: "shortcut_group_abcdefgh", name: " 巡检 " },
    { id: "shortcut_group_abcdefgh", name: "重复 ID" },
    { id: "shortcut_group_ijklmnop", name: "巡检" },
    { id: "shortcut_group_qrstuvwx", name: "发布" },
    { id: "apps", name: "保留" },
    null
  ]);
  assert.deepEqual(
    Array.from(groups, (group) => [group.id, group.name]),
    [
      ["shortcut_group_abcdefgh", "巡检"],
      ["shortcut_group_qrstuvwx", "发布"]
    ]
  );
  assert.deepEqual(
    Array.from(helpers.normalizeCollapsedShortcutGroups(
      ["apps", "shortcut_group_abcdefgh", "bad id", "shortcut_group_qrstuvwx", "apps"],
      ["apps", "shortcut_group_abcdefgh"]
    )),
    ["apps", "shortcut_group_abcdefgh"]
  );
  const grouped = helpers.normalizeShortcutDraft({
    type: "folder",
    name: "巡检入口",
    target: "/var/log",
    groupId: "shortcut_group_abcdefgh"
  });
  assert.equal(grouped.groupId, "shortcut_group_abcdefgh");
  const copied = helpers.normalizeShortcutDraft({
    ...grouped,
    id: "",
    name: "巡检入口 副本"
  });
  assert.equal(copied.groupId, "shortcut_group_abcdefgh");
  assert.notEqual(copied.id, grouped.id);
  const invalid = helpers.normalizeShortcutDraft({
    type: "folder",
    name: "没有分组",
    target: "/tmp",
    groupId: "bad group"
  });
  assert.equal(invalid.groupId, "");
});

test("icon grid collision resolution avoids overlaps and keeps explicit positions", () => {
  const helpers = loadDesktopModule().__test;
  assert.deepEqual({ ...helpers.nextFreeGridCell(new Set(["0:0", "0:1"]), 2) }, {
    col: 1,
    row: 0
  });
  const resolved = helpers.resolveIconPositions(
    ["a", "b", "c", "d"],
    {
      a: { col: 0, row: 1 },
      b: { col: 0, row: 1 },
      c: { col: 1, row: 99 },
      d: { col: 0, row: 0 }
    },
    3
  );
  assert.deepEqual({ ...resolved.a }, { col: 0, row: 1 });
  assert.notDeepEqual({ ...resolved.b }, { ...resolved.a });
  assert.deepEqual({ ...resolved.d }, { col: 0, row: 0 });
  assert.ok(resolved.b.col >= 1 || resolved.b.row === 2);
  const cells = new Set(Object.values(resolved).map((item) => `${item.col}:${item.row}`));
  assert.equal(cells.size, Object.keys(resolved).length);
  assert.equal(helpers.quoteShellValue("echo 'safe'"), "'echo '\\''safe'\\'''");
});

test("shortcut group, drag layout and validation UI are wired", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  assert.match(desktop, /data-od-group-dialog/);
  assert.match(desktop, /data-od-group-form/);
  assert.match(desktop, /data-od-shortcut-group/);
  assert.match(desktop, /name="newGroupName"/);
  assert.match(desktop, /data-od-group-toggle=/);
  assert.match(desktop, /data-od-group-menu=/);
  assert.match(desktop, /data-od-add-shortcut-group/);
  assert.match(desktop, /data-od-group-new-shortcut=/);
  assert.match(desktop, /function moveShortcutsToGroup/);
  assert.match(desktop, /function deleteShortcutGroup/);
  assert.match(desktop, /function shortcutGroupMoveMenuItems/);
  assert.match(desktop, /selectedShortcutIds\(/);
  assert.match(desktop, /selectDesktopIcon\([^)]+, true\)/);
  assert.match(desktop, /function startIconDrag/);
  assert.match(desktop, /iconDragCleanup/);
  assert.match(desktop, /data-od-icon-group-body=/);
  assert.match(desktop, /data-od-shortcut-invalid=/);
  assert.match(desktop, /\/node\/system\/networkTest/);
  assert.match(desktop, /sh -n -c/);
  assert.match(desktop, /function validateShortcuts/);
  assert.match(desktop, /data-od-settings-validate-shortcuts/);
  assert.match(css, /\.od-icon-group-body/);
  assert.match(css, /\.od-icon-group\.is-drop-target/);
  assert.match(css, /\.od-icon-drop-slot/);
  assert.match(css, /\.od-icon\.is-dragging/);
  assert.match(css, /\.od-icon-status\.is-invalid/);
  assert.match(css, /\.od-group-dialog-card/);
});
