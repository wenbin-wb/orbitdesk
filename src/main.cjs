const {
  app,
  BrowserWindow,
  Menu,
  dialog,
  ipcMain,
  nativeImage,
  nativeTheme,
  Notification,
  protocol,
  session,
  shell
} = require("electron");
const crypto = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const { createLocalService } = require("./local-service.cjs");
const { createTerminalHost } = require("./terminal-host.cjs");
const { createTunnelManager } = require("./tunnel-manager.cjs");
const { createServerBrowserManager } = require("./server-browser.cjs");
const { checkForUpdates } = require("./update-check.cjs");
const {
  createExternalBrowserManager,
  removeProfileDirectory
} = require("./external-browser.cjs");
const { createComponentManager } = require("./component-manager.cjs");
const {
  buildImportedComponentBundle
} = require("./component-manifest-bundle.cjs");
const {
  validateBackupPassword,
  decryptBackupFiles,
  readWorkspaceFiles,
  applyWorkspaceFiles,
  readBackupFile,
  exportWorkspaceBackup,
  createSafetyBackup,
  listSafetyBackups,
  readSafetyBackupMetadata,
  deleteSafetyBackup,
  readSafetyBackupFile,
  exportSafetyBackup,
  DEFAULT_SAFETY_BACKUP_RETENTION,
  DEFAULT_BACKUP_CAPACITY_BYTES,
  DEFAULT_BACKUP_CAPACITY_COUNT,
  normalizeSafetyBackupRetention,
  normalizeBackupCapacityBytes,
  normalizeBackupCapacityCount,
  calculateBackupStorageUsage,
  evaluateBackupCapacity,
  pruneSafetyBackups
} = require("./backup-manager.cjs");
const { collectUploadFolder } = require("./upload-folder.cjs");
const { shellSingleQuote } = require("./ssh-backend.cjs");
const {
  installedExternalApps,
  launchExternalApp,
  trustedExternalApp
} = require("./external-file-apps.cjs");
const {
  externalFileError,
  isHighRiskExecutablePath
} = require("./external-file-policy.cjs");
const { createExternalFileSessionStore } = require("./external-file-sessions.cjs");
const {
  createExternalUploadCoordinator
} = require("./external-upload-coordinator.cjs");

const APP_NAME = "OrbitDesk";
const APP_TITLE = "OrbitDesk · 星轨工作台";
const RENDERER_SCHEME = "orbitdesk";
const RENDERER_HOST = "renderer";
const RENDERER_MIME_TYPES = Object.freeze({
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".gif": "image/gif",
  ".webp": "image/webp",
  ".ico": "image/x-icon",
  ".ttf": "font/ttf",
  ".otf": "font/otf",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".pfb": "application/octet-stream",
  ".bcmap": "application/octet-stream",
  ".wasm": "application/wasm"
});
const WINDOW_DEFAULTS = {
  width: 1440,
  height: 900,
  minWidth: 1100,
  minHeight: 740
};

app.commandLine.appendSwitch("disable-gpu-sandbox");
app.commandLine.appendSwitch(
  "force-webrtc-ip-handling-policy",
  "disable_non_proxied_udp"
);
app.setName(APP_NAME);
protocol.registerSchemesAsPrivileged([
  {
    scheme: RENDERER_SCHEME,
    privileges: {
      standard: true,
      secure: true,
      supportFetchAPI: true,
      corsEnabled: true,
      stream: true
    }
  }
]);

let mainWindow = null;
let localService = null;
let terminalHost = null;
let tunnelManager = null;
let browserManager = null;
let externalBrowserManager = null;
let componentManager = null;
const componentManifests = new Map();
let legacyStorageMigrationWindow = null;
let pendingLegacyStorage = null;
let serviceOpen = false;
let servicePorts = {
  gmPort: 0,
  multiPort: 0,
  browserPort: 0,
  accessToken: ""
};
let serviceLifecycle = Promise.resolve();
let quitting = false;
let config = {
  language: "zh-CN",
  gmServerPort: 21789,
  theme: "midnight",
  density: "comfortable"
};
const pickedFiles = new Set();
const pickedDirectories = new Set();
const externalFileSessions = createExternalFileSessionStore({
  userDataDirectory: () => app.getPath("userData")
});
const externalUploadCoordinator = createExternalUploadCoordinator({
  externalFileSessions,
  callLocalService
});

function projectRoot() {
  return path.resolve(__dirname, "..");
}

function rendererRoot() {
  return path.join(__dirname, "renderer");
}

function rendererMimeType(filePath) {
  const extension = path.extname(filePath).toLowerCase();
  return RENDERER_MIME_TYPES[extension] || "application/octet-stream";
}

function registerRendererProtocol() {
  protocol.handle(RENDERER_SCHEME, async (request) => {
    try {
      const requestUrl = new URL(request.url);
      if (requestUrl.hostname !== RENDERER_HOST) {
        return new Response("Not found", { status: 404 });
      }
      let relativePath = decodeURIComponent(requestUrl.pathname || "/");
      relativePath = relativePath.replace(/^\/+/g, "");
      if (!relativePath) relativePath = "index.html";
      if (relativePath.includes("\0")) {
        return new Response("Bad request", { status: 400 });
      }
      const root = path.resolve(rendererRoot());
      const filePath = path.resolve(root, relativePath);
      if (filePath !== root &&
          !filePath.startsWith(`${root}${path.sep}`)) {
        return new Response("Forbidden", { status: 403 });
      }
      const stats = fs.lstatSync(filePath);
      if (stats.isSymbolicLink() || !stats.isFile() ||
          stats.size > 64 * 1024 * 1024) {
        return new Response("Not found", { status: 404 });
      }
      const data = fs.readFileSync(filePath);
      return new Response(data, {
        status: 200,
        headers: {
          "Content-Type": rendererMimeType(filePath),
          "Cache-Control": "no-store",
          "X-Content-Type-Options": "nosniff"
        }
      });
    } catch {
      return new Response("Not found", { status: 404 });
    }
  });
}

function legacyStorageCheckedFile() {
  return path.join(app.getPath("userData"), "legacy-file-storage.checked");
}

async function captureLegacyFileStorage() {
  if (fs.existsSync(legacyStorageCheckedFile())) {
    try {
      const stored = JSON.parse(fs.readFileSync(
        path.join(app.getPath("userData"), "legacy-file-storage.json"),
        "utf8"
      ));
      if (stored?.data && typeof stored.data === "object" &&
          !Array.isArray(stored.data)) {
        pendingLegacyStorage = stored.data;
      }
    } catch {}
    return;
  }
  const migrationWindow = new BrowserWindow({
    show: false,
    width: 1,
    height: 1,
    skipTaskbar: true,
    webPreferences: {
      nodeIntegration: false,
      contextIsolation: true,
      sandbox: true,
      offscreen: true
    }
  });
  legacyStorageMigrationWindow = migrationWindow;
  try {
    await migrationWindow.loadFile(
      path.join(rendererRoot(), "legacy-storage.html")
    );
    const raw = await migrationWindow.webContents.executeJavaScript(
      `(() => {
        const result = {};
        try {
          for (let index = 0;
               index < localStorage.length &&
               Object.keys(result).length < 200;
               index += 1) {
            const key = localStorage.key(index) || "";
            if (!key.startsWith("orbitdesk:")) continue;
            const value = localStorage.getItem(key);
            if (typeof value === "string" && value.length <= 4_500_000) {
              result[key] = value;
            }
          }
        } catch {}
        return JSON.stringify(result);
      })()`,
      true
    );
    const parsed = JSON.parse(String(raw || "{}"));
    const entries = parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? parsed
      : {};
    if (Object.keys(entries).length) {
      const migrationFile = path.join(
        app.getPath("userData"),
        "legacy-file-storage.json"
      );
      fs.writeFileSync(
        migrationFile,
        `${JSON.stringify({ version: 1, data: entries })}\n`,
        { mode: 0o600 }
      );
      try {
        fs.chmodSync(migrationFile, 0o600);
      } catch {}
      pendingLegacyStorage = entries;
    }
    fs.writeFileSync(
      legacyStorageCheckedFile(),
      `${new Date().toISOString()}\n`,
      { mode: 0o600 }
    );
  } catch {
    pendingLegacyStorage = null;
  }
}

function configFile() {
  return path.join(app.getPath("userData"), "config.json");
}

function loadConfig() {
  try {
    const parsed = JSON.parse(fs.readFileSync(configFile(), "utf8"));
    config = { ...config, ...parsed };
  } catch {
    config = { ...config };
  }
}

function saveConfig() {
  const file = configFile();
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const temporaryFile = `${file}.tmp`;
  fs.writeFileSync(temporaryFile, `${JSON.stringify(config, null, 2)}\n`, {
    encoding: "utf8",
    mode: 0o600
  });
  fs.renameSync(temporaryFile, file);
}

function validPort(value, fallback = 21789) {
  const port = Number(value);
  return Number.isInteger(port) && port >= 1024 && port <= 65535
    ? port
    : fallback;
}

function serviceStatus() {
  return {
    running: serviceOpen,
    gmPort: serviceOpen ? servicePorts.gmPort : 0,
    multiPort: serviceOpen ? servicePorts.multiPort : 0,
    browserPort: serviceOpen ? servicePorts.browserPort : 0,
    accessToken: serviceOpen ? servicePorts.accessToken : "",
    defaultPort: validPort(config.gmServerPort)
  };
}

function serviceDataDirectory() {
  const digest = crypto
    .createHash("sha256")
    .update(app.getPath("userData"))
    .digest("hex")
    .slice(0, 12);
  return path.join(app.getPath("userData"), "orbit-service", digest);
}

function componentDataDirectory() {
  return path.join(app.getPath("userData"), "components");
}

function backupDirectory() {
  return path.join(app.getPath("userData"), "backups");
}

function backupPolicyFile() {
  return path.join(app.getPath("userData"), "backup-policy.json");
}

