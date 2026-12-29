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
      cancelAnimationFrame: clearTimeout,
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

test("terminal link paths resolve against tracked cwd and remote home", () => {
  const helpers = loadDesktopModule().__test;
  assert.equal(
    helpers.resolveRemoteLinkPath("./run.sh", { cwd: "/srv/app" }),
    "/srv/app/run.sh"
  );
  assert.equal(
    helpers.resolveRemoteLinkPath("../shared/a.txt", { cwd: "/srv/app" }),
    "/srv/shared/a.txt"
  );
  assert.equal(
    helpers.resolveRemoteLinkPath("~/notes.md", { home: "/Users/ops" }),
    "/Users/ops/notes.md"
  );
  assert.equal(helpers.resolveRemoteLinkPath("./run.sh", { cwd: "" }), "");
  assert.deepEqual({ ...helpers.parseSimpleCdCommand("cd /srv/app") }, {
    kind: "target",
    target: "/srv/app"
  });
  assert.deepEqual({ ...helpers.parseSimpleCdCommand('cd -- "/srv/a b"') }, {
    kind: "target",
    target: "/srv/a b"
  });
  assert.equal(helpers.parseSimpleCdCommand("cd ~").target, "~");
  assert.equal(helpers.parseSimpleCdCommand("cd -").kind, "unknown");
  assert.equal(helpers.parseSimpleCdCommand("cd /tmp && ls").kind, "unknown");
  assert.equal(helpers.parseSimpleCdCommand("pwd").kind, "none");
});

test("desktop AI request context enforces a shared character budget", () => {
  const helpers = loadDesktopModule().__test;
  const prepared = helpers.prepareDesktopAiRequestMessages([
    {
      role: "user",
      content: "older question",
      attachments: [{ name: "old.txt", path: "/old.txt", content: "o".repeat(80) }]
    },
    {
      role: "assistant",
      content: "older answer"
    },
    {
      role: "user",
      content: "newer question",
      attachments: [{ name: "new.txt", path: "/new.txt", content: "n".repeat(120) }]
    }
  ], { maxChars: 50 });
  assert.equal(prepared.length, 3);
  assert.equal(prepared[0].content.includes("oooo"), false);
  assert.match(prepared[0].content, /Context omitted/);
  assert.match(prepared[2].content, /Context truncated/);
  assert.equal(prepared[2].content.split("n").length - 1 >= 50, true);
  assert.equal(prepared[2].content.split("n").length - 1 < 120, true);
  const restored = helpers.prepareDesktopAiRequestMessages([
    {
      role: "user",
      content: "restored",
      attachments: [{ name: "old.txt", content: "", restored: true }]
    }
  ]);
  assert.equal(restored[0].content, "restored");
});

test("desktop notification center normalizes storage and transfer events", () => {
  const helpers = loadDesktopModule().__test;
  const normalized = helpers.normalizeDesktopNotifications([
    { id: "same", message: "  第一条\n通知  ", kind: "success", at: 20, read: false },
    { id: "same", message: "第二条通知", kind: "warning", at: 30, read: true },
    { message: "第三条通知", kind: "unexpected", at: 10, read: "yes" },
    { id: "blank", message: "   ", at: 40 },
    null
  ], 2);
  assert.equal(normalized.length, 2);
  assert.notEqual(normalized[0].id, normalized[1].id);
  assert.equal(normalized[0].at, 30);
  assert.equal(normalized[0].message, "第二条通知");
  assert.equal(normalized[1].at, 20);
  assert.equal(normalized[1].message, "第一条 通知");
  const fallbackKind = helpers.normalizeDesktopNotifications([
    { message: "未知类型", kind: "unexpected", at: 10, read: "yes" }
  ]);
  assert.equal(fallbackKind[0].kind, "info");
  assert.equal(fallbackKind[0].read, true);

  const failed = helpers.transferEventNotification({
    status: "failed",
    name: "release.tar.gz",
    direction: "download",
    error: "permission denied"
  });
  assert.deepEqual({ ...failed }, { kind: "error", message: "permission denied" });
  const completed = helpers.transferEventNotification({
    status: "completed",
    name: "notes.txt",
    direction: "upload"
  });
  assert.equal(completed.kind, "success");
  assert.match(completed.message, /notes\.txt/);
  assert.equal(helpers.transferEventNotification({ status: "queued", name: "x" }), null);
});

