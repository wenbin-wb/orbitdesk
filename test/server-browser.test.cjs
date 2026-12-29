const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const {
  normalizeBrowserUrl,
  partitionFor,
  createServerBrowserManager
} = require("../src/server-browser.cjs");

function loadBrowserShellNormalizer() {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "browser-shell.js"),
    "utf8"
  );
  const element = {};
  const context = {
    window: {
      location: { search: "" },
      addEventListener() {}
    },
    document: {
      readyState: "loading",
      documentElement: { lang: "zh-CN" },
      addEventListener() {},
      getElementById: () => element
    },
    URL,
    URLSearchParams,
    setTimeout,
    clearTimeout,
    console
  };
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "browser-shell.js" });
  return context.window.OrbitServerBrowser.normalizeBrowserInput;
}

function loadBrowserShellHarness() {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "browser-shell.js"),
    "utf8"
  );
  const elements = new Map();
  const timers = new Map();
  let timerSequence = 0;
  let tunnelListener = null;
  let copied = "";

  function makeClassList() {
    const values = new Set();
    return {
      add(value) { values.add(value); },
      remove(value) { values.delete(value); },
      contains(value) { return values.has(value); },
      toggle(value, force) {
        const next = force === undefined ? !values.has(value) : Boolean(force);
        if (next) values.add(value);
        else values.delete(value);
        return next;
      }
    };
  }

  function makeElement(id = "") {
    const listeners = new Map();
    return {
      id,
      textContent: "",
      innerHTML: "",
      value: "",
      title: "",
      hidden: false,
      disabled: false,
      dataset: {},
      attrs: {},
      children: [],
      classList: makeClassList(),
      addEventListener(type, listener) {
        if (!listeners.has(type)) listeners.set(type, []);
        listeners.get(type).push(listener);
      },
      dispatch(type, event = {}) {
        const payload = {
          type,
          target: this,
          preventDefault() {},
          stopPropagation() {},
          ...event
        };
        return Promise.all((listeners.get(type) || []).map((listener) => listener(payload)));
      },
      setAttribute(key, value) { this.attrs[key] = String(value); },
      appendChild(child) { this.children.push(child); },
      querySelector() { return null; },
      focus() {},
      select() {},
      click() { return this.dispatch("click"); }
    };
  }

  class FakeWebview {
    constructor() {
      this.listeners = new Map();
      this.attrs = {};
      this.lastLoadedUrl = "";
    }
    setAttribute(key, value) { this.attrs[key] = String(value); }
    addEventListener(type, listener) {
      if (!this.listeners.has(type)) this.listeners.set(type, []);
      this.listeners.get(type).push(listener);
    }
    emit(type, event = {}) {
      for (const listener of this.listeners.get(type) || []) {
        listener({ type, isMainFrame: true, ...event });
      }
    }
    async loadURL(url) {
      this.lastLoadedUrl = url;
      return true;
    }
    canGoBack() { return false; }
    canGoForward() { return false; }
    goBack() {}
    goForward() {}
    reload() {}
    stop() {}
  }

  const output = new Set([
    "browser-brand-icon",
    "browser-address-form",
    "browser-address",
    "browser-address-lock",
    "browser-back",
    "browser-forward",
    "browser-reload",
    "browser-copy-url",
    "browser-open-external",
    "browser-webview-host",
    "browser-start",
    "browser-start-desc",
    "browser-start-focus",
    "browser-error",
    "browser-error-title",
    "browser-error-desc",
    "browser-error-url",
    "browser-error-retry",
    "browser-error-edit",
    "browser-load-progress",
    "browser-status-text",
    "browser-page-title",
    "browser-proxy-detail",
    "browser-route-badge",
    "browser-route-label",
    "browser-tunnel-alert",
    "browser-tunnel-alert-title",
    "browser-tunnel-alert-desc",
    "browser-tunnel-alert-close",
    "browser-minimize",
    "browser-maximize",
    "browser-close"
  ]);
  const elementMap = {};
  for (const id of output) {
    const element = makeElement(id);
    elementMap[id] = element;
    elements.set(id, element);
  }
  elementMap["browser-tunnel-alert"].hidden = true;
  const webhost = elementMap["browser-webview-host"];
  const window = {
    location: {
      search: "?partition=persist%3Atest&machine=Test&target=user%40host&proxyPort=45678"
    },
    addEventListener() {},
    OrbitIcons: { brand: () => "<svg></svg>" },
    orbitBrowserShell: {
      platform: "linux",
      onTunnelState(listener) { tunnelListener = listener; },
      externalInfo: async () => ({ available: false }),
      close() {},
      minimize() {},
      toggleMaximize() {}
    }
  };
  const document = {
    readyState: "complete",
    documentElement: { lang: "zh-CN" },
    body: { dataset: {} },
    title: "",
    getElementById(id) {
      return elementMap[id] || null;
    },
    createElement(tag) {
      if (tag === "webview") return new FakeWebview();
      return makeElement(tag);
    },
    addEventListener() {}
  };
  const context = {
    window,
    document,
    navigator: {
      clipboard: {
        async writeText(value) { copied = String(value); }
      }
    },
    URL,
    URLSearchParams,
    Promise,
    setTimeout(callback, delay) {
      const id = ++timerSequence;
      timers.set(id, { callback, delay });
      return id;
    },
    clearTimeout(id) {
      timers.delete(id);
    },
    console
  };
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "browser-shell.js" });
  return {
    api: window.OrbitServerBrowser,
    elements: elementMap,
    status: () => elementMap["browser-status-text"].textContent,
    emitTunnel(state) {
      tunnelListener?.(state);
    },
    webview: () => webhost.children[0],
    runTimers(delay) {
      for (const [id, timer] of [...timers.entries()]) {
        if (timer.delay !== delay) continue;
        timers.delete(id);
        timer.callback();
      }
    },
    copied: () => copied
  };
}

