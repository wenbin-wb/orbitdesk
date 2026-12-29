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

test("terminal tab order keeps pinned tabs first and clamps moves", () => {
  const { __test: helpers } = loadDesktopModule();
  const tabs = [
    { id: "a", pinned: false },
    { id: "b", pinned: true },
    { id: "c", pinned: false },
    { id: "d", pinned: true }
  ];
  assert.deepEqual(
    Array.from(helpers.normalizeTerminalTabOrder(tabs), (pane) => pane.id),
    ["b", "d", "a", "c"]
  );
  assert.deepEqual(
    Array.from(helpers.moveTerminalTabOrder(tabs, "c", "a", true) || [], (pane) => pane.id),
    ["b", "d", "c", "a"]
  );
  assert.deepEqual(
    Array.from(helpers.moveTerminalTabOrder(tabs, "d", "b", true) || [], (pane) => pane.id),
    ["d", "b", "a", "c"]
  );
  assert.deepEqual(
    Array.from(helpers.moveTerminalTabOrder(tabs, "a", "d", true) || [], (pane) => pane.id),
    ["b", "d", "a", "c"]
  );
  assert.equal(helpers.moveTerminalTabOrder(tabs, "b", "a", true), null);
  assert.equal(helpers.moveTerminalTabOrder(tabs, "a", "missing", true), null);
  assert.equal(helpers.canCloseTerminalPane({ pinned: true }, 3), false);
  assert.equal(helpers.canCloseTerminalPane({ pinned: false }, 1), false);
  assert.equal(helpers.canCloseTerminalPane({ pinned: false }, 2), true);
});

test("terminal tab pinning and split pane UI wiring are present", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  for (const token of [
    "data-od-terminal-tab-pin",
    "data-od-terminal-split-toggle",
    "toggleSplit",
    "pinPane",
    "splitPaneId",
    "get splitEnabled()",
    "is-pinned",
    "is-split-pane",
    "focusin",
    "data-od-terminal-drawer-tab=\"outputs\"",
    "data-od-terminal-output-copy",
    "data-od-terminal-output-toggle",
    "outputExpandedBlocks",
    "readCommandOutputBlock"
  ]) {
    assert.match(desktop, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(desktop, /panes\.length <= 1 \|\| pinned \? "disabled" : ""/);
  assert.match(desktop, /draggable="\$\{renaming \|\| pinned \? "false" : "true"\}"/);
  assert.match(css, /\.od-terminal-tab\.is-pinned\s*\{/);
  assert.match(css, /\.od-terminal-tab-pin\s*\{/);
  assert.match(css, /\.od-terminal-tab-split\s*\{/);
  assert.match(css, /\.od-terminal-panes\.is-split\s*\{/);
  assert.match(css, /\.od-terminal-pane\.is-secondary\s*\{/);
  assert.match(
    fs.readFileSync(
      path.join(__dirname, "..", "src", "renderer", "terminal-editor-tools.css"),
      "utf8"
    ),
    /\.te-terminal-output-card\s*\{/
  );
  assert.match(
    fs.readFileSync(
      path.join(__dirname, "..", "src", "renderer", "terminal-editor-tools.css"),
      "utf8"
    ),
    /\.te-terminal-output-toggle\s*\{/
  );
});
