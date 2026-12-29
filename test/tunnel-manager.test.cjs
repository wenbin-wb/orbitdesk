const assert = require("node:assert/strict");
const test = require("node:test");
const { createTunnelManager } = require("../src/tunnel-manager.cjs");

function machine(id = "machine-1") {
  return {
    id,
    ip: "192.0.2.10",
    port: 22,
    userName: "ops",
    authType: "password",
    authValue: "secret"
  };
}

function makeHandle(id, options = {}) {
  let resolveExit;
  let exitPromise = new Promise((resolve) => {
    resolveExit = resolve;
  });
  let stderr = "";
  let closeCount = 0;
  const handle = {
    ok: true,
    id,
    type: options.type || "socks",
    host: options.host || "127.0.0.1",
    port: options.port,
    localPort: options.localPort,
    remoteHost: options.remoteHost || "",
    remotePort: options.remotePort || 0,
    pid: null,
    exitPromise,
    get exited() {
      return false;
    },
    getStderr: () => stderr,
    waitForExit: () => exitPromise,
    async close() {
      closeCount += 1;
      resolveExit({ exitCode: 0, signal: null });
    },
    get closeCount() {
      return closeCount;
    },
    fail(info = { exitCode: 255 }, message = "") {
      stderr = message;
      resolveExit(info);
    }
  };
  return handle;
}

function fakeBackend() {
  let nextPort = 19000;
  const socksCalls = [];
  const forwardCalls = [];
  const handles = [];
  return {
    socksCalls,
    forwardCalls,
    handles,
    async startSocksProxy(_machine, options) {
      socksCalls.push(options);
      const handle = makeHandle(options.id, {
        type: "socks",
        port: options.preferredPort || ++nextPort
      });
      handle.hostKeyFingerprint = `SHA256:${"A".repeat(43)}`;
      handle.hostKeyAlgorithm = "ssh-ed25519";
      handles.push(handle);
      return handle;
    },
    async startLocalForward(_machine, options) {
      forwardCalls.push(options);
      const port = options.localPort || ++nextPort;
      const handle = makeHandle(options.id, {
        type: "local",
        port,
        localPort: port,
        remoteHost: options.remoteHost,
        remotePort: options.remotePort
      });
      handle.hostKeyFingerprint = `SHA256:${"B".repeat(43)}`;
      handle.hostKeyAlgorithm = "ssh-rsa";
      handles.push(handle);
      return handle;
    }
  };
}

test("tunnel manager opens, lists and closes SOCKS and local forwards", async () => {
  const backend = fakeBackend();
  const manager = createTunnelManager({ backend });
  const states = [];
  manager.on("state", (entry) => states.push(entry));

  const socks = await manager.openSocks("machine-1", machine(), {
    id: "browser",
    preferredPort: 0
  });
  assert.equal(socks.status, "running");
  assert.equal(socks.id, "browser");
  assert.equal(socks.machineId, "machine-1");
  assert.equal(socks.hostKeyFingerprint, `SHA256:${"A".repeat(43)}`);
  assert.equal(socks.hostKeyAlgorithm, "ssh-ed25519");
  assert.equal(backend.socksCalls[0].id, "browser");
  assert.ok(backend.socksCalls[0].signal);
  assert.equal(manager.get("browser").status, "running");

  const forward = await manager.openForward(
    "machine-1",
    {
      id: "database",
      localPort: 15432,
      remoteHost: "127.0.0.1",
      remotePort: 5432
    },
    machine()
  );
  assert.equal(forward.status, "running");
  assert.equal(forward.localPort, 15432);
  assert.equal(forward.remoteHost, "127.0.0.1");
  assert.equal(forward.remotePort, 5432);
  assert.equal(forward.hostKeyFingerprint, `SHA256:${"B".repeat(43)}`);
  assert.equal(forward.hostKeyAlgorithm, "ssh-rsa");
  assert.equal(manager.list("machine-1").length, 2);
  assert.equal(manager.list("other").length, 0);

  assert.equal(await manager.close("browser"), true);
  assert.equal(await manager.close("browser"), false);
  assert.equal(backend.handles[0].closeCount, 1);
  assert.equal(manager.get("browser"), null);
  assert.equal(manager.list().length, 1);
  assert.ok(states.some((entry) => entry.id === "browser" && entry.status === "closed"));

  await manager.closeAll();
  assert.equal(manager.list().length, 0);
  assert.equal(backend.handles[1].closeCount, 1);
  await manager.closeAll();
});