test("desktop terminal and editor hardening wiring", () => {
  const root = path.join(__dirname, "..");
  const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");
  const desktop = read("src/renderer/desktop.js");
  const editorCss = read("src/renderer/terminal-editor-tools.css");
  const advancedCss = read("src/renderer/editor-advanced.css");
  const indexHtml = read("src/renderer/index.html");
  const app = read("src/renderer/app.js");
  assert.match(desktop, /const observeTerminalOutput =/);
  assert.match(desktop, /secretInputMode = true/);
  assert.match(desktop, /This command spans multiple lines/);
  assert.match(desktop, /term\.paste\(sanitized\)/);
  assert.match(desktop, /x1b.*200~/);
  assert.match(desktop, /x1b.*201~/);
  assert.match(desktop, /data-od-terminal-install-dismiss/);
  assert.doesNotMatch(desktop, /if \(!detected\?\.active\) installGuard\?\.clear/);
  assert.match(desktop, /const resolveRemoteHome = async/);
  assert.match(desktop, /\/node\/files\/properties/);
  assert.match(desktop, /trackerNeedsPromptFallback/);
  assert.match(desktop, /is-composing/);
  assert.match(desktop, /is-highlight-pending/);
  assert.match(desktop, /--te-scrollbar-y/);
  assert.match(desktop, /selectionRange = \{/);
  assert.match(desktop, /stopImmediatePropagation/);
  assert.match(desktop, /state\.activeId !== win\.id/);
  assert.match(desktop, /event\.isComposing \|\| event\.keyCode === 229/);
  assert.match(editorCss, /\.te-editor-stage\.is-composing/);
  assert.match(editorCss, /\.te-editor-stage\.is-highlight-pending/);
  assert.match(editorCss, /var\(--te-scrollbar-y/);
  assert.match(app, /MAX_CHAT_CONTEXT_REQUEST_CHARS = 240_000/);
  assert.match(app, /Context budget exhausted/);
  assert.match(app, /event\.keyCode !== 229/);
  assert.match(desktop, /data-od-editor-diff-toggle/);
  assert.match(desktop, /data-od-editor-next-occurrence/);
  assert.match(desktop, /data-od-editor-multicursor-layer/);
  assert.match(desktop, /EA\?\.diffText/);
  assert.match(desktop, /function addNextOccurrence|const addNextOccurrence =/);
  assert.match(desktop, /applyMultiCursorEdit/);
  assert.match(desktop, /win\.data\.savedText/);
  assert.match(indexHtml, /editor-advanced\.css/);
  assert.match(indexHtml, /editor-advanced\.js/);
  assert.match(advancedCss, /\.od-editor-diff-slot/);
  assert.match(advancedCss, /\.od-multicursor-content/);
  assert.match(advancedCss, /\.od-multicursor-mirror/);
});

test("desktop notification center and transfer actions are wired", () => {
  const root = path.join(__dirname, "..");
  const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");
  const desktop = read("src/renderer/desktop.js");
  const css = read("src/renderer/desktop.css");
  const icons = read("src/renderer/icons.js");
  assert.match(desktop, /NOTIFICATIONS_KEY = "orbitdesk:desktop:notifications:v1"/);
  assert.match(desktop, /data-od-notification-open/);
  assert.match(desktop, /data-od-notification-center/);
  assert.match(desktop, /data-od-transfer-action/);
  assert.match(desktop, /function subscribeDesktopTransferCenter/);
  assert.match(desktop, /function handleTransferSnapshot/);
  assert.match(desktop, /function renderNotificationCenter/);
  assert.match(desktop, /function openNotificationCenter/);
  assert.match(desktop, /function closeNotificationCenter/);
  assert.match(desktop, /getTransferCenterSnapshot/);
  assert.match(desktop, /subscribeTransferCenter/);
  assert.match(desktop, /cancelTransferItem/);
  assert.match(desktop, /retryTransferItem/);
  assert.match(desktop, /dismissTransferEvent/);
  assert.match(desktop, /clearFinishedTransfers/);
  assert.match(css, /\.od-notification-panel\s*\{/);
  assert.match(css, /\.od-nc-transfer\s*\{/);
  assert.match(css, /\.od-nc-notification\s*\{/);
  assert.match(css, /\.od-notify-badge\s*\{/);
  assert.match(icons, /\bbell:/);
});
