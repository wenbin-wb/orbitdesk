const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const source = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "terminal.js"),
  "utf8"
);

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const tick = () => new Promise((resolve) => setImmediate(resolve));

function createFakeElement(tag = "div") {
  const listeners = new Map();
  const children = new Map();
  const element = {
    tagName: String(tag).toUpperCase(),
    id: "",
    className: "",
    innerHTML: "",
    textContent: "",
    hidden: false,
    disabled: false,
    dataset: {},
    style: { setProperty() {} },
    scrollLeft: 0,
    scrollWidth: 0,
    clientWidth: 800,
    clientHeight: 400,
    parentElement: null,
    attrs: {},
    classList: {
      add() {},
      remove() {},
      toggle() { return false; },
      contains() { return false; }
    },
    addEventListener(type, listener) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(listener);
    },
    removeEventListener() {},
    setAttribute(key, value) { this.attrs[key] = String(value); },
    appendChild(child) {
      child.parentElement = this;
      return child;
    },
    remove() {
      this.parentElement = null;
    },
    focus() {},
    select() {},
    reset() {},
    clear() {},
    querySelector(selector) {
      if (!children.has(selector)) {
        const child = createFakeElement();
        if (selector === ".terminal-session-tab.is-active") {
          child.offsetLeft = 0;
          child.offsetWidth = 0;
        }
        children.set(selector, child);
      }
      return children.get(selector);
    },
    querySelectorAll() {
      return [];
    }
  };
  return element;
}

function loadTerminalHarness(terminalApi) {
  const rootElements = new Map();
  const body = createFakeElement("body");
  const document = {
    documentElement: { lang: "zh-CN" },
    activeElement: null,
    body,
    getElementById() { return null; },
    createElement(tag) {
      if (tag === "div") {
        const element = createFakeElement("div");
        const originalQuerySelector = element.querySelector.bind(element);
        element.querySelector = (selector) => {
          if (!rootElements.has(selector)) {
            rootElements.set(selector, originalQuerySelector(selector));
          }
          return rootElements.get(selector);
        };
        return element;
      }
      return createFakeElement(tag);
    },
    addEventListener() {},
    removeEventListener() {}
  };
  class FakeTerminal {
    constructor() {
      this.cols = 100;
      this.rows = 28;
      this.options = {};
      this.buffer = { active: { length: 1 } };
    }
    open() {}
    loadAddon(addon) { addon.term = this; }
    onData() { return { dispose() {} }; }
    onResize() { return { dispose() {} }; }
    attachCustomKeyEventHandler() {}
    write() {}
    reset() {}
    clear() {}
    focus() {}
    dispose() { this.disposed = true; }
  }
  class FakeFitAddon {
    fit() {
      this.term.cols = 120;
      this.term.rows = 30;
    }
  }
  const window = {
    Terminal: FakeTerminal,
    FitAddon: { FitAddon: FakeFitAddon },
    OrbitIcons: { get: () => "<svg></svg>" },
    OrbitApi: {},
    orbit: { terminal: terminalApi },
    localStorage: { getItem: () => null, setItem() {} },
    requestAnimationFrame(callback) {
      callback();
      return 1;
    },
    cancelAnimationFrame() {}
  };
  const context = {
    window,
    document,
    navigator: {},
    requestAnimationFrame: window.requestAnimationFrame,
    cancelAnimationFrame() {},
    setTimeout,
    clearTimeout,
    console
  };
  vm.createContext(context);
  const coreSource = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "terminal-core.js"),
    "utf8"
  );
  vm.runInContext(coreSource, context, { filename: "terminal-core.js" });
  vm.runInContext(source, context, { filename: "terminal.js" });
  const terminal = window.OrbitTerminal;
  terminal.install({
    translate: (zh) => zh,
    resolveMachine: () => ({
      id: "m1",
      name: "Demo",
      ip: "192.0.2.31",
      port: 22,
      userName: "ops"
    })
  });
  return terminal;
}

const machine = {
  id: "m1",
  name: "Demo",
  ip: "192.0.2.31",
  port: 22,
  userName: "ops"
};

test("closing a terminal while openTerminal is pending closes the late remote session", async () => {
  const opened = deferred();
  const closeCalls = [];
  const resizeCalls = [];
  const terminal = loadTerminalHarness({
    openTerminal: () => opened.promise,
    closeTerminal: async (id) => { closeCalls.push(id); return true; },
    sendTerminalInput: async () => true,
    resizeTerminal: async (...args) => { resizeCalls.push(args); return true; },
    ackTerminal: async () => true,
    onTerminalData: () => () => {}
  });

  const openPromise = terminal.open("m1", machine, { mode: "terminal" });
  await tick();
  const session = [...terminal.sessions.values()][0];
  assert.ok(session);
  const disconnectPromise = terminal.disconnect(session, true);
  opened.resolve({ ok: true, sessionId: "term_late_remote", ready: true });
  await Promise.all([disconnectPromise, openPromise]);

  assert.equal(terminal.sessions.size, 0);
  assert.ok(closeCalls.includes("term_late_remote"));
  assert.equal(resizeCalls.length, 0);
});

test("disconnecting during a pending open does not let the late response reconnect the UI", async () => {
  const opened = deferred();
  const closeCalls = [];
  const resizeCalls = [];
  const terminal = loadTerminalHarness({
    openTerminal: () => opened.promise,
    closeTerminal: async (id) => { closeCalls.push(id); return true; },
    sendTerminalInput: async () => true,
    resizeTerminal: async (...args) => { resizeCalls.push(args); return true; },
    ackTerminal: async () => true,
    onTerminalData: () => () => {}
  });
  const openPromise = terminal.open("m1", machine, { mode: "terminal" });
  await tick();
  const session = [...terminal.sessions.values()][0];
  const disconnectPromise = terminal.disconnect(session, false);
  opened.resolve({ ok: true, sessionId: "term_remote_after_disconnect", ready: true });
  await Promise.all([disconnectPromise, openPromise]);

  assert.equal(session.status, "disconnected");
  assert.equal(session.connectedOnce, false);
  assert.equal(session.ready, false);
  assert.ok(closeCalls.includes("term_remote_after_disconnect"));
  assert.equal(resizeCalls.length, 0);
});

test("the latest reconnect attempt wins and closes the superseded remote session", async () => {
  const opens = [];
  const closeCalls = [];
  const terminal = loadTerminalHarness({
    openTerminal: () => {
      const request = deferred();
      opens.push(request);
      return request.promise;
    },
    closeTerminal: async (id) => { closeCalls.push(id); return true; },
    sendTerminalInput: async () => true,
    resizeTerminal: async () => true,
    ackTerminal: async () => true,
    onTerminalData: () => () => {}
  });
  const firstOpen = terminal.open("m1", machine, { mode: "terminal" });
  await tick();
  const session = [...terminal.sessions.values()][0];
  const secondOpen = terminal.reconnect(session);
  await tick();
  assert.equal(opens.length, 2);
  opens[0].resolve({ ok: true, sessionId: "term_first_remote", ready: true });
  opens[1].resolve({ ok: true, sessionId: "term_second_remote", ready: true });
  await Promise.all([firstOpen, secondOpen]);
  await tick();

  assert.ok(closeCalls.includes("term_first_remote"));
  assert.equal(closeCalls.includes("term_second_remote"), false);
  assert.equal(session.connectedOnce, true);
  assert.equal(terminal.sessions.get("term_second_remote"), session);
});
