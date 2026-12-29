const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { EventEmitter } = require("node:events");
const { PassThrough } = require("node:stream");
const proxyquireFreePath = require.resolve("../src/terminal-host.cjs");

function hostKeyFixture(seed) {
  const algorithm = Buffer.from("ssh-ed25519", "ascii");
  const length = Buffer.alloc(4);
  length.writeUInt32BE(algorithm.length, 0);
  const blob = Buffer.concat([
    length,
    algorithm,
    crypto.createHash("sha256").update(seed).digest()
  ]);
  return {
    line: `[192.0.2.60]:2222 ssh-ed25519 ${blob.toString("base64")}`,
    fingerprint: `SHA256:${crypto
      .createHash("sha256")
      .update(blob)
      .digest("base64")
      .replace(/=+$/g, "")}`
  };
}

function loadTerminalHostWithFakeSpawn() {
  const originalLoad = require("module")._load;
  const fakeSpawn = (command, args, options) => {
    const child = new EventEmitter();
    child.command = command;
    child.args = args;
    child.options = options;
    child.stdin = new PassThrough();
    child.stdout = new PassThrough();
    child.stderr = new PassThrough();
    child.pid = 31337;
    child.exitCode = null;
    child.killed = false;
    child.kill = (signal) => {
      child.killed = signal;
      child.exitCode = 0;
      child.emit("close", 0, null);
    };
    setImmediate(() => child.emit("spawn"));
    return child;
  };
  const sandboxGlobal = { spawned: [] };
  const fakeSpawnProxy = (command, args, options) => {
    const child = fakeSpawn(command, args, options);
    sandboxGlobal.spawned.push(child);
    return child;
  };
  const Module = require("node:module");
  const originalSpawn = require("child_process").spawn;
  require("child_process").spawn = fakeSpawnProxy;
  delete require.cache[proxyquireFreePath];
  const module = require("../src/terminal-host.cjs");
  return {
    module,
    sandboxGlobal,
    restore() {
      require("child_process").spawn = originalSpawn;
      delete require.cache[proxyquireFreePath];
    }
  };
}