function defaultBackupPolicy() {
  return {
    retentionCount: DEFAULT_SAFETY_BACKUP_RETENTION,
    capacityBytes: DEFAULT_BACKUP_CAPACITY_BYTES,
    capacityCount: DEFAULT_BACKUP_CAPACITY_COUNT
  };
}

function readBackupPolicy() {
  const defaults = defaultBackupPolicy();
  let parsed;
  try {
    parsed = JSON.parse(fs.readFileSync(backupPolicyFile(), "utf8"));
  } catch {
    return defaults;
  }
  const withDefault = (normalize, value, fallback) => {
    try {
      return normalize(value);
    } catch {
      return fallback;
    }
  };
  return {
    retentionCount: withDefault(
      normalizeSafetyBackupRetention,
      parsed?.retentionCount,
      defaults.retentionCount
    ),
    capacityBytes: withDefault(
      normalizeBackupCapacityBytes,
      parsed?.capacityBytes,
      defaults.capacityBytes
    ),
    capacityCount: withDefault(
      normalizeBackupCapacityCount,
      parsed?.capacityCount,
      defaults.capacityCount
    )
  };
}

function writeBackupPolicy(policy = {}) {
  const current = readBackupPolicy();
  const retentionCount = normalizeSafetyBackupRetention(
    policy?.retentionCount === undefined
      ? current.retentionCount
      : policy.retentionCount
  );
  const capacityBytes = normalizeBackupCapacityBytes(
    policy?.capacityBytes === undefined
      ? current.capacityBytes
      : policy.capacityBytes
  );
  const capacityCount = normalizeBackupCapacityCount(
    policy?.capacityCount === undefined
      ? current.capacityCount
      : policy.capacityCount
  );
  const file = backupPolicyFile();
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const temporaryFile = `${file}.tmp-${process.pid}-${Date.now()}-${crypto.randomBytes(4).toString("hex")}`;
  try {
    fs.writeFileSync(
      temporaryFile,
      `${JSON.stringify({ retentionCount, capacityBytes, capacityCount }, null, 2)}\n`,
      { encoding: "utf8", mode: 0o600 }
    );
    try {
      fs.chmodSync(temporaryFile, 0o600);
    } catch {}
    fs.renameSync(temporaryFile, file);
  } catch (error) {
    try {
      fs.rmSync(temporaryFile, { force: true });
    } catch {}
    throw error;
  }
  return { retentionCount, capacityBytes, capacityCount };
}

function backupCapacitySummary(policy = readBackupPolicy()) {
  return evaluateBackupCapacity(
    calculateBackupStorageUsage(backupDirectory()),
    policy
  );
}

function ensureComponentManager() {
  if (!componentManager) {
    componentManager = createComponentManager({
      rootDirectory: componentDataDirectory()
    });
  }
  return componentManager;
}

function ensureTunnelManager() {
  if (!tunnelManager) {
    tunnelManager = createTunnelManager({
      backendOptions: {
        knownHostsFile: path.join(serviceDataDirectory(), "known-hosts")
      }
    });
  }
  return tunnelManager;
}

const WORKSPACE_LOCKED_ERROR = "工作区已锁定，请先解锁";

function isWorkspaceLocked() {
  if (!localService || !serviceOpen) return false;
  try {
    return Boolean(
      localService.privateRequest?.({ type: "ping" })?.locked
    );
  } catch {
    return false;
  }
}

function getPrivateMachine(machineId) {
  if (!localService || !serviceOpen) {
    throw new Error("本地服务尚未启动");
  }
  const snapshot = typeof localService?.privateRequest === "function"
    ? localService.privateRequest({ type: "node-get", id: machineId })
    : null;
  if (snapshot?.locked) {
    const error = new Error(WORKSPACE_LOCKED_ERROR);
    error.code = "WORKSPACE_LOCKED";
    throw error;
  }
  if (!snapshot?.ok || !snapshot.machine) {
    throw new Error("节点不存在");
  }
  return snapshot.machine;
}

function ensureServerBrowserManager() {
  if (!browserManager) {
    browserManager = createServerBrowserManager({
      BrowserWindow,
      session,
      tunnelManager: ensureTunnelManager(),
      rendererRoot: rendererRoot(),
      preloadPath: path.join(__dirname, "browser-preload.cjs"),
      getMachine: async (machineId) => getPrivateMachine(machineId)
    });
  }
  return browserManager;
}

function ensureExternalBrowserManager() {
  if (!externalBrowserManager) {
    externalBrowserManager = createExternalBrowserManager({
      tunnelManager: ensureTunnelManager(),
      getMachine: async (machineId) => getPrivateMachine(machineId),
      userDataDirectory: app.getPath("userData"),
      onEvent: (event) => {
        if (!mainWindow || mainWindow.isDestroyed()) return;
        mainWindow.webContents.send("orbit:external-browser-event", event);
      }
    });
  }
  return externalBrowserManager;
}

async function openExternalBrowserForMachine(machineId, initialUrl = "") {
  if (!localService || !serviceOpen) {
    return { ok: false, error: "本地服务尚未启动" };
  }
  if (isWorkspaceLocked()) {
    return {
      ok: false,
      code: "WORKSPACE_LOCKED",
      error: WORKSPACE_LOCKED_ERROR
    };
  }
  try {
    return await ensureExternalBrowserManager().open({
      machineId,
      initialUrl
    });
  } catch (error) {
    return {
      ok: false,
      code: error?.code || "EXTERNAL_BROWSER_FAILED",
      error: error instanceof Error ? error.message : String(error)
    };
  }
}

function handleMachineConnectionChanged(machineId, details = {}) {
  const id = String(machineId || "").trim();
  if (!id) return Promise.resolve([]);
  const targetChanged = Boolean(details.targetChanged || details.deleted);
  try {
    browserManager?.closeMachine?.(id);
  } catch {}
  try {
    terminalHost?.closeByMachine?.(id);
  } catch {}
  const tasks = [];
  if (targetChanged && typeof browserManager?.clearMachineData === "function") {
    tasks.push(
      Promise.resolve()
        .then(() => browserManager.clearMachineData(id))
        .catch(() => false)
    );
  }
  tasks.push(
    Promise.resolve()
      .then(() => externalBrowserManager?.closeMachine?.(id))
      .catch(() => {})
      .finally(() => {
        if (!targetChanged) return;
        try {
          removeProfileDirectory(app.getPath("userData"), id);
        } catch {}
      })
  );
  if (tunnelManager) {
    tasks.push(
      Promise.resolve(tunnelManager.closeForMachine(id)).catch(() => {})
    );
  }
  return Promise.allSettled(tasks);
}

function handleMachineDeleted(machineId) {
  return handleMachineConnectionChanged(machineId, {
    targetChanged: true,
    deleted: true
  });
}

function ensureTerminalHost() {
  if (!terminalHost) {
    terminalHost = createTerminalHost({
      knownHostsFile: path.join(serviceDataDirectory(), "known-hosts")
    });
    terminalHost.onMessage((message) => {
      if (!mainWindow || mainWindow.isDestroyed()) return;
      mainWindow.webContents.send("orbit:terminal-event", message);
    });
  }
  return terminalHost;
}

function runServiceLifecycle(task) {
  const next = serviceLifecycle.then(task, task);
  serviceLifecycle = next.catch(() => {});
  return next;
}

function startService(requestedPort) {
  return runServiceLifecycle(() => startServiceInternal(requestedPort));
}

function stopService() {
  return runServiceLifecycle(() => stopServiceInternal());
}

async function startServiceInternal(requestedPort) {
  const port = validPort(requestedPort ?? config.gmServerPort);
  if (localService && serviceOpen) {
    if (port === servicePorts.gmPort) return serviceStatus();
    await stopServiceInternal();
  }
  const controller = createLocalService({
    dataDir: serviceDataDirectory(),
    onMachineDeleted: handleMachineDeleted,
    onMachineConnectionChanged: handleMachineConnectionChanged
  });
  const active = await controller.start(port);
  localService = active;
  ensureTerminalHost();
  servicePorts = {
    gmPort: active.gmPort,
    multiPort: active.multiPort,
    browserPort: active.browserPort,
    accessToken: active.accessToken || ""
  };
  serviceOpen = true;
  config.gmServerPort = servicePorts.gmPort;
  saveConfig();
  return serviceStatus();
}

async function stopServiceInternal() {
  if (!localService || !serviceOpen) return serviceStatus();
  const active = localService;
  const activeExternalBrowser = externalBrowserManager;
  const activeBrowser = browserManager;
  const activeTunnel = tunnelManager;
  const activeTerminal = terminalHost;
  await externalUploadCoordinator.cancelAll().catch(() => {});
  localService = null;
  externalBrowserManager = null;
  browserManager = null;
  tunnelManager = null;
  terminalHost = null;
  serviceOpen = false;
  servicePorts = {
    gmPort: 0,
    multiPort: 0,
    browserPort: 0,
    accessToken: ""
  };
  try {
    activeTerminal?.closeAll?.();
  } catch {}
  if (activeExternalBrowser) {
    await Promise.resolve(activeExternalBrowser.closeAll()).catch(() => {});
  }
  if (activeBrowser) {
    await Promise.resolve(activeBrowser.closeAll()).catch(() => {});
  }
  if (activeTunnel) {
    await activeTunnel.closeAll().catch(() => {});
  }
  await active.close();
  return serviceStatus();
}

function trustedSender(event) {
  return Boolean(
    mainWindow &&
    !mainWindow.isDestroyed() &&
    event.sender === mainWindow.webContents &&
    (!event.senderFrame || event.senderFrame === mainWindow.webContents.mainFrame)
  );
}

function canReadPath(filePath) {
  try {
    const realPath = fs.realpathSync(filePath);
    return pickedFiles.has(realPath);
  } catch {
    return false;
  }
}

function externalFileResult(error, fallback) {
  return {
    ok: false,
    code: error?.code || "EXTERNAL_FILE_ERROR",
    error: error?.message || fallback
  };
}

