const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const {
  TUNNEL_PREFIX,
  browserCandidates,
  findInstalledBrowser,
  profileDirectoryFor,
  ensureProfileDirectory,
  removeProfileDirectory,
  buildChromeArguments,
  createExternalBrowserManager
} = require("../src/external-browser.cjs");

function fakeChildFactory() {
  const children = [];
  function spawnImpl(command, args, options) {
    const child = new EventEmitter();
    child.command = command;
    child.args = args;
    child.options = options;
    child.pid = 5000 + children.length;
    child.exited = false;
    child.killedSignals = [];
    child.kill = (signal) => {
      child.killedSignals.push(signal);
      if (!child.exited) {
        child.exited = true;
        child.exitCode = signal === "SIGKILL" ? 137 : 0;
        child.exitSignal = signal;
        setImmediate(() => child.emit("exit", child.exitCode, signal));
      }
      return true;
    };
    child.exitNow = (code = 0, signal = null) => {
      if (child.exited) return;
      child.exited = true;
      child.exitCode = code;
      child.exitSignal = signal;
      child.emit("exit", code, signal);
    };
    children.push(child);
    setImmediate(() => child.emit("spawn"));
    return child;
  }
  return { spawnImpl, children };
}

function fakeTunnelManager() {
  const events = new EventEmitter();
  const opened = [];
  const closed = [];
  let nextPort = 41000;
  Object.assign(events, {
    async openSocks(machineId, machine, options) {
      opened.push({ machineId, machine, id: options.id, signal: options.signal });
      nextPort += 1;
      return { id: options.id, port: nextPort, close() {} };
    },
    async close(id) {
      closed.push(id);
      return true;
    }
  });
  return { tunnelManager: events, opened, closed };
}