function fakeBrowserWindowClass(created, loadCalls) {
  return class FakeBrowserWindow extends EventEmitter {
    constructor(options) {
      super();
      this.options = options;
      this.id = created.length + 1;
      this.destroyed = false;
      this.minimized = false;
      this.maximized = false;
      this.shown = false;
      this.focused = false;
      this.webContents = new EventEmitter();
      this.webContents.id = 100 + this.id;
      this.webContents.setWindowOpenHandler = () => {};
      this.webContents.sent = [];
      this.webContents.send = (channel, payload) => {
        this.webContents.sent.push({ channel, payload });
      };
      this.contentView = {};
      created.push(this);
    }
    isDestroyed() { return this.destroyed; }
    isMinimized() { return this.minimized; }
    isMaximized() { return this.maximized; }
    restore() { this.minimized = false; }
    minimize() { this.minimized = true; }
    maximize() { this.maximized = true; }
    unmaximize() { this.maximized = false; }
    show() { this.shown = true; }
    focus() { this.focused = true; }
    close() {
      if (this.destroyed) return;
      this.destroyed = true;
      this.emit("closed");
    }
    destroy() { this.close(); }
    async loadFile(filePath, options) {
      loadCalls.push({ filePath, options });
      return true;
    }
  };
}

test("server browser normalizes only safe HTTP(S) destinations", () => {
  assert.equal(normalizeBrowserUrl(""), "");
  assert.equal(normalizeBrowserUrl("about:blank"), "");
  assert.equal(normalizeBrowserUrl("http://127.0.0.1:8080/admin"), "http://127.0.0.1:8080/admin");
  assert.equal(normalizeBrowserUrl("10.0.0.8:9090/status"), "http://10.0.0.8:9090/status");
  assert.equal(normalizeBrowserUrl("grafana:3000"), "http://grafana:3000/");
  assert.equal(normalizeBrowserUrl("prometheus"), "http://prometheus/");
  assert.equal(normalizeBrowserUrl("service_name:8080/api"), "http://service_name:8080/api");
  assert.match(normalizeBrowserUrl("hello world"), /^https:\/\/www\.baidu\.com\/s\?wd=/);
  assert.match(normalizeBrowserUrl("内部监控"), /^https:\/\/www\.baidu\.com\/s\?wd=/);
  assert.throws(() => normalizeBrowserUrl("file:///etc/passwd"), /HTTP/);
  assert.throws(() => normalizeBrowserUrl("javascript:alert(1)"), /HTTP/);
  assert.throws(() => normalizeBrowserUrl("data:text/html,hello"), /HTTP/);
  assert.throws(() => normalizeBrowserUrl("ftp://internal.example/file"), /HTTP/);
});

