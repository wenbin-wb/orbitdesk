const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { normalizeBrowserUrl } = require("./server-browser.cjs");
const { createAppError } = require("./shared/errors.cjs");

const PROFILE_ROOT_NAME = "external-browser-profiles";
const TUNNEL_PREFIX = "external-browser:";
const DEFAULT_MAX_BROWSERS = 4;

function externalBrowserError(code, message) {
  return createAppError(code, message);
}

function expandHome(value, homeDirectory) {
  const raw = String(value || "").trim();
  if (!raw) return "";
  if (raw === "~") return homeDirectory;
  if (raw.startsWith("~/") || raw.startsWith("~\\")) {
    return path.join(homeDirectory, raw.slice(2));
  }
  return raw;
}

function browserCandidates(options = {}) {
  const platform = options.platform || process.platform;
  const homeDirectory = options.homeDirectory || os.homedir();
  const env = options.env || process.env;
  const candidates = [];
  const override = expandHome(env.ORBITDESK_CHROME_PATH, homeDirectory);
  if (override) {
    candidates.push({
      id: "custom",
      name: "Chrome",
      executable: override
    });
  }
  if (platform === "darwin") {
    const roots = ["/Applications", path.join(homeDirectory, "Applications")];
    const definitions = [
      {
        id: "chrome",
        name: "Google Chrome",
        app: "Google Chrome.app",
        executable: "Google Chrome"
      },
      {
        id: "edge",
        name: "Microsoft Edge",
        app: "Microsoft Edge.app",
        executable: "Microsoft Edge"
      },
      {
        id: "chromium",
        name: "Chromium",
        app: "Chromium.app",
        executable: "Chromium"
      },
      {
        id: "brave",
        name: "Brave",
        app: "Brave Browser.app",
        executable: "Brave Browser"
      }
    ];
    for (const definition of definitions) {
      for (const root of roots) {
        candidates.push({
          id: definition.id,
          name: definition.name,
          executable: path.join(
            root,
            definition.app,
            "Contents",
            "MacOS",
            definition.executable
          )
        });
      }
    }
    return candidates;
  }
  if (platform === "win32") {
    const roots = [
      env.PROGRAMFILES,
      env["PROGRAMFILES(X86)"],
      env.LOCALAPPDATA
    ].filter(Boolean);
    const definitions = [
      ["chrome", "Google Chrome", ["Google", "Chrome", "Application", "chrome.exe"]],
      ["edge", "Microsoft Edge", ["Microsoft", "Edge", "Application", "msedge.exe"]],
      ["chromium", "Chromium", ["Chromium", "Application", "chrome.exe"]],
      ["brave", "Brave", ["BraveSoftware", "Brave-Browser", "Application", "brave.exe"]]
    ];
    for (const [id, name, parts] of definitions) {
      for (const root of roots) {
        candidates.push({
          id,
          name,
          executable: path.join(root, ...parts)
        });
      }
    }
    return candidates;
  }
  const definitions = [
    ["chrome", "Google Chrome", ["/usr/bin/google-chrome", "/usr/bin/google-chrome-stable", "/opt/google/chrome/chrome"]],
    ["chromium", "Chromium", ["/usr/bin/chromium", "/usr/bin/chromium-browser", "/snap/bin/chromium"]],
    ["edge", "Microsoft Edge", ["/usr/bin/microsoft-edge", "/usr/bin/microsoft-edge-stable"]],
    ["brave", "Brave", ["/usr/bin/brave-browser", "/usr/bin/brave"]]
  ];
  for (const [id, name, paths] of definitions) {
    for (const executable of paths) {
      candidates.push({ id, name, executable });
    }
  }
  return candidates;
}

