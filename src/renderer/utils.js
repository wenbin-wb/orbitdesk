(function (root, factory) {
  const api = factory(root);
  if (typeof module === "object" && module.exports) module.exports = api;
  if (root && typeof root === "object") root.OrbitUtils = api;
})(typeof window !== "undefined" ? window : globalThis, function (root) {
  "use strict";

  function escapeHtml(value) {
    return String(value ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function attr(value) {
    return escapeHtml(value);
  }

  function escapeRegExp(value) {
    return String(value ?? "").replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  }

  function formatBytes(value, options = {}) {
    const bytes = Number(value);
    if (!Number.isFinite(bytes) || bytes <= 0) {
      return options.fallback ?? "—";
    }
    const units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let size = bytes;
    let index = 0;
    while (size >= 1024 && index < units.length - 1) {
      size /= 1024;
      index += 1;
    }
    const digits = options.decimals !== undefined
      ? Math.max(0, Number(options.decimals) || 0)
      : (size >= 100 ? 0 : size >= 10 ? 1 : 2);
    return `${size.toFixed(digits)} ${units[index]}`;
  }

  function localeTag(explicitLocale) {
    if (explicitLocale) return explicitLocale;
    const lang = String(root?.document?.documentElement?.lang || "zh-CN").toLowerCase();
    return lang.startsWith("en") ? "en-US" : "zh-CN";
  }

  function formatDateTime(value, options = {}) {
    const timestamp = Number(value);
    const looksNumeric = typeof value === "number" ||
      value === null ||
      value === "" ||
      (typeof value === "string" && /^\d+$/.test(value.trim()));
    if (looksNumeric && !(Number.isFinite(timestamp) && timestamp > 0)) return "—";
    const date = looksNumeric ? new Date(timestamp) : new Date(value);
    if (Number.isNaN(date.getTime())) return "—";
    try {
      return new Intl.DateTimeFormat(options.locale || localeTag(), {
        ...(options.year ? { year: "numeric" } : {}),
        month: "2-digit",
        day: "2-digit",
        hour: "2-digit",
        minute: "2-digit",
        ...(options.seconds ? { second: "2-digit" } : {}),
        hour12: false
      }).format(date);
    } catch {
      return date.toLocaleString();
    }
  }

  function t(zh, en, options = {}) {
    if (typeof options.translate === "function") {
      const translated = options.translate(zh, en ?? zh);
      return translated ?? en ?? zh;
    }
    const lang = String(
      options.lang ||
      root?.document?.documentElement?.lang ||
      "zh-CN"
    ).toLowerCase();
    return lang.startsWith("en") ? (en ?? zh) : zh;
  }

  function normalizeRemotePath(value) {
    const raw = String(value ?? "").trim().replace(/\\/g, "/");
    if (!raw) return "/";
    const absolute = raw.startsWith("/");
    const parts = [];
    for (const part of raw.split("/")) {
      if (!part || part === ".") continue;
      if (part === "..") {
        if (parts.length) parts.pop();
        continue;
      }
      parts.push(part);
    }
    const joined = parts.join("/");
    return absolute ? `/${joined}`.replace(/\/+/g, "/") : joined || ".";
  }

  function joinRemotePath(directory, name) {
    const base = normalizeRemotePath(directory || "/").replace(/\/+$/, "");
    const leaf = String(name || "").replace(/^\/+/, "");
    return normalizeRemotePath(`${base}/${leaf}`);
  }

  function parentRemotePath(value) {
    const normalized = normalizeRemotePath(value);
    if (normalized === "/" || normalized === ".") return normalized;
    const parts = normalized.split("/").filter(Boolean);
    parts.pop();
    return normalized.startsWith("/") ? `/${parts.join("/")}` : parts.join("/") || ".";
  }

  function baseNameRemotePath(value) {
    const parts = normalizeRemotePath(value).split("/").filter(Boolean);
    return parts.pop() || "/";
  }

  function normalizeDisks(machine) {
    const clampPercent = (value) => {
      const numeric = Number(value);
      if (!Number.isFinite(numeric)) return null;
      return Math.min(100, Math.max(0, Math.round(numeric)));
    };
    const disks = Array.isArray(machine?.disks)
      ? machine.disks
          .map((disk) => {
            if (!disk || typeof disk !== "object") return null;
            const percent = clampPercent(disk.percent);
            if (percent === null) return null;
            const totalBytes = Number(disk.totalBytes);
            const usedBytes = Number(disk.usedBytes);
            const availableBytes = Number(disk.availableBytes);
            return {
              mount: String(disk.mount || "/").trim() || "/",
              device: String(disk.device || "").trim(),
              percent,
              totalBytes: Number.isFinite(totalBytes) && totalBytes > 0 ? totalBytes : 0,
              usedBytes: Number.isFinite(usedBytes) && usedBytes >= 0 ? usedBytes : 0,
              availableBytes: Number.isFinite(availableBytes) && availableBytes >= 0
                ? availableBytes
                : 0
            };
          })
          .filter(Boolean)
      : [];
    if (disks.length) return disks;
    const fallback = clampPercent(machine?.disk);
    const status = String(
      machine?.statusState || machine?.status || (machine?.online === false ? "offline" : "")
    ).toLowerCase();
    const offline = status === "offline" || status === "error" || machine?.online === false;
    if (fallback !== null && (!offline || fallback > 0)) {
      return [{
        mount: "/",
        device: "",
        percent: fallback,
        totalBytes: 0,
        usedBytes: 0,
        availableBytes: 0
      }];
    }
    return [];
  }

  function isMacPlatform(options = {}) {
    if (options.platform) return options.platform === "darwin";
    const platform = String(root?.navigator?.platform || "");
    const userAgent = String(root?.navigator?.userAgent || "");
    return /mac/i.test(platform || userAgent);
  }

  async function copyText(value, dependencies = {}) {
    const text = String(value ?? "");
    if (!text) return false;
    const navigatorRef = dependencies.navigator || root?.navigator;
    const documentRef = dependencies.document || root?.document;
    try {
      if (typeof root?.orbit?.clipboardWrite === "function") {
        if (await root.orbit.clipboardWrite(text)) return true;
      }
    } catch {}
    try {
      if (navigatorRef?.clipboard?.writeText) {
        await navigatorRef.clipboard.writeText(text);
        return true;
      }
    } catch {}
    try {
      if (!documentRef?.createElement || !documentRef.body) return false;
      const textarea = documentRef.createElement("textarea");
      textarea.value = text;
      textarea.style.position = "fixed";
      textarea.style.opacity = "0";
      documentRef.body.appendChild(textarea);
      textarea.select();
      const copied = documentRef.execCommand?.("copy") !== false;
      textarea.remove?.();
      return copied;
    } catch {
      return false;
    }
  }

  async function readText(dependencies = {}) {
    try {
      if (typeof root?.orbit?.clipboardRead === "function") {
        const value = await root.orbit.clipboardRead();
        return String(value ?? "");
      }
    } catch {}
    try {
      const navigatorRef = dependencies.navigator || root?.navigator;
      if (navigatorRef?.clipboard?.readText) {
        return String(await navigatorRef.clipboard.readText() ?? "");
      }
    } catch {}
    return "";
  }

  function storageApi(storage) {
    const target = storage || root?.localStorage;
    return {
      get(key, fallback = "") {
        try {
          const value = target?.getItem?.(key);
          return value === null || value === undefined ? fallback : value;
        } catch {
          return fallback;
        }
      },
      getJson(key, fallback = null) {
        const raw = this.get(key, "");
        if (!raw) return fallback;
        try {
          return JSON.parse(raw);
        } catch {
          return fallback;
        }
      },
      set(key, value) {
        try {
          target?.setItem?.(key, String(value));
          return true;
        } catch {
          return false;
        }
      },
      setJson(key, value) {
        try {
          return this.set(key, JSON.stringify(value));
        } catch {
          return false;
        }
      },
      remove(key) {
        try {
          target?.removeItem?.(key);
          return true;
        } catch {
          return false;
        }
      }
    };
  }

  function downloadText(filename, text, mimeType = "text/plain;charset=utf-8") {
    const BlobCtor = root?.Blob || Blob;
    const urlApi = root?.URL || URL;
    const documentRef = root?.document || document;
    if (!BlobCtor || typeof urlApi?.createObjectURL !== "function") return false;
    const blob = new BlobCtor([String(text ?? "")], { type: mimeType });
    const url = urlApi.createObjectURL(blob);
    const anchor = documentRef.createElement("a");
    anchor.href = url;
    anchor.download = String(filename || "download.txt");
    anchor.style.display = "none";
    documentRef.body.appendChild(anchor);
    anchor.click();
    anchor.remove?.();
    setTimeout(() => urlApi.revokeObjectURL?.(url), 0);
    return true;
  }

  function createVisibilityPoller(run, intervalMs = 2000, shouldRun = () => true) {
    let timer = null;
    let stopped = true;
    const tick = () => {
      if (stopped || !shouldRun()) return;
      try {
        Promise.resolve(run()).catch(() => {});
      } catch {}
    };
    const onVisibility = () => {
      if (!documentHidden()) tick();
    };
    const documentHidden = () =>
      Boolean((root?.document || document)?.hidden);
    return {
      start() {
        if (!stopped) return;
        stopped = false;
        (root?.document || document)?.addEventListener?.("visibilitychange", onVisibility);
        timer = setInterval(tick, Math.max(100, Number(intervalMs) || 2000));
      },
      stop() {
        stopped = true;
        if (timer) clearInterval(timer);
        timer = null;
        (root?.document || document)?.removeEventListener?.("visibilitychange", onVisibility);
      },
      tick
    };
  }

  return {
    escapeHtml,
    attr,
    escapeRegExp,
    formatBytes,
    formatDateTime,
    t,
    normalizeDisks,
    normalizeRemotePath,
    joinRemotePath,
    parentRemotePath,
    baseNameRemotePath,
    isMacPlatform,
    copyText,
    readText,
    storage: storageApi(),
    downloadText,
    createVisibilityPoller
  };
});
