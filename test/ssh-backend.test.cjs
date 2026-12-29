const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const crypto = require("node:crypto");
const { EventEmitter } = require("node:events");
const fs = require("node:fs");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const { PassThrough } = require("node:stream");
const test = require("node:test");
const {
  createSshBackend,
  buildSshArguments,
  buildSftpArguments,
  escapeSftpToken,
  normalizeMachine,
  normalizeScriptLanguage,
  buildRemoteScriptCommand,
  listArchiveEntries,
  readArchiveEntry,
  normalizeHost,
  normalizePort,
  normalizeUser,
  normalizeForwardHost,
  normalizeProxyJump,
  validateRemotePath,
  validateLocalPath,
  shellSingleQuote,
  normalizeTrashId,
  normalizeLoginShell,
  normalizeProcessPid,
  normalizeProcessSignal,
  LOGIN_SHELLS,
  PROCESS_SIGNALS,
  formatSftpListOutput,
  runSubprocess,
  encodeReadBuffer,
  REMOTE_COMMAND_MAX_BYTES,
  SCRIPT_MAX_BYTES
} = require("../src/ssh-backend.cjs");

test("read buffer encoding keeps null-free binary payloads lossless when forced", () => {
  const neutral = encodeReadBuffer(Buffer.from("plain text", "utf8"));
  assert.equal(neutral.binary, false);
  assert.equal(neutral.encoding, "utf8");
  assert.equal(neutral.content, "plain text");

  const embeddedNull = Buffer.from([0x61, 0x00, 0x62]);
  const autoBinary = encodeReadBuffer(embeddedNull);
  assert.equal(autoBinary.binary, true);
  assert.equal(autoBinary.encoding, "base64");
  assert.deepEqual(Buffer.from(autoBinary.content, "base64"), embeddedNull);

  const noNullBinary = Buffer.from([0x25, 0x50, 0x44, 0x46, 0xff, 0xfe, 0x80]);
  const forced = encodeReadBuffer(noNullBinary, { forceBase64: true });
  assert.equal(forced.binary, true);
  assert.equal(forced.encoding, "base64");
  assert.deepEqual(Buffer.from(forced.content, "base64"), noNullBinary);
});

function fakeChild(handler) {
  const child = new EventEmitter();
  child.stdin = new PassThrough();
  child.stdout = new PassThrough();
  child.stderr = new PassThrough();
  child.pid = 424242;
  child.kill = () => {
    child.killed = true;
    return true;
  };
  setImmediate(() => handler(child));
  return child;
}

function freeTcpPort(host = "127.0.0.1") {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once("error", reject);
    server.listen(0, host, () => {
      const { port } = server.address();
      server.close((error) => error ? reject(error) : resolve(port));
    });
  });
}

function listenTcp(port, host = "127.0.0.1") {
  return new Promise((resolve, reject) => {
    const server = net.createServer((socket) => socket.end());
    server.once("error", reject);
    server.listen(port, host, () => resolve(server));
  });
}

function tunnelArgsPort(args) {
  if (args.includes("-D")) {
    const spec = args[args.indexOf("-D") + 1];
    return Number(spec.slice(spec.lastIndexOf(":") + 1));
  }
  if (args.includes("-L")) {
    const spec = args[args.indexOf("-L") + 1];
    const match = spec.match(/^(?:\[[^\]]+\]|[^:]+):(\d+):/);
    return match ? Number(match[1]) : 0;
  }
  return 0;
}

function passwordMachine(overrides = {}) {
  return {
    id: "m1",
    ip: "192.0.2.10",
    port: 2222,
    userName: "ops",
    authType: "password",
    authValue: "super-secret-password",
    ...overrides
  };
}

function keyMachine(overrides = {}) {
  return {
    id: "m2",
    ip: "192.0.2.20",
    port: 22,
    userName: "deploy",
    authType: "key",
    authValue: "-----BEGIN OPENSSH PRIVATE KEY-----\nfake-test-key\n-----END OPENSSH PRIVATE KEY-----",
    ...overrides
  };
}

function hostKeyFixture(seed = "ssh-backend-host-key") {
  const algorithm = Buffer.from("ssh-ed25519", "ascii");
  const length = Buffer.alloc(4);
  length.writeUInt32BE(algorithm.length, 0);
  const blob = Buffer.concat([
    length,
    algorithm,
    crypto.createHash("sha256").update(seed).digest()
  ]);
  return {
    line: `192.0.2.10 ssh-ed25519 ${blob.toString("base64")}`,
    fingerprint: `SHA256:${crypto
      .createHash("sha256")
      .update(blob)
      .digest("base64")
      .replace(/=+$/g, "")}`
  };
}

test("host, port, user and machine validation rejects injection attempts", () => {
  assert.equal(normalizeHost("example.com"), "example.com");
  assert.equal(normalizeHost("[2001:db8::1]"), "2001:db8::1");
  assert.equal(normalizePort(65535), 65535);
  assert.equal(normalizeUser("ops-user_1"), "ops-user_1");
  assert.throws(() => normalizeHost("host;rm -rf /"), { code: "INVALID_ARGUMENT" });
  assert.throws(() => normalizeHost("host name"), { code: "INVALID_ARGUMENT" });
  assert.throws(() => normalizeHost("-oProxyCommand=touch"), { code: "INVALID_ARGUMENT" });
  assert.throws(() => normalizePort(0), { code: "INVALID_ARGUMENT" });
  assert.throws(() => normalizePort(70000), { code: "INVALID_ARGUMENT" });
  assert.throws(() => normalizeUser("root;id"), { code: "INVALID_ARGUMENT" });
  assert.throws(() => normalizeMachine({ ip: "x", userName: "root", port: 22 }), {
    code: "INVALID_ARGUMENT"
  });
  assert.throws(() => validateRemotePath("../-oProxyCommand=x"), { code: "INVALID_ARGUMENT" });
  assert.throws(() => validateLocalPath("bad\npath"), { code: "INVALID_ARGUMENT" });
});

test("ProxyJump chains are normalized and validated without option injection", () => {
  assert.equal(
    normalizeProxyJump(" ops@jump.example:2222 "),
    "ops@jump.example:2222"
  );
  assert.equal(
    normalizeProxyJump("ops@[2001:db8::5]:2200,bob@jump.example"),
    "ops@[2001:db8::5]:2200,bob@jump.example"
  );
  assert.equal(normalizeProxyJump(""), "");
  for (const invalid of [
    "jump.example bad",
    "-oProxyCommand=touch",
    "user@host@duplicate",
    "ops@:2222",
    "ops@host:0",
    "a,b,c,d,e,f"
  ]) {
    assert.throws(() => normalizeProxyJump(invalid), { code: "INVALID_ARGUMENT" });
  }
  const jump = "ops@jump.example:2222,relay@[2001:db8::8]:2200";
  const sshArgs = buildSshArguments(passwordMachine({ proxyJump: jump }), "/tmp/kh").args;
  assert.equal(sshArgs[sshArgs.indexOf("-J") + 1], jump);
  assert.ok(sshArgs.indexOf("-J") < sshArgs.lastIndexOf("--"));
  const sftpArgs = buildSftpArguments(passwordMachine({ proxyJump: jump }), "/tmp/kh", "/tmp/batch").args;
  assert.equal(sftpArgs[sftpArgs.indexOf("-J") + 1], jump);
  assert.ok(sftpArgs.indexOf("-J") < sftpArgs.lastIndexOf("ops@192.0.2.10"));
});

test("SSH arguments enforce foreground, isolated known-hosts, no forwarding and no multiplexing", () => {
  const machine = passwordMachine();
  const { args } = buildSshArguments(machine, "/tmp/orbit-known-hosts", {
    connectTimeoutSeconds: 7
  });
  const joined = args.join(" ");
  assert.match(joined, /StrictHostKeyChecking=accept-new/);
  assert.match(joined, /UserKnownHostsFile=\/tmp\/orbit-known-hosts/);
  assert.match(joined, /GlobalKnownHostsFile=\/dev\/null/);
  assert.match(joined, /ControlMaster=no/);
  assert.match(joined, /ControlPath=none/);
  assert.match(joined, /ForwardAgent=no/);
  assert.match(joined, /ForwardX11=no/);
  assert.match(joined, /ClearAllForwardings=yes/);
  assert.equal(joined.includes("ExitOnForwardFailure"), false);
  assert.match(joined, /RequestTTY=no/);
  assert.match(joined, /ConnectTimeout=7/);
  assert.match(joined, /-- ops@192\.0\.2\.10/);
  assert.ok(!args.includes("super-secret-password"));

  const keyArgs = buildSshArguments(keyMachine(), "/tmp/orbit-known-hosts", {
    identityFile: "/tmp/private-key"
  }).args;
  assert.equal(keyArgs.at(-1), "deploy@192.0.2.20");
  assert.equal(keyArgs.at(-2), "--");
  assert.ok(keyArgs.includes("BatchMode=yes"));
  assert.ok(keyArgs.includes("PasswordAuthentication=no"));
  assert.ok(keyArgs.includes("/tmp/private-key"));
  assert.ok(!keyArgs.includes("BatchMode=no"));

  const forwarded = buildSshArguments(machine, "/tmp/orbit-known-hosts", {
    allowForwarding: true
  }).args.join(" ");
  assert.match(forwarded, /ClearAllForwardings=no/);
  assert.match(forwarded, /ExitOnForwardFailure=yes/);
  assert.match(forwarded, /ForwardAgent=no/);
  assert.match(forwarded, /ForwardX11=no/);
});

