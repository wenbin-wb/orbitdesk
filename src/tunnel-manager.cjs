const crypto = require("node:crypto");
const { EventEmitter } = require("node:events");
const { createSshBackend } = require("./ssh-backend.cjs");
const { createAppError } = require("./shared/errors.cjs");

function managerError(code, message, details = {}) {
  return createAppError(code, message, details);
}

function parsePort(value, label, allowZero = false) {
  if (allowZero &&
      (value === 0 || value === "0" ||
       value === undefined || value === null || value === "")) {
    return 0;
  }
  const port = Number(value);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw managerError(
      "INVALID_ARGUMENT",
      `${label}必须是 1-65535 的整数`
    );
  }
  return port;
}

function requireMachineId(value) {
  const machineId = String(value ?? "").trim();
  if (!machineId) {
    throw managerError("INVALID_ARGUMENT", "缺少节点 ID");
  }
  return machineId;
}

function requireMachine(machine) {
  if (!machine || typeof machine !== "object") {
    throw managerError("INVALID_ARGUMENT", "缺少节点连接配置");
  }
  return machine;
}

function snapshot(entry) {
  if (!entry) return null;
  return {
    id: entry.id,
    machineId: entry.machineId,
    type: entry.type,
    status: entry.status,
    host: entry.host,
    port: entry.port,
    localPort: entry.localPort,
    remoteHost: entry.remoteHost,
    remotePort: entry.remotePort,
    hostKeyFingerprint: entry.hostKeyFingerprint || "",
    hostKeyAlgorithm: entry.hostKeyAlgorithm || "",
    pid: entry.pid,
    error: entry.error,
    createdAt: entry.createdAt,
    startedAt: entry.startedAt || null,
    exitedAt: entry.exitedAt || null
  };
}