function callLocalService(route, payload = {}, options = {}) {
  const routePath = String(route || "");
  if (!/^\/node\/files\/uploadChunk\/(?:begin|chunk|status|finish|cancel)$/.test(routePath)) {
    return Promise.resolve({
      ok: false,
      code: "LOCAL_ROUTE_INVALID",
      error: "不允许的本地服务路由"
    });
  }
  if (!localService || !serviceOpen ||
      !servicePorts.multiPort || !servicePorts.accessToken) {
    return Promise.resolve({
      ok: false,
      code: "SERVICE_OFFLINE",
      error: "本地服务尚未启动"
    });
  }
  const body = Buffer.from(JSON.stringify(payload ?? {}), "utf8");
  const timeoutMs = Math.max(
    1000,
    Number(options.timeoutMs) || 30_000
  );
  return new Promise((resolve) => {
    let settled = false;
    let timer = null;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      resolve(result);
    };
    const request = http.request({
      host: "127.0.0.1",
      port: servicePorts.multiPort,
      path: routePath,
      method: "POST",
      headers: {
        Accept: "application/json",
        "Content-Type": "application/json",
        "Content-Length": body.length,
        "X-Orbit-Token": servicePorts.accessToken
      }
    }, (response) => {
      const chunks = [];
      let responseBytes = 0;
      response.on("data", (chunk) => {
        responseBytes += chunk.length;
        if (responseBytes > 1024 * 1024) {
          request.destroy();
          finish({
            ok: false,
            code: "LOCAL_RESPONSE_TOO_LARGE",
            error: "本地服务响应过大"
          });
          return;
        }
        chunks.push(chunk);
      });
      response.on("end", () => {
        if (settled) return;
        let parsed;
        try {
          parsed = JSON.parse(Buffer.concat(chunks).toString("utf8"));
        } catch {}
        if (!parsed || typeof parsed !== "object") {
          finish({
            ok: false,
            code: "LOCAL_SERVICE_INVALID",
            error: `本地服务返回了无效数据 (${response.statusCode})`
          });
          return;
        }
        if (response.statusCode < 200 || response.statusCode >= 300 ||
            (parsed.code !== undefined && parsed.code !== 200)) {
          const data = parsed.data && typeof parsed.data === "object"
            ? parsed.data
            : {};
          finish({
            ok: false,
            code: typeof data.code === "string" && data.code
              ? data.code
              : "LOCAL_SERVICE_ERROR",
            error: data.error || parsed.msg || parsed.message ||
              `本地服务请求失败 (${response.statusCode})`
          });
          return;
        }
        if (!parsed.data || typeof parsed.data !== "object") {
          finish({
            ok: false,
            code: "LOCAL_SERVICE_INVALID",
            error: "本地服务返回数据无效"
          });
          return;
        }
        finish(parsed.data);
      });
      response.on("error", (error) => {
        finish({
          ok: false,
          code: "LOCAL_SERVICE_UNAVAILABLE",
          error: error?.message || "本地服务响应中断"
        });
      });
    });
    timer = setTimeout(() => {
      request.destroy();
      finish({
        ok: false,
        code: "LOCAL_SERVICE_TIMEOUT",
        error: "本地服务请求超时"
      });
    }, timeoutMs);
    timer.unref?.();
    request.on("error", (error) => {
      finish({
        ok: false,
        code: "LOCAL_SERVICE_UNAVAILABLE",
        error: error?.message || "本地服务不可用"
      });
    });
    request.end(body);
  });
}

function pruneComponentManifests() {
  while (componentManifests.size > 8) {
    const oldest = componentManifests.keys().next().value;
    if (oldest === undefined) break;
    componentManifests.delete(oldest);
  }
}

function componentStatusSnapshot() {
  const manager = ensureComponentManager();
  return {
    ...manager.list(),
    runtime: manager.runtimeStatus(),
    trustedKeys: manager.listTrustedKeys().keys,
    revocations: manager.listRevocations().revocations
  };
}

function buildMenu() {
  const viewMenu = {
    label: "View",
    submenu: [
      { role: "togglefullscreen", label: "Toggle Full Screen" }
    ]
  };

  if (process.platform !== "darwin") {
    Menu.setApplicationMenu(Menu.buildFromTemplate([
      {
        label: "Edit",
        submenu: [
          { role: "undo" },
          { role: "redo" },
          { type: "separator" },
          { role: "cut" },
          { role: "copy" },
          { role: "paste" },
          { role: "selectAll" }
        ]
      },
      viewMenu
    ]));
    return;
  }

  Menu.setApplicationMenu(Menu.buildFromTemplate([
    {
      label: APP_NAME,
      submenu: [
        { role: "about", label: `关于 ${APP_NAME}` },
        { type: "separator" },
        { role: "services", label: "服务" },
        { type: "separator" },
        { role: "hide", label: `隐藏 ${APP_NAME}` },
        { role: "hideOthers", label: "隐藏其他" },
        { role: "unhide", label: "全部显示" },
        { type: "separator" },
        { role: "quit", label: `退出 ${APP_NAME}` }
      ]
    },
    { role: "fileMenu" },
    { role: "editMenu" },
    viewMenu,
    { role: "windowMenu" }
  ]));
}

function createMainWindow() {
  const isMac = process.platform === "darwin";
  mainWindow = new BrowserWindow({
    ...WINDOW_DEFAULTS,
    title: APP_TITLE,
    backgroundColor: "#08111f",
    frame: false,
    titleBarStyle: isMac ? "hiddenInset" : "hidden",
    ...(!isMac
      ? {
          icon: path.join(
            projectRoot(),
            "assets",
            process.platform === "win32" ? "icon.ico" : "icon.png"
          )
        }
      : {}),
    ...(isMac
      ? {
          trafficLightPosition: {
            x: 18,
            y: 18
          }
        }
      : {}),
    webPreferences: {
      nodeIntegration: false,
      nodeIntegrationInSubFrames: false,
      contextIsolation: true,
      sandbox: true,
      preload: path.join(__dirname, "preload.cjs")
    }
  });

  mainWindow.webContents.on("will-navigate", (event, targetUrl) => {
    try {
      const parsed = new URL(targetUrl);
      if (parsed.protocol === `${RENDERER_SCHEME}:` &&
          parsed.hostname === RENDERER_HOST) {
        return;
      }
    } catch {}
    event.preventDefault();
  });

  mainWindow.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
  mainWindow.on("closed", () => {
    mainWindow = null;
    if (terminalHost) {
      terminalHost.closeAll();
      terminalHost = null;
    }
    void Promise.resolve(externalUploadCoordinator.cancelAll())
      .catch(() => {})
      .finally(() => externalFileSessions.clearAll());
  });
  if (serviceOpen) ensureTerminalHost();
  mainWindow.loadURL(`${RENDERER_SCHEME}://${RENDERER_HOST}/index.html`);
}

function restoreWorkspaceFromDecrypted(decrypted, password) {
  return runServiceLifecycle(async () => {
    const dataDir = serviceDataDirectory();
    const port = validPort(servicePorts.gmPort || config.gmServerPort);
    let previousFiles;
    await stopServiceInternal();
    try {
      previousFiles = readWorkspaceFiles(dataDir, {
        requireData: false,
        validate: false
      });
    } catch (error) {
      let restartError = "";
      try {
        await startServiceInternal(port);
      } catch (restartFailure) {
        restartError = restartFailure instanceof Error
          ? restartFailure.message
          : String(restartFailure);
      }
      return {
        ok: false,
        canceled: false,
        restored: false,
        code: error?.code || "BACKUP_PRE_RESTORE_FAILED",
        error: `无法读取当前工作区以建立安全快照：${error?.message || error}`,
        restartError,
        service: serviceStatus()
      };
    }

    let safetyBackup = null;
    if (previousFiles["orbit-data.json"]) {
      try {
        safetyBackup = createSafetyBackup(
          previousFiles,
          backupDirectory(),
          password,
          { appVersion: app.getVersion() }
        );
      } catch (error) {
        let restartError = "";
        try {
          await startServiceInternal(port);
        } catch (restartFailure) {
          restartError = restartFailure instanceof Error
            ? restartFailure.message
            : String(restartFailure);
        }
        return {
          ok: false,
          canceled: false,
          restored: false,
          code: error?.code || "BACKUP_SAFETY_SNAPSHOT_FAILED",
          error: `无法创建恢复前安全快照：${error?.message || error}`,
          restartError,
          service: serviceStatus()
        };
      }
    }

    try {
      applyWorkspaceFiles(dataDir, decrypted.files, { requireData: true });
    } catch (error) {
      let restartError = "";
      try {
        await startServiceInternal(port);
      } catch (restartFailure) {
        restartError = restartFailure instanceof Error
          ? restartFailure.message
          : String(restartFailure);
      }
      return {
        ok: false,
        canceled: false,
        restored: false,
        code: error?.code || "BACKUP_RESTORE_FAILED",
        error: error?.message || "恢复工作区数据失败",
        restartError,
        service: serviceStatus()
      };
    }

    try {
      await startServiceInternal(port);
    } catch (error) {
      try {
        applyWorkspaceFiles(dataDir, previousFiles, { requireData: false });
      } catch {}
      let restartError = "";
      try {
        await startServiceInternal(port);
      } catch (restartFailure) {
        restartError = restartFailure instanceof Error
          ? restartFailure.message
          : String(restartFailure);
      }
      return {
        ok: false,
        canceled: false,
        restored: false,
        rolledBack: true,
        code: "BACKUP_RESTART_FAILED",
        error: `恢复后启动本地服务失败，已回滚原数据：${error?.message || error}`,
        restartError,
        service: serviceStatus()
      };
    }

    let pruned = null;
    let pruneError = "";
    if (safetyBackup) {
      try {
        pruned = pruneSafetyBackups(
          backupDirectory(),
          readBackupPolicy().retentionCount
        );
      } catch (error) {
        pruneError = error instanceof Error
          ? error.message
          : String(error);
      }
    }

    return {
      ok: true,
      canceled: false,
      restored: true,
      securityBackupPath: safetyBackup?.filePath || "",
      securityBackupSize: safetyBackup?.size || 0,
      pruned,
      pruneError,
      files: Object.keys(decrypted.files).sort(),
      metadata: decrypted.metadata,
      service: serviceStatus()
    };
  });
}