test("tunnel manager prevents duplicate ids and active local ports", async () => {
  const backend = fakeBackend();
  const manager = createTunnelManager({ backend });
  const first = await manager.openSocks("machine-1", machine(), {
    id: "browser",
    preferredPort: 19123
  });
  assert.equal(first.port, 19123);
  await assert.rejects(
    () => manager.openSocks("machine-1", machine(), { id: "browser" }),
    { code: "TUNNEL_EXISTS" }
  );
  await assert.rejects(
    () => manager.openForward(
      "machine-1",
      {
        id: "database",
        localPort: 19123,
        remoteHost: "127.0.0.1",
        remotePort: 5432
      },
      machine()
    ),
    { code: "TUNNEL_PORT_IN_USE" }
  );
  assert.equal(manager.list().length, 1);

  await manager.close("browser");
  const reopened = await manager.openForward(
    "machine-1",
    {
      id: "database",
      localPort: 19123,
      remoteHost: "127.0.0.1",
      remotePort: 5432
    },
    machine()
  );
  assert.equal(reopened.localPort, 19123);
  await manager.closeAll();
});

test("tunnel manager rejects new tunnels after closeAll", async () => {
  const backend = fakeBackend();
  const manager = createTunnelManager({ backend });
  await manager.openSocks("machine-1", machine(), { id: "before-close" });
  await manager.closeAll();
  assert.equal(manager.list().length, 0);
  await assert.rejects(
    () => manager.openSocks("machine-1", machine(), { id: "after-close" }),
    { code: "TUNNEL_MANAGER_CLOSED" }
  );
  await assert.rejects(
    () => manager.openForward(
      "machine-1",
      {
        id: "after-close-forward",
        localPort: 19444,
        remoteHost: "127.0.0.1",
        remotePort: 443
      },
      machine()
    ),
    { code: "TUNNEL_MANAGER_CLOSED" }
  );
});

test("tunnel manager records unexpected exits and releases ports", async () => {
  const backend = fakeBackend();
  const manager = createTunnelManager({ backend });
  const exited = [];
  manager.on("exit", (entry) => exited.push(entry));

  await manager.openForward(
    "machine-1",
    {
      id: "redis",
      localPort: 19200,
      remoteHost: "127.0.0.1",
      remotePort: 6379
    },
    machine()
  );
  const handle = backend.handles[0];
  handle.fail({ exitCode: 255, signal: null }, "remote port forwarding failed");
  await new Promise((resolve) => setImmediate(resolve));

  const failed = manager.get("redis");
  assert.equal(failed.status, "error");
  assert.match(failed.error, /remote port forwarding failed/);
  assert.equal(failed.pid, null);
  assert.ok(failed.exitedAt);
  assert.equal(exited.length, 1);

  const replacement = await manager.openForward(
    "machine-1",
    {
      id: "redis",
      localPort: 19200,
      remoteHost: "127.0.0.1",
      remotePort: 6379
    },
    machine()
  );
  assert.equal(replacement.status, "running");
  assert.equal(replacement.localPort, 19200);
  await manager.closeAll();
});

test("tunnel manager aborts pending starts and closes by machine", async () => {
  let aborted = false;
  let resolveStart;
  const backend = {
    startSocksProxy(_machine, options) {
      return new Promise((resolve, reject) => {
        resolveStart = resolve;
        options.signal.addEventListener("abort", () => {
          aborted = true;
          const error = new Error("cancelled");
          error.code = "TUNNEL_ABORTED";
          reject(error);
        }, { once: true });
      });
    },
    async startLocalForward(_machine, options) {
      return makeHandle(options.id, {
        type: "local",
        port: options.localPort,
        localPort: options.localPort
      });
    }
  };
  const manager = createTunnelManager({ backend });
  const pending = manager.openSocks("slow-machine", machine("slow-machine"), {
    id: "slow",
    preferredPort: 19300
  });
  await new Promise((resolve) => setImmediate(resolve));
  await assert.rejects(
    () => manager.openSocks("slow-machine", machine("slow-machine"), {
      id: "slow"
    }),
    { code: "TUNNEL_EXISTS" }
  );
  assert.equal(await manager.close("slow"), true);
  await assert.rejects(pending, { code: "TUNNEL_ABORTED" });
  assert.equal(aborted, true);
  assert.equal(manager.get("slow"), null);

  await manager.openForward(
    "machine-a",
    {
      id: "a-db",
      localPort: 19301,
      remoteHost: "127.0.0.1",
      remotePort: 5432
    },
    machine("machine-a")
  );
  await manager.openForward(
    "machine-b",
    {
      id: "b-db",
      localPort: 19302,
      remoteHost: "127.0.0.1",
      remotePort: 5432
    },
    machine("machine-b")
  );
  assert.equal(await manager.closeForMachine("machine-a"), 1);
  assert.equal(manager.get("a-db"), null);
  assert.equal(manager.get("b-db").status, "running");
  await manager.closeAll();
});