test("browser shell normalizes single-label intranet hosts like the backend", () => {
  const normalize = loadBrowserShellNormalizer();
  assert.equal(normalize("grafana:3000"), "http://grafana:3000/");
  assert.equal(normalize("prometheus"), "http://prometheus/");
  assert.equal(normalize("service_name:8080/api"), "http://service_name:8080/api");
  assert.equal(
    normalize("internal_metrics"),
    normalizeBrowserUrl("internal_metrics")
  );
  assert.match(normalize("hello world"), /^https:\/\/www\.baidu\.com\/s\?wd=/);
  assert.throws(() => normalize("file:///etc/passwd"), /HTTP/);
});

test("browser shell status feedback cannot be overwritten by copy timers or stale load events", async () => {
  const harness = loadBrowserShellHarness();
  const url = "https://example.com/";
  harness.api.navigate(url, { exact: true });
  const webview = harness.webview();
  webview.emit("dom-ready");
  webview.emit("did-navigate", { url });
  webview.emit("did-stop-loading");
  assert.equal(harness.status(), "加载完成");
  assert.equal(harness.elements["browser-tunnel-alert"].hidden, true);

  await harness.elements["browser-copy-url"].click();
  assert.equal(harness.copied(), url);
  assert.equal(harness.status(), "地址已复制到剪贴板");
  harness.emitTunnel({ status: "error", error: "ssh disconnected" });
  assert.equal(harness.status(), "SSH 隧道已断开");
  harness.runTimers(1500);
  assert.equal(harness.status(), "SSH 隧道已断开");
  webview.emit("did-stop-loading");
  webview.emit("did-frame-finish-load", { isMainFrame: true });
  assert.equal(harness.status(), "SSH 隧道已断开");
  assert.equal(harness.elements["browser-tunnel-alert"].hidden, false);

  harness.emitTunnel({ status: "running" });
  assert.equal(harness.status(), "加载完成");
  assert.equal(harness.elements["browser-tunnel-alert"].hidden, true);
});

test("server browser opens isolated proxied windows and closes their tunnel", async () => {
  const created = [];
  const loadCalls = [];
  const proxyCalls = [];
  const permissionHandlers = [];
  const tunnels = [];
  const tunnelEvents = new EventEmitter();
  const tunnelManager = Object.assign(tunnelEvents, {
    async openSocks(machineId, machine, options) {
      tunnels.push({ machineId, id: options.id, machine, options });
      return { id: options.id, machineId, port: 45678, close() {} };
    },
    async close(id) {
      tunnels.push({ closed: id });
    }
  });
  const FakeBrowserWindow = fakeBrowserWindowClass(created, loadCalls);
  const browserSession = {
    async setProxy(options) { proxyCalls.push(options); },
    setPermissionRequestHandler(callback) { permissionHandlers.push(callback); },
    setPermissionCheckHandler() {}
  };
  const manager = createServerBrowserManager({
    BrowserWindow: FakeBrowserWindow,
    session: {
      fromPartition(partition) {
        browserSession.partition = partition;
        return browserSession;
      }
    },
    tunnelManager,
    rendererRoot: path.resolve(__dirname, "../src/renderer"),
    preloadPath: path.resolve(__dirname, "../src/browser-preload.cjs"),
    getMachine: async (id) => ({ id, name: "生产节点", ip: "192.0.2.10", port: 22, userName: "ops" })
  });

  const first = await manager.open({
    machineId: "machine-1",
    initialUrl: "http://127.0.0.1:8080"
  });
  assert.equal(first.ok, true);
  assert.equal(first.reused, false);
  assert.equal(created.length, 1);
  assert.equal(created[0].options.webPreferences.webviewTag, true);
  assert.equal(created[0].options.webPreferences.nodeIntegration, false);
  assert.equal(proxyCalls[0].proxyRules, "socks5://127.0.0.1:45678");
  assert.equal(proxyCalls[0].proxyBypassRules, "<-loopback>");
  assert.equal(permissionHandlers.length, 1);
  assert.equal(browserSession.partition.startsWith("persist:orbit-browser-"), true);
  assert.equal(loadCalls[0].filePath.endsWith("browser-shell.html"), true);
  assert.equal(loadCalls[0].options.query.initial, "http://127.0.0.1:8080/");
  assert.equal(created[0].shown, true);
  assert.equal(manager.list().length, 1);
  assert.equal(
    manager.machineIdForWebContents(created[0].webContents),
    "machine-1"
  );
  assert.equal(manager.machineIdForWebContents({ id: 999 }), "");

  const guestContents = Object.assign(new EventEmitter(), {
    setWindowOpenHandler() {},
    setWebRTCIPHandlingPolicy(policy) {
      guestContents.webRtcPolicy = policy;
    },
    loadURL: async () => {}
  });
  created[0].webContents.emit("did-attach-webview", {}, guestContents);
  assert.equal(guestContents.webRtcPolicy, "disable_non_proxied_udp");

  tunnelManager.emit("state", {
    id: "browser:machine-1",
    status: "error",
    error: "tunnel interrupted",
    port: 45678
  });
  assert.equal(
    created[0].webContents.sent.some((entry) =>
      entry.channel === "orbit:browser-tunnel-state" &&
      entry.payload.status === "error" &&
      entry.payload.error === "tunnel interrupted"
    ),
    true
  );
  assert.equal(manager.list()[0].tunnelState, "error");

  const second = await manager.open({ machineId: "machine-1" });
  assert.equal(second.reused, true);
  assert.equal(created.length, 1);
  assert.equal(tunnels.filter((entry) => entry.id === "browser:machine-1").length, 1);

  const win = created[0];
  assert.equal(manager.handleWindowAction(win.webContents, "minimize"), true);
  assert.equal(win.minimized, true);
  manager.closeMachine("machine-1");
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(win.destroyed, true);
  assert.ok(tunnels.some((entry) => entry.closed === "browser:machine-1"));
  assert.equal(manager.list().length, 0);
});