function registerIpc() {
  ipcMain.handle("orbit:app-info", (event) => {
    if (!trustedSender(event)) return null;
    return {
      name: APP_NAME,
      title: APP_TITLE,
      version: app.getVersion(),
      electron: process.versions.electron,
      platform: process.platform,
      arch: process.arch
    };
  });

  ipcMain.handle("orbit:updates:check", async (event) => {
    if (!trustedSender(event)) {
      return { ok: false, code: "UNAUTHORIZED", error: "unauthorized" };
    }
    return checkForUpdates({ currentVersion: app.getVersion() });
  });

  ipcMain.handle("orbit:open-external-url", async (event, rawUrl) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    let parsed;
    try {
      parsed = new URL(String(rawUrl || ""));
    } catch {
      return { ok: false, error: "链接格式无效" };
    }
    if (parsed.protocol !== "https:" ||
        parsed.hostname !== "github.com" ||
        !parsed.pathname.startsWith("/wenbin-wb/orbitdesk")) {
      return { ok: false, error: "仅允许打开项目的 GitHub 页面" };
    }
    await shell.openExternal(parsed.toString());
    return { ok: true };
  });

  ipcMain.handle("orbit:service-status", (event) => {
    if (!trustedSender(event)) return null;
    return serviceStatus();
  });

  ipcMain.handle("orbit:service-start", async (event, port) => {
    if (!trustedSender(event)) throw new Error("未授权的调用来源");
    try {
      return await startService(port);
    } catch (error) {
      throw new Error(error instanceof Error ? error.message : String(error));
    }
  });

  ipcMain.handle("orbit:service-stop", async (event) => {
    if (!trustedSender(event)) throw new Error("未授权的调用来源");
    try {
      return await stopService();
    } catch (error) {
      throw new Error(error instanceof Error ? error.message : String(error));
    }
  });

  ipcMain.handle("orbit:backup-export", async (event, payload = {}) => {
    if (!trustedSender(event)) {
      return { ok: false, error: "未授权的调用来源" };
    }
    let password;
    try {
      password = validateBackupPassword(payload?.password);
    } catch (error) {
      return {
        ok: false,
        canceled: false,
        code: error?.code || "INVALID_BACKUP_PASSWORD",
        error: error?.message || "备份口令无效"
      };
    }
    const stamp = new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-");
    const result = await dialog.showSaveDialog(mainWindow, {
      title: "导出 OrbitDesk 加密备份",
      defaultPath: `OrbitDesk-backup-${stamp}.orbitbackup`,
      buttonLabel: "保存加密备份",
      filters: [
        { name: "OrbitDesk 加密备份", extensions: ["orbitbackup"] },
        { name: "所有文件", extensions: ["*"] }
      ]
    });
    if (result.canceled || !result.filePath) {
      return { ok: false, canceled: true };
    }
    try {
      const exported = exportWorkspaceBackup({
        dataDir: serviceDataDirectory(),
        destination: result.filePath,
        password,
        appVersion: app.getVersion()
      });
      return {
        ok: true,
        canceled: false,
        filePath: exported.filePath,
        name: path.basename(exported.filePath),
        size: exported.size,
        createdAt: exported.createdAt
      };
    } catch (error) {
      return {
        ok: false,
        canceled: false,
        code: error?.code || "BACKUP_EXPORT_FAILED",
        error: error?.message || "导出加密备份失败"
      };
    }
  });

  ipcMain.handle("orbit:backup-import", async (event, payload = {}) => {
    if (!trustedSender(event)) {
      return { ok: false, error: "未授权的调用来源" };
    }
    let password;
    try {
      password = validateBackupPassword(payload?.password);
    } catch (error) {
      return {
        ok: false,
        canceled: false,
        code: error?.code || "INVALID_BACKUP_PASSWORD",
        error: error?.message || "备份口令无效"
      };
    }
    const picked = await dialog.showOpenDialog(mainWindow, {
      title: "选择 OrbitDesk 加密备份",
      properties: ["openFile"],
      filters: [
        { name: "OrbitDesk 加密备份", extensions: ["orbitbackup"] },
        { name: "所有文件", extensions: ["*"] }
      ]
    });
    if (picked.canceled || !picked.filePaths.length) {
      return { ok: false, canceled: true };
    }
    let decrypted;
    try {
      const backupBuffer = readBackupFile(picked.filePaths[0]);
      decrypted = decryptBackupFiles(backupBuffer, password);
    } catch (error) {
      return {
        ok: false,
        canceled: false,
        code: error?.code || "BACKUP_IMPORT_FAILED",
        error: error?.message || "无法读取或解密备份文件"
      };
    }

    return restoreWorkspaceFromDecrypted(decrypted, password);
  });

  ipcMain.handle("orbit:backup-snapshots-list", async (event) => {
    if (!trustedSender(event)) {
      return { ok: false, error: "未授权的调用来源" };
    }
    try {
      const policy = readBackupPolicy();
      return {
        ok: true,
        snapshots: listSafetyBackups(backupDirectory()),
        capacity: backupCapacitySummary(policy)
      };
    } catch (error) {
      return {
        ok: false,
        code: error?.code || "BACKUP_SNAPSHOT_LIST_FAILED",
        error: error?.message || "无法读取安全快照列表"
      };
    }
  });

  ipcMain.handle("orbit:backup-snapshots-export", async (event, payload = {}) => {
    if (!trustedSender(event)) {
      return { ok: false, error: "未授权的调用来源" };
    }
    let snapshot;
    try {
      snapshot = readSafetyBackupMetadata(backupDirectory(), payload?.id);
    } catch (error) {
      return {
        ok: false,
        canceled: false,
        code: error?.code || "BACKUP_SNAPSHOT_EXPORT_FAILED",
        error: error?.message || "无法读取安全快照"
      };
    }
    let defaultPath = snapshot.id;
    try {
      const documentsDirectory = app.getPath("documents");
      if (documentsDirectory) defaultPath = path.join(documentsDirectory, snapshot.id);
    } catch {}
    let picked;
    try {
      picked = await dialog.showSaveDialog(mainWindow, {
        title: "导出 OrbitDesk 安全快照",
        defaultPath,
        buttonLabel: "保存安全快照",
        properties: ["createDirectory", "showOverwriteConfirmation"],
        filters: [
          { name: "OrbitDesk 加密备份", extensions: ["orbitbackup"] }
        ]
      });
    } catch (error) {
      return {
        ok: false,
        canceled: false,
        code: "BACKUP_SNAPSHOT_EXPORT_FAILED",
        error: error?.message || "无法打开导出对话框"
      };
    }
    if (picked.canceled || !picked.filePath) {
      return { ok: false, canceled: true };
    }
    try {
      const exported = exportSafetyBackup(
        backupDirectory(),
        snapshot.id,
        picked.filePath,
        {
          dataDir: serviceDataDirectory(),
          appVersion: app.getVersion()
        }
      );
      return {
        ok: true,
        canceled: false,
        ...exported
      };
    } catch (error) {
      return {
        ok: false,
        canceled: false,
        code: error?.code || "BACKUP_SNAPSHOT_EXPORT_FAILED",
        error: error?.message || "导出安全快照失败"
      };
    }
  });

  ipcMain.handle("orbit:backup-snapshots-delete", async (event, payload = {}) => {
    if (!trustedSender(event)) {
      return { ok: false, error: "未授权的调用来源" };
    }
    try {
      const result = deleteSafetyBackup(backupDirectory(), payload?.id);
      return { ok: true, ...result };
    } catch (error) {
      return {
        ok: false,
        code: error?.code || "BACKUP_SNAPSHOT_DELETE_FAILED",
        error: error?.message || "无法删除安全快照"
      };
    }
  });

  ipcMain.handle("orbit:backup-snapshots-restore", async (event, payload = {}) => {
    if (!trustedSender(event)) {
      return { ok: false, error: "未授权的调用来源" };
    }
    let password;
    try {
      password = validateBackupPassword(payload?.password);
    } catch (error) {
      return {
        ok: false,
        canceled: false,
        code: error?.code || "INVALID_BACKUP_PASSWORD",
        error: error?.message || "备份口令无效"
      };
    }
    let decrypted;
    try {
      const backupBuffer = readSafetyBackupFile(backupDirectory(), payload?.id);
      decrypted = decryptBackupFiles(backupBuffer, password);
    } catch (error) {
      return {
        ok: false,
        canceled: false,
        code: error?.code || "BACKUP_SNAPSHOT_RESTORE_FAILED",
        error: error?.message || "无法读取或解密安全快照"
      };
    }
    return restoreWorkspaceFromDecrypted(decrypted, password);
  });

  ipcMain.handle("orbit:backup-snapshots-policy-get", async (event) => {
    if (!trustedSender(event)) {
      return { ok: false, error: "未授权的调用来源" };
    }
    try {
      const policy = readBackupPolicy();
      return {
        ok: true,
        ...policy,
        capacity: backupCapacitySummary(policy)
      };
    } catch (error) {
      return {
        ok: false,
        code: error?.code || "BACKUP_POLICY_READ_FAILED",
        error: error?.message || "无法读取快照保留策略"
      };
    }
  });

  ipcMain.handle("orbit:backup-snapshots-policy-set", async (event, payload = {}) => {
    if (!trustedSender(event)) {
      return { ok: false, error: "未授权的调用来源" };
    }
    try {
      const policy = writeBackupPolicy({
        retentionCount: payload?.retentionCount,
        capacityBytes: payload?.capacityBytes,
        capacityCount: payload?.capacityCount
      });
      return {
        ok: true,
        ...policy,
        capacity: backupCapacitySummary(policy)
      };
    } catch (error) {
      return {
        ok: false,
        code: error?.code || "BACKUP_POLICY_WRITE_FAILED",
        error: error?.message || "无法保存快照保留策略"
      };
    }
  });

  ipcMain.handle("orbit:backup-snapshots-prune", async (event, payload = {}) => {
    if (!trustedSender(event)) {
      return { ok: false, error: "未授权的调用来源" };
    }
    try {
      const retentionCount = payload?.retentionCount === undefined
        ? readBackupPolicy().retentionCount
        : normalizeSafetyBackupRetention(payload.retentionCount);
      return {
        ok: true,
        ...pruneSafetyBackups(backupDirectory(), retentionCount)
      };
    } catch (error) {
      return {
        ok: false,
        code: error?.code || "BACKUP_SNAPSHOT_PRUNE_FAILED",
        error: error?.message || "无法清理旧安全快照"
      };
    }
  });

  ipcMain.handle("orbit:notification-show", async (event, payload = {}) => {
    if (!trustedSender(event)) {
      return { ok: false, error: "未授权的调用来源" };
    }
    const title = String(payload?.title || "OrbitDesk").trim().slice(0, 120) || "OrbitDesk";
    const body = String(payload?.body || "").trim().slice(0, 1000);
    if (!body) {
      return { ok: false, error: "通知内容不能为空" };
    }
    try {
      if (!Notification || typeof Notification.isSupported !== "function" || !Notification.isSupported()) {
        return { ok: false, unsupported: true, error: "当前系统不支持桌面通知" };
      }
      const notification = new Notification({
        title,
        body,
        silent: payload?.silent === true
      });
      notification.show();
      return { ok: true };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:file-pick", async (event, options = {}) => {
    if (!trustedSender(event)) return { canceled: true, error: "unauthorized" };
    const filters = Array.isArray(options.filters)
      ? options.filters
      : [
          { name: "文本文件", extensions: ["txt", "md", "json", "yaml", "yml", "conf", "sh"] },
          { name: "所有文件", extensions: ["*"] }
        ];
    const result = await dialog.showOpenDialog(mainWindow, {
      title: typeof options.title === "string" ? options.title : "选择本地文件",
      properties: ["openFile"],
      filters
    });
    if (result.canceled || !result.filePaths.length) {
      return { canceled: true };
    }
    const filePath = result.filePaths[0];
    try {
      pickedFiles.add(fs.realpathSync(filePath));
    } catch {}
    return {
      canceled: false,
      filePath,
      name: path.basename(filePath)
    };
  });

  ipcMain.handle("orbit:files-pick", async (event, options = {}) => {
    if (!trustedSender(event)) return { canceled: true, files: [], error: "unauthorized" };
    const filters = Array.isArray(options.filters)
      ? options.filters
      : [{ name: "所有文件", extensions: ["*"] }];
    const result = await dialog.showOpenDialog(mainWindow, {
      title: typeof options.title === "string" ? options.title : "选择本地文件",
      properties: ["openFile", "multiSelections"],
      filters
    });
    if (result.canceled || !result.filePaths.length) {
      return { canceled: true, files: [] };
    }
    const files = result.filePaths.map((filePath) => {
      try {
        pickedFiles.add(fs.realpathSync(filePath));
      } catch {}
      return {
        filePath,
        name: path.basename(filePath)
      };
    });
    return { canceled: false, files };
  });

  ipcMain.handle("orbit:upload-folder-pick", async (event, options = {}) => {
    if (!trustedSender(event)) {
      return { canceled: true, files: [], directories: [], error: "unauthorized" };
    }
    const result = await dialog.showOpenDialog(mainWindow, {
      title: typeof options.title === "string" ? options.title : "选择要上传的本地目录",
      properties: ["openDirectory"]
    });
    if (result.canceled || !result.filePaths.length) {
      return { canceled: true, files: [], directories: [] };
    }
    try {
      return {
        canceled: false,
        ...collectUploadFolder(result.filePaths[0])
      };
    } catch (error) {
      return {
        canceled: false,
        files: [],
        directories: [],
        error: error?.message || String(error)
      };
    }
  });

  ipcMain.handle("orbit:directory-pick", async (event, options = {}) => {
    if (!trustedSender(event)) return { canceled: true, error: "unauthorized" };
    const result = await dialog.showOpenDialog(mainWindow, {
      title: typeof options.title === "string" ? options.title : "选择目标目录",
      defaultPath: typeof options.defaultPath === "string" ? options.defaultPath : undefined,
      properties: ["openDirectory", "createDirectory"]
    });
    if (result.canceled || !result.filePaths.length) {
      return { canceled: true };
    }
    let directory = result.filePaths[0];
    try {
      directory = fs.realpathSync(directory);
      pickedDirectories.add(directory);
    } catch {}
    return {
      canceled: false,
      filePath: directory
    };
  });

  ipcMain.handle("orbit:prepare-downloads", (event, options = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const requestedDirectory = String(options.directory || "");
    const policy = String(options.policy || "overwrite");
    if (!["overwrite", "skip", "rename"].includes(policy)) {
      return { ok: false, error: "不支持的下载冲突策略" };
    }
    let directory;
    try {
      directory = fs.realpathSync(requestedDirectory);
    } catch {
      return { ok: false, error: "下载目录不存在或不可访问" };
    }
    if (!pickedDirectories.has(directory)) {
      return { ok: false, error: "仅允许写入本次目录选择器授权的目录" };
    }
    const files = Array.isArray(options.files) ? options.files.slice(0, 10000) : [];
    let occupied;
    try {
      occupied = new Set(fs.readdirSync(directory));
    } catch (error) {
      return { ok: false, error: error?.message || "无法读取下载目录" };
    }
    const uniqueName = (name) => {
      if (!occupied.has(name)) return name;
      const dot = name.lastIndexOf(".");
      const stem = dot > 0 ? name.slice(0, dot) : name;
      const extension = dot > 0 ? name.slice(dot) : "";
      for (let index = 1; index < 10000; index += 1) {
        const candidate = `${stem} (${index})${extension}`;
        if (!occupied.has(candidate)) return candidate;
      }
      return `${stem} (${Date.now()})${extension}`;
    };
    const targets = [];
    for (let index = 0; index < files.length; index += 1) {
      const raw = files[index];
      const originalName = String(
        typeof raw === "string" ? raw : raw?.name || ""
      );
      if (!originalName ||
          originalName.length > 255 ||
          originalName === "." ||
          originalName === ".." ||
          originalName.includes("/") ||
          originalName.includes("\\") ||
          /[\0\r\n]/.test(originalName)) {
        targets.push({
          index,
          originalName,
          name: originalName,
          localPath: "",
          skip: true,
          error: "文件名无效"
        });
        continue;
      }
      let targetName = originalName;
      let skip = false;
      let error = "";
      if (occupied.has(originalName)) {
        let nonRegularConflict = false;
        try {
          nonRegularConflict = !fs
            .lstatSync(path.join(directory, originalName))
            .isFile();
        } catch {}
        if (policy === "skip") {
          skip = true;
          error = "本地已存在同名文件，已跳过";
        } else if (policy === "rename") {
          targetName = uniqueName(originalName);
        } else if (nonRegularConflict) {
          skip = true;
          error = "本地同名路径不是普通文件，已跳过";
        }
      }
      occupied.add(targetName);
      targets.push({
        index,
        originalName,
        name: targetName,
        localPath: path.join(directory, targetName),
        skip,
        error
      });
    }
    return { ok: true, directory, targets };
  });

  ipcMain.handle("orbit:external-apps", (event) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized", apps: [] };
    return {
      ok: true,
      apps: installedExternalApps().map(({ id, name, executable }) => ({
        id,
        name,
        executable
      }))
    };
  });

  ipcMain.handle("orbit:external-cache-prepare", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      return externalFileSessions.prepareCacheFile(payload);
    } catch (error) {
      return externalFileResult(error, "无法准备外部编辑缓存");
    }
  });

  ipcMain.handle("orbit:external-cache-snapshot", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      const snapshot = externalFileSessions.snapshotSession(payload);
      return {
        ok: true,
        sessionId: snapshot.id,
        localPath: snapshot.localPath,
        name: snapshot.name,
        remotePath: snapshot.remotePath,
        machineId: snapshot.machineId,
        size: snapshot.size,
        mtimeMs: snapshot.mtimeMs,
        sha256: snapshot.sha256,
        changed: snapshot.changed,
        remoteMtime: snapshot.remoteMtime
      };
    } catch (error) {
      return externalFileResult(error, "无法检查本地修改");
    }
  });

  ipcMain.handle("orbit:external-cache-discard", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      return externalFileSessions.discardCache(payload);
    } catch (error) {
      return externalFileResult(error, "无法清理外部编辑缓存");
    }
  });

  ipcMain.handle("orbit:external-file-open", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const localPath = String(payload?.localPath || "");
    const remotePath = String(payload?.remotePath || "");
    const machineId = String(payload?.machineId || "");
    if (!localPath || !remotePath || !machineId) {
      return { ok: false, error: "缺少本地文件或远程文件信息" };
    }
    const explicitExecutable = payload.executable
      ? trustedExternalApp(payload.executable)
      : null;
    if (payload.executable && !explicitExecutable) {
      return {
        ok: false,
        code: "EXTERNAL_APP_UNTRUSTED",
        error: "所选本机应用未安装或不受支持"
      };
    }
    let record;
    try {
      record = externalFileSessions.registerOpened({
        sessionId: payload.sessionId,
        machineId,
        remotePath,
        localPath,
        name: payload.name,
        remoteMtime: payload.remoteMtime
      });
    } catch (error) {
      return externalFileResult(error, "无法登记外部文件会话");
    }
    try {
      if (explicitExecutable) {
        await launchExternalApp(explicitExecutable, record.localPath);
        return {
          ok: true,
          sessionId: record.id,
          localPath: record.localPath,
          name: record.name,
          mtimeMs: record.mtimeMs,
          size: record.size,
          app: explicitExecutable.name
        };
      }
      if (isHighRiskExecutablePath(record.localPath)) {
        throw externalFileError(
          "EXTERNAL_APP_RISK",
          "为防止执行远程脚本或程序，已阻止用默认应用直接打开可执行文件；请选用可信应用或使用内置编辑器查看"
        );
      }
      const openError = await shell.openPath(record.localPath);
      if (openError) throw externalFileError("EXTERNAL_OPEN_FAILED", openError);
      return {
        ok: true,
        sessionId: record.id,
        localPath: record.localPath,
        name: record.name,
        mtimeMs: record.mtimeMs,
        size: record.size,
        app: "默认应用"
      };
    } catch (error) {
      try {
        externalFileSessions.discardCache({
          sessionId: record.id,
          remotePath: record.remotePath,
          machineId: record.machineId
        });
      } catch {}
      return externalFileResult(error, "无法使用本机应用打开文件");
    }
  });

  ipcMain.handle("orbit:external-file-read", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      const upload = externalFileSessions.prepareExternalUpload(payload);
      return {
        ok: true,
        sessionId: upload.session.id,
        localPath: upload.localPath,
        remotePath: upload.session.remotePath,
        machineId: upload.session.machineId,
        size: upload.size,
        changed: true,
        sha256: upload.expectedSha256,
        contentBase64: upload.bytes.toString("base64")
      };
    } catch (error) {
      if (error?.code === "EXTERNAL_FILE_UNCHANGED") {
        return {
          ...externalFileResult(error, "本地文件尚未修改"),
          unchanged: true
        };
      }
      return externalFileResult(error, "无法读取外部修改");
    }
  });

  ipcMain.handle("orbit:external-file-commit", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      const result = externalFileSessions.commitSession(payload, {
        sha256: payload?.sha256,
        remoteMtime: payload?.remoteMtime
      });
      return { ok: true, sessionId: payload.sessionId, ...result };
    } catch (error) {
      return externalFileResult(error, "无法确认外部文件回写");
    }
  });

  ipcMain.handle("orbit:external-upload-begin", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const input = payload && typeof payload === "object" ? payload : {};
    try {
      return await externalUploadCoordinator.begin({
        sessionId: input.sessionId,
        machineId: input.machineId,
        remotePath: input.remotePath,
        uploadId: input.uploadId,
        chunkSize: input.chunkSize
      });
    } catch (error) {
      return externalFileResult(error, "无法开始分块上传");
    }
  });

  ipcMain.handle("orbit:external-upload-chunk", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const input = payload && typeof payload === "object" ? payload : {};
    try {
      return await externalUploadCoordinator.appendChunk({
        sessionId: input.sessionId,
        machineId: input.machineId,
        remotePath: input.remotePath,
        uploadId: input.uploadId,
        offset: input.offset
      });
    } catch (error) {
      return externalFileResult(error, "远程分块写入失败");
    }
  });

  ipcMain.handle("orbit:external-upload-status", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const input = payload && typeof payload === "object" ? payload : {};
    try {
      return await externalUploadCoordinator.status({
        sessionId: input.sessionId,
        machineId: input.machineId,
        remotePath: input.remotePath,
        uploadId: input.uploadId
      });
    } catch (error) {
      return externalFileResult(error, "无法读取上传进度");
    }
  });

  ipcMain.handle("orbit:external-upload-finish", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const input = payload && typeof payload === "object" ? payload : {};
    try {
      return await externalUploadCoordinator.finish({
        sessionId: input.sessionId,
        machineId: input.machineId,
        remotePath: input.remotePath,
        uploadId: input.uploadId
      });
    } catch (error) {
      return externalFileResult(error, "无法完成分块上传");
    }
  });

  ipcMain.handle("orbit:external-upload-cancel", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const input = payload && typeof payload === "object" ? payload : {};
    try {
      return await externalUploadCoordinator.cancel({
        sessionId: input.sessionId,
        machineId: input.machineId,
        remotePath: input.remotePath,
        uploadId: input.uploadId
      });
    } catch (error) {
      return externalFileResult(error, "无法取消分块上传");
    }
  });

  ipcMain.handle("orbit:save-path", async (event, options = {}) => {
    if (!trustedSender(event)) return { canceled: true, error: "unauthorized" };
    const result = await dialog.showSaveDialog(mainWindow, {
      title: typeof options.title === "string" ? options.title : "保存文件",
      defaultPath: typeof options.defaultName === "string"
        ? options.defaultName
        : "orbitdesk-download"
    });
    if (result.canceled || !result.filePath) return { canceled: true };
    return {
      canceled: false,
      filePath: result.filePath,
      name: path.basename(result.filePath)
    };
  });

  ipcMain.handle("orbit:file-read", (event, filePath) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const target = String(filePath || "");
    if (!target || !canReadPath(target)) {
      return { ok: false, error: "仅允许读取本次通过文件对话框授权的文件" };
    }
    try {
      const stats = fs.statSync(target);
      if (!stats.isFile()) return { ok: false, error: "目标不是普通文件" };
      if (stats.size > 5 * 1024 * 1024) {
        return { ok: false, error: "文件大小不能超过 5 MB" };
      }
      return {
        ok: true,
        content: fs.readFileSync(target, "utf8")
      };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:show-item", (event, itemPath) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const target = String(itemPath || "");
    if (!target || !fs.existsSync(target)) {
      return { ok: false, error: "路径不存在" };
    }
    let resolved = "";
    try {
      resolved = fs.realpathSync(target);
    } catch {
      return { ok: false, error: "路径不可访问" };
    }
    const allowedExternal = externalFileSessions.listSessions()
      .some((session) => session.localPath === resolved);
    if (!canReadPath(resolved) && !allowedExternal) {
      return { ok: false, error: "仅允许显示已授权的文件" };
    }
    shell.showItemInFolder(resolved);
    return { ok: true };
  });

  ipcMain.handle("orbit:window-minimize", (event) => {
    if (!trustedSender(event)) return false;
    mainWindow.minimize();
    return true;
  });

  ipcMain.handle("orbit:window-toggle-maximize", (event) => {
    if (!trustedSender(event)) return false;
    if (mainWindow.isMaximized()) mainWindow.unmaximize();
    else mainWindow.maximize();
    return true;
  });

  ipcMain.handle("orbit:window-close", (event) => {
    if (!trustedSender(event)) return false;
    mainWindow.close();
    return true;
  });

  ipcMain.handle("orbit:terminal-open", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    if (!localService || !serviceOpen || !terminalHost) {
      return { ok: false, error: "本地服务尚未启动" };
    }
    let snapshot;
    try {
      snapshot = typeof localService.privateRequest === "function"
        ? localService.privateRequest({ type: "node-get", id: payload.machineId })
        : { ok: false };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
    if (snapshot?.locked) {
      return {
        ok: false,
        code: "WORKSPACE_LOCKED",
        error: WORKSPACE_LOCKED_ERROR
      };
    }
    const machine = snapshot?.machine;
    if (!machine) {
      return { ok: false, error: "节点不存在或尚未加载" };
    }
    let containerId = "";
    if (payload.containerId !== undefined && payload.containerId !== null && payload.containerId !== "") {
      containerId = String(payload.containerId).trim();
      if (!/^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$/.test(containerId) || containerId.includes("..")) {
        return { ok: false, error: "容器标识无效" };
      }
    }
    const remoteCommand = containerId
      ? `if docker info >/dev/null 2>&1; then exec docker exec -it ${shellSingleQuote(containerId)} sh; else exec sudo -n docker exec -it ${shellSingleQuote(containerId)} sh; fi`
      : "";
    try {
      const opened = await terminalHost.open(
        machine,
        {
          cols: payload.cols,
          rows: payload.rows
        },
        payload.sessionId,
        { remoteCommand }
      );
      return {
        ...opened,
        shellHint: String(machine.loginShell || "")
      };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.on("orbit:terminal-input", (event, sessionId, data) => {
    if (!trustedSender(event) || !terminalHost) return;
    terminalHost.input(String(sessionId || ""), data);
  });

  ipcMain.on("orbit:terminal-resize", (event, sessionId, cols, rows) => {
    if (!trustedSender(event) || !terminalHost) return;
    terminalHost.resize(String(sessionId || ""), cols, rows);
  });

  ipcMain.on("orbit:terminal-ack", (event, sessionId, bytes) => {
    if (!trustedSender(event) || !terminalHost) return;
    const size = Number(bytes);
    if (!Number.isFinite(size) || size <= 0) return;
    terminalHost.ack?.(String(sessionId || ""), Math.min(size, 16 * 1024 * 1024));
  });

  ipcMain.handle("orbit:terminal-close", (event, sessionId) => {
    if (!trustedSender(event) || !terminalHost) return false;
    return terminalHost.close(String(sessionId || ""));
  });

  ipcMain.handle("orbit:browser-open", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    if (!localService || !serviceOpen) {
      return { ok: false, error: "本地服务尚未启动" };
    }
    if (isWorkspaceLocked()) {
      return {
        ok: false,
        code: "WORKSPACE_LOCKED",
        error: WORKSPACE_LOCKED_ERROR
      };
    }
    try {
      return await ensureServerBrowserManager().open(payload);
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:browser-open-external", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    return openExternalBrowserForMachine(
      String(payload.machineId || ""),
      payload.initialUrl || ""
    );
  });

  ipcMain.handle("orbit:browser-external-info", (event) => {
    if (!trustedSender(event)) {
      return { available: false, browser: null, error: "unauthorized" };
    }
    try {
      return ensureExternalBrowserManager().info();
    } catch (error) {
      return {
        available: false,
        browser: null,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:browser-close", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const embedded = Boolean(browserManager?.closeMachine(payload.machineId));
    const external = await Promise.resolve(
      externalBrowserManager?.closeMachine(payload.machineId)
    ).catch(() => false);
    return { ok: true, closed: embedded || Boolean(external) };
  });

  ipcMain.handle("orbit:browser-list", (event) => {
    if (!trustedSender(event)) return [];
    const embedded = (browserManager?.list?.() || []).map((entry) => ({
      ...entry,
      mode: "embedded"
    }));
    const external = externalBrowserManager?.list?.() || [];
    return [...embedded, ...external];
  });

  ipcMain.on("orbit:browser-window", (event, action) => {
    if (!browserManager) return;
    browserManager.handleWindowAction(event.sender, String(action || ""));
  });

  ipcMain.handle("orbit:browser-shell-external-info", (event) => {
    const machineId = browserManager?.machineIdForWebContents?.(event.sender) || "";
    if (!machineId) {
      return { available: false, browser: null, error: "unauthorized" };
    }
    try {
      return ensureExternalBrowserManager().info();
    } catch (error) {
      return {
        available: false,
        browser: null,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:browser-shell-open-external", async (event, payload = {}) => {
    const machineId = browserManager?.machineIdForWebContents?.(event.sender) || "";
    if (!machineId) return { ok: false, error: "unauthorized" };
    return openExternalBrowserForMachine(
      machineId,
      payload?.url || ""
    );
  });

  ipcMain.handle("orbit:tunnel-start", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    if (!localService || !serviceOpen) {
      return { ok: false, error: "本地服务尚未启动" };
    }
    if (isWorkspaceLocked()) {
      return {
        ok: false,
        code: "WORKSPACE_LOCKED",
        error: WORKSPACE_LOCKED_ERROR
      };
    }
    try {
      const tunnelId = String(payload.id || "").trim();
      const machineId = String(payload.machineId || "").trim();
      if (!tunnelId || !machineId) {
        return { ok: false, error: "缺少端口映射或节点标识" };
      }
      const machine = getPrivateMachine(machineId);
      const entry = await ensureTunnelManager().openForward(
        machineId,
        {
          id: `forward:${tunnelId}`,
          machineId,
          localPort: payload.localPort,
          remoteHost: payload.remoteHost,
          remotePort: payload.remotePort
        },
        machine,
        { timeoutMs: 15000 }
      );
      return { ok: true, entry };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:tunnel-stop", async (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const tunnelId = String(payload.id || payload.tunnelId || "").trim();
    if (!tunnelId) return { ok: false, error: "缺少端口映射标识" };
    try {
      const closed = await ensureTunnelManager().close(`forward:${tunnelId}`);
      return { ok: true, closed };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:tunnel-list", (event) => {
    if (!trustedSender(event)) return [];
    return (tunnelManager?.list?.() || []).filter(
      (entry) => entry.type === "local" && String(entry.id).startsWith("forward:")
    );
  });

  ipcMain.handle("orbit:components-status", (event) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      return { ok: true, ...componentStatusSnapshot() };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-verify", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      const manager = ensureComponentManager();
      const key = String(payload?.key || "").trim();
      const result = key
        ? manager.verifyInstalled(key)
        : manager.verifyAllInstalled();
      return { ok: Boolean(result.ok), ...result };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-import-manifest", async (event) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const result = await dialog.showOpenDialog(mainWindow, {
      title: "导入 OrbitDesk 离线组件清单",
      properties: ["openFile", "multiSelections"],
      filters: [
        { name: "组件清单", extensions: ["json"] },
        { name: "所有文件", extensions: ["*"] }
      ]
    });
    if (result.canceled || !result.filePaths.length) return { ok: false, canceled: true };
    try {
      const manager = ensureComponentManager();
      const bundle = buildImportedComponentBundle(result.filePaths, {
        verifyManifestSignature: (manifest) =>
          manager.verifyManifestSignature(manifest)
      });
      const storedComponents = bundle.components.map((item) => {
        const stored = {
          key: item.key,
          name: item.name,
          version: item.version,
          archive: item.archive,
          target: item.target,
          sha256: item.sha256,
          sourceUrl: item.sourceUrl,
          description: item.description
        };
        if (typeof item.signatureStatus === "string") {
          stored.signatureStatus = item.signatureStatus;
        }
        if (item.signatureExpiresAt) {
          stored.signatureExpiresAt = item.signatureExpiresAt;
        }
        if (item.signatureReason) {
          stored.signatureReason = item.signatureReason;
        }
        if (item.signatureManifestHash) {
          stored.signatureManifestHash = item.signatureManifestHash;
        }
        if (item.signedManifest?.signature) {
          stored.signature = item.signedManifest.signature;
        }
        return stored;
      });
      const storedManifest = {
        version: 1,
        source: bundle.sources.map((item) => item.name).join(", "),
        components: storedComponents
      };
      const token = crypto.randomUUID();
      componentManifests.set(token, {
        manifest: storedManifest,
        sources: bundle.components.map((item) => ({
          manifestPath: item.sourceManifestPath || result.filePaths[0],
          manifestHash: bundle.manifestHashes?.[item.key] || "",
          sourceRaw: item.sourceRaw || "",
          signatureRaw: item.signatureRaw,
          signatureKind: item.signatureKind || "none",
          componentKey: item.key,
          signatureStatus: item.signatureStatus || "unsigned"
        })),
        componentRoots: bundle.componentRoots,
        importedAt: Date.now()
      });
      pruneComponentManifests();
      return {
        ok: true,
        token,
        name: bundle.sources.length === 1
          ? bundle.sources[0].name
          : `${bundle.sources.length} 个来源`,
        source: storedManifest.source,
        sources: bundle.sources,
        warnings: bundle.warnings,
        components: bundle.components.map((item) => ({
          key: item.key,
          name: item.name,
          version: item.version,
          target: item.target,
          sha256: item.sha256,
          archive: path.basename(item.archive),
          description: item.description,
          sourceName: item.sourceName,
          signatureStatus: item.signatureStatus,
          signatureExpiresAt: item.signatureExpiresAt || null,
          signatureReason: item.signatureReason || "",
          signatureManifestHash: item.signatureManifestHash || "",
          revoked: item.signatureStatus === "revoked"
        }))
      };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-trusted-keys", (event) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      const trust = ensureComponentManager().listTrustedKeys();
      if (trust.storeError) {
        return { ok: false, error: trust.storeError };
      }
      return {
        ok: true,
        ...trust
      };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-add-trusted-key", async (event) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const result = await dialog.showOpenDialog(mainWindow, {
      title: "导入受信任的 Ed25519 组件公钥",
      properties: ["openFile"],
      filters: [
        { name: "Ed25519 公钥", extensions: ["pem", "pub", "key"] },
        { name: "所有文件", extensions: ["*"] }
      ]
    });
    if (result.canceled || !result.filePaths.length) {
      return { ok: false, canceled: true };
    }
    const publicKeyPath = result.filePaths[0];
    try {
      const stats = fs.lstatSync(publicKeyPath);
      if (stats.isSymbolicLink() || !stats.isFile() ||
          stats.size <= 0 || stats.size > 32 * 1024) {
        throw new Error("公钥文件必须是不超过 32 KB 的普通 PEM 文件");
      }
      const publicKeyPem = fs.readFileSync(publicKeyPath, "utf8");
      const added = ensureComponentManager().addTrustedKey(publicKeyPem, {
        label: path.basename(publicKeyPath)
      });
      return {
        ok: true,
        ...added
      };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-remove-trusted-key", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      return {
        ok: true,
        ...ensureComponentManager().removeTrustedKey(
          String(payload?.keyId || "")
        )
      };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-revocations", (event) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      return {
        ok: true,
        ...ensureComponentManager().listRevocations()
      };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-add-revocation", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      return {
        ok: true,
        ...ensureComponentManager().addRevocation({
          keyId: payload?.keyId,
          manifestHash: payload?.manifestHash,
          reason: payload?.reason,
          expiresAt: payload?.expiresAt
        })
      };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-remove-revocation", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      return {
        ok: true,
        ...ensureComponentManager().removeRevocation({
          keyId: payload?.keyId,
          manifestHash: payload?.manifestHash
        })
      };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-install", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const entry = componentManifests.get(String(payload.token || ""));
    if (!entry) {
      return { ok: false, error: "组件清单已失效，请重新导入" };
    }
    try {
      const keys = Array.isArray(payload.keys) ? payload.keys.map(String) : [];
      if (!keys.length) return { ok: false, error: "请选择要安装的组件" };
      const bundleSources = (entry.sources || []).filter((item) =>
        !item.componentKey || keys.includes(item.componentKey)
      );
      for (const bundleSource of bundleSources) {
        if (!path.isAbsolute(String(bundleSource.manifestPath || ""))) {
          return {
            ok: false,
            error: "清单来源已不可读取，请重新导入",
            signatureStatus: "invalid",
            signatureReason: "清单来源不可读取"
          };
        }
        let sourceRaw;
        let parsedSource;
        try {
          const sourceStats = fs.lstatSync(bundleSource.manifestPath);
          if (sourceStats.isSymbolicLink() || !sourceStats.isFile() ||
              sourceStats.size <= 0 || sourceStats.size > 1024 * 1024) {
            throw new Error("not regular file");
          }
          sourceRaw = fs.readFileSync(bundleSource.manifestPath, "utf8");
          parsedSource = JSON.parse(sourceRaw);
        } catch {
          return {
            ok: false,
            error: "清单来源已不可读取，请重新导入",
            signatureStatus: "invalid",
            signatureReason: "清单来源不可读取"
          };
        }
        if (sourceRaw !== bundleSource.sourceRaw) {
          return {
            ok: false,
            error: "清单在导入后被修改，请重新导入并验证签名",
            signatureStatus: "invalid",
            signatureReason: "清单内容已变更"
          };
        }
        if (bundleSource.signatureStatus === "unsigned") {
          if (parsedSource?.signature !== undefined &&
              parsedSource?.signature !== null) {
            return {
              ok: false,
              error: "清单在导入后被新增签名，请重新导入并验证",
              signatureStatus: "invalid",
              signatureReason: "清单签名状态已变更"
            };
          }
          let hasSidecar = false;
          for (const suffix of [".sig.json", ".sig"]) {
            if (fs.existsSync(`${bundleSource.manifestPath}${suffix}`)) {
              hasSidecar = true;
              break;
            }
          }
          if (hasSidecar) {
            return {
              ok: false,
              error: "清单在导入后被新增签名附件，请重新导入并验证",
              signatureStatus: "invalid",
              signatureReason: "清单签名状态已变更"
            };
          }
          const unsignedVerification = ensureComponentManager()
            .verifyManifestSignature(parsedSource);
          if (unsignedVerification.status === "revoked" ||
              unsignedVerification.status === "invalid") {
            return {
              ok: false,
              error: unsignedVerification.message,
              signatureStatus: unsignedVerification.status,
              signatureReason: unsignedVerification.reason
            };
          }
          continue;
        }
        let currentManifest = parsedSource;
        if (parsedSource?.signature === undefined ||
            parsedSource?.signature === null) {
          let foundSidecar = false;
          for (const suffix of [".sig.json", ".sig"]) {
            const signaturePath =
              `${bundleSource.manifestPath}${suffix}`;
            if (!fs.existsSync(signaturePath)) continue;
            foundSidecar = true;
            if (bundleSource.signatureKind !== "sidecar") {
              return {
                ok: false,
                error: "签名附件在导入后被新增，请重新导入并验证",
                signatureStatus: "invalid",
                signatureReason: "签名来源已变更"
              };
            }
            let sidecarRaw = "";
            try {
              const sidecarStats = fs.lstatSync(signaturePath);
              if (sidecarStats.isSymbolicLink() || !sidecarStats.isFile() ||
                  sidecarStats.size <= 0 || sidecarStats.size > 64 * 1024) {
                return {
                  ok: false,
                  error: "签名附件已损坏，请重新导入并验证",
                  signatureStatus: "invalid",
                  signatureReason: "签名附件不可读取"
                };
              }
              sidecarRaw = fs.readFileSync(signaturePath, "utf8");
            } catch {
              return {
                ok: false,
                error: "签名附件已损坏，请重新导入并验证",
                signatureStatus: "invalid",
                signatureReason: "签名附件不可读取"
              };
            }
            if (sidecarRaw !== bundleSource.signatureRaw) {
              return {
                ok: false,
                error: "签名附件在导入后被修改，请重新导入并验证",
                signatureStatus: "invalid",
                signatureReason: "签名内容已变更"
              };
            }
            try {
              const sidecar = JSON.parse(sidecarRaw);
              currentManifest = {
                ...parsedSource,
                signature: sidecar && typeof sidecar === "object" &&
                    !Array.isArray(sidecar)
                  ? sidecar
                  : { invalid: true }
              };
            } catch {
              currentManifest = {
                ...parsedSource,
                signature: { invalid: true }
              };
            }
            break;
          }
          if (!foundSidecar &&
              bundleSource.signatureKind === "sidecar") {
            return {
              ok: false,
              error: "签名附件在导入后丢失，请重新导入并验证",
              signatureStatus: "invalid",
              signatureReason: "签名附件缺失"
            };
          }
        } else if (bundleSource.signatureKind !== "inline") {
          return {
            ok: false,
            error: "清单在导入后被改为内嵌签名，请重新导入并验证",
            signatureStatus: "invalid",
            signatureReason: "签名来源已变更"
          };
        } else {
          if (bundleSource.signatureRaw === null) {
            return {
              ok: false,
              error: "内嵌签名在导入后被修改，请重新导入并验证",
              signatureStatus: "invalid",
              signatureReason: "签名内容已变更"
            };
          }
          const inlineRaw = JSON.stringify(parsedSource.signature);
          if (inlineRaw !== bundleSource.signatureRaw) {
            return {
              ok: false,
              error: "内嵌签名在导入后被修改，请重新导入并验证",
              signatureStatus: "invalid",
              signatureReason: "签名内容已变更"
            };
          }
        }
        if (parsedSource?.signature === undefined ||
            parsedSource?.signature === null) {
          const expectedSignatureKind =
            bundleSource.signatureKind || "none";
          if (expectedSignatureKind === "inline") {
            return {
              ok: false,
              error: "内嵌签名在导入后丢失，请重新导入并验证",
              signatureStatus: "invalid",
              signatureReason: "签名内容缺失"
            };
          }
        }
        const expectedHash = String(bundleSource.manifestHash || "").toLowerCase();
        if (expectedHash) {
          const currentHash = ensureComponentManager().manifestHash(currentManifest);
          if (currentHash !== expectedHash) {
            return {
              ok: false,
              error: "清单或签名在导入后被修改，请重新导入并验证",
              signatureStatus: "invalid",
              signatureReason: "清单或签名内容已变更"
            };
          }
        }
        const verification = ensureComponentManager()
          .verifyManifestSignature(currentManifest);
        if (["revoked", "expired", "invalid", "untrusted"].includes(
          verification.status
        )) {
          return {
            ok: false,
            error: verification.message,
            signatureStatus: verification.status,
            signatureReason: verification.reason
          };
        }
        if (bundleSource.signatureStatus === "verified" &&
            verification.status !== "verified") {
          return {
            ok: false,
            error: verification.message,
            signatureStatus: verification.status,
            signatureReason: verification.reason
          };
        }
      }
      const result = ensureComponentManager().install(entry.manifest, {
        archiveRoot: entry.archiveRoot,
        componentRoots: entry.componentRoots,
        keys
      });
      return { ok: true, ...result, status: componentStatusSnapshot() };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-rollback", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      const result = ensureComponentManager().rollback(String(payload.key || ""));
      return { ok: true, ...result, status: componentStatusSnapshot() };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-remove", (event, payload = {}) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    try {
      const key = String(payload.key || "");
      const result = ensureComponentManager().remove(key);
      componentManifests.clear();
      return { ok: true, ...result, status: componentStatusSnapshot() };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error)
      };
    }
  });

  ipcMain.handle("orbit:components-open-folder", (event) => {
    if (!trustedSender(event)) return { ok: false, error: "unauthorized" };
    const directory = componentDataDirectory();
    fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
    return shell.openPath(directory).then((error) => ({
      ok: !error,
      error: error || ""
    }));
  });

  ipcMain.on("orbit:legacy-storage-get", (event) => {
    let data = {};
    if (mainWindow &&
        !mainWindow.isDestroyed() &&
        event.sender === mainWindow.webContents &&
        pendingLegacyStorage) {
      data = pendingLegacyStorage;
      pendingLegacyStorage = null;
      try {
        fs.rmSync(
          path.join(app.getPath("userData"), "legacy-file-storage.json"),
          { force: true }
        );
      } catch {}
    }
    event.returnValue = data;
  });
}

