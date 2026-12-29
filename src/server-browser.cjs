const crypto = require("node:crypto");
const path = require("node:path");
const { pathToFileURL } = require("node:url");

const DEFAULT_BROWSER_WIDTH = 1320;
const DEFAULT_BROWSER_HEIGHT = 860;
const MAX_BROWSER_WINDOWS = 4;
const HOST_INPUT_PATTERN = /^(?:localhost|\[[0-9a-f:]+\]|(?:\d{1,3}\.){3}\d{1,3}|[a-z0-9_-]+(?:\.[a-z0-9_-]+)*)(?::\d{1,5})?(?:[/?#].*)?$/i;
const HOST_PORT_PREFIX_PATTERN = /^[a-z0-9_.-]+:\d{1,5}(?:[/?#]|$)/i;

function browserAbortError(message = "服务器浏览器打开已取消") {
  const error = new Error(message);
  error.code = "BROWSER_ABORTED";
  return error;
}

function normalizeBrowserUrl(value) {
  const raw = String(value ?? "").trim();
  if (!raw) return "";
  if (/^about:blank$/i.test(raw)) return "";
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(raw)) {
    let parsed;
    try {
      parsed = new URL(raw);
    } catch {
      throw new Error("浏览器地址格式无效");
    }
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      throw new Error("服务器浏览器只允许访问 HTTP 或 HTTPS 地址");
    }
    if (raw.length > 8192) throw new Error("浏览器地址过长");
    return parsed.toString();
  }
  if (/^(?:javascript|data|file|blob|about|chrome|devtools|ftp|mailto|tel):/i.test(raw) ||
      (/^[a-z][a-z0-9+.-]*:/i.test(raw) && !HOST_PORT_PREFIX_PATTERN.test(raw))) {
    throw new Error("服务器浏览器只允许访问 HTTP 或 HTTPS 地址");
  }
  if (HOST_INPUT_PATTERN.test(raw)) {
    try {
      const parsed = new URL(`http://${raw}`);
      if (parsed.protocol !== "http:") throw new Error("invalid protocol");
      return parsed.toString();
    } catch {
      throw new Error("浏览器地址格式无效");
    }
  }
  if (raw.length > 2048) throw new Error("搜索关键词过长");
  return `https://www.baidu.com/s?wd=${encodeURIComponent(raw)}`;
}

function partitionFor(machineId) {
  const digest = crypto
    .createHash("sha256")
    .update(String(machineId || "unknown"))
    .digest("hex")
    .slice(0, 16);
  return `persist:orbit-browser-${digest}`;
}

function createServerBrowserManager(options = {}) {
  const BrowserWindow = options.BrowserWindow;
  const session = options.session;
  const tunnelManager = options.tunnelManager;
  const rendererRoot = options.rendererRoot;
  const preloadPath = options.preloadPath;
  const getMachine = options.getMachine;
  const platform = options.platform || process.platform;
  if (!BrowserWindow || !session || !tunnelManager || !rendererRoot || !preloadPath) {
    throw new Error("Server browser manager requires Electron and tunnel dependencies");
  }
  const windows = new Map();
  const contextByWebContentsId = new Map();
  const pendingByMachine = new Map();
  const pendingPromises = new Set();
  let lifecycleGeneration = 0;
  let closed = false;

  function ensureActive(generation, signal) {
    if (closed || generation !== lifecycleGeneration || signal?.aborted) {
      throw browserAbortError();
    }
  }

  function closeProxy(tunnelId, proxy) {
    const closeHandle = () => Promise.resolve()
      .then(() => proxy?.close?.())
      .catch(() => {});
    const closeTunnel = () => Promise.resolve()
      .then(() => tunnelManager.close(tunnelId))
      .catch(() => {});
    return Promise.all([closeHandle(), closeTunnel()]);
  }

  function notifyTunnelState(entry) {
    const id = String(entry?.id || "");
    if (!id.startsWith("browser:")) return;
    const machineId = id.slice("browser:".length);
    const record = windows.get(machineId);
    if (!record?.window || record.window.isDestroyed()) return;
    record.tunnelState = entry.status || "error";
    record.tunnelError = String(entry.error || "");
    try {
      record.window.webContents.send("orbit:browser-tunnel-state", {
        status: record.tunnelState,
        error: record.tunnelError,
        port: entry.port || record.proxy.port || 0
      });
    } catch {}
  }

  if (typeof tunnelManager.on === "function") {
    tunnelManager.on("state", notifyTunnelState);
  }

  function contextFor(machine, proxy, partition, initialUrl) {
    return {
      partition,
      machine: String(machine.name || machine.id || "远程服务器"),
      target: `${machine.userName || machine.user || "root"}@${machine.ip || "-"}:${machine.port || 22}`,
      proxyPort: String(proxy.port || ""),
      initial: initialUrl || ""
    };
  }

  function focusRecord(record) {
    if (!record?.window || record.window.isDestroyed()) return;
    if (record.window.isMinimized()) record.window.restore();
    record.window.show();
    record.window.focus();
  }

  function pruneOldest() {
    if (windows.size < MAX_BROWSER_WINDOWS) return;
    const oldest = windows.values().next().value;
    if (oldest?.window && !oldest.window.isDestroyed()) {
      oldest.window.close();
    } else if (oldest) {
      windows.delete(oldest.machineId);
    }
  }

  async function open(payload = {}) {
    const machineId = String(payload.machineId || "").trim();
    if (!machineId) throw new Error("缺少节点标识");
    if (closed) throw browserAbortError("服务器浏览器已关闭");
    const existing = windows.get(machineId);
    if (existing && existing.window && !existing.window.isDestroyed()) {
      focusRecord(existing);
      return {
        ok: true,
        reused: true,
        machineId,
        proxyPort: existing.proxy.port,
        partition: existing.partition
      };
    }
    const pending = pendingByMachine.get(machineId);
    if (pending && pending.generation === lifecycleGeneration) {
      return pending.promise;
    }
    let initialUrl = "";
    if (payload.initialUrl) {
      initialUrl = normalizeBrowserUrl(payload.initialUrl);
    }
    const generation = lifecycleGeneration;
    const controller = new AbortController();
    let pendingEntry = null;
    const promise = (async () => {
      let machine = null;
      let proxy = null;
      let proxyStarted = false;
      let browserWindow = null;
      const tunnelId = `browser:${machineId}`;
      try {
        machine = typeof getMachine === "function"
          ? await getMachine(machineId)
          : null;
        if (!machine) throw new Error("节点不存在或本地服务尚未启动");
        ensureActive(generation, controller.signal);

        pruneOldest();
        proxy = await tunnelManager.openSocks(machineId, machine, {
          id: tunnelId,
          timeoutMs: 15000,
          signal: controller.signal
        });
        proxyStarted = true;
        if (pendingEntry) {
          pendingEntry.proxy = proxy;
          pendingEntry.tunnelId = tunnelId;
        }
        ensureActive(generation, controller.signal);

        const partition = partitionFor(machineId);
        const browserSession = session.fromPartition(partition);
        await browserSession.setProxy({
          mode: "fixed_servers",
          proxyRules: `socks5://127.0.0.1:${proxy.port}`,
          proxyBypassRules: "<-loopback>"
        });
        ensureActive(generation, controller.signal);
        if (typeof browserSession.setPermissionRequestHandler === "function") {
          browserSession.setPermissionRequestHandler((_contents, _permission, callback) => {
            callback(false);
          });
        }
        if (typeof browserSession.setPermissionCheckHandler === "function") {
          browserSession.setPermissionCheckHandler(() => false);
        }

        browserWindow = new BrowserWindow({
          width: DEFAULT_BROWSER_WIDTH,
          height: DEFAULT_BROWSER_HEIGHT,
          minWidth: 760,
          minHeight: 500,
          show: false,
          title: `OrbitDesk 服务器浏览器 · ${machine.name || machine.id}`,
          backgroundColor: "#060d17",
          frame: platform !== "darwin",
          titleBarStyle: platform === "darwin" ? "hiddenInset" : undefined,
          trafficLightPosition: platform === "darwin" ? { x: 16, y: 18 } : undefined,
          webPreferences: {
            nodeIntegration: false,
            nodeIntegrationInSubFrames: false,
            contextIsolation: true,
            sandbox: true,
            webSecurity: true,
            webviewTag: true,
            preload: preloadPath
          }
        });
        const shellWebContentsId = browserWindow.webContents.id;
        const shellUrl = pathToFileURL(
          path.join(rendererRoot, "browser-shell.html")
        ).href;
        browserWindow.webContents.on("will-navigate", (event, targetUrl) => {
          if (String(targetUrl).split("?")[0] !== shellUrl.split("?")[0]) {
            event.preventDefault();
          }
        });
        browserWindow.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
        browserWindow.webContents.on("will-attach-webview", (event, webPreferences, params) => {
          if (params.partition !== partition || params.preload) {
            event.preventDefault();
            return;
          }
          delete webPreferences.preload;
          webPreferences.nodeIntegration = false;
          webPreferences.nodeIntegrationInSubFrames = false;
          webPreferences.contextIsolation = true;
          webPreferences.sandbox = true;
          webPreferences.webSecurity = true;
          webPreferences.allowRunningInsecureContent = false;
        });
        browserWindow.webContents.on("did-attach-webview", (_event, contents) => {
          if (typeof contents.setWebRTCIPHandlingPolicy === "function") {
            contents.setWebRTCIPHandlingPolicy("disable_non_proxied_udp");
          }
          contents.setWindowOpenHandler(({ url }) => {
            try {
              const normalized = normalizeBrowserUrl(url);
              if (normalized) contents.loadURL(normalized).catch(() => {});
            } catch {}
            return { action: "deny" };
          });
          contents.on("will-navigate", (event, targetUrl) => {
            try {
              const parsed = new URL(targetUrl);
              if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
                event.preventDefault();
              }
            } catch {
              event.preventDefault();
            }
          });
        });

        const record = {
          machineId,
          machine,
          window: browserWindow,
          proxy,
          partition,
          tunnelId,
          tunnelState: "running",
          tunnelError: ""
        };
        windows.set(machineId, record);
        contextByWebContentsId.set(shellWebContentsId, record);
        browserWindow.on("closed", () => {
          contextByWebContentsId.delete(shellWebContentsId);
          if (windows.get(machineId)?.window === browserWindow) {
            windows.delete(machineId);
          }
          Promise.resolve()
            .then(() => tunnelManager.close(tunnelId))
            .catch(() => {});
        });

        await browserWindow.loadFile(
          path.join(rendererRoot, "browser-shell.html"),
          {
            query: contextFor(machine, proxy, partition, initialUrl)
          }
        );
        ensureActive(generation, controller.signal);
        if (!browserWindow.isDestroyed()) {
          browserWindow.show();
          browserWindow.focus();
        }
        return {
          ok: true,
          reused: false,
          machineId,
          proxyPort: proxy.port,
          partition
        };
      } catch (error) {
        if (browserWindow && !browserWindow.isDestroyed()) {
          browserWindow.destroy();
        }
        if (windows.get(machineId)?.window === browserWindow) {
          windows.delete(machineId);
        }
        if (proxyStarted) await closeProxy(tunnelId, proxy);
        throw error;
      }
    })();
    pendingEntry = {
      machineId,
      generation,
      controller,
      promise,
      proxy: null,
      tunnelId: `browser:${machineId}`
    };
    pendingByMachine.set(machineId, pendingEntry);
    pendingPromises.add(promise);
    promise.finally(() => {
      pendingPromises.delete(promise);
      if (pendingByMachine.get(machineId) === pendingEntry) {
        pendingByMachine.delete(machineId);
      }
    }).catch(() => {});
    return promise;
  }

  function closeMachine(machineId) {
    const id = String(machineId || "");
    const pending = pendingByMachine.get(id);
    if (pending) pending.controller.abort();
    const record = windows.get(id);
    if (record?.window && !record.window.isDestroyed()) record.window.close();
    return Boolean(record || pending);
  }

  async function closeAll() {
    closed = true;
    lifecycleGeneration += 1;
    const closing = [];
    for (const pending of pendingByMachine.values()) {
      pending.controller.abort();
      if (pending.proxy) {
        closing.push(closeProxy(pending.tunnelId, pending.proxy));
      }
    }
    const opening = [...pendingPromises];
    for (const record of [...windows.values()]) {
      if (record.window && !record.window.isDestroyed()) record.window.close();
    }
    windows.clear();
    contextByWebContentsId.clear();
    if (opening.length) closing.push(...opening);
    if (closing.length) {
      await Promise.race([
        Promise.allSettled(closing),
        new Promise((resolve) => {
          const timer = setTimeout(resolve, 2000);
          timer.unref?.();
        })
      ]);
    }
    return true;
  }

  async function clearMachineData(machineIdInput) {
    const id = String(machineIdInput || "").trim();
    if (!id) return false;
    const pending = pendingByMachine.get(id);
    if (pending) pending.controller.abort();
    closeMachine(id);
    if (pending) {
      try {
        await pending.promise;
      } catch {}
    }
    try {
      const partition = partitionFor(id);
      const browserSession = session.fromPartition(partition);
      await browserSession.clearStorageData?.();
      await browserSession.clearCache?.();
      return true;
    } catch {
      return false;
    }
  }

  function handleWindowAction(webContents, action) {
    if (!webContents || !contextByWebContentsId.has(webContents.id)) return false;
    const record = contextByWebContentsId.get(webContents.id);
    const browserWindow = record?.window;
    if (!browserWindow || browserWindow.isDestroyed()) return false;
    if (action === "minimize") browserWindow.minimize();
    else if (action === "toggle-maximize") {
      if (browserWindow.isMaximized()) browserWindow.unmaximize();
      else browserWindow.maximize();
    } else if (action === "close") {
      browserWindow.close();
    } else {
      return false;
    }
    return true;
  }

  function machineIdForWebContents(webContents) {
    if (!webContents || !contextByWebContentsId.has(webContents.id)) return "";
    return String(
      contextByWebContentsId.get(webContents.id)?.machineId || ""
    );
  }

  function list() {
    return [...windows.values()].map((record) => ({
      machineId: record.machineId,
      name: record.machine.name || record.machine.id,
      proxyPort: record.proxy.port,
      partition: record.partition,
      tunnelState: record.tunnelState || "running",
      tunnelError: record.tunnelError || ""
    }));
  }

  return {
    open,
    closeMachine,
    closeAll,
    clearMachineData,
    handleWindowAction,
    machineIdForWebContents,
    list
  };
}

module.exports = {
  normalizeBrowserUrl,
  partitionFor,
  createServerBrowserManager
};