test("external browser detection, profile isolation and safe launch arguments", () => {
  const candidates = browserCandidates({
    platform: "darwin",
    homeDirectory: "/Users/demo",
    env: {}
  });
  assert.equal(candidates[0].id, "chrome");
  assert.equal(
    candidates[0].executable,
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
  );
  assert.equal(
    candidates[1].executable,
    "/Users/demo/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
  );
  const custom = browserCandidates({
    platform: "linux",
    env: { ORBITDESK_CHROME_PATH: "~/bin/my-chrome" },
    homeDirectory: "/home/demo"
  });
  assert.equal(custom[0].id, "custom");
  assert.equal(custom[0].executable, "/home/demo/bin/my-chrome");

  const fakeFs = {
    statSync(target) {
      if (target === path.resolve("/opt/test/chrome")) {
        return { isFile: () => true };
      }
      throw Object.assign(new Error("missing"), { code: "ENOENT" });
    }
  };
  const detected = findInstalledBrowser({
    fsImpl: fakeFs,
    candidates: [
      { id: "chrome", name: "Google Chrome", executable: "/opt/test/chrome" }
    ]
  });
  assert.equal(detected.id, "chrome");
  assert.equal(detected.name, "Google Chrome");
  assert.equal(detected.executable, "/opt/test/chrome");
  assert.equal(findInstalledBrowser({
    fsImpl: fakeFs,
    candidates: [{ id: "chrome", name: "Chrome", executable: "/opt/test/missing" }]
  }), null);

  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-external-"));
  try {
    const first = profileDirectoryFor(root, "machine-a");
    const second = profileDirectoryFor(root, "machine-b");
    assert.notEqual(first, second);
    assert.equal(first, profileDirectoryFor(root, "machine-a"));
    assert.equal(first.includes("machine-a"), false);
    assert.equal(first.startsWith(path.join(root, "external-browser-profiles")), true);
    const ensured = ensureProfileDirectory(root, "machine-a");
    assert.equal(ensured, first);
    assert.equal(fs.statSync(ensured).mode & 0o777, 0o700);
    assert.equal(removeProfileDirectory(root, "machine-a"), true);
    assert.equal(fs.existsSync(first), false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }

  const args = buildChromeArguments({
    profileDirectory: "/tmp/profile-node",
    proxyPort: 45678,
    initialUrl: "10.0.0.8:3000/admin"
  });
  const joined = args.join(" ");
  assert.match(joined, /--user-data-dir=\/tmp\/profile-node/);
  assert.match(joined, /--proxy-server=socks5:\/\/127\.0\.0\.1:45678/);
  assert.match(joined, /--proxy-bypass-list=<-loopback>/);
  assert.match(joined, /--force-webrtc-ip-handling-policy=disable_non_proxied_udp/);
  assert.match(joined, /--disable-quic/);
  assert.match(joined, /--disable-sync/);
  assert.match(joined, /--disable-background-mode/);
  assert.equal(joined.includes("remote-debugging"), false);
  assert.equal(args.at(-1), "http://10.0.0.8:3000/admin");
  assert.throws(
    () => buildChromeArguments({ profileDirectory: "/tmp/p", proxyPort: 0 }),
    /端口无效/
  );
  assert.throws(
    () => buildChromeArguments({
      profileDirectory: "/tmp/p",
      proxyPort: 1234,
      initialUrl: "file:///etc/passwd"
    }),
    /HTTP/
  );
});

test("external browser manager reuses a node browser and cleans up its tunnel", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-external-manager-"));
  const { spawnImpl, children } = fakeChildFactory();
  const { tunnelManager, opened, closed } = fakeTunnelManager();
  const events = [];
  const manager = createExternalBrowserManager({
    tunnelManager,
    userDataDirectory: root,
    spawnImpl,
    findBrowser: () => ({
      id: "chrome",
      name: "Google Chrome",
      executable: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    }),
    getMachine: async (id) => ({
      id,
      name: "生产节点",
      ip: "192.0.2.10",
      port: 22,
      userName: "ops"
    }),
    onEvent: (event) => events.push(event)
  });
  try {
    assert.deepEqual(manager.info(), {
      available: true,
      browser: { id: "chrome", name: "Google Chrome" }
    });
    const first = await manager.open({
      machineId: "machine-1",
      initialUrl: "http://127.0.0.1:8080"
    });
    assert.equal(first.ok, true);
    assert.equal(first.mode, "external");
    assert.equal(first.reused, false);
    assert.equal(first.browserName, "Google Chrome");
    assert.equal(children.length, 1);
    assert.equal(children[0].command, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
    const joined = children[0].args.join(" ");
    assert.match(joined, /--proxy-server=socks5:\/\/127\.0\.0\.1:41001/);
    assert.ok(children[0].args.includes("http://127.0.0.1:8080/"));
    assert.equal(opened.length, 1);
    assert.equal(opened[0].id, `${TUNNEL_PREFIX}machine-1`);
    const profile = profileDirectoryFor(root, "machine-1");
    assert.ok(children[0].args.includes(`--user-data-dir=${profile}`));
    assert.equal(fs.existsSync(profile), true);
    assert.equal(manager.list().length, 1);
    assert.equal(manager.list()[0].mode, "external");

    const reused = await manager.open({ machineId: "machine-1" });
    assert.equal(reused.reused, true);
    assert.equal(children.length, 1);
    assert.equal(opened.length, 1);

    const second = await manager.open({ machineId: "machine-2" });
    assert.equal(second.reused, false);
    assert.equal(children.length, 2);
    assert.notEqual(
      children[0].args.find((arg) => arg.startsWith("--user-data-dir=")),
      children[1].args.find((arg) => arg.startsWith("--user-data-dir="))
    );

    children[0].exitNow(0, null);
    await new Promise((resolve) => setImmediate(resolve));
    assert.ok(closed.includes(`${TUNNEL_PREFIX}machine-1`));
    assert.equal(manager.list().length, 1);
    assert.equal(manager.list()[0].machineId, "machine-2");
    assert.equal(events.some((event) =>
      event.type === "closed" &&
      event.machineId === "machine-1" &&
      event.reason === "chrome-exited"
    ), true);

    assert.equal(await manager.closeMachine("machine-2"), true);
    assert.ok(children[1].killedSignals.includes("SIGTERM"));
    assert.ok(closed.includes(`${TUNNEL_PREFIX}machine-2`));
    assert.equal(manager.list().length, 0);
    assert.equal(manager.removeProfile("machine-2"), true);
    assert.equal(fs.existsSync(profileDirectoryFor(root, "machine-2")), false);
    assert.equal(await manager.closeMachine("missing"), false);
  } finally {
    await manager.closeAll();
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("external browser manager reports missing browsers and startup failures safely", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-external-fail-"));
  const { tunnelManager, opened, closed } = fakeTunnelManager();
  const missingManager = createExternalBrowserManager({
    tunnelManager,
    userDataDirectory: root,
    spawnImpl() {
      throw new Error("must not spawn without browser");
    },
    findBrowser: () => null,
    getMachine: async () => ({ id: "m1" })
  });
  try {
    assert.deepEqual(missingManager.info(), { available: false, browser: null });
    await assert.rejects(
      () => missingManager.open({ machineId: "m1" }),
      (error) => error.code === "CHROME_NOT_FOUND" && /不会自动下载/.test(error.message)
    );
    assert.equal(opened.length, 0);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }

  const failingRoot = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-external-spawn-fail-"));
  const failing = createExternalBrowserManager({
    tunnelManager,
    userDataDirectory: failingRoot,
    spawnImpl() {
      const child = new EventEmitter();
      child.kill = () => true;
      setImmediate(() => child.emit("error", new Error("permission denied")));
      return child;
    },
    findBrowser: () => ({ id: "chrome", name: "Chrome", executable: "/fake/chrome" }),
    getMachine: async () => ({ id: "m1", name: "Node" })
  });
  try {
    await assert.rejects(
      () => failing.open({ machineId: "m1" }),
      (error) => error.code === "CHROME_SPAWN_FAILED" && /permission denied/.test(error.message)
    );
    assert.ok(closed.includes(`${TUNNEL_PREFIX}m1`));
    assert.equal(failing.list().length, 0);
    await assert.rejects(
      () => failing.open({ machineId: "m1", initialUrl: "javascript:alert(1)" }),
      /HTTP/
    );
  } finally {
    await failing.closeAll();
    fs.rmSync(failingRoot, { recursive: true, force: true });
  }
});

test("external browser closes when its SSH tunnel fails", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-external-tunnel-"));
  const { spawnImpl, children } = fakeChildFactory();
  const { tunnelManager, closed } = fakeTunnelManager();
  const events = [];
  const manager = createExternalBrowserManager({
    tunnelManager,
    userDataDirectory: root,
    spawnImpl,
    findBrowser: () => ({ id: "chrome", name: "Chrome", executable: "/fake/chrome" }),
    getMachine: async (id) => ({ id, name: "节点" }),
    onEvent: (event) => events.push(event)
  });
  try {
    await manager.open({ machineId: "m9" });
    tunnelManager.emit("state", {
      id: `${TUNNEL_PREFIX}m9`,
      status: "error",
      error: "ssh disconnected"
    });
    await new Promise((resolve) => setTimeout(resolve, 10));
    assert.equal(events.some((event) =>
      event.type === "tunnel-error" &&
      event.machineId === "m9" &&
      event.error === "ssh disconnected"
    ), true);
    assert.ok(closed.includes(`${TUNNEL_PREFIX}m9`));
    assert.ok(children[0].killedSignals.length >= 1);
    assert.equal(manager.list().length, 0);
    assert.equal(events.some((event) => event.type === "closed"), false);
  } finally {
    await manager.closeAll();
    fs.rmSync(root, { recursive: true, force: true });
  }
});