function configureSession() {
  session.defaultSession.setPermissionRequestHandler((_contents, _permission, callback) => {
    callback(false);
  });
}

function setApplicationIcon() {
  if (process.platform !== "darwin" || !app.dock) return;
  const candidates = [
    path.join(process.resourcesPath, "icon.icns"),
    path.join(projectRoot(), "assets/icon.icns")
  ];
  const iconPath = candidates.find((candidate) => fs.existsSync(candidate));
  if (!iconPath) return;
  const icon = nativeImage.createFromPath(iconPath);
  if (!icon.isEmpty()) app.dock.setIcon(icon);
}

const singleInstanceLock = app.requestSingleInstanceLock();
if (!singleInstanceLock) {
  app.quit();
} else {
  app.on("second-instance", () => {
    if (!mainWindow || mainWindow.isDestroyed()) createMainWindow();
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  });

  app.whenReady().then(async () => {
    nativeTheme.themeSource = "dark";
    loadConfig();
    configureSession();
    registerRendererProtocol();
    registerIpc();
    buildMenu();
    try {
      await startService(config.gmServerPort);
    } catch (error) {
      try {
        const logDir = path.join(app.getPath("userData"), "logs");
        fs.mkdirSync(logDir, { recursive: true });
        fs.appendFileSync(
          path.join(logDir, "main.log"),
          `${new Date().toISOString()} service-start-failed ${error?.stack || error}\n`
        );
      } catch {}
    }
    await captureLegacyFileStorage();
    setApplicationIcon();
    createMainWindow();
    if (legacyStorageMigrationWindow) {
      legacyStorageMigrationWindow.destroy();
      legacyStorageMigrationWindow = null;
    }

    app.on("activate", () => {
      if (!mainWindow || mainWindow.isDestroyed()) createMainWindow();
      mainWindow.show();
      mainWindow.focus();
    });
  });

  app.on("window-all-closed", () => {
    if (process.platform !== "darwin") app.quit();
  });

  app.on("before-quit", async (event) => {
    if (quitting) return;
    event.preventDefault();
    quitting = true;
    if (externalBrowserManager) {
      await Promise.resolve(externalBrowserManager.closeAll()).catch(() => {});
      externalBrowserManager = null;
    }
    if (browserManager) {
      await Promise.resolve(browserManager.closeAll()).catch(() => {});
      browserManager = null;
    }
    if (serviceOpen) await stopService().catch(() => {});
    if (terminalHost) {
      try {
        terminalHost.closeAll?.();
      } catch {}
      terminalHost = null;
    }
    try {
      externalFileSessions.clearAll?.();
    } catch {}
    if (tunnelManager) {
      await tunnelManager.closeAll().catch(() => {});
      tunnelManager = null;
    }
    app.quit();
  });
}

process.on("uncaughtException", (error) => {
  try {
    const logDir = path.join(app.getPath("userData"), "logs");
    fs.mkdirSync(logDir, { recursive: true });
    fs.appendFileSync(
      path.join(logDir, "main.log"),
      `${new Date().toISOString()} ${error.stack || error.message}\n`,
      "utf8"
    );
  } catch {}
});

process.on("unhandledRejection", (reason) => {
  try {
    const logDir = path.join(app.getPath("userData"), "logs");
    fs.mkdirSync(logDir, { recursive: true });
    const detail = reason && reason.stack ? reason.stack : String(reason);
    fs.appendFileSync(
      path.join(logDir, "main.log"),
      `${new Date().toISOString()} unhandled-rejection ${detail}\n`,
      "utf8"
    );
  } catch {}
});
