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

test("Dock order normalization and drag reorder are deterministic", () => {
  const helpers = loadDesktopModule().__test;
  assert.deepEqual(
    Array.from(helpers.reorderDockApps(
      ["computer", "files", "terminal", "files", "unknown"],
      "terminal",
      "computer",
      true
    )),
    ["terminal", "computer", "files"]
  );
  assert.deepEqual(
    Array.from(helpers.reorderDockApps(
      ["computer", "files", "terminal"],
      "computer",
      "terminal",
      false
    )),
    ["files", "terminal", "computer"]
  );
  assert.equal(
    helpers.reorderDockApps(["computer", "files"], "computer", "computer", true),
    null
  );
  assert.equal(
    helpers.reorderDockApps(["computer", "files"], "terminal", "files", true),
    null
  );
  assert.equal(
    helpers.reorderDockApps(["computer", "files"], "files", "computer", false),
    null
  );
});

test("Shift range selection and grouped icon movement avoid collisions", () => {
  const helpers = loadDesktopModule().__test;
  const range = helpers.selectIconRange(
    ["a", "b", "c", "d"],
    "b",
    "d",
    new Set(["a"])
  );
  assert.deepEqual(Array.from(range.keys), ["b", "c", "d"]);
  assert.deepEqual(Array.from(range.rangeKeys), ["b", "c", "d"]);
  assert.equal(range.primary, "d");
  assert.equal(range.anchor, "b");

  const moved = helpers.moveSelectedIconPositions(
    ["a", "b", "c", "d"],
    {
      a: { col: 0, row: 0 },
      b: { col: 0, row: 1 },
      c: { col: 1, row: 0 },
      d: { col: 2, row: 0 }
    },
    new Set(["a", "b"]),
    1,
    0,
    3
  );
  assert.deepEqual(Array.from(moved.selected), ["a", "b"]);
  assert.deepEqual({ ...moved.positions.a }, { col: 0, row: 0 });
  assert.deepEqual({ ...moved.positions.b }, { col: 1, row: 1 });
  assert.deepEqual({ ...moved.positions.d }, { col: 2, row: 0 });
  const cells = new Set(
    Object.values(moved.positions).map((cell) => `${cell.col}:${cell.row}`)
  );
  assert.equal(cells.size, 4);
  assert.equal(cells.has("0:0"), true);

  const edge = helpers.normalizeIconMoveCluster([
    { key: "a", index: 0, col: -1, row: 4 },
    { key: "b", index: 1, col: 0, row: 5 }
  ], 4);
  assert.deepEqual(
    edge.entries.map((entry) => [entry.key, entry.row]),
    [["a", 2], ["b", 3]]
  );
});