test("terminal host validates nodes, opens requested session and routes I/O", async () => {
  const loaded = loadTerminalHostWithFakeSpawn();
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-term-host-"));
  const host = loaded.module.createTerminalHost({
    knownHostsFile: path.join(directory, "known-hosts"),
    sshCommand: "/usr/bin/ssh",
    readyDelayMs: 5
  });

  try {
    await assert.rejects(
      () => host.open({
        ip: "evil@host",
        port: 22,
        userName: "root",
        authType: "password",
        authValue: "secret"
      }),
      /主机地址格式无效/
    );

    const messages = [];
    host.onMessage((message) => messages.push(message));
    const opened = await host.open({
      id: "machine_demo",
      name: "demo",
      ip: "192.0.2.40",
      port: 2222,
      userName: "ops",
      authType: "password",
      authValue: "session-secret"
    }, {
      cols: 120,
      rows: 36
    }, "term_fixed_session");

    assert.equal(opened.ok, true);
    assert.equal(opened.sessionId, "term_fixed_session");
    assert.equal(host.sessions.has("term_fixed_session"), true);
    assert.equal(loaded.sandboxGlobal.spawned.length, 1);
    const child = loaded.sandboxGlobal.spawned[0];
    assert.equal(child.command, "/usr/bin/python3");
    assert.equal(child.args[0], "-u");
    assert.match(child.args[1], /pty-host\.py$/);
    assert.equal(child.args[2], "120");
    assert.equal(child.args[3], "36");
    assert.ok(child.args.includes("/usr/bin/ssh"));
    assert.ok(child.args.includes("RequestTTY=force"));
    assert.ok(child.args.includes("ops@192.0.2.40"));
    assert.equal(child.options.env.SSH_ASKPASS_REQUIRE, "force");
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(messages.some((message) => message.type === "ready"), false);

    assert.equal(host.input("term_fixed_session", "uptime\r"), true);
    const inputFrame = child.stdin.read();
    assert.equal(inputFrame[0], 0x49);
    assert.equal(inputFrame.readUInt32BE(1), 7);
    assert.equal(inputFrame.subarray(5).toString(), "uptime\r");
    assert.equal(host.resize("term_fixed_session", 160, 44), true);
    assert.equal(host.sessions.get("term_fixed_session").cols, 160);

    child.stdout.write("Linux demo\n");
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.equal(
      messages.some((message) => message.type === "data" && message.data === "Linux demo\n"),
      true
    );
    assert.equal(messages.some((message) => message.type === "ready"), true);

    assert.equal(host.close("term_fixed_session"), true);
    assert.equal(host.sessions.has("term_fixed_session"), false);
    await new Promise((resolve) => setTimeout(resolve, 50));
  } finally {
    host.closeAll();
    loaded.restore();
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("terminal host never overwrites existing sessions and reports actual ids", async () => {
  const loaded = loadTerminalHostWithFakeSpawn();
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-term-id-"));
  const host = loaded.module.createTerminalHost({
    knownHostsFile: path.join(directory, "known-hosts"),
    readyDelayMs: 5
  });
  try {
    const machine = {
      id: "node_alpha",
      ip: "192.0.2.41",
      port: 22,
      userName: "ops",
      authType: "password",
      authValue: "secret"
    };
    const first = await host.open(machine, {}, "term_same");
    const duplicate = await host.open(machine, {}, "term_same");
    assert.equal(first.sessionId, "term_same");
    assert.notEqual(duplicate.sessionId, "term_same");
    assert.match(duplicate.sessionId, /^term_[A-Za-z0-9_-]{1,100}$/);
    assert.equal(host.sessions.size, 2);
    assert.equal(host.sessions.get("term_same").machineId, "node_alpha");

    const invalid = await host.open(
      { ...machine, id: "node beta/with.dots" },
      {},
      "bad id/not valid"
    );
    assert.notEqual(invalid.sessionId, "bad id/not valid");
    assert.match(invalid.sessionId, /^term_[A-Za-z0-9_-]{1,100}$/);

    assert.equal(host.closeByMachine("node_alpha"), 2);
    assert.equal(host.sessions.has("term_same"), false);
    assert.equal(host.sessions.has(duplicate.sessionId), false);
    assert.equal(host.sessions.has(invalid.sessionId), true);
    assert.equal(host.closeByMachine("node beta/with.dots"), 1);
    assert.equal(host.sessions.size, 0);
  } finally {
    host.closeAll();
    loaded.restore();
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("terminal host cancels opens still waiting for host-key verification", async () => {
  const loaded = loadTerminalHostWithFakeSpawn();
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-term-pending-"));
  const fixture = hostKeyFixture("pending-open");
  let releaseProbe;
  let probeStarted;
  const started = new Promise((resolve) => {
    probeStarted = resolve;
  });
  const host = loaded.module.createTerminalHost({
    knownHostsFile: path.join(directory, "known-hosts"),
    readyDelayMs: 5,
    hostTrustOptions: {
      useCache: false,
      probeImpl: () => {
        probeStarted();
        return new Promise((resolve) => {
          releaseProbe = resolve;
        });
      }
    }
  });
  try {
    const machine = {
      id: "node_pending",
      ip: "192.0.2.61",
      port: 2222,
      userName: "ops",
      authType: "password",
      authValue: "secret",
      hostKeyFingerprint: fixture.fingerprint,
      hostKeyVerifiedAt: 0,
      hostKeyAlgorithm: "ssh-ed25519"
    };
    const opening = host.open(machine);
    await started;
    assert.equal(host.closeByMachine("node_pending"), 0);
    releaseProbe({
      keys: [{
        type: "ssh-ed25519",
        fingerprint: fixture.fingerprint
      }],
      fingerprint: fixture.fingerprint,
      algorithm: "ssh-ed25519"
    });
    const cancelled = await opening;
    assert.equal(cancelled.ok, false);
    assert.equal(cancelled.code, "TERMINAL_CANCELLED");
    assert.equal(loaded.sandboxGlobal.spawned.length, 0);
    assert.equal(host.sessions.size, 0);

    const next = await host.open({
      ...machine,
      id: "node_after_cancel",
      hostKeyFingerprint: ""
    });
    assert.equal(next.ok, true);
    assert.equal(loaded.sandboxGlobal.spawned.length, 1);
  } finally {
    host.closeAll();
    loaded.restore();
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("terminal host appends validated remote commands for container sessions", async () => {
  const loaded = loadTerminalHostWithFakeSpawn();
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-term-container-"));
  const host = loaded.module.createTerminalHost({
    knownHostsFile: path.join(directory, "known-hosts"),
    readyDelayMs: 5
  });
  try {
    const machine = {
      id: "node_container",
      ip: "192.0.2.70",
      port: 22,
      userName: "ops",
      authType: "password",
      authValue: "secret"
    };
    const command = "docker exec -it 'abc123' sh";
    const opened = await host.open(
      machine,
      { cols: 100, rows: 30 },
      "term_container_shell",
      { remoteCommand: command }
    );
    assert.equal(opened.ok, true);
    const child = loaded.sandboxGlobal.spawned.at(-1);
    assert.equal(child.args.at(-1), command);
    assert.ok(child.args.includes("RequestTTY=force"));
    assert.equal(host.close("term_container_shell"), true);

    await assert.rejects(
      () => host.open(
        machine,
        {},
        "term_bad_remote",
        { remoteCommand: "echo bad\ncommand" }
      ),
      /终端远程命令格式无效/
    );
  } finally {
    host.closeAll();
    loaded.restore();
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("terminal host ignores SSH host warnings for readiness", async () => {
  const loaded = loadTerminalHostWithFakeSpawn();
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-term-ready-"));
  const host = loaded.module.createTerminalHost({
    knownHostsFile: path.join(directory, "known-hosts"),
    readyDelayMs: 5
  });
  try {
    const messages = [];
    host.onMessage((message) => messages.push(message));
    const opened = await host.open({
      id: "node_ready",
      ip: "192.0.2.42",
      port: 22,
      userName: "ops",
      authType: "password",
      authValue: "secret"
    });
    const child = loaded.sandboxGlobal.spawned[0];
    child.stdout.write("Warning: Permanently added '192.0.2.42' to the list of known hosts.\r\n");
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.equal(
      messages.some((message) =>
        message.type === "ready" && message.sessionId === opened.sessionId
      ),
      false
    );
    child.stdout.write("Welcome to Linux\r\n");
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.equal(
      messages.some((message) =>
        message.type === "ready" && message.sessionId === opened.sessionId
      ),
      true
    );
  } finally {
    host.closeAll();
    loaded.restore();
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("terminal host never reports ready when SSH exits before the handshake", async () => {
  const loaded = loadTerminalHostWithFakeSpawn();
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-term-fail-"));
  const host = loaded.module.createTerminalHost({
    knownHostsFile: path.join(directory, "known-hosts"),
    readyDelayMs: 25
  });
  try {
    const messages = [];
    host.onMessage((message) => messages.push(message));
    const opened = await host.open({
      id: "node_fail",
      ip: "192.0.2.44",
      port: 22,
      userName: "ops",
      authType: "password",
      authValue: "secret"
    });
    const child = loaded.sandboxGlobal.spawned[0];
    child.stdout.write("ssh: connect to host 192.0.2.44 port 22: Connection refused\r\n");
    child.exitCode = 255;
    child.emit("close", 255, null);
    await new Promise((resolve) => setTimeout(resolve, 45));
    assert.equal(
      messages.some((message) =>
        message.type === "ready" && message.sessionId === opened.sessionId
      ),
      false
    );
    assert.equal(
      messages.some((message) =>
        message.type === "exit" && message.sessionId === opened.sessionId
      ),
      true
    );
  } finally {
    host.closeAll();
    loaded.restore();
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("terminal host applies acknowledgement backpressure and resumes", async () => {
  const loaded = loadTerminalHostWithFakeSpawn();
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-term-flow-"));
  const host = loaded.module.createTerminalHost({
    knownHostsFile: path.join(directory, "known-hosts"),
    readyDelayMs: 5,
    maxUnackedBytes: 16,
    resumeUnackedBytes: 4,
    ackFallbackMs: 200
  });
  try {
    const opened = await host.open({
      id: "node_flow",
      ip: "192.0.2.43",
      port: 22,
      userName: "ops",
      authType: "password",
      authValue: "secret"
    }, {}, "term_flow");
    const child = loaded.sandboxGlobal.spawned[0];
    child.stdout.write("x".repeat(20));
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(child.stdout.isPaused(), true);
    assert.equal(host.ack(opened.sessionId, 20), true);
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(child.stdout.isPaused(), false);
  } finally {
    host.closeAll();
    loaded.restore();
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("terminal host propagates ProxyJump and blocks a changed trusted host key", async () => {
  const loaded = loadTerminalHostWithFakeSpawn();
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-term-trust-"));
  const knownHostsFile = path.join(directory, "known-hosts");
  const trusted = hostKeyFixture("trusted");
  const rotated = hostKeyFixture("rotated");
  fs.writeFileSync(knownHostsFile, `${trusted.line}\n`, { mode: 0o600 });
  const host = loaded.module.createTerminalHost({
    knownHostsFile,
    readyDelayMs: 5
  });
  const machine = {
    id: "node_jump",
    ip: "192.0.2.60",
    port: 2222,
    userName: "ops",
    authType: "password",
    authValue: "secret",
    proxyJump: "ops@jump.example:2200",
    hostKeyFingerprint: trusted.fingerprint,
    hostKeyAlgorithm: "ssh-ed25519",
    hostKeyVerifiedAt: 0
  };
  try {
    const opened = await host.open(machine, {}, "term_trusted");
    assert.equal(opened.ok, true);
    assert.equal(opened.hostKeyFingerprint, trusted.fingerprint);
    assert.equal(loaded.sandboxGlobal.spawned.length, 1);
    const args = loaded.sandboxGlobal.spawned[0].args;
    assert.ok(args.includes("-J"));
    assert.equal(args[args.indexOf("-J") + 1], "ops@jump.example:2200");

    const blocked = await host.open({
      ...machine,
      id: "node_rotated",
      hostKeyFingerprint: rotated.fingerprint
    }, {}, "term_blocked");
    assert.equal(blocked.ok, false);
    assert.equal(blocked.code, "HOST_KEY_CHANGED");
    assert.equal(loaded.sandboxGlobal.spawned.length, 1);
    assert.equal(host.sessions.has("term_blocked"), false);
    assert.equal(host.sessions.has("term_trusted"), true);
    host.close("term_trusted");
  } finally {
    host.closeAll();
    loaded.restore();
    fs.rmSync(directory, { recursive: true, force: true });
  }
});