test("password askpass and private key files are created with strict permissions then removed", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-ssh-test-"));
  const knownHostsFile = path.join(root, "known_hosts");
  const calls = [];
  const backend = createSshBackend({
    knownHostsFile,
    runtime: {
      commandRunner(command, args, options) {
        calls.push({ command, args, options });
        const helperPath = options.env.SSH_ASKPASS;
        if (helperPath) {
          assert.equal(fs.existsSync(helperPath), true);
          assert.equal(fs.statSync(helperPath).mode & 0o777, 0o700);
          assert.equal(fs.existsSync(path.join(path.dirname(helperPath), "askpass.secret")), true);
        }
        return Promise.resolve({
          ok: true,
          exitCode: 0,
          signal: null,
          stdout: "OrbitDesk-ready",
          stderr: "",
          timedOut: false,
          durationMs: 12
        });
      }
    }
  });
  try {
    const passwordResult = await backend.testConnection(passwordMachine());
    assert.equal(passwordResult.ok, true);
    assert.equal(passwordResult.message, "连接测试成功");
    assert.equal(calls[0].options.env.SSH_ASKPASS_REQUIRE, "force");
    const helperPath = calls[0].options.env.SSH_ASKPASS;
    assert.equal(fs.existsSync(helperPath), false, "askpass helper leaked");
    assert.equal(fs.existsSync(path.dirname(helperPath)), false, "temporary directory leaked");
    assert.equal(fs.statSync(knownHostsFile).mode & 0o777, 0o600);

    const keyResult = await backend.testConnection(keyMachine());
    assert.equal(keyResult.ok, true);
    const identityPath = calls[1].args[calls[1].args.indexOf("-i") + 1];
    assert.equal(fs.existsSync(identityPath), false, "temporary identity file leaked");
    assert.equal(calls[1].options.env.SSH_ASKPASS, undefined);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("ProxyJump host trust is verified from isolated known_hosts before spawning SSH", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-proxy-trust-"));
  const knownHostsFile = path.join(root, "known_hosts");
  const key = hostKeyFixture();
  fs.writeFileSync(knownHostsFile, `${key.line}\n`, { mode: 0o600 });
  const calls = [];
  const backend = createSshBackend({
    knownHostsFile,
    runtime: {
      commandRunner(command, args, options) {
        calls.push({ command, args, options });
        return Promise.resolve({
          ok: true,
          exitCode: 0,
          signal: null,
          stdout: "OrbitDesk-ready",
          stderr: "",
          timedOut: false,
          durationMs: 9
        });
      }
    }
  });
  try {
    const result = await backend.testConnection(passwordMachine({
      port: 22,
      proxyJump: "ops@jump.example:2222",
      hostKeyFingerprint: key.fingerprint,
      hostKeyVerifiedAt: 0
    }));
    assert.equal(result.ok, true);
    assert.equal(result.hostKeyFingerprint, key.fingerprint);
    assert.equal(result.hostKeyAlgorithm, "ssh-ed25519");
    assert.equal(calls.length, 1);
    assert.ok(calls[0].args.includes("-J"));
    assert.equal(calls[0].args[calls[0].args.indexOf("-J") + 1], "ops@jump.example:2222");
    assert.ok(calls[0].args.indexOf("-J") < calls[0].args.lastIndexOf("--"));

    calls.length = 0;
    await assert.rejects(
      () => backend.testConnection(passwordMachine({
        port: 22,
        proxyJump: "ops@jump.example:2222",
        hostKeyFingerprint: `SHA256:${"A".repeat(43)}`,
        hostKeyVerifiedAt: 0
      })),
      (error) => error.code === "HOST_KEY_CHANGED"
    );
    assert.equal(calls.length, 0);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("SFTP helper is copied outside the packaged application before execution", async () => {
  if (process.platform !== "darwin") return;
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-sftp-helper-"));
  const knownHostsFile = path.join(root, "known_hosts");
  let invocation = null;
  let helperMode = null;
  let temporaryFilesPresent = false;
  const backend = createSshBackend({
    knownHostsFile,
    sftpCommand: "/usr/bin/sftp",
    runtime: {
      spawn(command, args, options) {
        invocation = { command, args, options };
        helperMode = fs.statSync(args[1]).mode & 0o777;
        temporaryFilesPresent =
          fs.existsSync(args[1]) &&
          fs.existsSync(args[2]) &&
          fs.existsSync(args[3]);
        return fakeChild((child) => {
          child.stdout.write("sftp> pwd\n");
          child.emit("close", 0, null);
        });
      }
    }
  });
  try {
    const result = await backend.listDirectory(passwordMachine(), "/srv");
    assert.equal(result.ok, true);
    assert.equal(invocation.command, "/usr/bin/python3");
    assert.equal(invocation.args[0], "-u");
    assert.match(invocation.args[1], /sftp-host\.py$/);
    assert.equal(invocation.args[1].includes("app.asar"), false);
    assert.equal(helperMode, 0o700);
    assert.equal(fs.existsSync(knownHostsFile), true);
    assert.equal(temporaryFilesPresent, true);
    assert.equal(fs.existsSync(invocation.args[1]), false);
    assert.equal(fs.existsSync(path.dirname(invocation.args[1])), false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("encrypted private key passphrase is supplied through askpass", async () => {
  let seenEnvironment = null;
  let seenArguments = null;
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-keypass-"));
  try {
    const backend = createSshBackend({
      knownHostsFile: path.join(root, "known_hosts"),
      runtime: {
        commandRunner(_command, args, options) {
          seenArguments = args;
          seenEnvironment = options.env;
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            signal: null,
            stdout: "OrbitDesk-ready",
            stderr: "",
            timedOut: false,
            durationMs: 10
          });
        }
      }
    });
    await backend.testConnection(keyMachine({ passphrase: "key-passphrase" }));
    assert.match(seenEnvironment.SSH_ASKPASS, /askpass-helper$/);
    assert.ok(seenArguments.includes("BatchMode=no"));
    assert.ok(seenArguments.includes("PasswordAuthentication=no"));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("startSocksProxy exposes a loopback SOCKS tunnel and removes credentials", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-socks-"));
  let seen = null;
  let server = null;
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      spawn(command, args, options) {
        seen = { command, args, options };
        const child = new EventEmitter();
        child.stdout = new PassThrough();
        child.stderr = new PassThrough();
        child.pid = null;
        let closed = false;
        child.kill = () => {
          if (closed) return true;
          closed = true;
          child.killed = true;
          if (server) server.close();
          setImmediate(() => child.emit("close", 0, "SIGTERM"));
          return true;
        };
        const port = tunnelArgsPort(args);
        listenTcp(port).then((listening) => {
          server = listening;
        }).catch((error) => {
          child.stderr.write(error.message);
          child.emit("close", 255, null);
        });
        return child;
      }
    }
  });
  let handle;
  try {
    handle = await backend.startSocksProxy(passwordMachine(), {
      id: "browser-proxy",
      timeoutMs: 2000
    });
    assert.equal(handle.ok, true);
    assert.equal(handle.id, "browser-proxy");
    assert.equal(handle.type, "socks");
    assert.equal(handle.host, "127.0.0.1");
    assert.ok(handle.port > 0);
    const joined = seen.args.join(" ");
    assert.match(joined, /ClearAllForwardings=no/);
    assert.match(joined, /ExitOnForwardFailure=yes/);
    assert.match(joined, /-N -D 127\.0\.0\.1:\d+/);
    assert.equal(joined.includes("super-secret-password"), false);
    assert.ok(seen.options.env.SSH_ASKPASS);
    assert.equal(fs.existsSync(seen.options.env.SSH_ASKPASS), false);
    assert.equal(
      fs.existsSync(path.dirname(seen.options.env.SSH_ASKPASS)),
      false
    );
    await new Promise((resolve, reject) => {
      const socket = net.createConnection({
        host: "127.0.0.1",
        port: handle.port
      });
      socket.once("connect", () => {
        socket.destroy();
        resolve();
      });
      socket.once("error", reject);
    });
    await handle.close();
    assert.equal(handle.exited, true);
    await handle.close();
  } finally {
    if (handle && !handle.exited) await handle.close().catch(() => {});
    if (server) server.close();
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("startLocalForward supports IPv6 targets, auto ports and safe validation", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-forward-"));
  const localPort = await freeTcpPort();
  let seen = null;
  let spawnCount = 0;
  let server = null;
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      spawn(command, args, options) {
        spawnCount += 1;
        seen = { command, args, options };
        const child = new EventEmitter();
        child.stdout = new PassThrough();
        child.stderr = new PassThrough();
        child.pid = null;
        child.kill = () => {
          if (server) server.close();
          setImmediate(() => child.emit("close", 0, "SIGTERM"));
          return true;
        };
        listenTcp(tunnelArgsPort(args)).then((listening) => {
          server = listening;
        }).catch((error) => {
          child.stderr.write(error.message);
          child.emit("close", 255, null);
        });
        return child;
      }
    }
  });
  let handle;
  try {
    handle = await backend.startLocalForward(passwordMachine(), {
      id: "postgres-forward",
      localHost: "127.0.0.1",
      localPort,
      remoteHost: "2001:db8::10",
      remotePort: 5432,
      timeoutMs: 2000
    });
    assert.equal(handle.ok, true);
    assert.equal(handle.type, "local");
    assert.equal(handle.localPort, localPort);
    assert.equal(handle.remoteHost, "2001:db8::10");
    assert.equal(handle.remotePort, 5432);
    assert.ok(
      seen.args.includes(`127.0.0.1:${localPort}:[2001:db8::10]:5432`)
    );
    assert.match(seen.args.join(" "), /ClearAllForwardings=no/);
    assert.match(seen.args.join(" "), /ExitOnForwardFailure=yes/);
    await handle.close();
    handle = null;
    assert.equal(spawnCount, 1);

    await assert.rejects(
      () => backend.startLocalForward(passwordMachine(), {
        localHost: "0.0.0.0",
        localPort: 0,
        remoteHost: "127.0.0.1",
        remotePort: 80,
        timeoutMs: 500
      }),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.startLocalForward(passwordMachine(), {
        localPort: 0,
        remoteHost: "bad host",
        remotePort: 80,
        timeoutMs: 500
      }),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.startLocalForward(passwordMachine(), {
        localPort: 0,
        remoteHost: "-oProxyCommand=touch",
        remotePort: 80,
        timeoutMs: 500
      }),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.startLocalForward(passwordMachine(), {
        localPort: 0,
        remoteHost: "127.0.0.1",
        remotePort: 0,
        timeoutMs: 500
      }),
      { code: "INVALID_ARGUMENT" }
    );
    assert.equal(spawnCount, 1);

    const occupied = await listenTcp(0);
    try {
      const occupiedPort = occupied.address().port;
      await assert.rejects(
        () => backend.startLocalForward(passwordMachine(), {
          localPort: occupiedPort,
          remoteHost: "127.0.0.1",
          remotePort: 80,
          timeoutMs: 500
        }),
        { code: "TUNNEL_PORT_IN_USE" }
      );
    } finally {
      await new Promise((resolve) => occupied.close(resolve));
    }
  } finally {
    if (handle) await handle.close().catch(() => {});
    if (server) server.close();
    fs.rmSync(root, { recursive: true, force: true });
  }
  assert.equal(normalizeForwardHost("2001:db8::1"), "2001:db8::1");
});

test("tunnel startup reports early SSH exit and readiness timeout", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-tunnel-fail-"));
  try {
    const exiting = createSshBackend({
      knownHostsFile: path.join(root, "known-hosts-exit"),
      runtime: {
        spawn() {
          const child = new EventEmitter();
          child.stdout = new PassThrough();
          child.stderr = new PassThrough();
          child.pid = null;
          child.kill = () => true;
          setImmediate(() => {
            child.stderr.write("Permission denied (publickey,password)");
            child.emit("close", 255, null);
          });
          return child;
        }
      }
    });
    await assert.rejects(
      () => exiting.startSocksProxy(passwordMachine(), { timeoutMs: 1200 }),
      (error) => error.code === "TUNNEL_EXITED" &&
        /Permission denied/.test(error.message)
    );

    let timedOutKilled = false;
    const hanging = createSshBackend({
      knownHostsFile: path.join(root, "known-hosts-timeout"),
      runtime: {
        spawn() {
          const child = new EventEmitter();
          child.stdout = new PassThrough();
          child.stderr = new PassThrough();
          child.pid = null;
          child.kill = () => {
            timedOutKilled = true;
            setImmediate(() => child.emit("close", null, "SIGTERM"));
            return true;
          };
          return child;
        }
      }
    });
    await assert.rejects(
      () => hanging.startLocalForward(passwordMachine(), {
        localPort: 0,
        remoteHost: "127.0.0.1",
        remotePort: 80,
        timeoutMs: 180
      }),
      (error) => error.code === "TUNNEL_TIMEOUT"
    );
    assert.equal(timedOutKilled, true);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("remote script builder selects isolated interpreters for each language", () => {
  assert.equal(normalizeScriptLanguage("shell"), "shell");
  assert.equal(normalizeScriptLanguage("sh"), "shell");
  assert.equal(normalizeScriptLanguage("BASH"), "bash");
  assert.equal(normalizeScriptLanguage("zsh"), "zsh");
  assert.equal(normalizeScriptLanguage("PYTHON"), "python");
  assert.equal(normalizeScriptLanguage("python3"), "python");
  assert.equal(normalizeScriptLanguage("php"), "php");
  assert.equal(normalizeScriptLanguage("javascript"), "javascript");
  assert.equal(normalizeScriptLanguage("mjs"), "javascript-module");
  assert.throws(
    () => normalizeScriptLanguage("ruby"),
    { code: "INVALID_ARGUMENT" }
  );
  assert.match(buildRemoteScriptCommand("shell"), /command -v sh/);
  assert.match(buildRemoteScriptCommand("shell"), /exec sh -s$/);
  assert.match(buildRemoteScriptCommand("bash"), /exec bash -s$/);
  assert.match(buildRemoteScriptCommand("zsh"), /exec zsh -s$/);
  assert.match(buildRemoteScriptCommand("python"), /command -v python3/);
  assert.match(buildRemoteScriptCommand("python"), /exec python3 -$/);
  assert.match(buildRemoteScriptCommand("php"), /exec php$/);
  assert.match(buildRemoteScriptCommand("javascript"), /exec node -$/);
  assert.match(
    buildRemoteScriptCommand("javascript-module"),
    /exec node --input-type=module -$/
  );
});

test("runScript streams scripts through stdin without remote argument expansion", async () => {
  const observed = [];
  const backend = createSshBackend({
    knownHostsFile: path.join(os.tmpdir(), `orbitdesk-script-${process.pid}-known-hosts`),
    runtime: {
      commandRunner(command, args, options) {
        observed.push({ command, args, options });
        return Promise.resolve({
          ok: true,
          exitCode: 0,
          signal: null,
          stdout: "ok",
          stderr: "",
          timedOut: false,
          durationMs: 3
        });
      }
    }
  });
  const script = "import sys\nprint('a b')\nsys.exit(4)\n";
  const result = await backend.runScript(passwordMachine(), "python", script);
  assert.equal(result.ok, true);
  assert.equal(observed.length, 1);
  assert.ok(observed[0].args.at(-1).length < 512);
  assert.match(observed[0].args.at(-1), /exec python3 -$/);
  assert.equal(
    Buffer.from(observed[0].options.stdinText).toString("utf8"),
    script
  );
  assert.equal(observed[0].options.stdio[0], "pipe");
  const maximumScript = "x".repeat(SCRIPT_MAX_BYTES);
  const maximumResult = await backend.runScript(passwordMachine(), "shell", maximumScript);
  assert.equal(maximumResult.ok, true);
  assert.equal(observed[1].options.stdinText.length, SCRIPT_MAX_BYTES);
  assert.ok(observed[1].args.at(-1).length < 512);
  await assert.rejects(
    () => backend.runScript(passwordMachine(), "shell", ""),
    { code: "INVALID_ARGUMENT" }
  );
  await assert.rejects(
    () => backend.runScript(passwordMachine(), "shell", "x".repeat(SCRIPT_MAX_BYTES + 1)),
    { code: "INVALID_ARGUMENT" }
  );
  await assert.rejects(
    () => backend.runScript(passwordMachine(), "ruby", "puts 1"),
    { code: "INVALID_ARGUMENT" }
  );
});

test("runSubprocess forwards stdinText to the spawned process", async () => {
  const result = await runSubprocess({
    command: "/bin/sh",
    args: ["-c", "cat"],
    env: process.env,
    cwd: os.tmpdir(),
    timeoutMs: 2000,
    maxOutputBytes: 4096,
    stdinText: "streamed script payload"
  });
  assert.equal(result.ok, true);
  assert.equal(result.stdout, "streamed script payload");
  assert.equal(result.stderr, "");
});

test("runCommand streams stdout/stderr, enforces output cap and reports timeout", async () => {
  const backend = createSshBackend({
    knownHostsFile: path.join(os.tmpdir(), `orbitdesk-test-${process.pid}-known-hosts`),
    runtime: {
      spawn() {
        return fakeChild((child) => {
          child.stdout.write("abcdefghij");
          child.stderr.write("ERR");
          child.emit("close", 0, null);
        });
      }
    }
  });
  const output = await backend.runCommand(passwordMachine(), "uptime", {
    maxOutputBytes: 4
  });
  assert.equal(output.ok, true);
  assert.equal(output.stdoutTruncated, true);
  assert.equal(output.stderrTruncated, false);
  assert.match(output.stdout, /abcd/);
  assert.match(output.stdout, /输出已截断/);
  assert.equal(output.stderr, "ERR");
  await assert.rejects(
    () => backend.runCommand(
      passwordMachine(),
      "x".repeat(REMOTE_COMMAND_MAX_BYTES + 1)
    ),
    { code: "INVALID_ARGUMENT" }
  );

  let killed = false;
  const timed = createSshBackend({
    knownHostsFile: path.join(os.tmpdir(), `orbitdesk-test-${process.pid}-known-hosts`),
    runtime: {
      spawn() {
        return fakeChild((child) => {
          child.kill = () => {
            killed = true;
            return true;
          };
          child.stdout.write("partial");
        });
      }
    }
  });
  const timeoutResult = await timed.runCommand(passwordMachine(), "sleep 100", {
    timeoutMs: 100
  });
  assert.equal(timeoutResult.ok, false);
  assert.equal(timeoutResult.timedOut, true);
  assert.equal(killed, true);
  assert.match(timeoutResult.stdout, /partial/);
});

test("runBatch continues around partial failures and preserves machine order", async () => {
  let count = 0;
  const backend = createSshBackend({
    knownHostsFile: path.join(os.tmpdir(), `orbitdesk-test-${process.pid}-known-hosts`),
    runtime: {
      commandRunner() {
        count += 1;
        if (count === 1) {
          return Promise.reject(new Error("connection reset"));
        }
        return Promise.resolve({
          ok: true,
          exitCode: 0,
          signal: null,
          stdout: "ok",
          stderr: "",
          timedOut: false,
          durationMs: 5
        });
      }
    }
  });
  const results = await backend.runBatch(
    [passwordMachine({ id: "first" }), passwordMachine({ id: "second", ip: "192.0.2.11" })],
    "uptime"
  );
  assert.equal(results.length, 2);
  assert.equal(results[0].id, "first");
  assert.equal(results[0].ok, false);
  assert.match(results[0].stderr, /connection reset/);
  assert.equal(results[1].id, "second");
  assert.equal(results[1].ok, true);
  assert.equal(results[1].stdout, "ok");
});

test("runBatch respects the configured concurrency bound", async () => {
  let active = 0;
  let peak = 0;
  const backend = createSshBackend({
    knownHostsFile: path.join(os.tmpdir(), `orbitdesk-concurrency-${process.pid}-known-hosts`),
    runtime: {
      commandRunner() {
        active += 1;
        peak = Math.max(peak, active);
        return new Promise((resolve) => {
          setTimeout(() => {
            active -= 1;
            resolve({
              ok: true,
              exitCode: 0,
              signal: null,
              stdout: "ok",
              stderr: "",
              timedOut: false,
              durationMs: 12
            });
          }, 18);
        });
      }
    }
  });
  const machines = Array.from({ length: 6 }, (_, index) =>
    passwordMachine({ id: `node-${index}`, ip: `192.0.2.${index + 1}` })
  );
  const results = await backend.runBatch(machines, "uptime", { concurrency: 2 });
  assert.equal(results.length, 6);
  assert.equal(results.every((result) => result.ok === true), true);
  assert.equal(peak, 2);
});

test("runBatch forwards abort signal to running SSH children", async () => {
  let spawned = 0;
  let resolveSpawned;
  const ready = new Promise((resolve) => {
    resolveSpawned = resolve;
  });
  const backend = createSshBackend({
    knownHostsFile: path.join(os.tmpdir(), `orbitdesk-abort-${process.pid}-known-hosts`),
    runtime: {
      spawn() {
        spawned += 1;
        const child = new EventEmitter();
        child.stdout = new PassThrough();
        child.stderr = new PassThrough();
        child.pid = 424242;
        child.kill = () => {
          child.killed = true;
          setTimeout(() => child.emit("close", null, "SIGTERM"), 5);
          return true;
        };
        if (spawned === 2) resolveSpawned();
        return child;
      }
    }
  });
  const controller = new AbortController();
  const pending = backend.runBatch(
    [passwordMachine({ id: "one" }), passwordMachine({ id: "two", ip: "192.0.2.11" })],
    "sleep 100",
    { timeoutMs: 5000, signal: controller.signal }
  );
  await ready;
  controller.abort();
  const results = await pending;
  assert.equal(results.length, 2);
  assert.equal(results.every((entry) => entry.ok === false && entry.aborted === true), true);
});

test("SFTP mutation helpers reject root paths and quote safe targets", async () => {
  const calls = [];
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-sftp-mutate-"));
  try {
    const backend = createSshBackend({
      knownHostsFile: path.join(root, "known_hosts"),
      runtime: {
        commandRunner(command, args) {
          calls.push({
            command,
            args,
            batch: fs.readFileSync(args[args.indexOf("-b") + 1], "utf8")
          });
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            signal: null,
            stdout: "sftp> ok\n",
            stderr: "",
            timedOut: false,
            durationMs: 2
          });
        }
      }
    });
    await assert.rejects(
      () => backend.createDirectory(passwordMachine(), "/"),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.deleteRemotePath(passwordMachine(), "/"),
      { code: "INVALID_ARGUMENT" }
    );
  await assert.rejects(
    () => backend.createDirectory(passwordMachine(), "/srv/../etc"),
    { code: "INVALID_ARGUMENT" }
  );
    const made = await backend.createDirectory(passwordMachine(), "/srv/a folder");
    assert.equal(made.ok, true);
    const renamed = await backend.renameRemotePath(
      passwordMachine(),
      "/srv/a folder/old name.txt",
      "/srv/a folder/new \"name\".txt"
    );
    assert.equal(renamed.ok, true);
    const removed = await backend.deleteRemotePath(passwordMachine(), "/srv/a folder/trash.txt");
    assert.equal(removed.ok, true);
    assert.match(calls[0].batch, /^mkdir "\/srv\/a folder"/);
    assert.match(calls[1].batch, /^rename "\/srv\/a folder\/old name\.txt" "\/srv\/a folder\/new \\"name\\"\.txt"/);
    assert.match(calls[2].batch, /^rm "\/srv\/a folder\/trash\.txt"/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("remote archive creation validates shared folders, formats and safe commands", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-archive-create-"));
  const calls = [];
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args) {
        const remote = String(args.at(-1) || "");
        calls.push(remote);
        return Promise.resolve({
          ok: true,
          exitCode: 0,
          signal: null,
          stdout: remote.includes("__OD_ARCHIVE_BYTES__")
            ? "__OD_ARCHIVE_BYTES__=12345\n"
            : "",
          stderr: "",
          timedOut: false,
          durationMs: 5
        });
      }
    }
  });
  try {
    const result = await backend.createRemoteArchive(
      passwordMachine(),
      ["/srv/app/a file.txt", "/srv/app/docs"],
      "/srv/backups/app.tar.gz",
      { format: "tar.gz" }
    );
    assert.equal(result.ok, true);
    assert.equal(result.archivePath, "/srv/backups/app.tar.gz");
    assert.equal(result.format, "tar.gz");
    assert.equal(result.bytes, 12345);
    assert.equal(result.entries, 2);
    assert.match(calls[0], /tar -czf "\$tmp" '\.\/a file\.txt' '\.\/docs'/);
    assert.match(calls[0], /tmp="\$\{dest\}\.orbitdesk-\$\$\.tmp"/);
    assert.match(calls[0], /mv -n -- "\$tmp" "\$dest"/);
    assert.match(calls[0], /target already exists/);

    const zip = await backend.createRemoteArchive(
      passwordMachine(),
      ["/srv/app/a.txt"],
      "/srv/app.zip",
      { format: "zip" }
    );
    assert.equal(zip.format, "zip");
    assert.match(calls[1], /zip -y -q -r "\$tmp" '\.\/a\.txt'/);
    assert.match(calls[1], /tmp="\$\{dest\}\.orbitdesk-\$\$\.tmp\.zip"/);
    assert.match(calls[1], /mv -n -- "\$tmp" "\$dest"/);

    await assert.rejects(
      () => backend.createRemoteArchive(
        passwordMachine(),
        ["/srv/app/a.txt", "/srv/other/b.txt"],
        "/srv/archive.tar.gz"
      ),
      /同一远程目录/
    );
    await assert.rejects(
      () => backend.createRemoteArchive(
        passwordMachine(),
        ["/srv/app/docs"],
        "/srv/app/docs/archive.tar.gz"
      ),
      /内部/
    );
    await assert.rejects(
      () => backend.createRemoteArchive(
        passwordMachine(),
        ["/srv/app/a.txt"],
        "/srv/app/archive.bin",
        { format: "rar" }
      ),
      /仅支持/
    );
    await assert.rejects(
      () => backend.createRemoteArchive(
        passwordMachine(),
        ["/srv/app/a.txt"],
        "/srv/app/archive.unknown"
      ),
      /无法根据扩展名/
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("remote archive extraction rejects traversal, symlinks and size risks", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-archive-extract-"));
  const calls = [];
  let listing = "./docs/\n./docs/a.txt\n./docs/b.txt\n";
  let verbose = [
    "Archive:  /srv/release.zip",
    "Zip file size: 580 bytes, number of entries: 3",
    "drwxr-xr-x  3.0 unx        0 bx        0 stor 26-Dec-27 19:59 ./docs/",
    "-rw-r--r--  3.0 unx        5 tx        5 stor 26-Dec-27 19:59 ./docs/a.txt",
    "-rw-r--r--  3.0 unx        5 tx        5 stor 26-Dec-27 19:59 ./docs/b.txt",
    "3 files, 10 bytes uncompressed, 10 bytes compressed:  0.0%"
  ].join("\n") + "\n";
  let extractionResult = {
    ok: true,
    exitCode: 0,
    stdout: "__OD_EXTRACT_ENTRIES__=3\n__OD_EXTRACT_KB__=20\n",
    stderr: ""
  };
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args) {
        const remote = String(args.at(-1) || "");
        calls.push(remote);
        if (remote.includes("unzip -Z1")) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: listing,
            stderr: "",
            timedOut: false,
            durationMs: 2
          });
        }
        if (remote.includes("zipinfo -l") || remote.includes("unzip -Z -l")) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: verbose,
            stderr: "",
            timedOut: false,
            durationMs: 2
          });
        }
        return Promise.resolve({
          ...extractionResult,
          signal: null,
          timedOut: false,
          durationMs: 4
        });
      }
    }
  });
  try {
    const extracted = await backend.extractRemoteArchive(
      passwordMachine(),
      "/srv/release.zip",
      "/srv/release"
    );
    assert.equal(extracted.ok, true);
    assert.equal(extracted.listedEntries, 3);
    assert.equal(extracted.extractedEntries, 2);
    assert.equal(extracted.bytes, 20 * 1024);
    assert.match(calls[0], /unzip -Z1/);
    assert.match(calls[1], /zipinfo -l/);
    assert.match(calls[2], /mktemp -d/);
    assert.match(calls[2], /unzip -qo/);
    assert.match(calls[2], /find "\$tmp" -type l/);
    assert.match(calls[2], /recursive|privileged mode|entry limit|size limit|mv -n/s);
    assert.match(calls[2], /mv -n -- "\$tmp" '\/srv\/release'/);

    listing = "./ok.txt\n../escape.txt\n";
    const before = calls.length;
    await assert.rejects(
      () => backend.extractRemoteArchive(
        passwordMachine(),
        "/srv/release.zip",
        "/srv/release-two"
      ),
      /上级目录/
    );
    assert.equal(calls.length, before + 1);
    listing = "/etc/passwd\n";
    await assert.rejects(
      () => backend.extractRemoteArchive(
        passwordMachine(),
        "/srv/release.zip",
        "/srv/release-three"
      ),
      /绝对路径/
    );

    listing = "./ok.txt\n";
    verbose = "-rw-r--r--  3.0 unx        4 tx        4 stor 26-Dec-27 19:59 ./ok.txt\n";
    extractionResult = {
      ok: false,
      exitCode: 17,
      stdout: "",
      stderr: "OrbitDesk: target already exists"
    };
    const conflict = await backend.extractRemoteArchive(
      passwordMachine(),
      "/srv/release.zip",
      "/srv/release-four"
    );
    assert.equal(conflict.ok, false);
    assert.equal(conflict.targetExists, true);
    assert.match(conflict.error, /already exists/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("archive extraction type preflight supports BSD and GNU verbose listings", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-archive-preflight-ok-"));
  const calls = [];
  let namesOutput = "";
  let verboseOutput = "";
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args) {
        const remote = String(args.at(-1) || "");
        calls.push(remote);
        if (remote.includes("mktemp -d")) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: "__OD_EXTRACT_ENTRIES__=3\n__OD_EXTRACT_KB__=20\n",
            stderr: "",
            timedOut: false,
            durationMs: 4
          });
        }
        if (/tar -tvz?f|zipinfo -l|unzip -Z -l/.test(remote)) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: verboseOutput,
            stderr: "",
            timedOut: false,
            durationMs: 3
          });
        }
        if (/tar -tz?f|unzip -Z1|zipinfo -1/.test(remote)) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: namesOutput,
            stderr: "",
            timedOut: false,
            durationMs: 2
          });
        }
        return Promise.resolve({
          ok: false,
          exitCode: 1,
          stdout: "",
          stderr: "unexpected archive command",
          timedOut: false,
          durationMs: 1
        });
      }
    }
  });
  try {
    namesOutput = "./a.txt\n./folder/\n./fat.txt\n";
    verboseOutput = [
      "Archive:  /srv/release.zip",
      "Zip file size: 580 bytes, number of entries: 3",
      "-rw-r--r--  3.0 unx        5 tx        5 stor 26-Dec-27 19:59 ./a.txt",
      "drwxr-xr-x  3.0 unx        0 bx        0 stor Dec 27 19:59 ./folder/",
      "-rw-a--     2.0 fat        3 b-        3 stor 80-Jan-01 00:00 ./fat.txt",
      "3 files, 8 bytes uncompressed, 8 bytes compressed:  0.0%"
    ].join("\n") + "\n";
    const zip = await backend.extractRemoteArchive(
      passwordMachine(),
      "/srv/release.zip",
      "/srv/release-zip"
    );
    assert.equal(zip.ok, true);
    assert.deepEqual(
      calls.map((remote) => /mktemp -d/.test(remote)
        ? "extract"
        : /tar -tvz?f|zipinfo -l|unzip -Z -l/.test(remote)
          ? "types"
          : "names"),
      ["names", "types", "extract"]
    );
    assert.match(calls[1], /zipinfo -l/);
    assert.match(calls[2], /unzip -qo/);

    calls.length = 0;
    namesOutput = "./a.txt\n./docs/\n";
    verboseOutput = [
      "-rw-r--r-- root/root         5 2026-12-27 19:59 ./a.txt",
      "drwxr-xr-x deploy/staff       0 2026-12-27 19:59 ./docs/"
    ].join("\n") + "\n";
    const tar = await backend.extractRemoteArchive(
      passwordMachine(),
      "/srv/release.tar",
      "/srv/release-tar",
      { format: "tar" }
    );
    assert.equal(tar.ok, true);
    assert.deepEqual(
      calls.map((remote) => /mktemp -d/.test(remote)
        ? "extract"
        : /tar -tvz?f|zipinfo -l|unzip -Z -l/.test(remote)
          ? "types"
          : "names"),
      ["names", "types", "extract"]
    );
    assert.match(calls[0], /tar -tf /);
    assert.match(calls[1], /tar -tvf /);
    assert.match(calls[2], /tar -xf /);

    calls.length = 0;
    verboseOutput = [
      "-rw-r--r--  0 wenbin staff       5 Dec 27 19:59 ./My File.txt",
      "drwxr-xr-x  0 wenbin staff       0 Dec 27 19:59 ./folder/"
    ].join("\n") + "\n";
    const tgz = await backend.extractRemoteArchive(
      passwordMachine(),
      "/srv/release.tar.gz",
      "/srv/release-tgz",
      { format: "tar.gz" }
    );
    assert.equal(tgz.ok, true);
    assert.match(calls[0], /tar -tzf /);
    assert.match(calls[1], /tar -tvzf /);
    assert.match(calls[2], /tar -xzf /);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("archive extraction rejects unsafe types before running extraction", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-archive-preflight-bad-"));
  const calls = [];
  let namesOutput = "";
  let verboseOutput = "";
  let extractionCalls = 0;
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args) {
        const remote = String(args.at(-1) || "");
        calls.push(remote);
        if (remote.includes("mktemp -d")) {
          extractionCalls += 1;
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: "__OD_EXTRACT_ENTRIES__=2\n__OD_EXTRACT_KB__=4\n",
            stderr: "",
            timedOut: false,
            durationMs: 4
          });
        }
        if (/tar -tvz?f|zipinfo -l|unzip -Z -l/.test(remote)) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: verboseOutput,
            stderr: "",
            timedOut: false,
            durationMs: 3
          });
        }
        if (/tar -tz?f|unzip -Z1|zipinfo -1/.test(remote)) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: namesOutput,
            stderr: "",
            timedOut: false,
            durationMs: 2
          });
        }
        return Promise.resolve({
          ok: false,
          exitCode: 1,
          stdout: "",
          stderr: "unexpected archive command",
          timedOut: false,
          durationMs: 1
        });
      }
    }
  });
  async function expectPreflightRejection(format, names, verbose, pattern) {
    namesOutput = names;
    verboseOutput = verbose;
    const before = calls.length;
    const suffix = format === "tar.gz" ? "tgz" : format;
    await assert.rejects(
      () => backend.extractRemoteArchive(
        passwordMachine(),
        `/srv/unsafe.${suffix}`,
        `/srv/unsafe-out-${before}`,
        { format }
      ),
      pattern
    );
    assert.equal(calls.length, before + 2);
    assert.equal(extractionCalls, 0);
    assert.doesNotMatch(calls.slice(before).join("\n"), /mktemp -d|unzip -qo|tar -x[zf]/);
  }
  const zipHeader = [
    "Archive:  /srv/unsafe.zip",
    "Zip file size: 500 bytes, number of entries: 2"
  ].join("\n") + "\n";
  const zipFooter = "2 files, 8 bytes uncompressed, 8 bytes compressed:  0.0%\n";
  try {
    await expectPreflightRejection(
      "zip",
      "ok.txt\nlink\n",
      `${zipHeader}-rw-r--r--  3.0 unx        4 tx        4 stor 26-Dec-27 19:59 ok.txt\n` +
        "lrwxrwxrwx  3.0 unx        7 tx        7 stor 26-Dec-27 19:59 link -> ok.txt\n" +
        zipFooter,
      /符号链接|特殊|异常行/
    );
    await expectPreflightRejection(
      "zip",
      "pipe\n",
      "Archive:  /srv/unsafe.zip\nZip file size: 120 bytes, number of entries: 1\n" +
        "prw-r--r--  3.0 unx        0 b-        0 stor 26-Dec-27 19:59 pipe\n" +
        "1 file, 0 bytes uncompressed, 0 bytes compressed:  0.0%\n",
      /特殊|异常行/
    );
    await expectPreflightRejection(
      "zip",
      "empty.txt\nother.txt\n",
      `${zipHeader}?rw-------  3.0 unx        0 b-        0 stor 26-Dec-27 19:59 empty.txt\n` +
        "-rw-r--r--  3.0 unx        4 tx        4 stor 26-Dec-27 19:59 other.txt\n" +
        zipFooter,
      /特殊|异常行/
    );
    await expectPreflightRejection(
      "zip",
      "ok.txt\n",
      "Archive:  /srv/unsafe.zip\nZip file size: 120 bytes, number of entries: 1\n" +
        "-rw-r--r--  3.0 unx        4 tx        4 stor 26-Dec-27 19:59 ok.txt\n" +
        "unexpected zipinfo line\n",
      /特殊|异常行/
    );
    await expectPreflightRejection(
      "zip",
      "a.txt\nb.txt\n",
      "-rw-r--r--  3.0 unx        1 tx        1 stor 26-Dec-27 19:59 a.txt\n",
      /数量不一致/
    );
    await expectPreflightRejection(
      "tar",
      "./ok.txt\n./link\n",
      "-rw-r--r-- user/group 4 2026-12-27 19:59 ./ok.txt\n" +
        "lrwxr-xr-x user/group 7 2026-12-27 19:59 ./link -> ok.txt\n",
      /符号链接|硬链接|特殊|异常行/
    );
    await expectPreflightRejection(
      "tar",
      "./ok.txt\n./hard\n",
      "-rw-r--r-- user/group 4 2026-12-27 19:59 ./ok.txt\n" +
        "hrw-r--r-- user/group 0 2026-12-27 19:59 ./hard link to ./ok.txt\n",
      /符号链接|硬链接|特殊|异常行/
    );
    await expectPreflightRejection(
      "tar.gz",
      "./pipe\n",
      "prw-r--r-- user/group 0 2026-12-27 19:59 ./pipe\n",
      /特殊|异常行/
    );
    await expectPreflightRejection(
      "tar",
      "./ok.txt\n",
      "-rw-r--r-- broken entry\n",
      /特殊|异常行/
    );
    await expectPreflightRejection(
      "tar",
      "./a.txt\n./b.txt\n",
      "-rw-r--r-- user/group 1 2026-12-27 19:59 ./a.txt\n",
      /数量不一致/
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("archive entry preview validates targets, enforces type/length limits and command boundaries", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-archive-entry-"));
  const calls = [];
  const payload = Buffer.from([0, 1, 2, 250, 253, 254, 255]);
  let listing = "./docs/\n./docs/a.txt\n./docs/b.bin\n";
  let verbose = [
    "drwxr-xr-x user/group 0 2026-12-27 19:59 ./docs/",
    "-rw-r--r-- user/group 5 2026-12-27 19:59 ./docs/a.txt",
    "-rw-r--r-- user/group 7 2026-12-27 19:59 ./docs/b.bin"
  ].join("\n") + "\n";
  let extractResult = {
    ok: true,
    exitCode: 0,
    stdout: `${payload.toString("base64")}\n`,
    stderr: `__OD_ARCHIVE_ENTRY_BYTES__=${payload.length}\n`,
    stdoutTruncated: false,
    stderrTruncated: false,
    timedOut: false,
    durationMs: 6
  };
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args) {
        const remote = String(args.at(-1) || "");
        calls.push(remote);
        if (remote.includes("tar -tf ")) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: listing,
            stderr: "",
            stdoutTruncated: false,
            stderrTruncated: false,
            timedOut: false,
            durationMs: 2
          });
        }
        if (remote.includes("tar -tvf ")) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: verbose,
            stderr: "",
            stdoutTruncated: false,
            stderrTruncated: false,
            timedOut: false,
            durationMs: 2
          });
        }
        return Promise.resolve(extractResult);
      }
    }
  });
  try {
    assert.equal(typeof readArchiveEntry, "function");
    const result = await backend.readArchiveEntry(
      passwordMachine(),
      "/srv/release.tar",
      "tar",
      "./docs/b.bin"
    );
    assert.equal(result.ok, true);
    assert.equal(result.format, "tar");
    assert.equal(result.entry, "./docs/b.bin");
    assert.equal(result.bytes, payload.length);
    assert.deepEqual(Buffer.from(result.contentBase64, "base64"), payload);
    assert.equal(calls.length, 3);
    assert.match(calls[0], /tar -tf /);
    assert.match(calls[1], /tar -tvf /);
    assert.match(calls[2], /mktemp \/tmp\/orbitdesk-archive-preview\.XXXXXX/);
    assert.match(calls[2], /trap cleanup EXIT HUP INT TERM/);
    assert.match(calls[2], /head -c 2097153/);
    assert.match(calls[2], /rm -f -- "\$tmp" "\$status"/);
    assert.match(calls[2], /base64 < "\$tmp"/);
    assert.match(calls[2], /tar -xOf '\/srv\/release\.tar' '\.\/docs\/b\.bin'/);
    assert.doesNotMatch(calls[2], /unzip -qo/);

    const beforeInvalid = calls.length;
    for (const target of [
      "../escape.txt",
      "/etc/passwd",
      "-option",
      "./docs/*",
      "./docs/",
      "./docs\\a.txt"
    ]) {
      await assert.rejects(
        () => backend.readArchiveEntry(
          passwordMachine(),
          "/srv/release.tar",
          "tar",
          target
        ),
        { code: "INVALID_ARGUMENT" }
      );
    }
    assert.equal(calls.length, beforeInvalid);

    await assert.rejects(
      () => backend.readArchiveEntry(
        passwordMachine(),
        "/srv/release.tar",
        "tar",
        "./docs/missing.txt"
      ),
      /不存在/
    );
    assert.equal(calls.length, beforeInvalid + 1);

    listing = "./docs/a.txt\n./docs/a.txt\n";
    verbose = [
      "-rw-r--r-- user/group 5 2026-12-27 19:59 ./docs/a.txt",
      "-rw-r--r-- user/group 5 2026-12-27 19:59 ./docs/a.txt"
    ].join("\n") + "\n";
    await assert.rejects(
      () => backend.readArchiveEntry(
        passwordMachine(),
        "/srv/release.tar",
        "tar",
        "./docs/a.txt"
      ),
      /重复条目/
    );

    listing = "./docs/a.txt\n./docs/link\n";
    verbose = [
      "-rw-r--r-- user/group 5 2026-12-27 19:59 ./docs/a.txt",
      "lrwxrwxrwx user/group 3 2026-12-27 19:59 ./docs/link"
    ].join("\n") + "\n";
    const beforeUnsafe = calls.length;
    await assert.rejects(
      () => backend.readArchiveEntry(
        passwordMachine(),
        "/srv/release.tar",
        "tar",
        "./docs/a.txt"
      ),
      /符号链接/
    );
    assert.equal(calls.length, beforeUnsafe + 2);

    listing = "./docs/b.bin\n";
    verbose = "-rw-r--r-- user/group 3 2026-12-27 19:59 ./docs/b.bin\n";
    extractResult = {
      ...extractResult,
      ok: false,
      exitCode: 22,
      stdout: "",
      stderr: "OrbitDesk: archive entry exceeds preview size limit\n"
    };
    await assert.rejects(
      () => backend.readArchiveEntry(
        passwordMachine(),
        "/srv/release.tar",
        "tar",
        "./docs/b.bin"
      ),
      /2 MB/
    );

    extractResult = {
      ...extractResult,
      ok: false,
      exitCode: 23,
      stderr: "OrbitDesk: archive exceeds preview size limit\n"
    };
    await assert.rejects(
      () => backend.readArchiveEntry(
        passwordMachine(),
        "/srv/release.tar",
        "tar",
        "./docs/b.bin"
      ),
      /512 MB/
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("real zip and tar archives pass type preflight and extract locally", {
  skip: !["tar", "zip", "unzip", "zipinfo", "base64"].every(
    (name) => spawnSync("/bin/sh", ["-c", `command -v ${name}`]).status === 0
  )
}, async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-archive-roundtrip-"));
  const source = path.join(root, "source");
  fs.mkdirSync(path.join(source, "nested"), { recursive: true });
  fs.writeFileSync(path.join(source, "alpha.txt"), "alpha\n");
  fs.writeFileSync(path.join(source, "nested", "beta.txt"), "beta\n");
  const binaryPayload = Buffer.from([0, 1, 2, 250, 253, 254, 255]);
  fs.writeFileSync(path.join(source, "binary.bin"), binaryPayload);
  fs.writeFileSync(path.join(source, "empty.txt"), "");
  fs.writeFileSync(
    path.join(source, "large.txt"),
    Buffer.alloc(2 * 1024 * 1024 + 1, 65)
  );
  fs.writeFileSync(
    path.join(source, "limit.txt"),
    Buffer.alloc(2 * 1024 * 1024, 66)
  );
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args) {
        const remote = String(args.at(-1) || "");
        const startedAt = Date.now();
        const result = spawnSync("/bin/sh", ["-c", remote], {
          encoding: "utf8",
          env: { ...process.env, LC_ALL: "C" },
          timeout: 30_000,
          maxBuffer: 8 * 1024 * 1024
        });
        return Promise.resolve({
          ok: result.status === 0,
          exitCode: result.status,
          signal: result.signal,
          stdout: result.stdout || "",
          stderr: result.stderr || "",
          stdoutTruncated: false,
          stderrTruncated: false,
          timedOut: Boolean(result.error?.code === "ETIMEDOUT"),
          durationMs: Date.now() - startedAt
        });
      }
    }
  });
  try {
    for (const format of ["zip", "tar", "tar.gz"]) {
      const extension = format;
      const archive = path.join(root, `bundle-${format.replace(/\./g, "-")}.${extension}`);
      const destination = path.join(root, `extracted-${format.replace(/\./g, "-")}`);
      const created = await backend.createRemoteArchive(
        passwordMachine(),
        [
          path.join(source, "alpha.txt"),
          path.join(source, "binary.bin"),
          path.join(source, "empty.txt"),
          path.join(source, "large.txt"),
          path.join(source, "limit.txt"),
          path.join(source, "nested")
        ],
        archive,
        { format }
      );
      assert.equal(created.ok, true, created.error);
      assert.equal(fs.existsSync(archive), true);
      const extracted = await backend.extractRemoteArchive(
        passwordMachine(),
        archive,
        destination,
        { format }
      );
      assert.equal(extracted.ok, true, extracted.error);
      assert.equal(fs.readFileSync(path.join(destination, "alpha.txt"), "utf8"), "alpha\n");
      assert.equal(
        fs.readFileSync(path.join(destination, "nested", "beta.txt"), "utf8"),
        "beta\n"
      );
      const entries = await backend.listArchiveEntries(
        passwordMachine(),
        archive,
        format
      );
      const betaEntry = entries.find((entry) => entry.endsWith("nested/beta.txt"));
      assert.ok(betaEntry, `${format} beta entry should exist`);
      const beta = await backend.readArchiveEntry(
        passwordMachine(),
        archive,
        format,
        betaEntry
      );
      assert.equal(Buffer.from(beta.contentBase64, "base64").toString("utf8"), "beta\n");
      const binaryEntry = entries.find((entry) => entry.endsWith("binary.bin"));
      assert.ok(binaryEntry, `${format} binary entry should exist`);
      const binary = await backend.readArchiveEntry(
        passwordMachine(),
        archive,
        format,
        binaryEntry
      );
      assert.deepEqual(
        Buffer.from(binary.contentBase64, "base64"),
        binaryPayload
      );
      const emptyEntry = entries.find((entry) => entry.endsWith("empty.txt"));
      assert.ok(emptyEntry, `${format} empty entry should exist`);
      const empty = await backend.readArchiveEntry(
        passwordMachine(),
        archive,
        format,
        emptyEntry
      );
      assert.equal(empty.bytes, 0);
      assert.equal(empty.contentBase64, "");
      const limitEntry = entries.find((entry) => entry.endsWith("limit.txt"));
      assert.ok(limitEntry, `${format} limit entry should exist`);
      const limit = await backend.readArchiveEntry(
        passwordMachine(),
        archive,
        format,
        limitEntry
      );
      assert.equal(limit.bytes, 2 * 1024 * 1024);
      assert.equal(
        Buffer.from(limit.contentBase64, "base64").length,
        2 * 1024 * 1024
      );
      const largeEntry = entries.find((entry) => entry.endsWith("large.txt"));
      assert.ok(largeEntry, `${format} large entry should exist`);
      await assert.rejects(
        () => backend.readArchiveEntry(
          passwordMachine(),
          archive,
          format,
          largeEntry
        ),
        /2 MB/
      );
      const directoryEntry = entries.find((entry) => entry.endsWith("/"));
      if (directoryEntry) {
        await assert.rejects(
          () => backend.readArchiveEntry(
            passwordMachine(),
            archive,
            format,
            directoryEntry
          ),
          /目录条目不能直接预览/
        );
      }
    }
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("recursive remote search uses find -P, literal escaping and bounded metadata", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-search-"));
  const calls = [];
  let reply = {
    ok: true,
    exitCode: 0,
    stdout: "",
    stderr: "",
    timedOut: false,
    durationMs: 8
  };
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args, options) {
        calls.push({ command, args, options, remote: String(args.at(-1) || "") });
        return Promise.resolve({ ...reply });
      }
    }
  });
  try {
    reply.stdout = [
      "regular file|12|1700000000|644\t./report*[1]' $(x).txt\t",
      "directory|0|1700000001|755\t./report*[1]' $(x)-dir\t",
      "symbolic link|7|1700000002|777\t./report*[1]' $(x)-link\t./report*[1]' $(x).txt",
      "fifo|0|1700000003|644\t./pipe\t",
      "regular file|1|1700000004|644\t./../escape\t",
      "__OD_SEARCH_LIMITED__"
    ].join("\n") + "\n";
    const result = await backend.searchRemoteFiles(
      passwordMachine(),
      "/srv/app/",
      "report*[1]' $(x)",
      { maxResults: 3, maxDepth: 4, timeoutMs: 99_999 }
    );
    assert.equal(result.ok, true);
    assert.equal(result.root, "/srv/app");
    assert.equal(result.count, 3);
    assert.equal(result.maxResults, 3);
    assert.equal(result.limit, 3);
    assert.equal(result.maxDepth, 4);
    assert.equal(result.limited, true);
    assert.equal(result.truncated, true);
    assert.equal(result.error, "");
    assert.deepEqual(
      Array.from(result.entries, (entry) => [entry.name, entry.type, entry.path]),
      [
        ["report*[1]' $(x).txt", "file", "/srv/app/report*[1]' $(x).txt"],
        ["report*[1]' $(x)-dir", "directory", "/srv/app/report*[1]' $(x)-dir"],
        ["report*[1]' $(x)-link", "symlink", "/srv/app/report*[1]' $(x)-link"]
      ]
    );
    assert.equal(result.entries[0].mode, "0644");
    assert.equal(result.entries[0].permissions, "-rw-r--r--");
    assert.equal(result.entries[0].modified, "2023-11-14T22:13:20.000Z");
    assert.equal(result.entries[1].permissions, "drwxr-xr-x");
    assert.equal(result.entries[2].permissions, "lrwxrwxrwx");
    assert.equal(result.entries[2].linkTarget, "./report*[1]' $(x).txt");

    const remote = calls[0].remote;
    assert.match(remote, /find -P \. -mindepth 1 -maxdepth 4 /);
    assert.match(remote, /\\\( -type f -o -type d -o -type l \\\)/);
    assert.match(remote, /-ipath "\$pattern"/);
    assert.equal(/find -L/.test(remote), false);
    const patternLine = remote.split("\n").find((line) => line.startsWith("pattern="));
    assert.equal(patternLine, "pattern='./*report\\*\\[1\\]'\\'' $(x)*'");
    assert.equal(calls[0].options?.signal, undefined);

    reply.stdout = "regular file|1|1700000000|644\t./first.txt\t\n";
    const capped = await backend.searchRemoteFiles(
      passwordMachine(),
      "/srv/app",
      "txt",
      { maxResults: 1 }
    );
    assert.equal(capped.ok, true);
    assert.equal(capped.entries.length, 1);
    assert.equal(capped.count, 1);

    reply.stdout = "Regular File|5|1700000000|600\t./bsd.txt\t\n";
    const bsd = await backend.searchRemoteFiles(
      passwordMachine(),
      "/srv/app",
      "bsd"
    );
    assert.equal(bsd.ok, true);
    assert.equal(bsd.entries[0].type, "file");
    assert.equal(bsd.entries[0].permissions, "-rw-------");

    const controller = new AbortController();
    reply = {
      ok: false,
      exitCode: null,
      stdout: "",
      stderr: "",
      timedOut: false,
      aborted: true,
      durationMs: 2
    };
    const cancelled = await backend.searchRemoteFiles(
      passwordMachine(),
      "/srv/app",
      "txt",
      { signal: controller.signal }
    );
    assert.equal(cancelled.ok, false);
    assert.equal(cancelled.cancelled, true);
    assert.match(cancelled.error, /取消/);

    reply = {
      ok: false,
      exitCode: null,
      stdout: "",
      stderr: "",
      timedOut: true,
      durationMs: 25
    };
    const timedOut = await backend.searchRemoteFiles(
      passwordMachine(),
      "/srv/app",
      "txt"
    );
    assert.equal(timedOut.ok, false);
    assert.equal(timedOut.timedOut, true);
    assert.match(timedOut.error, /超时/);

    const streamingBackend = createSshBackend({
      knownHostsFile: path.join(root, "known_hosts_stream"),
      runtime: {
        spawn() {
          return fakeChild((child) => {
            child.stdout.write("x".repeat(2 * 1024 * 1024 + 32));
            child.emit("close", 0, null);
          });
        }
      }
    });
    const truncated = await streamingBackend.searchRemoteFiles(
      passwordMachine(),
      "/srv/app",
      "txt"
    );
    assert.equal(truncated.ok, false);
    assert.equal(truncated.truncated, true);
    assert.equal(truncated.limited, true);
    assert.match(truncated.error, /输出安全上限/);

    await assert.rejects(
      () => backend.searchRemoteFiles(passwordMachine(), "relative", "txt"),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.searchRemoteFiles(passwordMachine(), "/srv/\u0001bad", "txt"),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.searchRemoteFiles(passwordMachine(), "/srv", ""),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.searchRemoteFiles(passwordMachine(), "/srv", "line\nbreak"),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.searchRemoteFiles(passwordMachine(), "/srv", "txt", { maxResults: 0 }),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.searchRemoteFiles(passwordMachine(), "/srv", "txt", { maxResults: 201 }),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.searchRemoteFiles(passwordMachine(), "/srv", "txt", { maxDepth: 0 }),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.searchRemoteFiles(passwordMachine(), "/srv", "txt", { maxDepth: 11 }),
      { code: "INVALID_ARGUMENT" }
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("recursive remote search command runs safely on the real local filesystem", {
  skip: !["find", "stat", "readlink"].every(
    (name) => spawnSync("/bin/sh", ["-c", `command -v ${name}`]).status === 0
  )
}, async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-search-real-"));
  const workspace = path.join(root, "workspace");
  fs.mkdirSync(path.join(workspace, "sub", "deep"), { recursive: true });
  fs.writeFileSync(path.join(workspace, "report*.txt"), "hello");
  fs.writeFileSync(path.join(workspace, "sub", "my report.md"), "world");
  fs.writeFileSync(path.join(workspace, "sub", "deep", "deep report.log"), "deep");
  fs.symlinkSync("../report*.txt", path.join(workspace, "sub", "latest"));
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args) {
        const startedAt = Date.now();
        const result = spawnSync("/bin/sh", ["-c", String(args.at(-1) || "")], {
          encoding: "utf8",
          env: { ...process.env, LC_ALL: "C" },
          timeout: 30_000,
          maxBuffer: 8 * 1024 * 1024
        });
        return Promise.resolve({
          ok: result.status === 0,
          exitCode: result.status,
          signal: result.signal,
          stdout: result.stdout || "",
          stderr: result.stderr || "",
          timedOut: false,
          durationMs: Date.now() - startedAt
        });
      }
    }
  });
  try {
    const literal = await backend.searchRemoteFiles(
      passwordMachine(),
      workspace,
      "report*",
      { maxDepth: 3 }
    );
    assert.equal(literal.ok, true, literal.error);
    assert.equal(literal.entries.some((entry) => entry.name === "report*.txt"), true);
    assert.equal(literal.entries.some((entry) => entry.name === "my report.md"), false);
    assert.equal(literal.entries.length, 1);

    const link = await backend.searchRemoteFiles(
      passwordMachine(),
      workspace,
      "latest",
      { maxDepth: 3 }
    );
    assert.equal(link.ok, true, link.error);
    assert.equal(link.entries[0].type, "symlink");
    assert.equal(link.entries[0].name, "latest");

    const shallow = await backend.searchRemoteFiles(
      passwordMachine(),
      workspace,
      "deep report",
      { maxDepth: 2 }
    );
    assert.equal(shallow.ok, true, shallow.error);
    assert.equal(shallow.entries.length, 0);

    const deeper = await backend.searchRemoteFiles(
      passwordMachine(),
      workspace,
      "deep report",
      { maxDepth: 3 }
    );
    assert.equal(deeper.ok, true, deeper.error);
    assert.equal(deeper.entries[0].type, "file");
    assert.equal(deeper.entries[0].name, "deep report.log");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("URL download validates protocol, lets curl enforce limits and never overwrites", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-url-download-"));
  const calls = [];
  let reply = {
    ok: true,
    exitCode: 0,
    stdout: "__OD_DOWNLOAD_BYTES__=4096\n",
    stderr: ""
  };
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args) {
        calls.push(String(args.at(-1) || ""));
        return Promise.resolve({
          ...reply,
          signal: null,
          timedOut: false,
          durationMs: 7
        });
      }
    }
  });
  try {
    const result = await backend.downloadUrlToRemote(
      passwordMachine(),
      "https://example.com/releases/My%20App%20v2.pkg",
      "/srv/downloads",
      "",
      { maxBytes: 1024 * 1024 }
    );
    assert.equal(result.ok, true);
    assert.equal(result.fileName, "My App v2.pkg");
    assert.equal(result.remotePath, "/srv/downloads/My App v2.pkg");
    assert.equal(result.bytes, 4096);
    assert.match(calls[0], /curl -fsSL --proto '=http,https' --proto-redir '=http,https'/);
    assert.match(calls[0], /--max-filesize 1048576/);
    assert.match(calls[0], /target already exists/);

    const named = await backend.downloadUrlToRemote(
      passwordMachine(),
      "http://example.com/file",
      "/",
      "custom.bin"
    );
    assert.equal(named.remotePath, "/custom.bin");

    await assert.rejects(
      () => backend.downloadUrlToRemote(
        passwordMachine(),
        "file:///etc/passwd",
        "/tmp"
      ),
      /http 或 https/
    );
    await assert.rejects(
      () => backend.downloadUrlToRemote(
        passwordMachine(),
        "https://user:secret@example.com/file",
        "/tmp"
      ),
      /用户名或密码/
    );
    await assert.rejects(
      () => backend.downloadUrlToRemote(
        passwordMachine(),
        "https://example.com/file",
        "/tmp",
        "../escape"
      ),
      /文件名无效/
    );

    reply = {
      ok: false,
      exitCode: 17,
      stdout: "",
      stderr: "OrbitDesk: target already exists"
    };
    const conflict = await backend.downloadUrlToRemote(
      passwordMachine(),
      "https://example.com/file",
      "/tmp"
    );
    assert.equal(conflict.ok, false);
    assert.equal(conflict.targetExists, true);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("remote archive download packs, downloads and cleans the temporary archive", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-download-archive-"));
  const calls = [];
  const remoteTmp = "/tmp/orbitdesk-download.AbC123";
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args) {
        const remote = String(args.at(-1) || "");
        calls.push({ command, args, remote });
        if (command.endsWith("sftp") || args.includes("-b")) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            signal: null,
            stdout: "sftp> get ok\n",
            stderr: "",
            timedOut: false,
            durationMs: 4
          });
        }
        if (remote.includes("__OD_ARCHIVE_TMP__")) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            signal: null,
            stdout: `__OD_ARCHIVE_TMP__=${remoteTmp}\n`,
            stderr: "",
            timedOut: false,
            durationMs: 6
          });
        }
        return Promise.resolve({
          ok: true,
          exitCode: 0,
          signal: null,
          stdout: "",
          stderr: "",
          timedOut: false,
          durationMs: 3
        });
      }
    }
  });
  try {
    const target = path.join(root, "bundle.tar.gz");
    const result = await backend.downloadRemoteArchive(
      passwordMachine(),
      ["/srv/reports", "/srv/README.md"],
      target
    );
    assert.equal(result.ok, true);
    assert.equal(result.format, "tar.gz");
    assert.equal(result.localPath, target);
    assert.equal(result.cleanupOk, true);
    const pack = calls.find((call) => call.remote.includes("__OD_ARCHIVE_TMP__"));
    assert.match(pack.remote, /tar -czf "\$tmp" '\.\/reports' '\.\/README\.md'/);
    assert.match(pack.remote, /mktemp \/tmp\/orbitdesk-download\.XXXXXX/);
    assert.equal(
      calls.some((call) => call.remote === `rm -f -- '${remoteTmp}'`),
      true
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("remote file properties parse both GNU and BSD stat forms", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-file-properties-"));
  const replies = [
    [
      "__OD_PROP_STATS__",
      "regular file|4096|0644|1000|1000|1798360000|12345|2",
      "__OD_PROP_LS__",
      "-rw-r--r-- 2 ops staff 4096 Dec 27 10:00 /srv/a.txt",
      "__OD_PROP_LINK__",
      "",
      "__OD_PROP_END__",
      ""
    ].join("\n"),
    [
      "__OD_PROP_STATS__",
      "Symbolic Link|7|0755|0|0|1798360001|88|1",
      "__OD_PROP_LS__",
      "lrwxr-xr-x 1 root wheel 7 Dec 27 10:00 /srv/current -> app",
      "__OD_PROP_LINK__",
      "app",
      "__OD_PROP_END__",
      ""
    ].join("\n")
  ];
  let index = 0;
  let propertyCommand = "";
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args) {
        propertyCommand = String(args.at(-1) || "");
        return Promise.resolve({
          ok: true,
          exitCode: 0,
          signal: null,
          stdout: replies[index++] || "",
          stderr: "",
          timedOut: false,
          durationMs: 2
        });
      }
    }
  });
  try {
    const file = await backend.getRemoteFileProperties(passwordMachine(), "/srv/a.txt");
    assert.match(propertyCommand, /LC_ALL=C stat -c/);
    assert.equal(file.type, "file");
    assert.equal(file.size, 4096);
    assert.equal(file.mode, "0644");
    assert.equal(file.owner, "ops");
    assert.equal(file.group, "staff");
    assert.equal(file.modifiedAt, 1798360000000);
    assert.equal(file.inode, 12345);
    assert.equal(file.nlink, 2);
    const link = await backend.getRemoteFileProperties(passwordMachine(), "/srv/current");
    assert.equal(link.type, "symlink");
    assert.equal(link.permissions, "lrwxr-xr-x");
    assert.equal(link.linkTarget, "app");
    assert.equal(link.owner, "root");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("SFTP batch syntax quotes paths and rejects unsafe options or control characters", () => {
  const backend = createSshBackend({ knownHostsFile: "/tmp/unused-known-hosts" });
  const batch = backend.buildSafeSftpBatch([
    { verb: "ls", path: "/srv/my folder" },
    { verb: "get", remotePath: "/srv/report \"Q1\".txt", localPath: "/tmp/downloads/report.txt" },
    { verb: "put", localPath: "/tmp/upload file.txt", remotePath: "/srv/upload file.txt" },
    { verb: "mkdir", path: "/srv/version 2" }
  ]);
  assert.equal(batch, [
    'ls -la "/srv/my folder"',
    'get "/srv/report \\"Q1\\".txt" "/tmp/downloads/report.txt"',
    'put "/tmp/upload file.txt" "/srv/upload file.txt"',
    'mkdir "/srv/version 2"',
    "quit",
    ""
  ].join("\n"));
  assert.equal(escapeSftpToken('a"b'), '"a\\"b"');
  assert.throws(() => backend.buildSafeSftpBatch([{ verb: "cd", path: "-oProxyCommand=x" }]));
  assert.throws(() => backend.buildSafeSftpBatch([{ verb: "rm", path: "/tmp/a\nb" }]));
  assert.throws(() => backend.buildSafeSftpBatch([{ verb: "shell", path: "/bin/sh" }]));
});

test("SFTP listing parses file types and ignores banner/prompt lines", () => {
  const entries = formatSftpListOutput([
    "Connected to example.com.",
    "drwxr-xr-x    2 root     root         4096 Dec 25 12:00 .",
    "drwxr-xr-x    3 root     root         4096 Dec 25 12:00 ..",
    "drwxr-xr-x    2 ops      staff        4096 Dec 25 12:00 releases",
    "-rw-r--r--    1 ops      staff        1024 Dec 25 12:00 app.tar.gz",
    "sftp> ls -la",
    ""
  ].join("\n"));
  assert.deepEqual(entries.map((entry) => [entry.name, entry.type, entry.size]), [
    ["releases", "directory", 4096],
    ["app.tar.gz", "file", 1024]
  ]);
  assert.equal(entries[0].permissions, "drwxr-xr-x");
  assert.equal(entries[1].permissions, "-rw-r--r--");

  const openSshEntries = formatSftpListOutput([
    "\rConnected to example.com.\r\n",
    "sftp> ls -la \"/home/ops\"\r\n",
    "drwxr-x---    ? ops      ops          4096 Dec 25 22:49 /home/ops/.\r\n",
    "drwxr-xr-x    ? root     root         4096 Mar 29  2026 /home/ops/..\r\n",
    "\u0008\u0008-rw-------    ? ops      ops            59 Dec 25 22:49 /home/ops/note.txt\r\n",
    "sftp> quit\r\n"
  ].join(""));
  assert.deepEqual(
    openSshEntries.map((entry) => [entry.name, entry.type, entry.size]),
    [["note.txt", "file", 59]]
  );
  assert.equal(openSshEntries[0].permissions, "-rw-------");
});

test("SFTP helper passes isolated batch file and cleans temporary resources", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-sftp-test-"));
  let captured = null;
  let capturedDirectory = null;
  try {
    const backend = createSshBackend({
      knownHostsFile: path.join(root, "known_hosts"),
      runtime: {
        commandRunner(command, args, options) {
          captured = { command, args, options };
          const batchFile = args[args.indexOf("-b") + 1];
          capturedDirectory = path.dirname(batchFile);
          captured.batchFile = batchFile;
          captured.batchText = fs.readFileSync(batchFile, "utf8");
          captured.batchMode = fs.statSync(batchFile).mode & 0o777;
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            signal: null,
            stdout: "-rw-r--r--    1 ops staff 42 Dec 25 12:00 demo.txt\n",
            stderr: "",
            timedOut: false,
            durationMs: 8
          });
        }
      }
    });
    const result = await backend.listDirectory(passwordMachine(), "/srv");
    assert.equal(result.ok, true);
    assert.equal(result.path, "/srv");
    assert.equal(result.entries[0].path, "/srv/demo.txt");
    assert.equal(captured.command, "/usr/bin/sftp");
    assert.equal(captured.batchMode, 0o600);
    assert.match(captured.batchText, /ls -la "\/srv"/);
    assert.equal(fs.existsSync(captured.batchFile), false);
    assert.equal(fs.existsSync(capturedDirectory), false);
    const joined = captured.args.join(" ");
    assert.match(joined, /StrictHostKeyChecking=accept-new/);
    assert.match(joined, /UserKnownHostsFile=/);
    assert.match(joined, /ControlMaster=no/);
    assert.equal(captured.args.at(-1), "ops@192.0.2.10");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
    try {
      if (capturedDirectory && fs.existsSync(capturedDirectory)) {
        fs.rmSync(capturedDirectory, { recursive: true, force: true });
      }
    } catch {}
  }
});