function findInstalledBrowser(options = {}) {
  const fsImpl = options.fsImpl || fs;
  const candidates = Array.isArray(options.candidates)
    ? options.candidates
    : browserCandidates(options);
  const seen = new Set();
  for (const candidate of candidates) {
    const raw = String(candidate?.executable || "").trim();
    if (!raw) continue;
    const executable = path.resolve(raw);
    if (seen.has(executable)) continue;
    seen.add(executable);
    try {
      if (!fsImpl.statSync(executable).isFile()) continue;
    } catch {
      continue;
    }
    return {
      id: String(candidate.id || "chrome"),
      name: String(candidate.name || "Chrome"),
      executable
    };
  }
  return null;
}

function profileDirectoryFor(userDataDirectory, machineId) {
  const root = String(userDataDirectory || "").trim();
  const id = String(machineId || "").trim();
  if (!root) throw new Error("缺少应用用户数据目录");
  if (!id) throw new Error("缺少节点标识");
  const digest = crypto
    .createHash("sha256")
    .update(id)
    .digest("hex")
    .slice(0, 16);
  return path.join(path.resolve(root), PROFILE_ROOT_NAME, digest);
}

function ensureProfileDirectory(userDataDirectory, machineId, fsImpl = fs) {
  const root = path.join(path.resolve(String(userDataDirectory || "")), PROFILE_ROOT_NAME);
  const directory = profileDirectoryFor(userDataDirectory, machineId);
  fsImpl.mkdirSync(root, { recursive: true, mode: 0o700 });
  let stats = null;
  try {
    stats = fsImpl.lstatSync(directory);
  } catch (error) {
    if (error?.code !== "ENOENT") throw error;
  }
  if (stats) {
    if (stats.isSymbolicLink() || !stats.isDirectory()) {
      throw externalBrowserError(
        "CHROME_PROFILE_UNSAFE",
        "本机 Chrome 的节点 Profile 路径不是安全目录"
      );
    }
  } else {
    fsImpl.mkdirSync(directory, { recursive: true, mode: 0o700 });
  }
  try {
    fsImpl.chmodSync(directory, 0o700);
  } catch {}
  return directory;
}

function removeProfileDirectory(userDataDirectory, machineId, fsImpl = fs) {
  const baseDirectory = String(userDataDirectory || "").trim();
  if (!baseDirectory) throw new Error("缺少应用用户数据目录");
  const root = path.join(path.resolve(baseDirectory), PROFILE_ROOT_NAME);
  const directory = profileDirectoryFor(userDataDirectory, machineId);
  if (!directory.startsWith(`${root}${path.sep}`)) {
    throw new Error("拒绝清理 Profile 根目录之外的路径");
  }
  fsImpl.rmSync(directory, { recursive: true, force: true });
  return true;
}

function buildChromeArguments(options = {}) {
  const proxyPort = Number(options.proxyPort);
  if (!Number.isInteger(proxyPort) || proxyPort < 1 || proxyPort > 65535) {
    throw new Error("本机 Chrome 的 SOCKS 端口无效");
  }
  const profileDirectory = String(options.profileDirectory || "").trim();
  if (!profileDirectory) throw new Error("缺少本机 Chrome 的节点 Profile 目录");
  const args = [
    `--user-data-dir=${profileDirectory}`,
    `--proxy-server=socks5://127.0.0.1:${proxyPort}`,
    "--proxy-bypass-list=<-loopback>",
    "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
    "--disable-quic",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-sync",
    "--disable-background-networking",
    "--disable-background-mode"
  ];
  const initialUrl = normalizeBrowserUrl(options.initialUrl || "");
  if (initialUrl) args.push(initialUrl);
  return args;
}

