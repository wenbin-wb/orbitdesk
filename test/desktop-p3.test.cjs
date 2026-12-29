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

test("quiet hours normalize and handle overnight and daytime ranges", () => {
  const helpers = loadDesktopModule().__test;
  assert.equal(helpers.normalizeQuietTime("22:30", "22:00"), "22:30");
  assert.equal(helpers.normalizeQuietTime("08:05", "22:00"), "08:05");
  assert.equal(helpers.normalizeQuietTime("25:00", "22:00"), "22:00");
  assert.equal(helpers.normalizeQuietTime("", "08:00"), "08:00");

  const overnight = (hour, minute = 0) =>
    helpers.isWithinQuietHours(new Date(2026, 0, 1, hour, minute), "22:00", "08:00");
  assert.equal(overnight(22, 0), true);
  assert.equal(overnight(23, 30), true);
  assert.equal(overnight(0, 0), true);
  assert.equal(overnight(7, 59), true);
  assert.equal(overnight(8, 0), false);
  assert.equal(overnight(12, 0), false);

  const daytime = (hour) =>
    helpers.isWithinQuietHours(new Date(2026, 0, 1, hour, 0), "09:00", "17:00");
  assert.equal(daytime(8), false);
  assert.equal(daytime(9), true);
  assert.equal(daytime(16), true);
  assert.equal(daytime(17), false);
  assert.equal(
    helpers.isWithinQuietHours(new Date(2026, 0, 1, 12, 0), "12:00", "12:00"),
    false
  );
  assert.equal(
    helpers.isWithinQuietHours(new Date(2026, 0, 1, 12, 0), "bad", "17:00"),
    false
  );
});

test("desktop P3 terminal tabs, app center components and quiet hours are wired", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );

  assert.match(desktop, /function mountTerminal\(win, options = \{\}\)/);
  assert.match(desktop, /function mountTerminalPane\(win, options = \{\}\)/);
  assert.match(desktop, /data-od-terminal-tabs/);
  assert.match(desktop, /data-od-terminal-tab-close/);
  assert.match(desktop, /data-od-terminal-tab-add/);
  assert.match(desktop, /win\.data\.terminalTabs/);
  assert.match(desktop, /onFontSizeChange/);
  assert.match(desktop, /win\.applyFontSize/);
  assert.match(desktop, /win\.focusTerminal/);
  assert.match(desktop, /options\.isActive/);
  assert.match(css, /\.od-terminal-tabs\s*\{/);
  assert.match(css, /\.od-terminal-tab\s*\{/);
  assert.match(css, /\.od-terminal-pane\s*\{/);

  assert.match(desktop, /function renderAppCenter\(win\)/);
  assert.match(desktop, /function loadAppCenterComponents\(win/);
  assert.match(desktop, /data-od-open-components/);
  assert.match(desktop, /data-od-app-center-refresh/);
  assert.match(desktop, /window\.orbit\?\.components/);
  assert.match(desktop, /od-app-center-components/);
  assert.match(css, /\.od-app-center-components\s*\{/);
  assert.match(css, /\.od-app-center-component-grid\s*\{/);
  assert.match(css, /\.od-app-card\s*\{[\s\S]{0,180}display:\s*grid/);
  assert.match(css, /\.od-app-card-actions\s*\{[\s\S]{0,260}grid-template-columns:/);
  assert.doesNotMatch(css, /\.od-app-card-actions\s*\{[\s\S]{0,120}flex-direction:\s*column/);
  assert.match(css, /@media \(max-width: 520px\)[\s\S]{0,220}\.od-app-card-actions/);
  assert.match(desktop, /id: "system-docker"/);
  assert.match(desktop, /label: t\("Docker 管理", "Docker management"\)/);
  assert.match(desktop, /tab: "services"/);

  assert.match(desktop, /notificationQuietHoursEnabled/);
  assert.match(desktop, /notificationQuietStart/);
  assert.match(desktop, /notificationQuietEnd/);
  assert.match(desktop, /data-od-pref-quiet-hours/);
  assert.match(desktop, /data-od-pref-quiet-start/);
  assert.match(desktop, /data-od-pref-quiet-end/);
  assert.match(desktop, /isWithinQuietHours/);
  assert.match(css, /\.od-quiet-hours-row\s*\{/);
});