test("server browser rejects unsafe initial URLs and closes failed proxies", async () => {
  let closed = 0;
  const created = [];
  const manager = createServerBrowserManager({
    BrowserWindow: fakeBrowserWindowClass(created, []),
    session: { fromPartition: () => ({ setProxy: async () => {} }) },
    tunnelManager: {
      async openSocks() {
        return { port: 40123 };
      },
      async close() {
        closed += 1;
      }
    },
    rendererRoot: path.resolve(__dirname, "../src/renderer"),
    preloadPath: path.resolve(__dirname, "../src/browser-preload.cjs"),
    getMachine: async (id) => ({ id, name: "节点", ip: "192.0.2.2" })
  });
  await assert.rejects(
    () => manager.open({ machineId: "m", initialUrl: "file:///etc/passwd" }),
    /HTTP/
  );
  assert.equal(created.length, 0);
  assert.equal(closed, 0);
  assert.equal(
    partitionFor("machine-1"),
    partitionFor("machine-1")
  );
  assert.notEqual(
    partitionFor("machine-1"),
    partitionFor("machine-2")
  );
});

test("server browser cancels pending opens and rolls back tunnels when closing", async () => {
  const created = [];
  const loadCalls = [];
  const closed = [];
  let proxyStarted = false;
  let releaseProxy;
  let proxyConfigured = false;
  let releaseConfigured;
  const configuredPromise = new Promise((resolve) => {
    releaseConfigured = resolve;
  });
  const proxyPromise = new Promise((resolve) => {
    releaseProxy = resolve;
  });
  const FakeBrowserWindow = fakeBrowserWindowClass(created, loadCalls);
  const manager = createServerBrowserManager({
    BrowserWindow: FakeBrowserWindow,
    session: {
      fromPartition: () => ({
        async setProxy() {
          proxyConfigured = true;
          releaseConfigured();
          await proxyPromise;
        }
      })
    },
    tunnelManager: {
      async openSocks(machineId, machine, options) {
        proxyStarted = true;
        return { id: options.id, machineId, port: 45789 };
      },
      async close(id) {
        closed.push(id);
      }
    },
    rendererRoot: path.resolve(__dirname, "../src/renderer"),
    preloadPath: path.resolve(__dirname, "../src/browser-preload.cjs"),
    getMachine: async (id) => ({ id, name: "慢节点", ip: "192.0.2.30" })
  });

  const opening = manager.open({ machineId: "slow" });
  await configuredPromise;
  assert.equal(proxyStarted, true);
  const closing = manager.closeAll();
  await new Promise((resolve) => setImmediate(resolve));
  assert.ok(closed.includes("browser:slow"));
  releaseProxy();
  await assert.rejects(opening, { code: "BROWSER_ABORTED" });
  await closing;
  assert.equal(proxyConfigured, true);
  assert.equal(created.length, 0);
  assert.ok(closed.includes("browser:slow"));
  assert.equal(manager.list().length, 0);
});