test("snap corners, half screens, thirds and restore geometry are stable", () => {
  const helpers = loadDesktopModule().__test;
  assert.equal(helpers.normalizeSnapZone("top-left"), "tl");
  assert.equal(helpers.normalizeSnapZone("right-two-thirds"), "two-thirds-right");
  assert.equal(helpers.normalizeSnapZone("unknown"), "");
  assert.equal(helpers.detectSnapZone(5, 5, 1440, 900), "tl");
  assert.equal(helpers.detectSnapZone(1435, 5, 1440, 900), "tr");
  assert.equal(helpers.detectSnapZone(5, 895, 1440, 900), "bl");
  assert.equal(helpers.detectSnapZone(1435, 895, 1440, 900), "br");
  assert.equal(helpers.detectSnapZone(720, 10, 1440, 900), "max");
  assert.equal(helpers.detectSnapZone(10, 400, 1440, 900), "left");
  assert.equal(helpers.detectSnapZone(1430, 400, 1440, 900), "right");

  assert.deepEqual({ ...helpers.computeSnapRect("tl", 1440, 900) }, {
    x: 8,
    y: 60,
    w: 708,
    h: 370
  });
  assert.deepEqual({ ...helpers.computeSnapRect("br", 1440, 900) }, {
    x: 724,
    y: 438,
    w: 708,
    h: 370
  });
  assert.equal(helpers.computeSnapRect("third-left", 1440, 900).w, 474);
  assert.equal(helpers.computeSnapRect("third-center", 1440, 900).x, 483);
  assert.equal(helpers.computeSnapRect("two-thirds-left", 1440, 900).w, 944);
  assert.equal(helpers.computeSnapRect("two-thirds-right", 1440, 900).x, 488);
  assert.equal(helpers.computeSnapRect("max", 1440, 900).h, 748);

  const restored = helpers.snapRectForZone("tr", { x: 120, y: 130, w: 640, h: 480 });
  assert.deepEqual({ ...restored.restoreRect }, { x: 120, y: 130, w: 640, h: 480 });
  const savedSnap = helpers.normalizeSavedSnapState({
    zone: "right-two-thirds",
    restoreRect: { x: 12.4, y: 18.6, w: 500.2, h: 400.8 }
  });
  assert.equal(savedSnap.zone, "two-thirds-right");
  assert.deepEqual({ ...savedSnap.restoreRect }, { x: 12, y: 19, w: 500, h: 401 });
  assert.equal(helpers.normalizeSavedSnapState({ zone: "invalid" }), null);
  assert.equal(helpers.SNAP_PRESETS.some((preset) => preset.id === "third-center"), true);
});

test("desktop enhancement interactions and accessibility are wired", () => {
  const root = path.join(__dirname, "..");
  const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");
  const desktop = read("src/renderer/desktop.js");
  const css = read("src/renderer/desktop.css");

  assert.match(desktop, /function startDockDrag/);
  assert.match(desktop, /function updateDockDropMarker/);
  assert.match(desktop, /function moveDockAppByKeyboard/);
  assert.match(desktop, /function resetDockOrder/);
  assert.match(desktop, /label: t\("恢复默认 Dock 顺序", "Reset Dock order to default"\)/);
  assert.doesNotMatch(desktop, /data-od-dock-reset-order/);
  assert.match(desktop, /aria-keyshortcuts="Alt\+ArrowLeft Alt\+ArrowRight"/);
  assert.match(desktop, /class="od-sr-only"[^>]*data-od-dock-reorder-hint/);
  assert.match(desktop, /data-od-dock-status/);
  assert.match(css, /\.od-dock-item\.is-drop-before::before/);
  assert.match(css, /\.od-dock-item\.is-drop-after::after/);
  assert.match(css, /\.od-dock-item\.is-dragging/);

  assert.match(desktop, /function selectIconRange/);
  assert.match(desktop, /function normalizeIconMoveCluster/);
  assert.match(desktop, /function moveSelectedIconPositions/);
  assert.match(desktop, /function moveSelectedIconsFromKeyboard/);
  assert.match(desktop, /data-od-icon-selection-summary/);
  assert.match(desktop, /data-od-icon-selection-clear/);
  assert.match(desktop, /Shift 连选/);
  assert.match(desktop, /event\.shiftKey\)[\s\S]*selectDesktopIcon\([^)]*true\)/);
  assert.match(css, /\.od-icon-selection-bar/);

  assert.match(desktop, /function detectSnapZone/);
  assert.match(desktop, /function normalizeSavedSnapState/);
  assert.match(desktop, /function snapRectForZone/);
  assert.match(desktop, /function applySnapZone/);
  assert.match(desktop, /function restoreSnappedWindow/);
  assert.match(desktop, /function openWindowSnapMenu/);
  assert.match(desktop, /data-od-window-action="snap-menu"/);
  assert.match(desktop, /Alt\+Shift\+ArrowLeft/);
  assert.match(desktop, /two-thirds-right/);
  assert.match(css, /\.od-snap-preview::after/);
  assert.match(css, /\.od-window\.is-snapped/);
});