function createExternalBrowserManager(options = {}) {
  const tunnelManager = options.tunnelManager;
  const getMachine = options.getMachine;
  const userDataDirectory = options.userDataDirectory;
  if (!tunnelManager || typeof getMachine !== "function" || !userDataDirectory) {
    throw new Error("本机 Chrome 管理器缺少必要依赖");
  }
  const fsImpl = options.fsImpl || fs;
  const spawnImpl = options.spawnImpl || spawn;
  const maxBrowsers = Number.isInteger(Number(options.maxBrowsers)) &&
    Number(options.maxBrowsers) > 0
    ? Number(options.maxBrowsers)
    : DEFAULT_MAX_BROWSERS;
  const findBrowser = typeof options.findBrowser === "function"
    ? options.findBrowser
    : () => findInstalledBrowser({
        fsImpl,
        platform: options.platform,
        env: options.env,
        homeDirectory: options.homeDirectory,
        candidates: options.candidates
      });
  const notify = typeof options.onEvent === "function"
    ? options.onEvent
    : () => {};
  const entries = new Map();
  const pendingByMachine = new Map();
  const pendingPromises = new Set();
  let lifecycleGeneration = 0;
  let closed = false;

  function browserInfo(browser) {
    return browser
      ? { id: browser.id, name: browser.name }
      : null;
  }

  function info() {
    const browser = findBrowser();
    return {
      available: Boolean(browser),
      browser: browserInfo(browser)
    };
  }

  function resultFor(record, reused) {
    return {
      ok: true,
      mode: "external",
      reused: Boolean(reused),
      machineId: record.machineId,
      browserId: record.browser.id,
      browserName: record.browser.name,
      proxyPort: record.proxy.port
    };
  }

  function emit(type, record, extra = {}) {
    try {
      notify({
        type,
        machineId: record.machineId,
        browserId: record.browser.id,
        browserName: record.browser.name,
        ...extra
      });
    } catch {}
  }

  function markExited(record, code, signal, error = "") {
    if (record.exited) return;
    record.exited = true;
    record.exitCode = Number.isInteger(code) ? code : null;
    record.exitSignal = signal || null;
    for (const resolve of record.exitWaiters.splice(0)) resolve();
    if (entries.get(record.machineId) === record) {
      entries.delete(record.machineId);
    }
    Promise.resolve()
      .then(() => tunnelManager.close(record.tunnelId))
      .catch(() => {});
    if (!record.closing) {
      emit(
        error ? "spawn-error" : "closed",
        record,
        error
          ? { reason: "chrome-error", error: error?.message || String(error) }
          : { reason: "chrome-exited", code: record.exitCode, signal: record.exitSignal }
      );
    }
  }

  function terminateEntry(record) {
    if (record.termination) return record.termination;
    record.closing = true;
    record.termination = (async () => {
      await Promise.resolve()
        .then(() => tunnelManager.close(record.tunnelId))
        .catch(() => {});
      if (!record.exited) {
        try {
          record.child.kill("SIGTERM");
        } catch {}
        await new Promise((resolve) => {
          let settled = false;
          const finish = () => {
            if (settled) return;
            settled = true;
            clearTimeout(timer);
            resolve();
          };
          record.exitWaiters.push(finish);
          const timer = setTimeout(() => {
            try {
              record.child.kill("SIGKILL");
            } catch {}
            setTimeout(finish, 250);
          }, 1600);
          timer.unref?.();
        });
      }
      if (entries.get(record.machineId) === record) {
        entries.delete(record.machineId);
      }
    })();
    return record.termination;
  }

  if (typeof tunnelManager.on === "function") {
    tunnelManager.on("state", (entry) => {
      const id = String(entry?.id || "");
      if (!id.startsWith(TUNNEL_PREFIX)) return;
      const machineId = id.slice(TUNNEL_PREFIX.length);
      const record = entries.get(machineId);
      if (!record || record.closing || record.tunnelTerminated) return;
      const status = String(entry.status || "");
      if (status !== "error" && status !== "closed") return;
      record.tunnelTerminated = true;
      record.tunnelState = status;
      record.tunnelError = String(entry.error || "");
      emit("tunnel-error", record, {
        reason: "tunnel-error",
        error: record.tunnelError
      });
      void terminateEntry(record);
    });
  }

  async function pruneOldest() {
    while (entries.size >= maxBrowsers) {
      const oldest = entries.values().next().value;
      if (!oldest) break;
      await terminateEntry(oldest);
    }
  }

  function open(payload = {}) {
    const machineId = String(payload.machineId || "").trim();
    if (!machineId) {
      return Promise.reject(externalBrowserError("INVALID_ARGUMENT", "缺少节点标识"));
    }
    if (closed) {
      return Promise.reject(externalBrowserError("CHROME_ABORTED", "本机浏览器管理器已关闭"));
    }
    const existing = entries.get(machineId);
    if (existing && !existing.exited) {
      return Promise.resolve(resultFor(existing, true));
    }
    const pending = pendingByMachine.get(machineId);
    if (pending && pending.generation === lifecycleGeneration) {
      return pending.promise;
    }
    let initialUrl = "";
    try {
      initialUrl = normalizeBrowserUrl(payload.initialUrl || "");
    } catch (error) {
      return Promise.reject(error);
    }
    const browser = findBrowser();
    if (!browser) {
      return Promise.reject(externalBrowserError(
        "CHROME_NOT_FOUND",
        "未检测到本机 Chrome / Chromium / Edge；OrbitDesk 不会自动下载浏览器，请先自行安装"
      ));
    }
    const generation = lifecycleGeneration;
    const controller = new AbortController();
    let pendingEntry = null;
    const promise = (async () => {
      let machine = null;
      let proxy = null;
      let profileDirectory = "";
      let child = null;
      let record = null;
      try {
        machine = await getMachine(machineId);
        if (!machine) {
          throw externalBrowserError("MACHINE_NOT_FOUND", "节点不存在");
        }
        if (closed || generation !== lifecycleGeneration || controller.signal.aborted) {
          throw externalBrowserError("CHROME_ABORTED", "本机 Chrome 打开已取消");
        }
        await pruneOldest();
        if (closed || generation !== lifecycleGeneration || controller.signal.aborted) {
          throw externalBrowserError("CHROME_ABORTED", "本机 Chrome 打开已取消");
        }
        profileDirectory = ensureProfileDirectory(
          userDataDirectory,
          machineId,
          fsImpl
        );
        const tunnelId = `${TUNNEL_PREFIX}${machineId}`;
        proxy = await tunnelManager.openSocks(machineId, machine, {
          id: tunnelId,
          timeoutMs: 15000,
          signal: controller.signal
        });
        if (pendingEntry) {
          pendingEntry.proxy = proxy;
          pendingEntry.tunnelId = tunnelId;
        }
        if (closed || generation !== lifecycleGeneration || controller.signal.aborted) {
          throw externalBrowserError("CHROME_ABORTED", "本机 Chrome 打开已取消");
        }
        const args = buildChromeArguments({
          initialUrl,
          proxyPort: proxy.port,
          profileDirectory
        });
        try {
          child = spawnImpl(browser.executable, args, {
            stdio: "ignore",
            detached: false,
            shell: false
          });
        } catch (error) {
          throw externalBrowserError(
            "CHROME_SPAWN_FAILED",
            `无法启动本机 ${browser.name}：${error?.message || error}`
          );
        }
        let earlyExit = null;
        const onEarlyExit = (code, signal) => {
          earlyExit = { code, signal };
        };
        child.once("exit", onEarlyExit);
        await new Promise((resolve, reject) => {
          let settled = false;
          const finish = (error) => {
            if (settled) return;
            settled = true;
            clearTimeout(timer);
            if (error) reject(error);
            else resolve();
          };
          const timer = setTimeout(() => {
            finish(externalBrowserError(
              "CHROME_SPAWN_FAILED",
              `启动本机 ${browser.name} 超时`
            ));
          }, 6000);
          timer.unref?.();
          child.once("spawn", () => finish());
          child.once("error", (error) => finish(externalBrowserError(
            "CHROME_SPAWN_FAILED",
            `无法启动本机 ${browser.name}：${error?.message || error}`
          )));
        });
        child.removeListener("exit", onEarlyExit);
        if (earlyExit) {
          throw externalBrowserError(
            "CHROME_SPAWN_FAILED",
            `本机 ${browser.name} 启动后立即退出（退出码 ${earlyExit.code ?? "未知"}）`
          );
        }
        if (closed || generation !== lifecycleGeneration || controller.signal.aborted) {
          throw externalBrowserError("CHROME_ABORTED", "本机 Chrome 打开已取消");
        }
        record = {
          machineId,
          machine,
          browser,
          proxy,
          tunnelId,
          profileDirectory,
          child,
          startedAt: Date.now(),
          initialUrl,
          exited: false,
          exitCode: null,
          exitSignal: null,
          exitWaiters: [],
          closing: false,
          tunnelTerminated: false,
          tunnelState: "running",
          tunnelError: "",
          termination: null,
          closePromise: null
        };
        entries.set(machineId, record);
        child.once("exit", (code, signal) => {
          markExited(record, code, signal);
        });
        child.on("error", (error) => {
          markExited(record, null, null, error);
        });
        return resultFor(record, false);
      } catch (error) {
        if (child && !record) {
          try {
            child.kill("SIGTERM");
          } catch {}
        }
        if (proxy) {
          await Promise.resolve()
            .then(() => tunnelManager.close(`${TUNNEL_PREFIX}${machineId}`))
            .catch(() => {});
        }
        throw error;
      }
    })();
    pendingEntry = {
      machineId,
      generation,
      controller,
      promise,
      proxy: null,
      tunnelId: `${TUNNEL_PREFIX}${machineId}`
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

  function closeMachine(machineIdInput) {
    const machineId = String(machineIdInput || "");
    const pending = pendingByMachine.get(machineId);
    if (pending) pending.controller.abort();
    const record = entries.get(machineId);
    if (!record && !pending) return Promise.resolve(false);
    return (async () => {
      if (pending) {
        try {
          await pending.promise;
        } catch {}
      }
      const current = entries.get(machineId);
      if (current) await terminateEntry(current);
      return true;
    })();
  }

  async function closeAll() {
    closed = true;
    lifecycleGeneration += 1;
    for (const pending of pendingByMachine.values()) {
      pending.controller.abort();
    }
    const tasks = [
      ...[...entries.values()].map((record) => terminateEntry(record)),
      ...[...pendingPromises].map((promise) => promise.catch(() => {}))
    ];
    if (tasks.length) {
      await Promise.race([
        Promise.allSettled(tasks),
        new Promise((resolve) => {
          const timer = setTimeout(resolve, 2500);
          timer.unref?.();
        })
      ]);
    }
    entries.clear();
    pendingByMachine.clear();
    return true;
  }

  function list() {
    return [...entries.values()].map((record) => ({
      machineId: record.machineId,
      name: record.machine.name || record.machine.id || record.machineId,
      mode: "external",
      browserId: record.browser.id,
      browserName: record.browser.name,
      proxyPort: record.proxy.port,
      tunnelState: record.tunnelState || "running",
      tunnelError: record.tunnelError || ""
    }));
  }

  function removeProfile(machineId) {
    return removeProfileDirectory(
      userDataDirectory,
      String(machineId || ""),
      fsImpl
    );
  }

  return {
    info,
    open,
    list,
    closeMachine,
    closeAll,
    removeProfile
  };
}

module.exports = {
  PROFILE_ROOT_NAME,
  TUNNEL_PREFIX,
  browserCandidates,
  findInstalledBrowser,
  profileDirectoryFor,
  ensureProfileDirectory,
  removeProfileDirectory,
  buildChromeArguments,
  createExternalBrowserManager
};
