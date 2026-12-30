const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { buildSshArguments, normalizeMachine } = require("./ssh-backend.cjs");
const { verifyTrustedHost } = require("./host-trust.cjs");
const { resolveRuntimeTools } = require("./platform.cjs");
const { shellSingleQuote } = require("./shared/shell.cjs");
const shellQuote = shellSingleQuote;
const {
  createTempWorkspace,
  writePrivateFile: privateFile,
  createAskpassHelper: createSharedAskpassHelper,
  writeIdentityFile: writeSharedIdentityFile
} = require("./shared/ssh-askpass.cjs");

const DEFAULT_READY_DELAY_MS = 350;
const DEFAULT_MAX_UNACKED_BYTES = 256 * 1024;
const DEFAULT_RESUME_UNACKED_BYTES = 64 * 1024;
const DEFAULT_ACK_FALLBACK_MS = 2000;

function boundedInteger(value, fallback, min, max) {
  const number = Number(value);
  return Number.isInteger(number) && number >= min && number <= max
    ? number
    : fallback;
}

function createAskpassHelper(directory, password) {
  return createSharedAskpassHelper(directory, password, {
    secretName: "terminal-askpass.secret",
    markerName: "terminal-askpass.marker",
    helperName: "terminal-askpass-helper",
    windowsHelperName: "terminal-askpass-helper.cjs"
  });
}

function writeIdentityFile(directory, identity) {
  return writeSharedIdentityFile(directory, identity, {
    name: "terminal-identity",
    allowEmpty: true
  });
}