function createTunnelManager(options = {}) {
  const backend = options.backend || createSshBackend(options.backendOptions || {});
  const events = new EventEmitter();
  const entries = new Map();
  const reservedPorts = new Map();
  let generation = 0;
  let closed = false;

  function emitState(entry) {
    const value = snapshot(entry);
    try {
      events.emit("state", value);
    } catch {}
    if (typeof options.onStateChange === "function") {
      try {
        options.onStateChange(value);
      } catch {}
    }
  }

  function releaseEntryPorts(entry) {
    if (!entry?.reservedPorts) return;
    for (const port of entry.reservedPorts) {
      if (reservedPorts.get(port) === entry.id) {
        reservedPorts.delete(port);
      }
    }
    entry.reservedPorts.clear();
  }

  function releasePort(entry, port) {
    if (!port || !entry?.reservedPorts?.has(port)) return;
    entry.reservedPorts.delete(port);
    if (reservedPorts.get(port) === entry.id) {
      reservedPorts.delete(port);
    }
  }

  function reservePort(entry, port) {
    if (!port) return;
    const owner = reservedPorts.get(port);
    if (owner && owner !== entry.id) {
      throw managerError(
        "TUNNEL_PORT_IN_USE",
        `本地端口 ${port} 已被其他隧道占用`,
        { port, owner }
      );
    }
    reservedPorts.set(port, entry.id);
    entry.reservedPorts.add(port);
    if (!entry.localPort) entry.localPort = port;
    if (!entry.port) entry.port = port;
  }

  function prepareEntry(id, machineId, type, fields = {}) {
    if (closed) {
      throw managerError("TUNNEL_MANAGER_CLOSED", "隧道管理器已关闭");
    }
    const existing = entries.get(id);
    if (existing && ["starting", "running"].includes(existing.status)) {
      throw managerError(
        "TUNNEL_EXISTS",
        `隧道 ${id} 已存在`,
        { id }
      );
    }
    if (existing) {
      releaseEntryPorts(existing);
      entries.delete(id);
    }
    const entry = {
      id,
      machineId,
      type,
      status: "starting",
      host: fields.host || "127.0.0.1",
      port: fields.port || 0,
      localPort: fields.localPort || 0,
      remoteHost: fields.remoteHost || "",
      remotePort: fields.remotePort || 0,
      hostKeyFingerprint: "",
      hostKeyAlgorithm: "",
      pid: null,
      error: "",
      createdAt: Date.now(),
      startedAt: null,
      exitedAt: null,
      handle: null,
      abortController: null,
      startPromise: null,
      closing: false,
      generation,
      reservedPorts: new Set()
    };
    entries.set(id, entry);
    return entry;
  }

  function monitorExit(entry, handle) {
    if (typeof handle?.waitForExit !== "function") return;
    Promise.resolve(handle.waitForExit()).then((info = {}) => {
      if (entry.closing || entries.get(entry.id) !== entry) return;
      entry.status = "error";
      entry.exitedAt = Date.now();
      entry.error = typeof handle.getStderr === "function"
        ? handle.getStderr()
        : "";
      if (!entry.error) {
        entry.error = `SSH 转发进程已退出（退出码 ${info.exitCode ?? "未知"}）`;
      }
      releaseEntryPorts(entry);
      emitState(entry);
      try {
        events.emit("exit", snapshot(entry));
      } catch {}
    }).catch((error) => {
      if (entry.closing || entries.get(entry.id) !== entry) return;
      entry.status = "error";
      entry.error = error?.message || String(error);
      entry.exitedAt = Date.now();
      releaseEntryPorts(entry);
      emitState(entry);
      try {
        events.emit("exit", snapshot(entry));
      } catch {}
    });
  }

  function combineSignal(controller, callerSignal) {
    if (!callerSignal) return controller.signal;
    if (typeof AbortSignal !== "undefined" &&
        typeof AbortSignal.any === "function") {
      return AbortSignal.any([controller.signal, callerSignal]);
    }
    const combined = new AbortController();
    const abort = () => combined.abort();
    if (controller.signal.aborted || callerSignal.aborted) {
      combined.abort();
    } else {
      controller.signal.addEventListener("abort", abort, { once: true });
      callerSignal.addEventListener("abort", abort, { once: true });
    }
    return combined.signal;
  }

  async function openSocks(machineIdInput, machineInput, openOptions = {}) {
    const machineId = requireMachineId(machineIdInput);
    const machine = requireMachine(machineInput);
    const id = String(openOptions.id || `socks:${machineId}`);
    const preferredPort = parsePort(
      openOptions.preferredPort ??
        openOptions.localPort ??
        openOptions.port,
      "本地 SOCKS 端口",
      true
    );
    const entry = prepareEntry(id, machineId, "socks", {
      host: "127.0.0.1",
      port: preferredPort,
      localPort: preferredPort
    });
    const controller = new AbortController();
    entry.abortController = controller;
    try {
      reservePort(entry, preferredPort);
    } catch (error) {
      releaseEntryPorts(entry);
      entries.delete(id);
      throw error;
    }
    const startPromise = (async () => {
      let handle = null;
      try {
        handle = await Promise.resolve().then(() =>
          backend.startSocksProxy(machine, {
            ...openOptions,
            id,
            preferredPort,
            signal: combineSignal(controller, openOptions.signal)
          })
        );
        if (entry.closing || entry.generation !== generation) {
          await handle.close?.();
          throw managerError("TUNNEL_CANCELLED", "隧道启动已取消");
        }
        if (!handle?.ok || !handle.port) {
          throw managerError("TUNNEL_START_FAILED", "SSH SOCKS 代理未返回有效端口");
        }
        if (handle.port !== preferredPort) {
          releasePort(entry, preferredPort);
          reservePort(entry, handle.port);
        }
        entry.handle = handle;
        entry.host = handle.host || "127.0.0.1";
        entry.port = handle.port;
        entry.localPort = handle.port;
        entry.pid = handle.pid ?? null;
        entry.hostKeyFingerprint = handle.hostKeyFingerprint || "";
        entry.hostKeyAlgorithm = handle.hostKeyAlgorithm || "";
        entry.status = "running";
        entry.startedAt = Date.now();
        entry.error = "";
        monitorExit(entry, handle);
        emitState(entry);
        return snapshot(entry);
      } catch (error) {
        if (handle && !entry.handle) {
          try {
            await handle.close?.();
          } catch {}
        }
        releaseEntryPorts(entry);
        if (entry.closing) {
          if (entries.get(id) === entry) entries.delete(id);
        } else {
          entry.status = "error";
          entry.error = error?.message || String(error);
          entry.exitedAt = Date.now();
          emitState(entry);
        }
        throw error;
      } finally {
        entry.startPromise = null;
      }
    })();
    entry.startPromise = startPromise;
    return startPromise;
  }

  async function openForward(
    machineIdInput,
    definition,
    machineInput,
    openOptions = {}
  ) {
    const machineId = requireMachineId(
      machineIdInput ?? definition?.machineId ?? definition?.nodeId
    );
    const machine = requireMachine(machineInput);
    if (!definition || typeof definition !== "object") {
      throw managerError("INVALID_ARGUMENT", "缺少端口映射配置");
    }
    const id = String(
      openOptions.id ||
      definition.id ||
      `forward:${crypto.randomUUID()}`
    );
    const localPort = parsePort(
      openOptions.localPort ?? definition.localPort,
      "本地监听端口",
      true
    );
    const remoteHost = String(
      openOptions.remoteHost ?? definition.remoteHost ?? ""
    ).trim();
    if (!remoteHost) {
      throw managerError("INVALID_ARGUMENT", "缺少远程目标主机");
    }
    const remotePort = parsePort(
      openOptions.remotePort ?? definition.remotePort,
      "远程目标端口"
    );
    const entry = prepareEntry(id, machineId, "local", {
      host: String(openOptions.localHost ?? definition.localHost ?? "127.0.0.1"),
      port: localPort,
      localPort,
      remoteHost,
      remotePort
    });
    const controller = new AbortController();
    entry.abortController = controller;
    try {
      reservePort(entry, localPort);
    } catch (error) {
      releaseEntryPorts(entry);
      entries.delete(id);
      throw error;
    }
    const startPromise = (async () => {
      let handle = null;
      try {
        handle = await Promise.resolve().then(() =>
          backend.startLocalForward(machine, {
            ...openOptions,
            id,
            localHost: openOptions.localHost ?? definition.localHost,
            localPort,
            remoteHost,
            remotePort,
            signal: combineSignal(controller, openOptions.signal)
          })
        );
        if (entry.closing || entry.generation !== generation) {
          await handle.close?.();
          throw managerError("TUNNEL_CANCELLED", "隧道启动已取消");
        }
        if (!handle?.ok || !handle.localPort) {
          throw managerError("TUNNEL_START_FAILED", "SSH 端口映射未返回有效本地端口");
        }
        if (handle.localPort !== localPort) {
          releasePort(entry, localPort);
          reservePort(entry, handle.localPort);
        }
        entry.handle = handle;
        entry.host = handle.host || entry.host;
        entry.port = handle.localPort;
        entry.localPort = handle.localPort;
        entry.remoteHost = handle.remoteHost || remoteHost;
        entry.remotePort = handle.remotePort || remotePort;
        entry.pid = handle.pid ?? null;
        entry.hostKeyFingerprint = handle.hostKeyFingerprint || "";
        entry.hostKeyAlgorithm = handle.hostKeyAlgorithm || "";
        entry.status = "running";
        entry.startedAt = Date.now();
        entry.error = "";
        monitorExit(entry, handle);
        emitState(entry);
        return snapshot(entry);
      } catch (error) {
        if (handle && !entry.handle) {
          try {
            await handle.close?.();
          } catch {}
        }
        releaseEntryPorts(entry);
        if (entry.closing) {
          if (entries.get(id) === entry) entries.delete(id);
        } else {
          entry.status = "error";
          entry.error = error?.message || String(error);
          entry.exitedAt = Date.now();
          emitState(entry);
        }
        throw error;
      } finally {
        entry.startPromise = null;
      }
    })();
    entry.startPromise = startPromise;
    return startPromise;
  }

  async function close(idInput) {
    const id = String(idInput ?? "");
    const entry = entries.get(id);
    if (!entry) return false;
    entry.closing = true;
    entry.abortController?.abort();
    if (entry.startPromise) {
      try {
        await entry.startPromise;
      } catch {}
    }
    if (entry.handle) {
      try {
        await entry.handle.close?.();
      } catch {}
    }
    releaseEntryPorts(entry);
    if (entries.get(id) === entry) entries.delete(id);
    entry.status = "closed";
    entry.error = "";
    entry.exitedAt = Date.now();
    emitState(entry);
    return true;
  }

  async function closeForMachine(machineIdInput) {
    const machineId = String(machineIdInput ?? "");
    const ids = [...entries.values()]
      .filter((entry) => entry.machineId === machineId)
      .map((entry) => entry.id);
    const results = await Promise.all(ids.map((id) => close(id)));
    return results.filter(Boolean).length;
  }

  async function closeAll() {
    closed = true;
    generation += 1;
    const closingEntries = [...entries.values()];
    const pending = closingEntries.map(async (entry) => {
      entry.closing = true;
      entry.abortController?.abort();
      if (entry.startPromise) {
        try {
          await entry.startPromise;
        } catch {}
      }
      if (entry.handle) {
        try {
          await entry.handle.close?.();
        } catch {}
      }
      releaseEntryPorts(entry);
      if (entries.get(entry.id) === entry) entries.delete(entry.id);
      entry.status = "closed";
      entry.error = "";
      entry.exitedAt = Date.now();
      emitState(entry);
    });
    await Promise.allSettled(pending);
    for (const entry of closingEntries) {
      releaseEntryPorts(entry);
      if (entries.get(entry.id) === entry) entries.delete(entry.id);
    }
  }

  return {
    openSocks,
    openForward,
    close,
    closeForMachine,
    closeAll,
    get(id) {
      return snapshot(entries.get(String(id ?? "")));
    },
    list(machineIdInput) {
      const machineId = machineIdInput === undefined
        ? null
        : String(machineIdInput ?? "");
      return [...entries.values()]
        .filter((entry) => machineId === null || entry.machineId === machineId)
        .sort((left, right) => left.createdAt - right.createdAt)
        .map(snapshot);
    },
    on(eventName, listener) {
      events.on(eventName, listener);
      return this;
    },
    once(eventName, listener) {
      events.once(eventName, listener);
      return this;
    },
    off(eventName, listener) {
      events.off(eventName, listener);
      return this;
    },
    removeListener(eventName, listener) {
      events.removeListener(eventName, listener);
      return this;
    },
    get size() {
      return entries.size;
    }
  };
}

module.exports = {
  createTunnelManager
};