test("remote operation primitives quote paths, validate inputs, and isolate privileged stdin", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-remote-ops-"));
  const calls = [];
  let restoreConflict = false;
  let emptyBootMarker = false;
  let createConflict = false;
  const okResult = (stdout = "") => ({
    ok: true,
    exitCode: 0,
    signal: null,
    stdout,
    stderr: "",
    timedOut: false,
    durationMs: 3
  });
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(command, args, options) {
        const remote = String(args.at(-1) || "");
        calls.push({
          command,
          args,
          remote,
          stdinText: options?.stdinText
        });
        if (remote.includes("getent passwd")) {
          return Promise.resolve(okResult("/bin/zsh\n"));
        }
        if (remote.includes("boot_id")) {
          return Promise.resolve(okResult(emptyBootMarker ? "" : "boot-marker-1\n"));
        }
        if (createConflict && remote.includes("set -C; cat >")) {
          return Promise.resolve({
            ...okResult(),
            ok: false,
            exitCode: 17,
            stderr: "OrbitDesk: file already exists"
          });
        }
        if (restoreConflict && remote.includes("target already exists")) {
          return Promise.resolve({
            ...okResult(),
            ok: false,
            exitCode: 17,
            stderr: "OrbitDesk: target already exists"
          });
        }
        return Promise.resolve(okResult());
      }
    }
  });
  try {
    const trickyPath = "/srv/a b/it's report";
    const quoted = shellSingleQuote(trickyPath);
    assert.equal(quoted, "'/srv/a b/it'\\''s report'");

    const recursiveDelete = await backend.deleteRemotePath(
      passwordMachine(),
      trickyPath,
      { recursive: true }
    );
    assert.equal(recursiveDelete.ok, true);
    assert.equal(calls.at(-1).remote, `rm -rf -- ${quoted}`);
    await assert.rejects(
      () => backend.deleteRemotePath(passwordMachine(), "/", { recursive: true }),
      { code: "INVALID_ARGUMENT" }
    );

    const chmod = await backend.chmodRemotePath(passwordMachine(), trickyPath, "640");
    assert.equal(chmod.ok, true);
    assert.equal(chmod.mode, "640");
    assert.equal(calls.at(-1).remote, `chmod 640 -- ${quoted}`);
    await assert.rejects(
      () => backend.chmodRemotePath(passwordMachine(), trickyPath, "888"),
      { code: "INVALID_ARGUMENT" }
    );

    const created = await backend.writeRemoteFile(
      passwordMachine(),
      "/srv/new file.txt",
      "fresh content",
      { createOnly: true }
    );
    assert.equal(created.ok, true);
    assert.match(calls.at(-1).remote, /set -C; cat > '\/srv\/new file\.txt'$/);
    assert.equal(calls.at(-1).stdinText, "fresh content");
    createConflict = true;
    const conflictedCreate = await backend.writeRemoteFile(
      passwordMachine(),
      "/srv/existing.txt",
      "overwrite",
      { createOnly: true }
    );
    assert.equal(conflictedCreate.ok, false);
    assert.match(conflictedCreate.error, /already exists/);
    createConflict = false;

    const trashId = "abcdef1234567890";
    const moved = await backend.moveToTrash(passwordMachine(), trickyPath, trashId);
    assert.equal(moved.ok, true);
    assert.equal(moved.name, "it's report");
    assert.match(
      calls.at(-1).remote,
      /^mkdir -p -m 700 -- "\$HOME"\/'\.orbitdesk-trash'\/'abcdef1234567890' && mv -- /
    );
    assert.ok(calls.at(-1).remote.endsWith(`${quoted} "$HOME"/'.orbitdesk-trash'/'abcdef1234567890'/'it'\\''s report'`));
    await assert.rejects(
      () => backend.moveToTrash(passwordMachine(), trickyPath, "../escape"),
      { code: "INVALID_ARGUMENT" }
    );

    const restored = await backend.restoreFromTrash(passwordMachine(), {
      trashId,
      name: "it's report",
      originalPath: trickyPath
    });
    assert.equal(restored.ok, true);
    assert.equal(restored.originalPath, trickyPath);
    assert.match(calls.at(-1).remote, /^if \[ -e '/);
    assert.ok(calls.at(-1).remote.includes("mkdir -p -- '/srv/a b'"));
    assert.ok(calls.at(-1).remote.endsWith(`mv -- "$HOME"/'.orbitdesk-trash'/'abcdef1234567890'/'it'\\''s report' ${quoted}`));
    await assert.rejects(
      () => backend.restoreFromTrash(passwordMachine(), {
        trashId,
        name: "../escape",
        originalPath: trickyPath
      }),
      { code: "INVALID_ARGUMENT" }
    );
    restoreConflict = true;
    const conflicted = await backend.restoreFromTrash(passwordMachine(), {
      trashId,
      name: "it's report",
      originalPath: trickyPath
    });
    assert.equal(conflicted.ok, false);
    assert.equal(conflicted.targetExists, true);
    restoreConflict = false;

    await backend.purgeTrashEntry(passwordMachine(), {
      trashId,
      name: "it's report"
    });
    assert.match(calls.at(-1).remote, /rm -rf -- "\$HOME"\/'\.orbitdesk-trash'/);
    assert.match(calls.at(-1).remote, /exit "\$rc"$/);
    assert.equal(calls.at(-1).remote.includes("status=0"), false);
    const beforeEmpty = calls.length;
    const empty = await backend.emptyTrash(passwordMachine(), [{
      trashId,
      name: "it's report"
    }, {
      trashId,
      name: "other"
    }]);
    assert.equal(empty.ok, true);
    assert.equal(empty.count, 2);
    assert.equal(calls.length, beforeEmpty + 1);
    assert.match(calls.at(-1).remote, /rm -rf -- .*rm -rf --/);
    assert.match(calls.at(-1).remote, /^rc=0; /);
    assert.match(calls.at(-1).remote, /exit "\$rc"$/);
    assert.equal((await backend.emptyTrash(passwordMachine(), [])).ok, true);

    const beforeBulk = calls.length;
    const bulkEntries = Array.from({ length: 70 }, (_, index) => ({
      id: `trash_${index}`,
      trashId: `bulk_trash_${String(index).padStart(4, "0")}`,
      name: `report-${index}.txt`
    }));
    const bulkEmpty = await backend.emptyTrash(passwordMachine(), bulkEntries);
    assert.equal(bulkEmpty.ok, true);
    assert.equal(bulkEmpty.succeededEntryIds.length, 70);
    assert.equal(calls.length, beforeBulk + 3);
    for (const call of calls.slice(beforeBulk)) {
      assert.ok(Buffer.byteLength(call.remote, "utf8") < 120 * 1024);
    }

    const killed = await backend.killRemoteProcess(passwordMachine(), 4321, "KILL");
    assert.equal(killed.ok, true);
    assert.equal(killed.signal, "KILL");
    assert.equal(calls.at(-1).remote, "kill -KILL 4321");
    await assert.rejects(
      () => backend.killRemoteProcess(passwordMachine(), 1, "TERM"),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.killRemoteProcess(passwordMachine(), 4321, "-9"),
      { code: "INVALID_ARGUMENT" }
    );

    const loginShell = await backend.getLoginShell(passwordMachine());
    assert.equal(loginShell.ok, true);
    assert.equal(loginShell.shell, "/bin/zsh");
    assert.deepEqual(Array.from(loginShell.available), Array.from(LOGIN_SHELLS));

    const sudoLooksLikePassword = "p@ss 'word";
    const validated = await backend.validateSudoPassword(
      passwordMachine(),
      sudoLooksLikePassword
    );
    assert.equal(validated.ok, true);
    assert.equal(calls.at(-1).remote, "sudo -k >/dev/null 2>&1; sudo -S -p '' -v");
    assert.equal(calls.at(-1).stdinText, `${sudoLooksLikePassword}\n`);
    assert.equal(calls.at(-1).remote.includes(sudoLooksLikePassword), false);

    const switched = await backend.switchLoginShell(passwordMachine(), "/bin/zsh", {
      sudoPassword: "sudo-secret"
    });
    assert.equal(switched.ok, true);
    assert.equal(switched.shell, "/bin/zsh");
    assert.equal(calls.at(-1).remote, "sudo -S -p '' chsh -s '/bin/zsh' 'ops'");
    assert.equal(calls.at(-1).stdinText, "sudo-secret\n");

    const rootMachine = passwordMachine({ userName: "root", user: "root" });
    const rootSwitch = await backend.switchLoginShell(rootMachine, "/bin/bash");
    assert.equal(rootSwitch.ok, true);
    assert.equal(calls.at(-1).remote, "chsh -s '/bin/bash' 'root'");
    assert.equal(calls.at(-1).stdinText, undefined);

    const marker = await backend.readBootMarker(passwordMachine());
    assert.equal(marker.ok, true);
    assert.equal(marker.marker, "boot-marker-1");
    emptyBootMarker = true;
    const missingMarker = await backend.readBootMarker(passwordMachine());
    assert.equal(missingMarker.ok, false);
    assert.match(missingMarker.error, /无法读取远程启动标识/);
    emptyBootMarker = false;

    const rebooted = await backend.scheduleReboot(passwordMachine(), "sudo-secret");
    assert.equal(rebooted.ok, true);
    assert.match(calls.at(-1).remote, /^sudo -S -p '' sh -c "nohup sh -c 'sleep 1; reboot 2>\/dev\/null/);
    assert.match(calls.at(-1).remote, /OrbitDesk-reboot-scheduled"$/);
    assert.equal(calls.at(-1).stdinText, "sudo-secret\n");
    const rootReboot = await backend.scheduleReboot(rootMachine);
    assert.equal(rootReboot.ok, true);
    assert.match(calls.at(-1).remote, /^sh -c "nohup sh -c 'sleep 1; reboot 2>\/dev\/null/);
    assert.match(calls.at(-1).remote, />\/dev\/null 2>&1 <\/dev\/null & printf/);
    assert.equal(calls.at(-1).stdinText, undefined);

    assert.throws(() => normalizeTrashId("../bad"), { code: "INVALID_ARGUMENT" });
    assert.throws(() => normalizeLoginShell("/bin/evil"), { code: "INVALID_ARGUMENT" });
    assert.equal(LOGIN_SHELLS.includes("/usr/bin/fish"), false);
    assert.throws(() => normalizeProcessPid(9999999), { code: "INVALID_ARGUMENT" });
    assert.equal(normalizeProcessSignal("term"), "TERM");
    assert.deepEqual(Array.from(PROCESS_SIGNALS), ["TERM", "KILL", "HUP", "INT"]);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("archive listing helper is exported for preview routes", () => {
  assert.equal(typeof listArchiveEntries, "function");
  assert.equal(typeof createSshBackend().listArchiveEntries, "function");
});