function createTerminalHost(options = {}) {
  const uid = typeof process.getuid === "function" ? process.getuid() : "user";
  const knownHostsFile = options.knownHostsFile ||
    path.join(os.tmpdir(), `orbitdesk-${uid}-known-hosts`);
  const runtimeTools = resolveRuntimeTools();
  const explicitPython = String(options.pythonCommand || "").trim();
  const pythonCommand = explicitPython || runtimeTools.python;
  const pythonArgs = Array.isArray(options.pythonArgs)
    ? options.pythonArgs
    : runtimeTools.pythonArgs;
  const sshCommand = options.sshCommand || runtimeTools.ssh;
  const pythonUnavailable =
    !pythonCommand ||
    !path.isAbsolute(pythonCommand) ||
    !fs.existsSync(pythonCommand);
  if (process.platform !== "win32" && options.directSsh !== true) {
    if (explicitPython && !path.isAbsolute(explicitPython)) {
      throw new Error("非 Windows 平台的 Python 运行时必须使用绝对路径");
    }
    if (pythonUnavailable) {
      throw new Error("未找到可用的 Python 3 运行时");
    }
  }
  const directSsh = options.directSsh === true || process.platform === "win32";
  const helperSource = fs.readFileSync(
    path.join(__dirname, "pty-host.py"),
    "utf8"
  );
  const readyDelayMs = boundedInteger(
    options.readyDelayMs,
    DEFAULT_READY_DELAY_MS,
    1,
    5000
  );
  const maxUnackedBytes = boundedInteger(
    options.maxUnackedBytes,
    DEFAULT_MAX_UNACKED_BYTES,
    1,
    32 * 1024 * 1024
  );
  const resumeUnackedBytes = Math.min(
    maxUnackedBytes,
    boundedInteger(
      options.resumeUnackedBytes,
      DEFAULT_RESUME_UNACKED_BYTES,
      0,
      32 * 1024 * 1024
    )
  );
  const ackFallbackMs = boundedInteger(
    options.ackFallbackMs,
    DEFAULT_ACK_FALLBACK_MS,
    50,
    120_000
  );
  const hostTrustOptions = options.hostTrustOptions || {};
  const sessions = new Map();
  const pendingOpens = new Set();
  let pendingOpenGeneration = 0;
  const terminalListeners = new Set();

  function broadcast(message) {
    for (const callback of terminalListeners) {
      try {
        callback(message);
      } catch {}
    }
    const session = sessions.get(message.sessionId);
    if (session) {
      for (const listener of session.listeners) {
        try {
          listener(message);
        } catch {}
      }
    }
  }

  function ensureKnownHosts() {
    const directory = path.dirname(knownHostsFile);
    fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
    if (!fs.existsSync(knownHostsFile)) {
      privateFile(knownHostsFile, "", 0o600);
    } else {
      fs.chmodSync(knownHostsFile, 0o600);
    }
  }

  function nextSessionId(requestedSessionId = "") {
    const candidate = String(requestedSessionId || "").trim();
    if (/^term_[A-Za-z0-9_-]{1,100}$/.test(candidate) && !sessions.has(candidate)) {
      return candidate;
    }
    let generated;
    do {
      generated = `term_${crypto.randomUUID()}`;
    } while (sessions.has(generated));
    return generated;
  }

  function visibleOutput(text) {
    return String(text || "")
      .replace(/\x1b\[[0-9;?]*[A-Za-z]/g, "")
      .replace(/\bWarning:\s+Permanently[^\r\n]*(?:\r?\n|$)/gi, "")
      .trim();
  }

  function clearFlowTimers(session) {
    if (session.ackFallbackTimer) {
      clearTimeout(session.ackFallbackTimer);
      session.ackFallbackTimer = null;
    }
  }

  function clearReadyTimer(session) {
    if (session.readyTimer) {
      clearTimeout(session.readyTimer);
      session.readyTimer = null;
    }
  }

  function resumeFlow(session) {
    clearFlowTimers(session);
    if (!session.paused) return;
    session.paused = false;
    try {
      session.child.stdout?.resume?.();
      session.child.stderr?.resume?.();
    } catch {}
  }

  function pauseFlow(session) {
    if (session.paused || session.flowDisabled || session.closed) return;
    session.paused = true;
    try {
      session.child.stdout?.pause?.();
      session.child.stderr?.pause?.();
    } catch {}
    clearFlowTimers(session);
    session.ackFallbackTimer = setTimeout(() => {
      session.ackFallbackTimer = null;
      if (!session.paused || session.closed) return;
      session.flowDisabled = true;
      resumeFlow(session);
    }, ackFallbackMs);
    session.ackFallbackTimer.unref?.();
  }

  function appendUnacked(session, bytes) {
    session.unackedBytes += bytes;
    if (session.unackedBytes > maxUnackedBytes) pauseFlow(session);
  }

  async function open(machine, dimensions = {}, requestedSessionId = "", terminalOptions = {}) {
    const machineId = String(machine?.id || "");
    const pending = {
      machineId,
      generation: pendingOpenGeneration,
      cancelled: false
    };
    pendingOpens.add(pending);
    const cancelledResult = () => ({
      ok: false,
      code: "TERMINAL_CANCELLED",
      error: "终端打开已取消"
    });
    const stillPending = () =>
      !pending.cancelled && pending.generation === pendingOpenGeneration;
    let normalized;
    try {
      normalized = normalizeMachine(machine);
    } catch (error) {
      pendingOpens.delete(pending);
      throw error;
    }
    let trust;
    try {
      trust = await verifyTrustedHost(
        {
          ip: normalized.host,
          port: normalized.port,
          hostKeyFingerprint: normalized.hostKeyFingerprint,
          hostKeyVerifiedAt: normalized.hostKeyVerifiedAt,
          hostKeyAlgorithm: normalized.hostKeyAlgorithm,
          proxyJump: normalized.proxyJump
        },
        {
          ...hostTrustOptions,
          expectedFingerprint: normalized.hostKeyFingerprint,
          hostKeyVerifiedAt: normalized.hostKeyVerifiedAt,
          algorithm: normalized.hostKeyAlgorithm,
          proxyJump: normalized.proxyJump,
          knownHostsFile
        }
      );
    } catch (error) {
      const wasPending = stillPending();
      pendingOpens.delete(pending);
      if (!wasPending) return cancelledResult();
      return {
        ok: false,
        code: error?.code || "HOST_KEY_PROBE_FAILED",
        error: error?.message || "主机密钥校验失败"
      };
    }
    if (!stillPending()) {
      pendingOpens.delete(pending);
      return cancelledResult();
    }
    if (!trust.ok) {
      pendingOpens.delete(pending);
      return {
        ok: false,
        code: trust.code || "HOST_KEY_PROBE_FAILED",
        error: trust.error || "主机密钥校验失败",
        expectedFingerprint: trust.expectedFingerprint || "",
        actualFingerprint: trust.actualFingerprint || ""
      };
    }
    if (!stillPending()) {
      pendingOpens.delete(pending);
      return cancelledResult();
    }
    pendingOpens.delete(pending);
    const sessionId = nextSessionId(requestedSessionId);
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-terminal-"));
    fs.chmodSync(directory, 0o700);
    ensureKnownHosts();

    let askpass = null;
    let identityFile = "";
    const cols = Math.min(240, Math.max(40, Number(dimensions.cols) || 100));
    const rows = Math.min(100, Math.max(10, Number(dimensions.rows) || 30));
    let child;
    try {
      if (normalized.authentication === "password") {
        askpass = createAskpassHelper(directory, normalized.identity);
      } else if (normalized.identity) {
        identityFile = writeIdentityFile(directory, normalized.identity);
      } else if (normalized.keyPath) {
        identityFile = normalized.keyPath;
      }
      if (normalized.authentication === "key" && normalized.passphrase) {
        askpass = createAskpassHelper(directory, normalized.passphrase);
      }

      const { args } = buildSshArguments(
        {
          ...machine,
          ip: normalized.host,
          userName: normalized.user,
          port: normalized.port,
          authType: normalized.authentication,
          authValue: normalized.identity,
          keyPass: normalized.passphrase,
          proxyJump: normalized.proxyJump,
          hostKeyFingerprint: normalized.hostKeyFingerprint,
          hostKeyAlgorithm: normalized.hostKeyAlgorithm
        },
        knownHostsFile,
        {
          identityFile,
          usePassphrase: Boolean(normalized.passphrase)
        }
      );

      const filteredArgs = args.filter((argument) => argument !== "-T");
      const requestTtyIndex = filteredArgs.indexOf("RequestTTY=no");
      if (requestTtyIndex >= 0) {
        filteredArgs[requestTtyIndex] = "RequestTTY=force";
      }
      const batchModeIndex = filteredArgs.indexOf("BatchMode=yes");
      if (batchModeIndex >= 0) {
        filteredArgs[batchModeIndex] = "BatchMode=no";
      }
      const remoteCommand = String(terminalOptions?.remoteCommand || "").trim();
      if (remoteCommand &&
          (remoteCommand.length > 1024 ||
           /[\u0000-\u001f\u007f]/.test(remoteCommand))) {
        throw new Error("终端远程命令格式无效");
      }
      const sshArgs = remoteCommand
        ? [...filteredArgs, remoteCommand]
        : filteredArgs;

      const env = {
        ...process.env,
        LC_ALL: "C.UTF-8"
      };
      if (askpass) {
        env.SSH_ASKPASS = askpass.helperFile;
        env.SSH_ASKPASS_REQUIRE = "force";
        env.DISPLAY = env.DISPLAY || "orbitdesk:0";
        if (askpass.env) Object.assign(env, askpass.env);
      } else {
        delete env.SSH_ASKPASS;
        delete env.SSH_ASKPASS_REQUIRE;
      }

      if (directSsh) {
        child = spawn(sshCommand, sshArgs, {
          env,
          cwd: os.homedir(),
          stdio: ["pipe", "pipe", "pipe"],
          detached: process.platform !== "win32",
          windowsHide: true
        });
      } else {
        const helperFile = privateFile(
          path.join(directory, "pty-host.py"),
          helperSource,
          0o700
        );
        child = spawn(pythonCommand, [
          ...pythonArgs,
          "-u",
          helperFile,
          String(cols),
          String(rows),
          sshCommand,
          ...sshArgs
        ], {
          env: {
            ...env,
            COLUMNS: String(cols),
            LINES: String(rows),
            TERM: "xterm-256color"
          },
          cwd: os.homedir(),
          stdio: ["pipe", "pipe", "pipe"],
          detached: process.platform !== "win32",
          windowsHide: true
        });
      }
      child.stdin?.on("error", () => {});
      child.stdout?.on("error", () => {});
      child.stderr?.on("error", () => {});
    } catch (error) {
      try {
        fs.rmSync(directory, { recursive: true, force: true });
      } catch {}
      throw error;
    }

    const session = {
      id: sessionId,
      machineId,
      child,
      directory,
      cols,
      rows,
      listeners: new Set(),
      closed: false,
      ready: false,
      readyTimer: null,
      readyProbe: "",
      unackedBytes: 0,
      paused: false,
      flowDisabled: false,
      ackFallbackTimer: null,
      directSsh
    };
    sessions.set(sessionId, session);

    function emit(message) {
      broadcast(message);
    }

    function scheduleReady(chunk) {
      if (session.ready || session.closed) return;
      session.readyProbe = `${session.readyProbe}${chunk}`.slice(-8192);
      if (session.readyTimer) return;
      if (!visibleOutput(session.readyProbe)) return;
      session.readyTimer = setTimeout(() => {
        session.readyTimer = null;
        if (session.ready || session.closed || child.exitCode !== null) return;
        if (!visibleOutput(session.readyProbe)) return;
        session.ready = true;
        emit({ type: "ready", sessionId });
      }, readyDelayMs);
      session.readyTimer.unref?.();
    }

    function handleOutput(chunk) {
      if (session.closed) return;
      const data = chunk.toString("utf8");
      const bytes = Buffer.byteLength(data, "utf8");
      scheduleReady(data);
      appendUnacked(session, bytes);
      emit({
        type: "data",
        sessionId,
        data
      });
    }

    child.stdout.on("data", handleOutput);
    child.stderr.on("data", handleOutput);
    if (directSsh) {
      session.readyTimer = setTimeout(() => {
        session.readyTimer = null;
        if (session.ready || session.closed) return;
        session.ready = true;
        emit({ type: "ready", sessionId });
      }, readyDelayMs);
      session.readyTimer.unref?.();
    }
    child.on("error", (error) => {
      clearReadyTimer(session);
      clearFlowTimers(session);
      emit({
        type: "error",
        sessionId,
        message: error.message
      });
    });
    child.on("close", (exitCode, signal) => {
      session.closed = true;
      clearReadyTimer(session);
      clearFlowTimers(session);
      if (sessions.get(sessionId) === session) {
        sessions.delete(sessionId);
      }
      emit({
        type: "exit",
        sessionId,
        exitCode: exitCode ?? (signal ? 1 : 0)
      });
      try {
        fs.rmSync(directory, { recursive: true, force: true });
      } catch {}
    });

    return {
      ok: true,
      sessionId,
      cols,
      rows,
      hostKeyFingerprint: trust.fingerprint ||
        normalized.hostKeyFingerprint ||
        "",
      hostKeyAlgorithm: trust.algorithm ||
        normalized.hostKeyAlgorithm ||
        ""
    };
  }

  function input(sessionId, data) {
    const session = sessions.get(sessionId);
    if (!session || session.closed || !session.child.stdin.writable ||
        session.child.stdin.destroyed) return false;
    const text = String(data ?? "");
    if (!text || Buffer.byteLength(text, "utf8") > 1024 * 1024) return false;
    const payload = Buffer.from(text, "utf8");
    if (session.directSsh) {
      session.child.stdin.write(payload);
      return true;
    }
    const header = Buffer.alloc(5);
    header.write("I", 0, 1, "utf8");
    header.writeUInt32BE(payload.length, 1);
    session.child.stdin.write(Buffer.concat([header, payload]));
    return true;
  }

  function resize(sessionId, cols, rows) {
    const session = sessions.get(sessionId);
    if (!session || session.closed) return false;
    session.cols = Math.min(240, Math.max(40, Number(cols) || session.cols));
    session.rows = Math.min(100, Math.max(10, Number(rows) || session.rows));
    if (session.directSsh) return false;
    const payload = Buffer.alloc(4);
    payload.writeUInt16BE(session.cols, 0);
    payload.writeUInt16BE(session.rows, 2);
    const header = Buffer.alloc(5);
    header.write("R", 0, 1, "utf8");
    header.writeUInt32BE(payload.length, 1);
    if (session.child.stdin.writable) {
      session.child.stdin.write(Buffer.concat([header, payload]));
    }
    return true;
  }

  function close(sessionId) {
    const session = sessions.get(sessionId);
    if (!session) return false;
    session.closed = true;
    sessions.delete(sessionId);
    clearReadyTimer(session);
    clearFlowTimers(session);
    try {
      if (session.child.pid && process.platform !== "win32") {
        process.kill(-session.child.pid, "SIGTERM");
      } else {
        session.child.kill("SIGTERM");
      }
    } catch {
      try {
        session.child.kill("SIGTERM");
      } catch {}
    }
    setTimeout(() => {
      try {
        if (!session.closed || session.child.exitCode === null) {
          if (session.child.pid && process.platform !== "win32") {
            process.kill(-session.child.pid, "SIGKILL");
          } else {
            session.child.kill("SIGKILL");
          }
        }
      } catch {}
      try {
        fs.rmSync(session.directory, { recursive: true, force: true });
      } catch {}
    }, 500).unref();
    return true;
  }

  function ack(sessionId, bytesInput) {
    const session = sessions.get(sessionId);
    if (!session || session.closed) return false;
    const bytes = Number(bytesInput);
    if (!Number.isFinite(bytes) || bytes <= 0) return false;
    session.unackedBytes = Math.max(0, session.unackedBytes - Math.floor(bytes));
    clearFlowTimers(session);
    if (session.paused && session.unackedBytes <= resumeUnackedBytes) {
      resumeFlow(session);
    }
    return true;
  }

  function closeByMachine(machineIdInput) {
    const machineId = String(machineIdInput ?? "");
    if (!machineId) return 0;
    for (const pending of pendingOpens) {
      if (pending.machineId === machineId) pending.cancelled = true;
    }
    const ids = [...sessions.values()]
      .filter((session) => session.machineId === machineId)
      .map((session) => session.id);
    let closed = 0;
    for (const id of ids) {
      if (close(id)) closed += 1;
    }
    return closed;
  }

  function closeAll() {
    pendingOpenGeneration += 1;
    for (const pending of pendingOpens) pending.cancelled = true;
    pendingOpens.clear();
    for (const sessionId of [...sessions.keys()]) close(sessionId);
  }

  function onMessage(callback) {
    if (typeof callback !== "function") return () => {};
    terminalListeners.add(callback);
    return () => terminalListeners.delete(callback);
  }

  function subscribe(sessionId, callback) {
    const session = sessions.get(sessionId);
    if (!session || typeof callback !== "function") return () => {};
    session.listeners.add(callback);
    return () => session.listeners.delete(callback);
  }

  return {
    open,
    input,
    resize,
    ack,
    close,
    closeByMachine,
    closeAll,
    subscribe,
    onMessage,
    broadcast,
    sessions
  };
}

module.exports = {
  createTerminalHost,
  createAskpassHelper,
  shellQuote
};
