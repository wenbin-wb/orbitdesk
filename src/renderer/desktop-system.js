(function () {
  "use strict";

  const TIMEZONES = [
    "UTC",
    "Asia/Shanghai",
    "Asia/Hong_Kong",
    "Asia/Tokyo",
    "Asia/Singapore",
    "Asia/Seoul",
    "Asia/Kolkata",
    "Asia/Dubai",
    "Europe/London",
    "Europe/Paris",
    "Europe/Berlin",
    "Europe/Moscow",
    "America/New_York",
    "America/Chicago",
    "America/Denver",
    "America/Los_Angeles",
    "America/Sao_Paulo",
    "Australia/Sydney",
    "Pacific/Auckland"
  ];
  const MONTHS = {
    Jan: 0,
    Feb: 1,
    Mar: 2,
    Apr: 3,
    May: 4,
    Jun: 5,
    Jul: 6,
    Aug: 7,
    Sep: 8,
    Oct: 9,
    Nov: 10,
    Dec: 11
  };
  const RANGE_MS = {
    "15m": 15 * 60 * 1000,
    "1h": 60 * 60 * 1000,
    "24h": 24 * 60 * 60 * 1000,
    "7d": 7 * 24 * 60 * 60 * 1000
  };
  const ROUTE_DIFF_MAX_CURRENT = 120;
  const ROUTE_DIFF_MAX_ITEMS = 120;
  const Utils = window.OrbitUtils || {};

  function escapeHtml(value) {
    if (typeof Utils.escapeHtml === "function") return Utils.escapeHtml(value);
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

  function formatBytes(value) {
    if (typeof Utils.formatBytes === "function") {
      return Utils.formatBytes(value, { fallback: "—" });
    }
    const bytes = Number(value);
    if (!Number.isFinite(bytes) || bytes <= 0) return "—";
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
    if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(2)} MiB`;
    return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GiB`;
  }

  function formatDate(value) {
    if (typeof Utils.formatDateTime === "function") {
      return Utils.formatDateTime(value, { seconds: true });
    }
    const timestamp = Number(value);
    if (!Number.isFinite(timestamp) || timestamp <= 0) return "—";
    try {
      return new Intl.DateTimeFormat("zh-CN", {
        month: "2-digit",
        day: "2-digit",
        hour: "2-digit",
        minute: "2-digit",
        second: "2-digit",
        hour12: false
      }).format(new Date(timestamp));
    } catch {
      return new Date(timestamp).toISOString();
    }
  }

  function parseLogTimestamp(line, now = Date.now()) {
    const text = String(line || "");
    const iso = text.match(/\b(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2}):(\d{2})(?:\.\d+)?(Z|[+-]\d{2}:?\d{2})?\b/);
    if (iso) {
      const zone = iso[7]
        ? iso[7] === "Z"
          ? "Z"
          : iso[7].includes(":")
            ? iso[7]
            : `${iso[7].slice(0, 3)}:${iso[7].slice(3)}`
        : "";
      const parsed = Date.parse(
        `${iso[1]}-${iso[2]}-${iso[3]}T${iso[4]}:${iso[5]}:${iso[6]}${zone}`
      );
      if (Number.isFinite(parsed)) return parsed;
    }
    const syslog = text.match(/\b(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\s+(\d{1,2})\s+(\d{2}):(\d{2}):(\d{2})\b/);
    if (syslog && Object.prototype.hasOwnProperty.call(MONTHS, syslog[1])) {
      const current = new Date(now);
      let parsed = new Date(
        current.getFullYear(),
        MONTHS[syslog[1]],
        Number(syslog[2]),
        Number(syslog[3]),
        Number(syslog[4]),
        Number(syslog[5])
      ).getTime();
      if (parsed > now + 24 * 60 * 60 * 1000) {
        parsed = new Date(
          current.getFullYear() - 1,
          MONTHS[syslog[1]],
          Number(syslog[2]),
          Number(syslog[3]),
          Number(syslog[4]),
          Number(syslog[5])
        ).getTime();
      }
      return parsed;
    }
    const lastDate = text.match(/\b(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun)\s+(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\s+(\d{1,2})\s+(\d{2}):(\d{2})(?::(\d{2}))?\b/);
    if (lastDate && Object.prototype.hasOwnProperty.call(MONTHS, lastDate[1])) {
      const current = new Date(now);
      let parsed = new Date(
        current.getFullYear(),
        MONTHS[lastDate[1]],
        Number(lastDate[2]),
        Number(lastDate[3]),
        Number(lastDate[4]),
        Number(lastDate[5] || 0)
      ).getTime();
      if (parsed > now + 24 * 60 * 60 * 1000) {
        parsed = new Date(
          current.getFullYear() - 1,
          MONTHS[lastDate[1]],
          Number(lastDate[2]),
          Number(lastDate[3]),
          Number(lastDate[4]),
          Number(lastDate[5] || 0)
        ).getTime();
      }
      return parsed;
    }
    return null;
  }

  function classifyLogLevel(line) {
    const text = String(line || "");
    if (/HTTP\/[\d.]+"?\s+5\d\d\b/.test(text) || /\b(?:status|code)[=:]\s*5\d\d\b/i.test(text)) {
      return "error";
    }
    if (/HTTP\/[\d.]+"?\s+4\d\d\b/.test(text) || /\b(?:status|code)[=:]\s*4\d\d\b/i.test(text)) {
      return "warning";
    }
    if (/\b(?:emerg|emergency|alert|crit|critical|fatal|panic|error|err|failed|failure|denied|refused)\b/i.test(text)) {
      return "error";
    }
    if (/\bwarn(?:ing)?\b/i.test(text)) return "warning";
    return "info";
  }

  function filterLogEntries(lines, filters = {}, now = Date.now()) {
    const keyword = String(filters.keyword || "").trim().toLowerCase();
    const level = ["error", "warning", "info"].includes(filters.level)
      ? filters.level
      : "all";
    const rangeMs = RANGE_MS[filters.range] || 0;
    const cutoff = rangeMs ? now - rangeMs : 0;
    const result = [];
    for (const rawLine of Array.isArray(lines) ? lines : []) {
      const line = String(rawLine || "").trim();
      if (!line) continue;
      const computedLevel = classifyLogLevel(line);
      if (level !== "all" && computedLevel !== level) continue;
      const timestamp = parseLogTimestamp(line, now);
      if (cutoff && timestamp !== null && timestamp < cutoff) continue;
      if (keyword && !line.toLowerCase().includes(keyword)) continue;
      result.push({
        line,
        level: computedLevel,
        timestamp
      });
    }
    return result;
  }

  function maskSensitiveLogLine(line) {
    return String(line || "")
      .replace(/\b(?:\d{1,3}\.){3}\d{1,3}\b/g, "[IP]")
      .replace(/\b(?:[0-9a-f]{1,4}:){3,7}[0-9a-f]{1,4}\b/gi, "[IPv6]")
      .replace(/\b(?:[0-9a-f]{1,4}:){1,7}:(?:[0-9a-f]{1,4})?\b/gi, "[IPv6]")
      .replace(
        /\b(password|passwd|token|secret|api[_-]?key)(\s*[=:]\s*)([^\s,;]+)/gi,
        "$1$2[REDACTED]"
      );
  }

  function copyText(text, notify) {
    if (!text) {
      notify?.("没有可复制的内容", "warning");
      return;
    }
    if (typeof Utils.copyText === "function") {
      void Utils.copyText(text).then((copied) => {
        notify?.(
          copied ? "已复制到剪贴板" : "复制失败，请手动选择内容",
          copied ? "success" : "error"
        );
      });
      return;
    }
    if (!navigator.clipboard?.writeText) {
      notify?.("当前环境无法访问剪贴板", "warning");
      return;
    }
    navigator.clipboard.writeText(text)
      .then(() => notify?.("已复制到剪贴板", "success"))
      .catch(() => notify?.("复制失败，请手动选择内容", "error"));
  }

  function downloadText(filename, text, notify) {
    if (!text) {
      notify?.("没有可下载的内容", "warning");
      return;
    }
    if (typeof Utils.downloadText === "function") {
      try {
        if (Utils.downloadText(filename, text)) {
          notify?.("下载已开始", "success");
          return;
        }
      } catch {}
    }
    try {
      const blob = new Blob([text], { type: "text/plain;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement("a");
      anchor.href = url;
      anchor.download = filename;
      anchor.style.display = "none";
      document.body.appendChild(anchor);
      anchor.click();
      anchor.remove();
      setTimeout(() => URL.revokeObjectURL(url), 1500);
      notify?.("下载已开始", "success");
    } catch {
      notify?.("下载失败，请使用复制功能", "error");
    }
  }

  function safeFilePart(value) {
    return String(value || "node").replace(/[^A-Za-z0-9_.-]+/g, "-").slice(0, 48) || "node";
  }

  function statusPill(state) {
    const normalized = String(state || "").toLowerCase();
    const label = normalized === "up" || normalized === "active"
      ? "在线"
      : normalized === "down"
        ? "关闭"
        : normalized || "未知";
    const kind = normalized === "up" || normalized === "active"
      ? "is-success"
      : normalized === "down"
        ? "is-muted"
        : "is-warning";
    return `<span class="od-sys-pill ${kind}">${escapeHtml(label)}</span>`;
  }

  function loadingMarkup(text) {
    return `<div class="od-sys-state"><span class="tfiles-spinner"></span><span>${escapeHtml(text)}</span></div>`;
  }

  function errorMarkup(message, retryAction = "refresh") {
    return `<div class="od-sys-state is-error">${icon("warning", 20)}<strong>${escapeHtml(message)}</strong><button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-sys-action="${attr(retryAction)}">${icon("refresh", 12)} 重试</button></div>`;
  }

  function formatPercent(value) {
    const numeric = Number(value);
    if (!Number.isFinite(numeric)) return "—";
    return `${Math.max(0, Math.min(100, numeric)).toFixed(1)}%`;
  }

  function percentOf(used, total) {
    const usedValue = Number(used);
    const totalValue = Number(total);
    if (!Number.isFinite(usedValue) || !Number.isFinite(totalValue) || totalValue <= 0) {
      return null;
    }
    return Math.max(0, Math.min(100, (usedValue / totalValue) * 100));
  }

  function mountUsePercent(item) {
    if (item?.usePercent !== null &&
        item?.usePercent !== undefined &&
        Number.isFinite(Number(item.usePercent))) {
      return Math.max(0, Math.min(100, Number(item.usePercent)));
    }
    return percentOf(item?.usedBytes, item?.totalBytes);
  }

  const VIRTUAL_STORAGE_FILESYSTEMS = new Set([
    "proc", "sysfs", "devtmpfs", "devfs", "devpts", "tmpfs", "ramfs",
    "zram", "overlay", "aufs", "squashfs", "securityfs", "debugfs",
    "tracefs", "pstore", "mqueue", "hugetlbfs", "fusectl", "configfs",
    "autofs", "binfmt_misc", "rpc_pipefs", "nsfs", "nfsd", "efivarfs",
    "cgroup", "cgroup2", "9p", "nfs", "nfs4", "cifs", "smbfs", "afpfs",
    "sshfs", "webdav", "davfs", "shm"
  ]);

  function isCountableStorageMount(item) {
    if (!item || typeof item !== "object") return false;
    const totalBytes = Number(item.totalBytes);
    if (!Number.isFinite(totalBytes) || totalBytes <= 0) return false;
    const fstype = String(item.fstype || "").trim().toLowerCase();
    if (!fstype || VIRTUAL_STORAGE_FILESYSTEMS.has(fstype)) return false;
    if (fstype.startsWith("fuse.")) return false;
    const device = String(item.device || "").trim();
    if (/^(?:none|tmpfs|devtmpfs|devfs|overlay|aufs|squashfs|ramfs|shm|map|-)$/i.test(device)) {
      return false;
    }
    if (device.startsWith("//") || device.startsWith("\\\\")) return false;
    const mountpoint = String(item.mountpoint || "");
    if (!mountpoint) return false;
    if (mountpoint === "/proc" || mountpoint.startsWith("/proc/") ||
        mountpoint === "/sys" || mountpoint.startsWith("/sys/") ||
        mountpoint === "/dev" || mountpoint.startsWith("/dev/") ||
        mountpoint === "/run" ||
        (mountpoint.startsWith("/run/") && !mountpoint.startsWith("/run/media/")) ||
        mountpoint === "/snap" || mountpoint.startsWith("/snap/") ||
        /^\/System\/Volumes\/(?:Preboot|VM|Update|Recovery|Hardware)(?:\/|$)/.test(mountpoint)) {
      return false;
    }
    return true;
  }

  function storageDeviceKey(item) {
    const device = String(item?.device || "").trim();
    const fstype = String(item?.fstype || "").trim().toLowerCase();
    const macDisk = device.match(/^\/dev\/disk(\d+)/i);
    if (macDisk && (fstype === "apfs" || fstype === "hfs" || fstype === "hfsplus")) {
      return `mac-disk:${macDisk[1]}`;
    }
    if (device) return `device:${device}`;
    return `mount:${String(item?.mountpoint || "")}`;
  }

  function storageCapacityTotals(mountsInput) {
    const mounts = Array.isArray(mountsInput) ? mountsInput : [];
    const devices = new Map();
    for (const item of mounts) {
      if (!isCountableStorageMount(item)) continue;
      const key = storageDeviceKey(item);
      const totalBytes = Math.max(0, Number(item.totalBytes) || 0);
      const usedBytes = Math.max(0, Number(item.usedBytes) || 0);
      const availableBytes = Math.max(0, Number(item.availableBytes) || 0);
      const apfs = String(item.fstype || "").trim().toLowerCase() === "apfs";
      const current = devices.get(key);
      if (!current) {
        devices.set(key, {
          key,
          apfs,
          totalBytes,
          usedBytes,
          availableBytes,
          mountpoints: [String(item.mountpoint || "")]
        });
        continue;
      }
      current.totalBytes = Math.max(current.totalBytes, totalBytes);
      current.usedBytes = Math.max(current.usedBytes, usedBytes);
      current.availableBytes = Math.max(current.availableBytes, availableBytes);
      current.apfs = current.apfs || apfs;
      current.mountpoints.push(String(item.mountpoint || ""));
    }
    let totalBytes = 0;
    let usedBytes = 0;
    let availableBytes = 0;
    for (const device of devices.values()) {
      const total = Math.max(0, device.totalBytes);
      const available = Math.min(total, Math.max(0, device.availableBytes));
      const used = device.apfs
        ? Math.max(0, total - available)
        : Math.min(total, Math.max(0, device.usedBytes));
      totalBytes += total;
      usedBytes += used;
      availableBytes += available;
    }
    return {
      totalBytes,
      usedBytes,
      availableBytes,
      deviceCount: devices.size,
      devices: [...devices.values()]
    };
  }

  function normalizeStorageAlertThreshold(value) {
    const numeric = Number(value);
    return [80, 90, 95].includes(numeric) ? numeric : 90;
  }

  function storageAlertThresholdKey(machineId = "") {
    return `orbitdesk:desktop:storage-alert-threshold:v1:${String(machineId || "")}`;
  }

  function readStorageAlertThreshold(machineId = "") {
    try {
      if (typeof window.localStorage?.getItem !== "function") return 90;
      const id = String(machineId || "").trim();
      if (id) {
        const perNode = window.localStorage.getItem(
          storageAlertThresholdKey(id)
        );
        if (perNode !== null && perNode !== undefined && perNode !== "") {
          return normalizeStorageAlertThreshold(perNode);
        }
      }
      return normalizeStorageAlertThreshold(
        window.localStorage.getItem("orbitdesk:desktop:storage-alert-threshold:v1")
      );
    } catch {
      return 90;
    }
  }

  function writeStorageAlertThreshold(value, machineId = "") {
    const threshold = normalizeStorageAlertThreshold(value);
    try {
      if (typeof window.localStorage?.setItem === "function") {
        window.localStorage.setItem(
          "orbitdesk:desktop:storage-alert-threshold:v1",
          String(threshold)
        );
        const id = String(machineId || "").trim();
        if (id) {
          window.localStorage.setItem(
            storageAlertThresholdKey(id),
            String(threshold)
          );
        }
      }
    } catch {}
    return threshold;
  }

  const STORAGE_ALERT_HISTORY_LIMIT = 200;

  function normalizeStorageAlertType(value) {
    return ["triggered", "changed", "recovered"].includes(value)
      ? value
      : "triggered";
  }

  function normalizeStorageAlertHistory(value) {
    const source = Array.isArray(value)
      ? value
      : Array.isArray(value?.events)
        ? value.events
        : [];
    const result = [];
    const seen = new Set();
    for (const raw of source) {
      if (!raw || typeof raw !== "object") continue;
      const at = Number(raw.at);
      if (!Number.isFinite(at) || at <= 0) continue;
      const threshold = normalizeStorageAlertThreshold(raw.threshold);
      const type = normalizeStorageAlertType(raw.type);
      let id = String(raw.id || "")
        .replace(/[^A-Za-z0-9_-]/g, "")
        .slice(0, 96);
      if (!id) id = `alert_${Math.floor(at)}_${type}_${result.length + 1}`;
      while (seen.has(id)) id = `${id.slice(0, 88)}_${result.length + 1}`;
      seen.add(id);
      const mounts = (Array.isArray(raw.mounts) ? raw.mounts : [])
        .map((mount) => ({
          mountpoint: String(mount?.mountpoint || "").trim().slice(0, 512),
          usePercent: Math.max(
            0,
            Math.min(100, Number(mount?.usePercent) || 0)
          )
        }))
        .filter((mount) => mount.mountpoint)
        .slice(0, 32);
      result.push({
        id,
        at,
        type,
        threshold,
        mounts,
        signature: String(raw.signature || "").slice(0, 2048),
        previousSignature: String(raw.previousSignature || "").slice(0, 2048)
      });
      if (result.length >= STORAGE_ALERT_HISTORY_LIMIT) break;
    }
    return result.sort((left, right) => right.at - left.at);
  }

  function storageAlertHistoryKey(machineId = "") {
    return `orbitdesk:desktop:storage-alert-state:v1:${String(machineId || "")}`;
  }

  function normalizeStorageAlertState(value) {
    return {
      lastSignature: String(
        Array.isArray(value) ? "" : value?.lastSignature || ""
      ).slice(0, 2048),
      events: normalizeStorageAlertHistory(value)
    };
  }

  function readStorageAlertState(machineId = "") {
    try {
      if (typeof window.localStorage?.getItem !== "function") {
        return { lastSignature: "", events: [] };
      }
      const raw = window.localStorage.getItem(
        storageAlertHistoryKey(machineId)
      );
      return raw
        ? normalizeStorageAlertState(JSON.parse(raw))
        : { lastSignature: "", events: [] };
    } catch {
      return { lastSignature: "", events: [] };
    }
  }

  function writeStorageAlertState(machineId, value) {
    const state = normalizeStorageAlertState(value);
    try {
      if (typeof window.localStorage?.setItem === "function") {
        window.localStorage.setItem(
          storageAlertHistoryKey(machineId),
          JSON.stringify(state)
        );
      }
    } catch {}
    return state;
  }

  function storageAlertSnapshot(mountsInput, thresholdInput = 90) {
    const threshold = normalizeStorageAlertThreshold(thresholdInput);
    const alerts = (Array.isArray(mountsInput) ? mountsInput : [])
      .filter((item) => (mountUsePercent(item) ?? 0) >= threshold)
      .map((item) => ({
        mountpoint: String(item?.mountpoint || "—"),
        usePercent: Number((mountUsePercent(item) ?? 0).toFixed(1))
      }))
      .sort((left, right) => left.mountpoint.localeCompare(right.mountpoint));
    return {
      threshold,
      alerts,
      signature: alerts.length
        ? `${threshold}|${alerts.map((item) => item.mountpoint).join("|")}`
        : ""
    };
  }

  function storageAlertTransition(
    mountsInput,
    thresholdInput,
    previousSignature = "",
    now = Date.now()
  ) {
    const snapshot = storageAlertSnapshot(mountsInput, thresholdInput);
    const previous = String(previousSignature || "");
    if (snapshot.signature === previous) {
      return { snapshot, event: null };
    }
    const at = Number(now);
    if (!Number.isFinite(at) || at <= 0) {
      return { snapshot, event: null };
    }
    const type = snapshot.signature
      ? previous
        ? "changed"
        : "triggered"
      : previous
        ? "recovered"
        : "";
    if (!type) return { snapshot, event: null };
    return {
      snapshot,
      event: {
        at,
        type,
        threshold: snapshot.threshold,
        mounts: type === "recovered" ? [] : snapshot.alerts,
        signature: snapshot.signature,
        previousSignature: previous
      }
    };
  }

  function appendStorageAlertHistory(entries, event) {
    const history = normalizeStorageAlertHistory(entries);
    if (!event || typeof event !== "object") return history;
    const normalized = normalizeStorageAlertHistory([{
      ...event,
      id: event.id || `alert_${Math.floor(Number(event.at) || 0)}_${event.type || "triggered"}_${history.length + 1}`
    }]);
    if (!normalized.length) return history;
    const next = normalized[0];
    return [next, ...history.filter((item) => item.id !== next.id)]
      .slice(0, STORAGE_ALERT_HISTORY_LIMIT);
  }

  function storageAlertHistoryText(entries) {
    return normalizeStorageAlertHistory(entries).map((entry) => {
      const mounts = entry.mounts.length
        ? entry.mounts.map((item) => `${item.mountpoint} ${item.usePercent}%`).join(", ")
        : "all below threshold";
      return `${new Date(entry.at).toISOString()} | ${entry.type} | ${entry.threshold}% | ${mounts}`;
    }).join("\n");
  }

  function normalizeMountFavorites(value) {
    const source = Array.isArray(value) ? value : [];
    return [...new Set(
      source
        .map((item) => String(item ?? "").trim())
        .filter(Boolean)
    )].slice(0, 50);
  }

  function mountFavoritesKey(machineId) {
    return `orbitdesk:desktop:mount-favorites:v1:${String(machineId || "")}`;
  }

  function readMountFavorites(machineId) {
    try {
      if (typeof window.localStorage?.getItem !== "function") return [];
      const raw = window.localStorage.getItem(mountFavoritesKey(machineId));
      if (!raw) return [];
      return normalizeMountFavorites(JSON.parse(raw));
    } catch {
      return [];
    }
  }

  function writeMountFavorites(machineId, value) {
    const favorites = normalizeMountFavorites(value);
    try {
      if (typeof window.localStorage?.setItem === "function") {
        window.localStorage.setItem(
          mountFavoritesKey(machineId),
          JSON.stringify(favorites)
        );
      }
    } catch {}
    return favorites;
  }

  function sortedMounts(mountsInput, favoritesInput) {
    const favorites = new Set(normalizeMountFavorites(favoritesInput));
    return [...(Array.isArray(mountsInput) ? mountsInput : [])].sort((left, right) => {
      const leftFavorite = favorites.has(String(left?.mountpoint || ""));
      const rightFavorite = favorites.has(String(right?.mountpoint || ""));
      if (leftFavorite !== rightFavorite) return rightFavorite ? 1 : -1;
      return 0;
    });
  }

  function storageAlertSignature(mountsInput, thresholdInput = 90) {
    return storageAlertSnapshot(mountsInput, thresholdInput).signature;
  }

  function gpuThermalText(item) {
    const parts = [];
    if (item?.temperatureC !== null &&
        item?.temperatureC !== undefined &&
        Number.isFinite(Number(item.temperatureC))) {
      parts.push(`温度 ${Math.round(Number(item.temperatureC))}°C`);
    }
    if (item?.fanPercent !== null &&
        item?.fanPercent !== undefined &&
        Number.isFinite(Number(item.fanPercent))) {
      parts.push(`风扇 ${Math.round(Number(item.fanPercent))}%`);
    }
    return parts.join(" · ");
  }

  function progressBar(percent, tone = "") {
    const value = Number(percent);
    const width = Number.isFinite(value)
      ? Math.max(0, Math.min(100, value))
      : 0;
    return `<span class="od-sys-progress ${tone ? `is-${attr(tone)}` : ""}" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${Math.round(width)}"><span style="width:${width.toFixed(1)}%"></span></span>`;
  }

  function parseDnsList(value) {
    const seen = new Set();
    const result = [];
    for (const token of String(value || "").split(/[\s,;]+/)) {
      const item = token.trim();
      if (!item || seen.has(item)) continue;
      seen.add(item);
      result.push(item);
    }
    return result;
  }

  function isIpv4Cidr(value) {
    const match = String(value || "").trim().match(
      /^(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.(?:25[0-5]|2[0-4]\d|1?\d?\d)){3})\/(?:[0-9]|[12]\d|3[0-2])$/
    );
    return Boolean(match);
  }

  function isIpv6Cidr(value) {
    const text = String(value || "").trim();
    const slash = text.lastIndexOf("/");
    if (slash <= 0) return false;
    const address = text.slice(0, slash);
    const prefix = Number(text.slice(slash + 1));
    return /^[0-9A-Fa-f:.]+$/.test(address) &&
      address.includes(":") &&
      Number.isInteger(prefix) &&
      prefix >= 0 &&
      prefix <= 128;
  }

  function buildRouteSubmitPayload(input = {}, backend = "") {
    const normalizedBackend = String(backend || "").trim().toLowerCase();
    const backendSupported = ["networkmanager", "netplan", "systemd-networkd"].includes(normalizedBackend);
    const action = input.action === "delete" ? "delete" : "add";
    const destination = String(input.destination || "").trim();
    const gateway = String(input.gateway || "").trim();
    const device = String(input.device || "").trim();
    const metricRaw = String(input.metric ?? "").trim();
    if (!destination) {
      return { ok: false, error: "请填写目标网段或 default" };
    }
    if (destination !== "default" && !isIpv4Cidr(destination) && !isIpv6Cidr(destination)) {
      return { ok: false, error: "目标必须是 default 或有效的 IPv4/IPv6 CIDR" };
    }
    if (action === "add" && !gateway && !device) {
      return { ok: false, error: "添加静态路由至少需要网关或接口" };
    }
    let metric = null;
    if (metricRaw) {
      metric = Number(metricRaw);
      if (!Number.isInteger(metric) || metric < 1 || metric > 65535) {
        return { ok: false, error: "Metric 必须是 1–65535 的整数" };
      }
    }
    if (device && !/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,31}$/.test(device)) {
      return { ok: false, error: "网络接口名称无效" };
    }
    return {
      ok: true,
      backendSupported,
      payload: {
        action,
        destination,
        ...(gateway ? { gateway } : {}),
        ...(device ? { device } : {}),
        ...(metric !== null ? { metric } : {}),
        persist: backendSupported && input.persist === true
      }
    };
  }

  function buildVlanSubmitPayload(input = {}, backend = "") {
    const normalizedBackend = String(backend || "").trim().toLowerCase();
    const backendSupported = ["networkmanager", "netplan", "systemd-networkd"].includes(normalizedBackend);
    const action = input.action === "delete" ? "delete" : "create";
    const parent = String(input.parent || "").trim();
    const vlanId = Number(input.vlanId);
    if (!parent) return { ok: false, error: "请选择父接口" };
    if (!/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,31}$/.test(parent)) {
      return { ok: false, error: "父接口名称无效" };
    }
    if (!Number.isInteger(vlanId) || vlanId < 1 || vlanId > 4094) {
      return { ok: false, error: "VLAN ID 必须是 1–4094 的整数" };
    }
    if (!backendSupported) {
      return {
        ok: false,
        backendSupported: false,
        error: "当前节点未检测到受支持的网络配置后端（NetworkManager / netplan / systemd-networkd）"
      };
    }
    return {
      ok: true,
      backendSupported: true,
      payload: { action, parent, vlanId }
    };
  }

  function normalizeRoutePolicyText(value) {
    const lines = String(value ?? "")
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line && !line.startsWith("#"));
    if (!lines.length || lines.length > 64) {
      return {
        ok: false,
        error: t("批量路由策略必须包含 1–64 行", "A route policy must contain 1–64 lines")
      };
    }
    const routes = [];
    const seen = new Set();
    for (let index = 0; index < lines.length; index += 1) {
      const tokens = lines[index].split(/\s+/);
      let cursor = 0;
      let action = "add";
      if (tokens[cursor] === "delete" || tokens[cursor] === "add") {
        action = tokens[cursor];
        cursor += 1;
      }
      const destination = tokens[cursor] || "";
      cursor += 1;
      const route = {
        action,
        destination
      };
      while (cursor < tokens.length) {
        const token = tokens[cursor];
        if (token === "via" && tokens[cursor + 1]) {
          route.gateway = tokens[cursor + 1];
          cursor += 2;
        } else if (token === "dev" && tokens[cursor + 1]) {
          route.device = tokens[cursor + 1];
          cursor += 2;
        } else if (token === "metric" && tokens[cursor + 1]) {
          route.metric = tokens[cursor + 1];
          cursor += 2;
        } else {
          return {
            ok: false,
            line: index + 1,
            error: t(
              `第 ${index + 1} 行包含不支持的字段 ${token}`,
              `Line ${index + 1} has unsupported token ${token}`
            )
          };
        }
      }
      const built = buildRouteSubmitPayload(route, "networkmanager");
      if (!built.ok) {
        return {
          ok: false,
          line: index + 1,
          error: t(`第 ${index + 1} 行：`, `Line ${index + 1}: `) + built.error
        };
      }
      const key = `${built.payload.destination}|${built.payload.gateway || ""}|${built.payload.device || ""}`;
      if (seen.has(key)) {
        return {
          ok: false,
          line: index + 1,
          error: t(`第 ${index + 1} 行存在重复路由`, `Line ${index + 1} duplicates a route`)
        };
      }
      seen.add(key);
      routes.push(built.payload);
    }
    return { ok: true, routes };
  }

  function formatRoutePolicyText(routesInput) {
    const routes = Array.isArray(routesInput) ? routesInput : [];
    return routes.map((item) => {
      const destination = String(item.destination || "default").trim();
      const gateway = String(item.gateway || item.via || "").trim();
      const device = String(item.device || "").trim();
      const metric = item.metric === null || item.metric === undefined || item.metric === ""
        ? ""
        : ` metric ${item.metric}`;
      return `${item.action === "delete" ? "delete " : ""}${destination}${gateway ? ` via ${gateway}` : ""}${device ? ` dev ${device}` : ""}${metric}`.trim();
    }).join("\n");
  }

  function buildRoutePolicyPayload(input = {}, backend = "") {
    const normalizedBackend = String(backend || "").trim().toLowerCase();
    const backendSupported = ["networkmanager", "netplan", "systemd-networkd"].includes(normalizedBackend);
    const parsed = normalizeRoutePolicyText(input.text ?? input);
    if (!parsed.ok) return parsed;
    const mode = ["replace", "append", "delete"].includes(input.mode)
      ? input.mode
      : "replace";
    const routes = parsed.routes.map((route) => ({
      ...route,
      action: mode === "delete" ? "delete" : route.action,
      persist: backendSupported && input.persist === true
    }));
    return {
      ok: true,
      backendSupported,
      payload: {
        mode,
        persist: backendSupported && input.persist === true,
        routes
      }
    };
  }

  function normalizeRouteDiffDestination(value) {
    const raw = String(value ?? "").trim().toLowerCase();
    if (!raw) return "";
    if (raw === "default" || raw === "0.0.0.0/0") return "default";
    return raw.slice(0, 128);
  }

  function normalizeRouteDiffToken(value, limit = 128) {
    return String(value ?? "").trim().toLowerCase().slice(0, limit);
  }

  function normalizeRouteDiffMetric(value) {
    if (value === null || value === undefined || String(value).trim() === "") {
      return null;
    }
    const metric = Number(value);
    return Number.isInteger(metric) && metric >= 0 ? metric : null;
  }

  function normalizeRouteForDiff(route) {
    if (!route || typeof route !== "object") return null;
    const destination = normalizeRouteDiffDestination(
      route.destination ?? route.dest ?? route.target ?? ""
    );
    if (!destination) return null;
    return {
      action: route.action === "delete" ? "delete" : "add",
      destination,
      gateway: normalizeRouteDiffToken(route.gateway ?? route.via ?? ""),
      device: String(route.device ?? route.dev ?? route.interface ?? "")
        .trim()
        .slice(0, 128),
      metric: normalizeRouteDiffMetric(route.metric),
      protocol: normalizeRouteDiffToken(route.protocol ?? route.proto ?? "", 32),
      scope: normalizeRouteDiffToken(route.scope ?? "", 32),
      source: normalizeRouteDiffToken(route.source ?? route.src ?? ""),
      table: normalizeRouteDiffToken(route.table ?? "", 32),
      raw: String(route.raw ?? "").trim().slice(0, 300)
    };
  }

  function parseRouteForDiff(line) {
    const raw = String(line ?? "").trim();
    if (!raw ||
        /^Routing tables?/i.test(raw) ||
        /^Internet6?:/i.test(raw) ||
        /^Destination\s+/i.test(raw) ||
        /^Kernel IP routing table/i.test(raw) ||
        /^Network\s+Destination/i.test(raw)) {
      return null;
    }
    const tokens = raw.split(/\s+/);
    let cursor = 0;
    const first = String(tokens[0] || "").toLowerCase();
    const routeType = ["unicast", "local", "broadcast", "multicast",
      "blackhole", "unreachable", "prohibit", "throw", "nat", "anycast"]
      .includes(first)
      ? first
      : "";
    if (routeType) {
      if (routeType !== "unicast") return null;
      cursor = 1;
    }
    const destination = tokens[cursor] || "";
    if (!destination) return null;
    const valueAfter = (...keys) => {
      for (const key of keys) {
        const index = tokens.findIndex((token, position) =>
          position > cursor && token.toLowerCase() === key
        );
        if (index >= 0 && tokens[index + 1]) return tokens[index + 1];
      }
      return "";
    };
    return normalizeRouteForDiff({
      destination,
      gateway: valueAfter("via"),
      device: valueAfter("dev"),
      metric: valueAfter("metric"),
      protocol: valueAfter("proto", "protocol"),
      scope: valueAfter("scope"),
      source: valueAfter("src"),
      table: valueAfter("table"),
      raw
    });
  }

  function collectRoutesForDiff(input) {
    const result = [];
    const routes = Array.isArray(input) ? input : [];
    for (const item of routes.slice(0, ROUTE_DIFF_MAX_CURRENT)) {
      const normalized = typeof item === "string"
        ? parseRouteForDiff(item)
        : normalizeRouteForDiff(item);
      if (normalized) result.push(normalized);
    }
    return result;
  }

  function routeFieldChanges(from, to) {
    const changes = [];
    if (from.gateway !== to.gateway) {
      changes.push({ field: "gateway", from: from.gateway, to: to.gateway });
    }
    if (to.device && from.device !== to.device) {
      changes.push({ field: "device", from: from.device, to: to.device });
    }
    if (from.metric !== to.metric) {
      changes.push({ field: "metric", from: from.metric, to: to.metric });
    }
    return changes;
  }

  function buildRoutePolicyDiff(input = {}) {
    const currentRoutes = collectRoutesForDiff(
      input.currentRoutes ?? input.routes ?? []
    );
    const text = String(input.text ?? "");
    const textLines = text
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line && !line.startsWith("#"));
    const emptyResult = {
      ok: true,
      empty: true,
      mode: ["replace", "append", "delete"].includes(input.mode)
        ? input.mode
        : "replace",
      backend: String(input.backend || "").trim().toLowerCase(),
      backendSupported: false,
      persist: false,
      persistRequested: input.persist === true,
      items: [],
      truncated: 0,
      plannedCount: 0,
      currentCount: currentRoutes.length,
      untouchedCurrent: currentRoutes.length,
      summary: {
        added: 0,
        changed: 0,
        removed: 0,
        unchanged: 0,
        missing: 0
      }
    };
    if (!textLines.length) return emptyResult;

    const built = buildRoutePolicyPayload({
      text,
      mode: input.mode,
      persist: input.persist === true
    }, input.backend || "");
    if (!built.ok) {
      return {
        ...emptyResult,
        ok: false,
        empty: false,
        line: built.line || 0,
        error: built.error || t("批量路由策略无效", "Invalid route policy")
      };
    }

    const plannedRoutes = built.payload.routes
      .map((route) => normalizeRouteForDiff(route))
      .filter(Boolean);
    const usedCurrent = new Array(currentRoutes.length).fill(false);
    const items = [];
    const summary = {
      added: 0,
      changed: 0,
      removed: 0,
      unchanged: 0,
      missing: 0
    };

    plannedRoutes.forEach((planned, index) => {
      const line = index + 1;
      if (planned.action === "delete") {
        const matches = [];
        currentRoutes.forEach((route, routeIndex) => {
          if (usedCurrent[routeIndex]) return;
          if (route.destination !== planned.destination) return;
          if (planned.gateway && route.gateway !== planned.gateway) return;
          if (planned.device && route.device !== planned.device) return;
          if (planned.metric !== null && route.metric !== planned.metric) return;
          matches.push(routeIndex);
        });
        if (!matches.length) {
          summary.missing += 1;
          items.push({
            kind: "missing",
            line,
            action: "delete",
            from: null,
            to: planned,
            fields: []
          });
          return;
        }
        matches.forEach((routeIndex) => {
          usedCurrent[routeIndex] = true;
          summary.removed += 1;
          items.push({
            kind: "removed",
            line,
            action: "delete",
            from: currentRoutes[routeIndex],
            to: null,
            fields: []
          });
        });
        return;
      }

      const exactIndex = currentRoutes.findIndex((route, routeIndex) => {
        if (usedCurrent[routeIndex]) return false;
        return route.destination === planned.destination &&
          route.gateway === planned.gateway &&
          route.metric === planned.metric &&
          (!planned.device || route.device === planned.device);
      });
      if (exactIndex >= 0) {
        usedCurrent[exactIndex] = true;
        summary.unchanged += 1;
        items.push({
          kind: "unchanged",
          line,
          action: "add",
          from: currentRoutes[exactIndex],
          to: planned,
          fields: []
        });
        return;
      }

      const candidateIndex = currentRoutes.findIndex((route, routeIndex) => {
        if (usedCurrent[routeIndex]) return false;
        return route.destination === planned.destination &&
          route.metric === planned.metric;
      });
      if (candidateIndex >= 0) {
        const candidate = currentRoutes[candidateIndex];
        const fields = routeFieldChanges(candidate, planned);
        usedCurrent[candidateIndex] = true;
        if (!fields.length) {
          summary.unchanged += 1;
          items.push({
            kind: "unchanged",
            line,
            action: "add",
            from: candidate,
            to: planned,
            fields: []
          });
        } else {
          summary.changed += 1;
          items.push({
            kind: "changed",
            line,
            action: "add",
            from: candidate,
            to: planned,
            fields
          });
        }
        return;
      }

      summary.added += 1;
      items.push({
        kind: "added",
        line,
        action: "add",
        from: null,
        to: planned,
        fields: []
      });
    });

    const priority = {
      changed: 0,
      added: 1,
      removed: 2,
      missing: 3,
      unchanged: 4
    };
    items.sort((left, right) =>
      (priority[left.kind] ?? 9) - (priority[right.kind] ?? 9) ||
      left.line - right.line
    );
    return {
      ok: true,
      empty: false,
      mode: built.payload.mode,
      backend: String(input.backend || "").trim().toLowerCase(),
      backendSupported: built.backendSupported === true,
      persist: built.payload.persist === true,
      persistRequested: input.persist === true,
      items: items.slice(0, ROUTE_DIFF_MAX_ITEMS),
      truncated: Math.max(0, items.length - ROUTE_DIFF_MAX_ITEMS),
      plannedCount: plannedRoutes.length,
      currentCount: currentRoutes.length,
      untouchedCurrent: usedCurrent.filter((used) => !used).length,
      summary
    };
  }

  function normalizeVlanForDiff(item) {
    if (!item || typeof item !== "object") return null;
    const id = Number(item.id);
    const name = String(item.name || "").trim().slice(0, 64);
    if (!name && !Number.isInteger(id)) return null;
    return {
      name: name || (Number.isInteger(id) ? `odv${id}` : ""),
      id: Number.isInteger(id) ? id : null,
      parent: String(item.parent || "").trim().slice(0, 64),
      state: String(item.state || "").trim().toLowerCase().slice(0, 24)
    };
  }

  function buildVlanPolicyDiff(input = {}) {
    const parent = String(input.parent ?? "").trim();
    const vlanIdRaw = String(input.vlanId ?? "").trim();
    const current = (Array.isArray(input.vlans) ? input.vlans : [])
      .slice(0, 60)
      .map(normalizeVlanForDiff)
      .filter(Boolean);
    if (!parent && !vlanIdRaw) {
      return {
        ok: true,
        empty: true,
        parent: "",
        vlanId: null,
        targetName: "",
        matches: [],
        create: null,
        remove: null
      };
    }
    if (!parent || !/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,31}$/.test(parent)) {
      return {
        ok: false,
        empty: false,
        error: t("请填写有效的父接口名称（1–32 个字符）", "Enter a valid parent interface name (1–32 characters)")
      };
    }
    const vlanId = Number(vlanIdRaw);
    if (!Number.isInteger(vlanId) || vlanId < 1 || vlanId > 4094) {
      return {
        ok: false,
        empty: false,
        error: t("VLAN ID 必须是 1–4094 的整数", "VLAN ID must be an integer from 1 to 4094")
      };
    }
    const target = { name: `odv${vlanId}`, id: vlanId, parent };
    const matches = current.filter((vlan) => vlan.id === vlanId);
    return {
      ok: true,
      empty: false,
      parent,
      vlanId,
      targetName: target.name,
      matches,
      create: matches.length
        ? { kind: "conflict", target, targets: matches }
        : { kind: "added", target, targets: [] },
      remove: matches.length
        ? { kind: "removed", target, targets: matches }
        : { kind: "missing", target, targets: [] }
    };
  }

  function formatRouteForDiff(route) {
    if (!route) return "";
    const parts = [route.destination || "—"];
    if (route.gateway) parts.push(`via ${route.gateway}`);
    if (route.device) parts.push(`dev ${route.device}`);
    if (route.metric !== null && route.metric !== undefined) {
      parts.push(`metric ${route.metric}`);
    }
    return parts.join(" ");
  }

  function routeDiffMetaMarkup(route) {
    if (!route) return "";
    const tokens = [
      ["proto", route.protocol],
      ["scope", route.scope],
      ["src", route.source],
      ["table", route.table]
    ].filter(([, value]) => value);
    if (!tokens.length) return "";
    return `<div class="od-route-diff-meta">${tokens.map(([key, value]) =>
      `<span><b>${escapeHtml(key)}</b>${escapeHtml(value)}</span>`
    ).join("")}</div>`;
  }

  function routeDiffFieldValue(value) {
    return value === null || value === undefined || value === ""
      ? "—"
      : String(value);
  }

  function composeScheduleTargetKey(target) {
    return `${String(target?.nodeId || "").trim()}::${String(target?.project || "").trim()}`;
  }

  function validateComposeScheduleDependencies(targets) {
    const list = Array.isArray(targets) ? targets : [];
    const keys = list.map((target) => composeScheduleTargetKey(target));
    if (new Set(keys).size !== keys.length) {
      return { ok: false, error: "duplicate", order: [] };
    }
    const indexByKey = new Map(keys.map((key, index) => [key, index]));
    const normalized = list.map((target, index) => {
      const raw = Array.isArray(target?.dependsOn)
        ? target.dependsOn
        : Array.isArray(target?.dependencies)
          ? target.dependencies
          : [];
      const dependencies = [];
      const seen = new Set();
      for (const rawKey of raw) {
        const dependencyKey = String(rawKey || "").trim();
        if (!dependencyKey || !indexByKey.has(dependencyKey)) {
          return { error: "missing" };
        }
        if (dependencyKey === keys[index]) {
          return { error: "self" };
        }
        if (!seen.has(dependencyKey)) {
          seen.add(dependencyKey);
          dependencies.push(dependencyKey);
        }
      }
      return { dependencies };
    });
    if (normalized.some((item) => item.error)) {
      return {
        ok: false,
        error: normalized.find((item) => item.error)?.error || "missing",
        order: []
      };
    }
    const indegree = new Array(list.length).fill(0);
    const adjacency = Array.from({ length: list.length }, () => []);
    normalized.forEach((item, index) => {
      for (const dependencyKey of item.dependencies) {
        const dependencyIndex = indexByKey.get(dependencyKey);
        adjacency[dependencyIndex].push(index);
        indegree[index] += 1;
      }
    });
    const ready = [];
    for (let index = 0; index < list.length; index += 1) {
      if (indegree[index] === 0) ready.push(index);
    }
    const order = [];
    while (ready.length) {
      ready.sort((left, right) => left - right);
      const index = ready.shift();
      order.push(index);
      for (const next of adjacency[index]) {
        indegree[next] -= 1;
        if (indegree[next] === 0) ready.push(next);
      }
    }
    if (order.length !== list.length) {
      return { ok: false, error: "cycle", order: [] };
    }
    return {
      ok: true,
      error: "",
      order: order.map((index) => list[index])
    };
  }

  function normalizeRouteCompareSelection(ids, nodeIds, max = 8) {
    const allowed = new Set(
      (Array.isArray(nodeIds) ? nodeIds : [])
        .map((id) => String(id || "").trim())
        .filter(Boolean)
    );
    const selected = [];
    const seen = new Set();
    for (const raw of Array.isArray(ids) ? ids : []) {
      const id = String(raw || "").trim();
      if (!id || seen.has(id) || !allowed.has(id)) continue;
      seen.add(id);
      selected.push(id);
      if (selected.length >= max) break;
    }
    return selected;
  }

  function defaultRouteCompareSelection(nodes, currentId) {
    const list = Array.isArray(nodes) ? nodes : [];
    const ids = list.map((node) => String(node?.id || node?.nodeId || ""));
    const current = String(currentId || "");
    const selected = [];
    if (current && ids.includes(current)) selected.push(current);
    const nextOnline = list.find((node) =>
      String(node?.id || node?.nodeId || "") !== current &&
      String(node?.status || node?.statusState || "") === "online"
    );
    const nextAny = list.find((node) =>
      String(node?.id || node?.nodeId || "") !== current &&
      !selected.includes(String(node?.id || node?.nodeId || ""))
    );
    const second = nextOnline || nextAny;
    if (second) {
      const id = String(second.id || second.nodeId || "");
      if (id && !selected.includes(id)) selected.push(id);
    }
    if (selected.length < 2) {
      for (const id of ids) {
        if (id && !selected.includes(id)) selected.push(id);
        if (selected.length >= 2) break;
      }
    }
    return selected.slice(0, 8);
  }

  function formatRouteCompareSummary(result) {
    const summary = window.OrbitRouteCompareSummary;
    if (!summary?.formatRouteCompareSummary) return "";
    return summary.formatRouteCompareSummary(result, { formatDate });
  }

  function routeCompareTrendMarkup(result) {
    if (!result || typeof result !== "object" || result.ok === false) return "";
    const trend = result.trend && typeof result.trend === "object"
      ? result.trend
      : null;
    if (!trend) return "";
    const addedRoutes = Math.max(0, Number(trend.addedRoutes) || 0);
    const removedRoutes = Math.max(0, Number(trend.removedRoutes) || 0);
    const addedVlans = Math.max(0, Number(trend.addedVlans) || 0);
    const removedVlans = Math.max(0, Number(trend.removedVlans) || 0);
    const changed = trend.changed === true ||
      addedRoutes + removedRoutes + addedVlans + removedVlans > 0;
    if (trend.hasPrevious !== true) {
      if (result.snapshotCreated) {
        const snapshotAt = result.snapshot?.createdAt || result.generatedAt;
        return `<div class="od-route-compare-trend is-baseline" data-od-route-compare-trend data-state="baseline">${icon("check", 12)}
          <span>${escapeHtml(t(
            `已保存首个对比快照（${formatDate(snapshotAt)}），后续对比将自动显示变化趋势。`,
            `Saved the first comparison snapshot (${formatDate(snapshotAt)}); future comparisons will show trends automatically.`
          ))}</span>
        </div>`;
      }
      return "";
    }
    const changes = [];
    if (addedRoutes) changes.push(t(`新增 ${addedRoutes} 条路由`, `${addedRoutes} routes added`));
    if (removedRoutes) changes.push(t(`移除 ${removedRoutes} 条路由`, `${removedRoutes} routes removed`));
    if (addedVlans) changes.push(t(`新增 ${addedVlans} 个 VLAN`, `${addedVlans} VLANs added`));
    if (removedVlans) changes.push(t(`移除 ${removedVlans} 个 VLAN`, `${removedVlans} VLANs removed`));
    const previousAt = formatDate(trend.previousAt);
    const message = changed
      ? t(
          `较上次快照（${previousAt}）发生变化：${changes.join("、")}`,
          `Changes since the previous snapshot (${previousAt}): ${changes.join(", ")}`
        )
      : result.snapshotDuplicate
        ? t(
            `与上次快照（${previousAt}）一致，未重复创建快照。`,
            `No changes since the previous snapshot (${previousAt}); no duplicate was created.`
          )
        : t(
            `与上次快照（${previousAt}）一致，没有路由或 VLAN 变化。`,
            `No route or VLAN changes since the previous snapshot (${previousAt}).`
          );
    return `<div class="od-route-compare-trend ${changed ? "is-changed" : "is-unchanged"}" data-od-route-compare-trend data-state="${changed ? "changed" : "unchanged"}">${icon(changed ? "activity" : "check", 12)}
      <span>${escapeHtml(message)}</span>
    </div>`;
  }

  function routeCompareSnapshotSelectionKey(ids) {
    return [...new Set((Array.isArray(ids) ? ids : [])
      .map((id) => String(id || "").trim())
      .filter(Boolean))].sort().join("|");
  }

  function routeCompareSnapshotsMarkup(options = {}) {
    const snapshots = Array.isArray(options.snapshots) ? options.snapshots : [];
    const selectedKey = routeCompareSnapshotSelectionKey(options.selectedIds);
    const busy = String(options.busy || "");
    const loading = options.loading === true;
    const loaded = options.loaded === true;
    const error = String(options.error || "");
    const message = String(options.message || "");
    const limit = Math.max(1, Number(options.limit) || 40);
    const snapshotCount = snapshots.length;
    const body = error
      ? `<div class="od-sys-inline-warning is-error" role="alert">${icon("warning", 12)} ${escapeHtml(error)}</div>`
      : loading && !loaded
        ? `<div class="od-route-compare-loading"><span class="tfiles-spinner is-small"></span> ${escapeHtml(t("正在读取历史快照…", "Loading snapshot history…"))}</div>`
        : !snapshotCount
          ? `<div class="od-route-compare-snapshots-empty">${icon("clock", 16)}
              <span>${escapeHtml(t(
                "还没有历史快照。点击“保存快照并对比”即可建立第一个基线。",
                "No snapshots yet. Use Save snapshot & compare to create the first baseline."
              ))}</span>
            </div>`
          : `<div class="od-route-compare-snapshot-list" role="list">${snapshots.map((snapshot) => {
              const id = String(snapshot?.id || "");
              if (!id) return "";
              const nodeIds = Array.isArray(snapshot.nodeIds)
                ? snapshot.nodeIds.map(String).filter(Boolean)
                : [];
              const names = (Array.isArray(snapshot.nodes) ? snapshot.nodes : [])
                .map((node) => String(node?.name || node?.nodeId || "").trim())
                .filter(Boolean);
              const matchesSelection = Boolean(selectedKey) &&
                routeCompareSnapshotSelectionKey(nodeIds) === selectedKey;
              const summary = snapshot.summary && typeof snapshot.summary === "object"
                ? snapshot.summary
                : {};
              const routes = summary.routes && typeof summary.routes === "object"
                ? summary.routes
                : {};
              const vlans = summary.vlans && typeof summary.vlans === "object"
                ? summary.vlans
                : {};
              const delta = snapshot.delta && typeof snapshot.delta === "object"
                ? snapshot.delta
                : {};
              const deltaParts = [
                Number(delta.addedRoutes) > 0 ? t(`路由 +${Number(delta.addedRoutes)}`, `routes +${Number(delta.addedRoutes)}`) : "",
                Number(delta.removedRoutes) > 0 ? t(`路由 -${Number(delta.removedRoutes)}`, `routes -${Number(delta.removedRoutes)}`) : "",
                Number(delta.addedVlans) > 0 ? t(`VLAN +${Number(delta.addedVlans)}`, `VLAN +${Number(delta.addedVlans)}`) : "",
                Number(delta.removedVlans) > 0 ? t(`VLAN -${Number(delta.removedVlans)}`, `VLAN -${Number(delta.removedVlans)}`) : ""
              ].filter(Boolean);
              const deltaChanged = delta.changed === true || deltaParts.length > 0;
              const signature = String(snapshot.signature || "");
              const deleteBusy = busy === `delete:${id}`;
              const createdAt = formatDate(snapshot.createdAt);
              return `<article class="od-route-compare-snapshot ${matchesSelection ? "is-current" : ""}" role="listitem" data-od-route-compare-snapshot="${attr(id)}">
                <div class="od-route-compare-snapshot-main">
                  <div class="od-route-compare-snapshot-head">
                    <strong>${escapeHtml(createdAt)}</strong>
                    ${matchesSelection ? `<span class="od-route-compare-snapshot-badge">${escapeHtml(t("当前选择", "Current selection"))}</span>` : ""}
                    ${signature ? `<code title="${attr(signature)}">${escapeHtml(signature.slice(0, 12))}</code>` : ""}
                  </div>
                  <small>${escapeHtml(names.join(" · ") || nodeIds.join(" · "))}</small>
                  <div class="od-route-compare-snapshot-meta">
                    <span>${escapeHtml(t(
                      `路由 ${Number(routes.total) || 0}（差异 ${Number(routes.different) || 0}）`,
                      `Routes ${Number(routes.total) || 0} (different ${Number(routes.different) || 0})`
                    ))}</span>
                    <span>${escapeHtml(t(
                      `VLAN ${Number(vlans.total) || 0}（差异 ${Number(vlans.different) || 0}）`,
                      `VLANs ${Number(vlans.total) || 0} (different ${Number(vlans.different) || 0})`
                    ))}</span>
                    <span class="${deltaChanged ? "is-changed" : "is-unchanged"}">${escapeHtml(deltaChanged
                      ? t(`较前次：${deltaParts.join("、")}`, `vs previous: ${deltaParts.join(", ")}`)
                      : t("较前次：无变化", "vs previous: no change"))}</span>
                  </div>
                </div>
                <button class="od-btn od-btn-secondary od-btn-sm od-route-compare-snapshot-delete" type="button" data-od-route-compare-snapshot-delete="${attr(id)}" ${busy ? "disabled" : ""} aria-label="${attr(t(`删除快照 ${createdAt}`, `Delete snapshot ${createdAt}`))}">
                  ${icon("trash", 11)} ${escapeHtml(deleteBusy ? t("删除中…", "Deleting…") : t("删除", "Delete"))}
                </button>
              </article>`;
            }).join("")}</div>`;
    return `<section class="od-route-compare-snapshots" data-od-route-compare-snapshots>
      <div class="od-route-compare-snapshots-head">
        <div>
          <strong>${icon("clock", 12)} ${escapeHtml(t("历史快照与趋势", "Snapshot history and trends"))}</strong>
          <small>${escapeHtml(t(
            `保留最近 ${limit} 个包含当前节点的对比快照；仅保存摘要与条目键。`,
            `Keeps the latest ${limit} comparison snapshots that include this node; only summaries and item keys are stored.`
          ))}</small>
        </div>
        <div class="od-row-actions">
          <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-route-compare-snapshots-refresh ${loading || busy ? "disabled" : ""}>${icon("refresh", 11)} ${escapeHtml(t("刷新快照", "Refresh snapshots"))}</button>
          ${snapshotCount ? `<button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-route-compare-snapshots-clear ${busy ? "disabled" : ""}>${icon("trash", 11)} ${escapeHtml(t("清空当前节点快照", "Clear snapshots for this node"))}</button>` : ""}
        </div>
      </div>
      ${message ? `<div class="od-route-compare-snapshot-message" role="status">${icon("check", 12)} ${escapeHtml(message)}</div>` : ""}
      ${body}
    </section>`;
  }

  function routeCompareMarkup(result, options = {}) {
    if (!result || typeof result !== "object" || result.ok === false) {
      return `<div class="od-sys-empty is-compact">${icon("info", 18)}
        <strong>${t("尚未生成跨节点对比", "No cross-node comparison yet")}</strong>
        <span>${t("选择 2–8 个节点并点击“对比所选节点”，将分别比较路由表与 VLAN。", "Select 2–8 nodes and choose Compare to compare routing tables and VLANs.")}</span>
      </div>`;
    }
    const nodes = Array.isArray(result.nodes) ? result.nodes : [];
    if (nodes.length < 2) {
      return `<div class="od-sys-empty is-compact">${icon("info", 18)}
        <strong>${t("没有可对比的节点", "No nodes to compare")}</strong>
        <span>${t("至少需要选择两个已保存的节点。", "At least two saved nodes are required.")}</span>
      </div>`;
    }
    const view = options.view === "vlans" ? "vlans" : "routes";
    const onlyDifferences = options.onlyDifferences !== false;
    const section = result[view] && typeof result[view] === "object"
      ? result[view]
      : {};
    const allRows = Array.isArray(section.rows) ? section.rows : [];
    const visibleRows = onlyDifferences
      ? allRows.filter((row) => row.kind !== "common")
      : allRows;
    const activeCount = Number.isFinite(Number(result.activeCount))
      ? Number(result.activeCount)
      : nodes.filter((node) => node.ok !== false).length;
    const failedNodes = nodes.filter((node) => node.ok === false);
    const statusLabels = {
      online: t("在线", "Online"),
      offline: t("离线", "Offline"),
      unchecked: t("未检测", "Unchecked")
    };
    const kindLabels = {
      common: t("共同", "Common"),
      different: t("差异", "Different"),
      single: t("单节点", "Single node")
    };
    const viewLabel = view === "routes" ? t("路由", "Routes") : t("VLAN", "VLANs");
    const nodeHeaders = nodes.map((node) => {
      const ok = node.ok !== false;
      const status = String(node.status || (ok ? "online" : "offline"));
      return `<th scope="col" class="${ok ? "" : "is-unavailable"}" data-od-route-compare-node-header="${attr(node.nodeId)}">
        <div class="od-route-compare-node-head">
          <strong>${escapeHtml(node.name || node.nodeId || "—")}</strong>
          <span class="od-route-compare-status is-${attr(status)}">${escapeHtml(statusLabels[status] || status)}</span>
        </div>
        <small>${ok
          ? escapeHtml(t(`${Number(node.routeCount) || 0} 路由 · ${Number(node.vlanCount) || 0} VLAN`, `${Number(node.routeCount) || 0} routes · ${Number(node.vlanCount) || 0} VLANs`))
          : escapeHtml(node.error || t("节点数据不可用", "Node data unavailable"))}</small>
      </th>`;
    }).join("");
    const rowMarkup = visibleRows.map((row) => {
      const kind = ["common", "different", "single"].includes(row.kind)
        ? row.kind
        : "single";
      const isRoute = view === "routes";
      const primary = isRoute
        ? (row.destination || "—")
        : `VLAN ${row.id === null || row.id === undefined ? "—" : row.id}`;
      const meta = isRoute
        ? [
            row.gateway ? `via ${row.gateway}` : "",
            row.device ? `dev ${row.device}` : "",
            row.metric !== null && row.metric !== undefined ? `metric ${row.metric}` : ""
          ].filter(Boolean).join(" · ")
        : [
            row.name || "",
            row.parent ? `parent ${row.parent}` : "",
            row.state || ""
          ].filter(Boolean).join(" · ");
      const presence = row.presence && typeof row.presence === "object"
        ? row.presence
        : {};
      const cells = nodes.map((node) => {
        if (node.ok === false) {
          return `<td class="is-unavailable" aria-label="${attr(t("节点不可用", "Node unavailable"))}">—</td>`;
        }
        const present = presence[node.nodeId] === true;
        return `<td class="${present ? "is-present" : "is-missing"}" data-present="${present ? "true" : "false"}" aria-label="${attr(present ? t("存在", "Present") : t("不存在", "Missing"))}">
          <span class="od-route-compare-mark">${present ? "✓" : "—"}</span>
        </td>`;
      }).join("");
      return `<tr class="is-${attr(kind)}" data-od-route-compare-kind="${attr(kind)}" data-od-route-compare-key="${attr(row.key || "")}">
        <th scope="row">
          <span class="od-route-compare-kind is-${attr(kind)}">${escapeHtml(kindLabels[kind] || kind)}</span>
          <code>${escapeHtml(primary)}</code>
          <small>${escapeHtml(meta || "—")}</small>
        </th>
        ${cells}
      </tr>`;
    }).join("");
    const failedMarkup = failedNodes.length
      ? `<div class="od-route-compare-errors">${failedNodes.map((node) =>
          `<div class="od-sys-inline-warning is-error">${icon("warning", 12)} <strong>${escapeHtml(node.name || node.nodeId)}</strong> ${escapeHtml(node.error || t("读取失败", "Read failed"))}</div>`
        ).join("")}</div>`
      : "";
    const compareNotice = activeCount < 2
      ? `<div class="od-sys-inline-warning">${icon("warning", 12)} ${t(
          `仅 ${activeCount} 个节点成功返回数据，无法判定共同/差异。请修复失败节点后重试。`,
          `Only ${activeCount} node returned data, so common/different cannot be determined. Fix the failed node and retry.`
        )}</div>`
      : "";
    const tableMarkup = visibleRows.length
      ? `<div class="od-route-compare-table-wrap" tabindex="0" role="region" aria-label="${attr(t("跨节点差异矩阵", "Cross-node difference matrix"))}">
          <table class="od-sys-table od-route-compare-table">
            <thead><tr>
              <th scope="col">${escapeHtml(viewLabel)} ${escapeHtml(t("条目", "entry"))}</th>
              ${nodeHeaders}
            </tr></thead>
            <tbody>${rowMarkup}</tbody>
          </table>
        </div>`
      : `<div class="od-sys-empty is-compact">${icon("check", 18)}
          <strong>${allRows.length && onlyDifferences
            ? t(`没有${viewLabel}差异`, `No ${viewLabel.toLowerCase()} differences`)
            : t(`没有可显示的${viewLabel}条目`, `No ${viewLabel.toLowerCase()} entries to display`)}</strong>
          <span>${allRows.length && onlyDifferences
            ? t("取消“仅显示差异”可查看所有共同条目。", "Uncheck Show differences only to view shared entries.")
            : t("所选节点的路由/ VLAN 读取结果为空。", "The selected nodes returned no routing/VLAN entries.")}</span>
        </div>`;
    return `<div class="od-route-compare-result" data-od-route-compare-result data-view="${attr(view)}">
      <div class="od-route-compare-summary" role="status" aria-live="polite">
        <span class="od-route-compare-pill is-common" data-od-route-compare-count="common"><strong>${escapeHtml(section.common || 0)}</strong> ${t("共同", "Common")}</span>
        <span class="od-route-compare-pill is-different" data-od-route-compare-count="different"><strong>${escapeHtml(section.different || 0)}</strong> ${t("差异", "Different")}</span>
        <span class="od-route-compare-pill is-missing" data-od-route-compare-count="missing"><strong>${escapeHtml(section.missing || 0)}</strong> ${t("缺失", "Missing")}</span>
        <span class="od-route-compare-pill is-active"><strong>${escapeHtml(activeCount)}</strong>/${escapeHtml(nodes.length)} ${t("可用", "available")}</span>
        <span class="od-route-compare-updated">${escapeHtml(formatDate(result.generatedAt))}</span>
      </div>
      ${routeCompareTrendMarkup(result)}
      ${compareNotice}
      ${failedMarkup}
      <div class="od-route-compare-toolbar">
        <div class="od-route-compare-tabs" role="tablist" aria-label="${attr(t("对比对象", "Comparison target"))}">
          <button type="button" class="${view === "routes" ? "is-active" : ""}" data-od-route-compare-view="routes" role="tab" aria-selected="${view === "routes" ? "true" : "false"}">${escapeHtml(t("路由", "Routes"))} <span>${escapeHtml(result.routes?.total || 0)}</span></button>
          <button type="button" class="${view === "vlans" ? "is-active" : ""}" data-od-route-compare-view="vlans" role="tab" aria-selected="${view === "vlans" ? "true" : "false"}">${escapeHtml(t("VLAN", "VLANs"))} <span>${escapeHtml(result.vlans?.total || 0)}</span></button>
        </div>
        <label class="od-route-compare-filter">
          <input type="checkbox" data-od-route-compare-only-diff ${onlyDifferences ? "checked" : ""}>
          ${escapeHtml(t("仅显示差异", "Show differences only"))}
        </label>
        <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-route-compare-copy>${icon("copy", 11)} ${escapeHtml(t("复制摘要", "Copy summary"))}</button>
      </div>
      ${tableMarkup}
      ${section.truncated ? `<div class="od-route-compare-truncated">${icon("info", 11)} ${escapeHtml(t(
        `条目超过显示上限，已截断展示；共 ${section.total || 0} 条。`,
        `Entries exceeded the display limit; showing the first ${visibleRows.length} of ${section.total || 0}.`
      ))}</div>` : ""}
    </div>`;
  }

  function routePolicyDiffMarkup(diff) {
    if (!diff || diff.empty) {
      return `<div class="od-route-diff-empty">${icon("info", 13)}
        <span>${t(
          "输入 1–64 行路由策略后，将实时对比当前路由表；预览不会修改远端网络。",
          "Enter 1–64 route policy lines to preview the live difference against the current routing table without changing the remote network."
        )}</span>
      </div>`;
    }
    if (!diff.ok) {
      return `<div class="od-route-diff-error" role="alert">${icon("warning", 14)}
        <div>
          <strong>${diff.line
            ? t(`第 ${diff.line} 行策略无法解析`, `Line ${diff.line} cannot be parsed`)
            : t("策略无法解析", "Policy cannot be parsed")}</strong>
          <span>${escapeHtml(diff.error || t("批量路由策略无效", "Invalid route policy"))}</span>
        </div>
      </div>`;
    }
    const backendLabels = {
      networkmanager: "NetworkManager",
      netplan: "Netplan",
      "systemd-networkd": "systemd-networkd"
    };
    const backendLabel = diff.backendSupported
      ? backendLabels[diff.backend] || diff.backend
      : t("未检测到持久化后端", "No persistent backend detected");
    const modeLabel = diff.mode === "delete"
      ? t("删除", "Delete")
      : diff.mode === "append"
        ? t("追加", "Append")
        : t("替换", "Replace");
    const persistLabel = diff.persist
      ? t("持久化写入", "Persistent")
      : diff.persistRequested && !diff.backendSupported
        ? t("持久化不可用，将按临时执行", "Persistent unavailable; runs temporarily")
        : t("仅临时生效", "Temporary only");
    const modeNote = diff.mode === "delete"
      ? t(
          "逐条执行 ip route del；未匹配项在真实执行时可能失败，已完成项不会自动回滚。",
          "Runs ip route del per entry; unmatched rows may fail and completed changes are not rolled back."
        )
      : t(
          "当前 replace 与 append 都按逐条 ip route replace 执行，不会清空未列出的现有路由。",
          "Both replace and append execute ip route replace per entry; existing routes not listed are never flushed."
        );
    const counts = diff.summary || {};
    const pills = [
      ["added", t("新增", "Added"), counts.added || 0],
      ["changed", t("变更", "Changed"), counts.changed || 0],
      ["removed", t("删除", "Removed"), counts.removed || 0],
      ["unchanged", t("不变", "Unchanged"), counts.unchanged || 0]
    ];
    if (counts.missing) {
      pills.push(["missing", t("未匹配", "Unmatched"), counts.missing]);
    }
    const kindLabels = {
      added: [t("新增", "Added"), "+"],
      changed: [t("变更", "Changed"), "~"],
      removed: [t("删除", "Removed"), "−"],
      unchanged: [t("不变", "Unchanged"), "="],
      missing: [t("未匹配", "Unmatched"), "!"]
    };
    const fieldLabels = {
      gateway: t("网关", "Gateway"),
      device: t("接口", "Interface"),
      metric: "Metric"
    };
    const itemMarkup = diff.items.map((item) => {
      const [label, symbol] = kindLabels[item.kind] || [item.kind, "•"];
      const primary = item.kind === "added" || item.kind === "missing"
        ? item.to
        : item.from || item.to;
      const routeBlock = item.kind === "changed"
        ? `<div class="od-route-diff-change">
            <div class="od-route-diff-before"><span>−</span><code>${escapeHtml(formatRouteForDiff(item.from))}</code></div>
            <div class="od-route-diff-after"><span>+</span><code>${escapeHtml(formatRouteForDiff(item.to))}</code></div>
          </div>`
        : `<code class="od-route-diff-route">${escapeHtml(formatRouteForDiff(primary))}</code>`;
      const fields = (item.fields || []).map((field) =>
        `<span class="od-route-diff-field"><b>${escapeHtml(fieldLabels[field.field] || field.field)}</b><code>${escapeHtml(routeDiffFieldValue(field.from))} → ${escapeHtml(routeDiffFieldValue(field.to))}</code></span>`
      ).join("");
      const extra = item.kind === "missing"
        ? `<div class="od-route-diff-item-note">${icon("warning", 11)} ${t(
            "当前路由表中未找到匹配项，真实删除时可能失败。",
            "No matching current route was found; the real delete may fail."
          )}</div>`
        : "";
      return `<article class="od-route-diff-item is-${attr(item.kind)}" data-od-diff-kind="${attr(item.kind)}" data-od-diff-line="${attr(item.line)}" role="listitem">
        <div class="od-route-diff-item-head">
          <span class="od-route-diff-badge is-${attr(item.kind)}">${escapeHtml(symbol)} ${escapeHtml(label)}</span>
          <span class="od-route-diff-line">L${escapeHtml(item.line)}</span>
        </div>
        ${routeBlock}
        ${fields ? `<div class="od-route-diff-fields">${fields}</div>` : ""}
        ${routeDiffMetaMarkup(item.from)}
        ${extra}
      </article>`;
    }).join("");
    return `<div class="od-route-diff-head">
        <div class="od-route-diff-title">
          ${icon("layers", 13)}
          <div>
            <strong>${t(`实时差异预览 · ${modeLabel}`, `Live diff preview · ${modeLabel}`)}</strong>
            <small>${t("仅预览，不会修改远端路由；实际应用仍会再次校验并弹出确认。", "Preview only; applying still revalidates and asks for confirmation.")}</small>
          </div>
        </div>
        <div class="od-route-diff-context">
          <span class="od-route-diff-context-pill">${escapeHtml(backendLabel)}</span>
          <span class="od-route-diff-context-pill ${diff.persist ? "is-persistent" : ""}">${escapeHtml(persistLabel)}</span>
        </div>
      </div>
      <div class="od-route-diff-summary" role="status" aria-live="polite" aria-atomic="true">
        ${pills.map(([kind, label, count]) =>
          `<span class="od-route-diff-pill is-${kind} ${count ? "" : "is-zero"}" data-od-diff-count="${kind}"><strong>${escapeHtml(count)}</strong> ${escapeHtml(label)}</span>`
        ).join("")}
        <span class="od-route-diff-untouched">${t(
          `当前 ${diff.currentCount} 条 · 未涉及 ${diff.untouchedCurrent} 条`,
          `${diff.currentCount} current · ${diff.untouchedCurrent} untouched`
        )}</span>
      </div>
      <div class="od-route-diff-note">${icon("info", 11)} ${escapeHtml(modeNote)}</div>
      ${diff.items.length
        ? `<div class="od-route-diff-list" role="list" tabindex="0" aria-label="${attr(t("路由差异明细", "Route diff details"))}">${itemMarkup}</div>`
        : `<div class="od-route-diff-empty is-compact">${icon("check", 12)} ${t("没有需要展示的路由变化。", "No route changes to display.")}</div>`}
      ${diff.truncated ? `<div class="od-route-diff-truncated">${t(
        `另有 ${diff.truncated} 项未在预览中展开。`,
        `${diff.truncated} more item(s) are omitted from this preview.`
      )}</div>` : ""}`;
  }

  function vlanPolicyDiffMarkup(diff) {
    if (!diff || diff.empty) {
      return `<div class="od-route-diff-empty is-compact">${icon("info", 11)} ${t(
        "填写父接口与 VLAN ID 后，将显示创建与删除操作对当前 VLAN 的影响。",
        "Enter a parent interface and VLAN ID to preview how create and delete affect current VLANs."
      )}</div>`;
    }
    if (!diff.ok) {
      return `<div class="od-route-diff-error is-compact" role="alert">${icon("warning", 12)}<span>${escapeHtml(diff.error || t("VLAN 参数无效", "Invalid VLAN arguments"))}</span></div>`;
    }
    const existingNames = (diff.matches || [])
      .map((vlan) => vlan.name || `VLAN ${vlan.id}`)
      .join(", ");
    const createKind = diff.create?.kind || "";
    const removeKind = diff.remove?.kind || "";
    const createText = createKind === "conflict"
      ? t(
          `创建冲突：ID ${diff.vlanId} 已存在${existingNames ? `（${existingNames}）` : ""}`,
          `Create conflict: ID ${diff.vlanId} already exists${existingNames ? ` (${existingNames})` : ""}`
        )
      : t(
          `创建：新增 ${diff.targetName}（${diff.parent} / ${diff.vlanId}）`,
          `Create: add ${diff.targetName} (${diff.parent} / ${diff.vlanId})`
        );
    const removeText = removeKind === "removed"
      ? t(
          `删除：将移除 ${diff.matches.length} 个匹配 VLAN（ID ${diff.vlanId}）`,
          `Delete: removes ${diff.matches.length} matching VLAN(s) (ID ${diff.vlanId})`
        )
      : t(
          `删除：当前没有 ID ${diff.vlanId} 的匹配 VLAN`,
          `Delete: no current VLAN matches ID ${diff.vlanId}`
        );
    return `<div class="od-vlan-diff-row">
      <span class="od-vlan-diff-pill is-${attr(createKind)}" data-od-vlan-diff-kind="create-${attr(createKind)}">${createKind === "conflict" ? icon("warning", 11) : icon("plus", 11)} ${escapeHtml(createText)}</span>
      <span class="od-vlan-diff-pill is-${attr(removeKind)}" data-od-vlan-diff-kind="delete-${attr(removeKind)}">${removeKind === "missing" ? icon("info", 11) : icon("trash", 11)} ${escapeHtml(removeText)}</span>
    </div>`;
  }

  function actionResultError(result, fallback) {
    if (!result || result.ok !== false) return "";
    return String(
      result.error ||
      result.message ||
      result.stderr ||
      result.stdout ||
      fallback ||
      "远程操作失败"
    ).trim();
  }

  function formatLoadValue(value) {
    const numeric = Number(value);
    return Number.isFinite(numeric) ? numeric.toFixed(2) : "—";
  }

  function overviewSummary(data) {
    const load = data?.load || {};
    const memory = data?.memory || {};
    const swap = data?.swap || {};
    const gpu = Array.isArray(data?.gpu) ? data.gpu : [];
    const hardware = data?.hardware && typeof data.hardware === "object"
      ? data.hardware
      : {};
    const lines = [
      `主机: ${data?.host || "—"}`,
      `内核: ${data?.kernel || "—"}`,
      `架构: ${data?.architecture || "—"}`,
      `CPU: ${data?.cpuModel || "—"}${data?.cores ? ` · ${data.cores} 核` : ""}`,
      `Load Average: ${formatLoadValue(load.one)} / ${formatLoadValue(load.five)} / ${formatLoadValue(load.fifteen)}`,
      `内存: ${formatBytes(memory.usedBytes)} / ${formatBytes(memory.totalBytes)}`,
      `Swap: ${formatBytes(swap.usedBytes)} / ${formatBytes(swap.totalBytes)}`,
      `GPU: ${gpu.length ? gpu.map((item) => {
        const thermal = gpuThermalText(item);
        return `${item.name || "GPU"}${thermal ? `（${thermal}）` : ""}`;
      }).join(", ") : "未检测到"}`,
      "",
      "硬件摘要:",
      ...Object.entries(hardware)
        .filter(([, value]) => ["string", "number", "boolean"].includes(typeof value))
        .slice(0, 16)
        .map(([key, value]) => `  ${key}: ${value}`)
    ];
    return lines.join("\n");
  }

  function storageSummary(data, thresholdInput = 90) {
    const mounts = Array.isArray(data?.mounts) ? data.mounts : [];
    const swap = data?.swap || {};
    const swapDevices = Array.isArray(data?.swapDevices) ? data.swapDevices : [];
    const backups = Array.isArray(data?.backups) ? data.backups : [];
    const threshold = normalizeStorageAlertThreshold(thresholdInput);
    const capacity = storageCapacityTotals(mounts);
    const alerts = mounts.filter((item) =>
      (mountUsePercent(item) ?? 0) >= threshold
    );
    return [
      `挂载点: ${mounts.length}`,
      `总容量: ${formatBytes(capacity.usedBytes)} / ${formatBytes(capacity.totalBytes)} · ${capacity.deviceCount} 个设备`,
      `容量告警: ${alerts.length} 个（阈值 ${threshold}%）`,
      ...mounts.map((item) =>
        `  ${item.mountpoint || "—"} · ${item.device || "—"} · ${item.fstype || "—"} · ${formatPercent(item.usePercent)} · ${item.readOnly ? "只读" : "读写"}`
      ),
      `Swap: ${formatBytes(swap.usedBytes)} / ${formatBytes(swap.totalBytes)}`,
      ...swapDevices.map((item) =>
        `  ${item.name || "—"} · ${item.type || "—"} · ${formatBytes(item.sizeBytes)}`
      ),
      `配置备份: ${backups.length}`
    ].join("\n");
  }

  function normalizeLvmUiData(raw) {
    const source = raw && typeof raw === "object" ? raw : {};
    const list = (value, limit = 200) =>
      Array.isArray(value) ? value.filter((item) => item && typeof item === "object").slice(0, limit) : [];
    const tools = source.availableTools && typeof source.availableTools === "object"
      ? source.availableTools
      : {};
    return {
      ok: source.ok !== false,
      error: typeof source.error === "string" ? source.error : "",
      availableTools: {
        pvs: tools.pvs === true,
        vgs: tools.vgs === true,
        lvs: tools.lvs === true,
        cryptsetup: tools.cryptsetup === true,
        blockdev: tools.blockdev === true,
        lsblk: tools.lsblk === true
      },
      pvs: list(source.pvs),
      vgs: list(source.vgs),
      lvs: list(source.lvs),
      luks: list(source.luks),
      mounts: list(source.mounts, 240),
      warnings: Array.isArray(source.warnings)
        ? source.warnings.map((item) => String(item).trim()).filter(Boolean).slice(0, 8)
        : []
    };
  }

  function networkConfigSummary(data) {
    const interfaces = Array.isArray(data?.interfaces) ? data.interfaces : [];
    const backups = Array.isArray(data?.backups) ? data.backups : [];
    return [
      `后端: ${data?.backend || "unsupported"}`,
      `可写: ${data?.writable ? "是" : "否"}`,
      `接口: ${interfaces.map((item) => item.name).filter(Boolean).join(", ") || "—"}`,
      `配置备份: ${backups.length}`,
      ...(data?.error ? [`错误: ${data.error}`] : [])
    ].join("\n");
  }

  let icon = (name, size = 16) => window.OrbitIcons?.get?.(name, size) || "";
  let t = (zh, _en) => zh;
  let notify = () => {};

  function mountOverview(win, host, context) {
    const store = win.data.systemCenter || (win.data.systemCenter = {});
    const api = context.api;
    const machineId = String(context.machineId);
    let disposed = false;
    let requestSeq = 0;
    const alive = () => !disposed && host.isConnected && (!context.isCurrent || context.isCurrent());

    const load = async (force = false) => {
      const cached = store.overview;
      if (!force && cached && !cached.error && Date.now() - Number(cached.at || 0) < 30000) {
        render();
        return;
      }
      const seq = ++requestSeq;
      store.overview = {
        ...(cached || {}),
        loading: !cached?.data,
        refreshing: Boolean(cached?.data)
      };
      render();
      try {
        const result = await api.multiPost("/node/system/overview", { id: machineId });
        if (!alive() || seq !== requestSeq) return;
        store.overview = {
          data: result || {},
          loading: false,
          refreshing: false,
          error: "",
          at: Date.now()
        };
      } catch (error) {
        if (!alive() || seq !== requestSeq) return;
        store.overview = {
          ...(store.overview || {}),
          loading: false,
          refreshing: false,
          error: error?.message || String(error)
        };
      }
      render();
    };

    const render = () => {
      const entry = store.overview || {};
      if (entry.loading && !entry.data) {
        host.innerHTML = `<div class="od-sys-panel">${loadingMarkup("正在读取系统负载、内存、Swap、GPU 与硬件摘要…")}</div>`;
        return;
      }
      if (entry.error && !entry.data) {
        host.innerHTML = `<div class="od-sys-panel">${errorMarkup(entry.error, "refresh-overview")}</div>`;
        return;
      }
      const data = entry.data || {};
      const load = data.load || {};
      const memory = data.memory || {};
      const swap = data.swap || {};
      const gpu = Array.isArray(data.gpu) ? data.gpu : [];
      const hardware = data.hardware && typeof data.hardware === "object"
        ? Object.entries(data.hardware).filter(([, value]) =>
            ["string", "number", "boolean"].includes(typeof value)
          )
        : [];
      const memoryPercent = percentOf(memory.usedBytes, memory.totalBytes);
      const swapPercent = percentOf(swap.usedBytes, swap.totalBytes);
      const loadValues = [
        { label: "1 分钟", value: load.one },
        { label: "5 分钟", value: load.five },
        { label: "15 分钟", value: load.fifteen }
      ];
      const maxLoad = Math.max(
        1,
        ...loadValues.map((item) => Number(item.value)).filter(Number.isFinite)
      );

      host.innerHTML = `<div class="od-sys-panel od-overview-panel">
        <header class="od-sys-header">
          <div>
            <span class="od-pane-eyebrow">SYSTEM OVERVIEW</span>
            <h3>系统概览</h3>
            <p>汇总当前节点的 CPU、Load Average、内存、Swap、GPU 与硬件摘要；所有数据均来自当前 SSH 连接。</p>
          </div>
          <div class="od-sys-header-actions">
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-sys-action="copy-overview">${icon("copy", 12)} 复制摘要</button>
            <button class="od-btn od-btn-secondary od-btn-sm ${entry.refreshing ? "is-busy" : ""}" type="button" data-od-sys-action="refresh-overview" ${entry.refreshing ? "disabled" : ""}>${icon("refresh", 12)} ${entry.refreshing ? "刷新中…" : "刷新"}</button>
          </div>
        </header>
        ${entry.error ? `<div class="od-sys-inline-warning">${icon("warning", 13)} ${escapeHtml(entry.error)}（显示上次结果）</div>` : ""}
        <div class="od-sys-summary-grid">
          <article><span>${icon("servers", 14)} 主机</span><strong class="is-wide-value">${escapeHtml(data.host || "—")}</strong><small>${escapeHtml(data.kernel || "—")}${data.architecture ? ` · ${escapeHtml(data.architecture)}` : ""}</small></article>
          <article><span>${icon("cpu", 14)} CPU</span><strong class="is-wide-value">${escapeHtml(data.cpuModel || "—")}</strong><small>${data.cores ? `${escapeHtml(data.cores)} 核` : "核心数未知"}</small></article>
          <article><span>${icon("activity", 14)} Load Average</span><strong class="is-wide-value">${escapeHtml(formatLoadValue(load.one))} / ${escapeHtml(formatLoadValue(load.five))} / ${escapeHtml(formatLoadValue(load.fifteen))}</strong><small>1 / 5 / 15 分钟</small></article>
          <article><span>${icon("memory", 14)} 内存</span><strong class="is-wide-value">${escapeHtml(formatBytes(memory.usedBytes))} / ${escapeHtml(formatBytes(memory.totalBytes))}</strong><small>${memoryPercent === null ? "使用率未知" : `${formatPercent(memoryPercent)} 已使用`}</small></article>
        </div>
        <div class="od-sys-two-column">
          <section class="od-sys-section">
            <div class="od-sys-section-head"><div><strong>${icon("activity", 13)} Load Average</strong><small>相对核心数的负载参考</small></div></div>
            <div class="od-load-grid">
              ${loadValues.map((item) => {
                const numeric = Number(item.value);
                const percent = Number.isFinite(numeric)
                  ? Math.min(100, (numeric / maxLoad) * 100)
                  : 0;
                return `<div class="od-load-item">
                  <span>${escapeHtml(item.label)}</span>
                  <strong>${escapeHtml(formatLoadValue(item.value))}</strong>
                  ${progressBar(percent, numeric > Math.max(1, Number(data.cores) || 1) ? "danger" : "teal")}
                </div>`;
              }).join("")}
            </div>
          </section>
          <section class="od-sys-section">
            <div class="od-sys-section-head"><div><strong>${icon("memory", 13)} 内存与 Swap</strong><small>实时容量与使用情况</small></div></div>
            <div class="od-resource-list">
              <div class="od-resource-row">
                <div><span>物理内存</span><strong>${escapeHtml(formatBytes(memory.usedBytes))} / ${escapeHtml(formatBytes(memory.totalBytes))}</strong></div>
                ${progressBar(memoryPercent ?? 0, (memoryPercent ?? 0) >= 90 ? "danger" : "teal")}
                <small>可用 ${escapeHtml(formatBytes(memory.availableBytes))}</small>
              </div>
              <div class="od-resource-row">
                <div><span>Swap</span><strong>${escapeHtml(formatBytes(swap.usedBytes))} / ${escapeHtml(formatBytes(swap.totalBytes))}</strong></div>
                ${progressBar(swapPercent ?? 0, (swapPercent ?? 0) >= 90 ? "danger" : "amber")}
                <small>空闲 ${escapeHtml(formatBytes(swap.freeBytes))}</small>
              </div>
            </div>
          </section>
        </div>
        <section class="od-sys-section">
          <div class="od-sys-section-head"><div><strong>${icon("cpu", 13)} GPU</strong><small>${gpu.length ? `${gpu.length} 个设备` : "未检测到 GPU"}</small></div></div>
          ${gpu.length
            ? `<div class="od-gpu-grid">${gpu.map((item) => {
                const used = Number(item.memoryUsedBytes);
                const total = Number(item.memoryTotalBytes);
                const percent = percentOf(used, total);
                const thermal = gpuThermalText(item);
                return `<article class="od-gpu-card">
                  <div><strong>${escapeHtml(item.name || "GPU")}</strong><span class="od-sys-pill ${percent !== null && percent >= 90 ? "is-warning" : "is-success"}">${escapeHtml(item.driver || "GPU")}</span></div>
                  <small>${escapeHtml(item.memoryTotalBytes ? `${formatBytes(used)} / ${formatBytes(total)}` : "显存信息不可用")}</small>
                  ${thermal ? `<small class="od-gpu-thermal">${escapeHtml(thermal)}</small>` : ""}
                  ${percent !== null ? progressBar(percent, percent >= 90 ? "danger" : "violet") : ""}
                </article>`;
              }).join("")}</div>`
            : `<div class="od-sys-empty">${icon("cpu", 24)}<strong>未检测到可用 GPU</strong><span>远端可能没有独立显卡、驱动或 nvidia-smi。</span></div>`}
        </section>
        <section class="od-sys-section">
          <div class="od-sys-section-head"><div><strong>${icon("info", 13)} 硬件摘要</strong><small>${hardware.length} 项信息</small></div></div>
          ${hardware.length
            ? `<div class="od-key-value-list">${hardware.slice(0, 24).map(([key, value]) =>
                `<span>${escapeHtml(key)}</span><strong>${escapeHtml(value)}</strong>`
              ).join("")}</div>`
            : `<div class="od-sys-empty">${icon("info", 22)}<strong>暂无硬件摘要</strong><span>当前系统未返回可用的硬件信息。</span></div>`}
        </section>
      </div>`;
    };

    host.addEventListener("click", (event) => {
      const action = event.target.closest?.("[data-od-sys-action]")?.dataset.odSysAction;
      if (action === "refresh-overview") {
        void load(true);
        return;
      }
      if (action === "copy-overview") {
        copyText(overviewSummary(store.overview?.data), notify);
      }
    });

    render();
    void load(false);
    return () => {
      disposed = true;
      requestSeq += 1;
    };
  }

  function mountStorage(win, host, context) {
    const store = win.data.systemCenter || (win.data.systemCenter = {});
    const machineId = String(context.machineId);
    store.storageForm = {
      device: "",
      mountpoint: "",
      fstype: "ext4",
      options: "defaults",
      persist: false,
      confirm: false,
      ...(store.storageForm || {})
    };
    store.swapForm = {
      path: "/swapfile",
      sizeMb: "1024",
      confirm: false,
      ...(store.swapForm || {})
    };
    store.lvmForm = {
      action: "lvCreate",
      device: "",
      vg: "",
      lv: "",
      name: "",
      devices: "",
      sizeMiB: "1024",
      resizeFilesystem: false,
      mappingName: "",
      confirm: false,
      ...(store.lvmForm || {})
    };
    delete store.lvmForm.passphrase;
    store.storageBusy = store.storageBusy || "";
    store.storageError = store.storageError || "";
    store.storageResult = store.storageResult || "";
    store.blockDevices = store.blockDevices || null;
    store.lvm = store.lvm || null;
    store.lvmBusy = store.lvmBusy || "";
    store.lvmError = store.lvmError || "";
    store.lvmResult = store.lvmResult || "";
    if (store.storageAlertMachineId !== machineId ||
        ![80, 90, 95].includes(Number(store.storageAlertThreshold))) {
      const state = readStorageAlertState(machineId);
      store.storageAlertThreshold = readStorageAlertThreshold(machineId);
      store.storageAlertHistory = state.events;
      store.storageAlertSignature = state.lastSignature;
      store.storageAlertMachineId = machineId;
    }
    store.storageAlertHistory = normalizeStorageAlertHistory(
      store.storageAlertHistory
    );
    const api = context.api;
    if (store.mountFavoritesMachineId !== machineId ||
        !Array.isArray(store.mountFavorites)) {
      store.mountFavorites = readMountFavorites(machineId);
      store.mountFavoritesMachineId = machineId;
    }
    if (typeof store.storageAlertSignature !== "string") store.storageAlertSignature = "";
    let disposed = false;
    let requestSeq = 0;
    let lvmRequestSeq = 0;
    const alive = () => !disposed && host.isConnected && (!context.isCurrent || context.isCurrent());
    const confirmAction = async (message) =>
      typeof context.confirm === "function"
        ? Boolean(await context.confirm(message))
        : false;
    const notifyStorageAlerts = (data) => {
      const mounts = Array.isArray(data?.mounts) ? data.mounts : [];
      const threshold = normalizeStorageAlertThreshold(store.storageAlertThreshold);
      const transition = storageAlertTransition(
        mounts,
        threshold,
        store.storageAlertSignature,
        Date.now()
      );
      const { snapshot, event } = transition;
      if (event) {
        store.storageAlertHistory = writeStorageAlertState(machineId, {
          lastSignature: snapshot.signature,
          events: appendStorageAlertHistory(
            store.storageAlertHistory,
            event
          )
        }).events;
      } else if (store.storageAlertSignature !== snapshot.signature) {
        store.storageAlertSignature = writeStorageAlertState(machineId, {
          lastSignature: snapshot.signature,
          events: store.storageAlertHistory
        }).lastSignature;
      }
      if (event && snapshot.signature && snapshot.alerts.length) {
        const names = snapshot.alerts.slice(0, 5).map((item) => item.mountpoint || "—").join("、");
        notify?.(
          t(
            `${snapshot.alerts.length} 个挂载点达到或超过 ${threshold}%：${names}${snapshot.alerts.length > 5 ? " 等" : ""}`,
            `${snapshot.alerts.length} mount(s) at or above ${threshold}%: ${names}${snapshot.alerts.length > 5 ? " and more" : ""}`
          ),
          "warning"
        );
      }
      store.storageAlertSignature = snapshot.signature;
    };

    const load = async (force = false) => {
      const cached = store.storage;
      if (!force && cached && !cached.error && Date.now() - Number(cached.at || 0) < 30000) {
        render();
        return;
      }
      const seq = ++requestSeq;
      store.storage = {
        ...(cached || {}),
        loading: !cached?.data,
        refreshing: Boolean(cached?.data)
      };
      render();
      try {
        const [result, blockResult] = await Promise.all([
          api.multiPost("/node/system/storage", { id: machineId }),
          api.multiPost("/node/system/blockDevices", { id: machineId }).catch((error) => ({
            ok: false,
            error: error?.message || String(error),
            devices: []
          }))
        ]);
        if (!alive() || seq !== requestSeq) return;
        store.storage = {
          data: result || {},
          loading: false,
          refreshing: false,
          error: "",
          at: Date.now()
        };
        store.blockDevices = {
          data: blockResult || { ok: true, devices: [] },
          loading: false,
          error: blockResult?.ok === false ? (blockResult.error || "") : "",
          at: Date.now()
        };
        notifyStorageAlerts(result);
      } catch (error) {
        if (!alive() || seq !== requestSeq) return;
        store.storage = {
          ...(store.storage || {}),
          loading: false,
          refreshing: false,
          error: error?.message || String(error)
        };
      }
      render();
    };

    const loadLvm = async (force = false) => {
      const cached = store.lvm;
      if (!force && cached && !cached.error && Date.now() - Number(cached.at || 0) < 30000) {
        render();
        return;
      }
      const seq = ++lvmRequestSeq;
      store.lvm = {
        ...(cached || {}),
        loading: !cached?.data,
        refreshing: Boolean(cached?.data),
        error: ""
      };
      render();
      try {
        const result = await api.multiPost("/node/system/lvm", { id: machineId });
        if (!alive() || seq !== lvmRequestSeq) return;
        const normalized = normalizeLvmUiData(result);
        store.lvm = {
          data: normalized,
          loading: false,
          refreshing: false,
          error: normalized.ok ? "" : (normalized.error || "无法读取 LVM 信息"),
          at: Date.now()
        };
      } catch (error) {
        if (!alive() || seq !== lvmRequestSeq) return;
        store.lvm = {
          ...(store.lvm || {}),
          loading: false,
          refreshing: false,
          error: error?.message || String(error)
        };
      }
      render();
    };

    const runAction = async (kind, endpoint, payload, confirmMessage, successMessage) => {
      if (store.storageBusy) return;
      if (!await confirmAction(confirmMessage)) return;
      if (store.storageBusy) return;
      store.storageBusy = kind;
      store.storageError = "";
      store.storageResult = "";
      render();
      try {
        const result = await api.multiPost(endpoint, {
          id: machineId,
          confirm: true,
          ...payload
        });
        if (!alive()) return;
        const error = actionResultError(result, "存储操作失败");
        if (error) throw new Error(error);
        store.storageBusy = "";
        store.storageResult = successMessage;
        store.storageForm.confirm = false;
        store.swapForm.confirm = false;
        notify?.(successMessage, "success");
        store.storage = { ...(store.storage || {}), at: 0 };
        await load(true);
      } catch (error) {
        if (!alive()) return;
        store.storageBusy = "";
        store.storageError = error?.message || String(error);
        render();
      }
    };

    const lvmActionOptions = [
      ["pvCreate", "创建物理卷 (PV)", "Create physical volume"],
      ["vgCreate", "创建卷组 (VG)", "Create volume group"],
      ["lvCreate", "创建逻辑卷 (LV)", "Create logical volume"],
      ["lvExtend", "扩展逻辑卷", "Extend logical volume"],
      ["pvRemove", "移除物理卷", "Remove physical volume"],
      ["vgRemove", "移除卷组", "Remove volume group"],
      ["lvRemove", "移除逻辑卷", "Remove logical volume"],
      ["luksFormat", "格式化 LUKS2", "Format LUKS2"],
      ["luksOpen", "打开 LUKS 映射", "Open LUKS mapping"],
      ["luksClose", "关闭 LUKS 映射", "Close LUKS mapping"]
    ];
    if (!lvmActionOptions.some(([value]) => value === store.lvmForm.action)) {
      store.lvmForm.action = "lvCreate";
    }
    const lvmActionTools = {
      pvCreate: ["pvs"],
      vgCreate: ["pvs", "vgs"],
      lvCreate: ["vgs", "lvs"],
      lvExtend: ["vgs", "lvs"],
      lvRemove: ["vgs", "lvs"],
      vgRemove: ["vgs"],
      pvRemove: ["pvs"],
      luksFormat: ["cryptsetup"],
      luksOpen: ["cryptsetup"],
      luksClose: ["cryptsetup"]
    };
    const lvmActionLabel = (action) => {
      const found = lvmActionOptions.find((item) => item[0] === action);
      return found ? t(found[1], found[2]) : action;
    };
    const currentLvmData = () => normalizeLvmUiData(store.lvm?.data || {});
    const lvmActionAvailable = (action, data = currentLvmData()) => {
      const required = lvmActionTools[action];
      const tools = data.availableTools || {};
      return Boolean(required && required.every((tool) => tools[tool] === true));
    };
    const lvmActionUnavailableMessage = (action, data = currentLvmData()) => {
      const required = lvmActionTools[action] || [];
      const tools = data.availableTools || {};
      const missing = required.filter((tool) => tools[tool] !== true);
      if (!missing.length) return "";
      if (missing.includes("cryptsetup")) {
        return t(
          "远端缺少 cryptsetup，无法执行 LUKS 操作。",
          "cryptsetup is unavailable; LUKS actions are disabled."
        );
      }
      return t(
        `远端缺少 ${missing.join(" / ")}，无法执行该 LVM 操作。`,
        `${missing.join(" / ")} is unavailable for this LVM action.`
      );
    };
    const readLvmFormState = (form) => {
      const current = store.lvmForm || {};
      const elements = form?.elements || {};
      const value = (name) => {
        const element = elements[name];
        return element ? String(element.value || "") : String(current[name] || "");
      };
      const checked = (name) => {
        const element = elements[name];
        return element ? Boolean(element.checked) : Boolean(current[name]);
      };
      return {
        action: value("action") || current.action || "lvCreate",
        device: value("device"),
        vg: value("vg"),
        lv: value("lv"),
        name: value("name"),
        devices: value("devices"),
        sizeMiB: value("sizeMiB"),
        resizeFilesystem: checked("resizeFilesystem"),
        mappingName: value("mappingName"),
        confirm: checked("confirm")
      };
    };
    const ensureLvmActionAvailable = (action) => {
      const data = currentLvmData();
      if (lvmActionAvailable(action, data)) return true;
      store.lvmError = lvmActionUnavailableMessage(action, data) ||
        t("当前操作所需的远端工具不可用。", "A required remote tool is unavailable for this action.");
      store.lvmResult = "";
      render();
      return false;
    };
    const lvmConfirmationText = (action, payload) => {
      if (action === "pvCreate") {
        return t(
          `确定在 ${payload.device} 上创建 LVM 物理卷？\n\n当前设备必须未挂载、无文件系统与子分区。`,
          `Create an LVM physical volume on ${payload.device}?\n\nThe device must be unmounted and contain no filesystem or child partitions.`
        );
      }
      if (action === "vgCreate") {
        return t(
          `确定使用 ${(payload.devices || []).join("、")} 创建卷组 ${payload.name}？`,
          `Create volume group ${payload.name} using ${(payload.devices || []).join(", ")}?`
        );
      }
      if (action === "lvCreate") {
        return t(
          `确定从卷组 ${payload.vg} 创建 ${payload.sizeMiB} MiB 的逻辑卷 ${payload.lv}？`,
          `Create logical volume ${payload.lv} (${payload.sizeMiB} MiB) in ${payload.vg}?`
        );
      }
      if (action === "lvExtend") {
        return t(
          `确定将逻辑卷 ${payload.vg}/${payload.lv} 扩展 ${payload.sizeMiB} MiB？${payload.resizeFilesystem ? "\n\n将尝试自动扩展文件系统。" : ""}`,
          `Extend ${payload.vg}/${payload.lv} by ${payload.sizeMiB} MiB?${payload.resizeFilesystem ? "\n\nFilesystem growth will be attempted." : ""}`
        );
      }
      if (action === "lvRemove") {
        return t(
          `确定永久删除逻辑卷 ${payload.vg}/${payload.lv}？\n\n卷内数据将不可恢复。`,
          `Permanently remove logical volume ${payload.vg}/${payload.lv}?\n\nData on the volume cannot be recovered.`
        );
      }
      if (action === "vgRemove") {
        return t(
          `确定永久删除卷组 ${payload.name}？\n\n卷组必须不含逻辑卷。`,
          `Permanently remove volume group ${payload.name}?\n\nThe group must not contain logical volumes.`
        );
      }
      if (action === "pvRemove") {
        return t(
          `确定永久移除物理卷 ${payload.device}？`,
          `Permanently remove physical volume ${payload.device}?`
        );
      }
      if (action === "luksFormat") {
        return t(
          `确定将 ${payload.device} 格式化为 LUKS2？\n\n此操作会销毁设备现有数据且不可撤销，口令仅通过标准输入发送。`,
          `Format ${payload.device} as LUKS2?\n\nThis destroys existing data and cannot be undone. The passphrase is sent only through stdin.`
        );
      }
      if (action === "luksOpen") {
        return t(
          `确定解锁 ${payload.device} 并创建映射 ${payload.mappingName}？`,
          `Unlock ${payload.device} and create mapping ${payload.mappingName}?`
        );
      }
      return t(
        `确定关闭 LUKS 映射 ${payload.mappingName}？`,
        `Close LUKS mapping ${payload.mappingName}?`
      );
    };

    const runLvmAction = async (action, payload, successMessage) => {
      if (store.lvmBusy) return;
      if (!ensureLvmActionAvailable(action)) return;
      if (!await confirmAction(lvmConfirmationText(action, payload))) return;
      if (store.lvmBusy) return;
      store.lvmBusy = action;
      store.lvmError = "";
      store.lvmResult = "";
      render();
      try {
        const result = await api.multiPost("/node/system/lvmAction", {
          id: machineId,
          confirm: true,
          action,
          ...payload
        });
        if (!alive()) return;
        const error = actionResultError(result, "LVM/LUKS 操作失败");
        if (error) throw new Error(error);
        store.lvmBusy = "";
        store.lvmError = "";
        store.lvmResult = successMessage;
        store.lvmForm.confirm = false;
        notify?.(successMessage, "success");
        store.storage = { ...(store.storage || {}), at: 0 };
        store.blockDevices = { ...(store.blockDevices || {}), at: 0 };
        store.lvm = { ...(store.lvm || {}), at: 0 };
        await Promise.all([load(true), loadLvm(true)]);
      } catch (error) {
        if (!alive()) return;
        store.lvmBusy = "";
        store.lvmError = error?.message || String(error);
        render();
      }
    };

    const renderLvmFormFields = (form) => {
      const action = form.action;
      const textField = (name, label, placeholder, options = {}) => `<label class="od-lvm-field ${options.wide ? "is-wide" : ""}">
        <span>${escapeHtml(label)}</span>
        <input class="od-input" name="${attr(name)}" value="${attr(form[name] || "")}" placeholder="${attr(placeholder)}" ${options.numeric ? 'inputmode="numeric"' : 'autocomplete="off"'}${options.list ? ' list="od-lvm-device-list"' : ""} spellcheck="false">
      </label>`;
      const passwordField = () => `<label class="od-lvm-field is-wide">
        <span>${t("LUKS 口令", "LUKS passphrase")}</span>
        <input class="od-input" type="password" name="passphrase" value="" autocomplete="new-password" placeholder="${attr(t("8–1024 个字符，不会保存到本机", "8–1024 characters; never stored locally"))}" spellcheck="false">
      </label>`;
      if (action === "pvCreate" || action === "pvRemove" || action === "luksFormat") {
        return textField(
          "device",
          t("块设备路径", "Block device"),
          "/dev/sdb1",
          { wide: true, list: true }
        ) + (action === "luksFormat" ? passwordField() : "");
      }
      if (action === "vgCreate") {
        return textField("name", t("卷组名", "Volume group name"), "data_vg")
          + textField(
            "devices",
            t("物理卷列表（空格或逗号分隔）", "Physical volumes (space/comma separated)"),
            "/dev/sdb1 /dev/sdc1",
            { wide: true }
          );
      }
      if (action === "vgRemove") {
        return textField("name", t("卷组名", "Volume group name"), "data_vg", { wide: true });
      }
      if (action === "lvCreate" || action === "lvExtend" || action === "lvRemove") {
        let fields = textField("vg", t("卷组名", "Volume group"), "data_vg")
          + textField("lv", t("逻辑卷名", "Logical volume"), "work");
        if (action !== "lvRemove") {
          fields += textField(
            "sizeMiB",
            action === "lvExtend"
              ? t("增加容量（MiB）", "Add size (MiB)")
              : t("容量（MiB）", "Size (MiB)"),
            "1024",
            { numeric: true }
          );
        }
        if (action === "lvExtend") {
          fields += `<label class="od-sys-check is-wide"><input type="checkbox" name="resizeFilesystem" ${form.resizeFilesystem ? "checked" : ""}> ${t("同时尝试扩展文件系统（lvextend -r）", "Also grow the filesystem (lvextend -r)")}</label>`;
        }
        return fields;
      }
      if (action === "luksOpen") {
        return textField("device", t("LUKS 设备", "LUKS device"), "/dev/sdb1", { list: true })
          + textField("mappingName", t("映射名", "Mapping name"), "secure")
          + passwordField();
      }
      return textField(
        "mappingName",
        t("映射名", "Mapping name"),
        "secure",
        { wide: true }
      );
    };

    const renderLvmInventory = (data, form, blockDevices, lvmBusy) => {
      const pvs = data.pvs;
      const vgs = data.vgs;
      const lvs = data.lvs;
      const luks = data.luks;
      const actionReady = (action) => lvmActionAvailable(action, data);
      const lvmToolsIncomplete = !data.availableTools.pvs ||
        !data.availableTools.vgs ||
        !data.availableTools.lvs;
      const warnings = [];
      const addWarning = (message) => {
        const text = String(message || "").trim();
        if (text && !warnings.includes(text)) warnings.push(text);
      };
      if (lvmToolsIncomplete) {
        addWarning(t(
          "未检测到完整 LVM 工具（pvs/vgs/lvs），当前仅显示 lsblk 兜底信息。",
          "LVM tools (pvs/vgs/lvs) are incomplete; showing lsblk fallback only."
        ));
      }
      if (!data.availableTools.cryptsetup) {
        addWarning(t(
          "远端缺少 cryptsetup，LUKS 格式化/打开/关闭不可用。",
          "cryptsetup is unavailable; LUKS format/open/close are disabled."
        ));
      }
      for (const warning of data.warnings) {
        if (lvmToolsIncomplete && /LVM 命令行工具|lsblk 只读兜底|LVM tools/i.test(warning)) continue;
        if (!data.availableTools.cryptsetup && /cryptsetup/i.test(warning)) continue;
        addWarning(warning);
      }
      const deviceOptions = blockDevices
        .map((item) => {
          const raw = String(item.name || "").trim();
          if (!raw) return "";
          return raw.startsWith("/dev/") ? raw : `/dev/${raw}`;
        })
        .filter(Boolean);
      const tableMessage = (text) => `<div class="od-lvm-empty">${icon("layers", 18)} ${escapeHtml(text)}</div>`;
      const pvTable = pvs.length
        ? `<div class="od-sys-table-wrap"><table class="od-sys-table od-lvm-table">
            <thead><tr><th>${t("设备", "Device")}</th><th>${t("卷组", "VG")}</th><th>${t("容量", "Size")}</th><th>${t("空闲", "Free")}</th><th>${t("操作", "Actions")}</th></tr></thead>
            <tbody>${pvs.map((item) => `<tr>
              <td><code>${escapeHtml(item.device)}</code></td>
              <td>${escapeHtml(item.vg || "—")}</td>
              <td>${escapeHtml(formatBytes(item.sizeBytes))}</td>
              <td>${escapeHtml(formatBytes(item.freeBytes))}</td>
              <td><div class="od-row-actions">
                ${!item.vg ? `<button class="od-btn od-btn-ghost od-btn-sm" type="button" data-od-lvm-fill-action="luksFormat" data-od-lvm-device="${attr(item.device)}" ${lvmBusy || !actionReady("luksFormat") ? "disabled" : ""}>${icon("shield", 11)} ${t("格式化 LUKS", "Format LUKS")}</button>` : ""}
                <button class="od-btn od-btn-danger-ghost od-btn-sm" type="button" data-od-lvm-quick-action="pvRemove" data-od-lvm-device="${attr(item.device)}" ${lvmBusy || item.vg || !actionReady("pvRemove") ? "disabled" : ""}>${icon("trash", 11)} ${t("移除", "Remove")}</button>
              </div></td>
            </tr>`).join("")}</tbody>
          </table></div>`
        : tableMessage(t("没有物理卷", "No physical volumes"));
      const vgTable = vgs.length
        ? `<div class="od-sys-table-wrap"><table class="od-sys-table od-lvm-table">
            <thead><tr><th>${t("卷组", "VG")}</th><th>PV</th><th>LV</th><th>${t("容量 / 空闲", "Size / Free")}</th><th>${t("操作", "Actions")}</th></tr></thead>
            <tbody>${vgs.map((item) => `<tr>
              <td><code>${escapeHtml(item.name)}</code></td>
              <td>${escapeHtml(item.pvCount)}</td>
              <td>${escapeHtml(item.lvCount)}</td>
              <td>${escapeHtml(formatBytes(item.sizeBytes))} / ${escapeHtml(formatBytes(item.freeBytes))}</td>
              <td><div class="od-row-actions">
                <button class="od-btn od-btn-ghost od-btn-sm" type="button" data-od-lvm-fill-action="lvCreate" data-od-lvm-vg="${attr(item.name)}" ${lvmBusy || !actionReady("lvCreate") ? "disabled" : ""}>${icon("plus", 11)} ${t("创建 LV", "Create LV")}</button>
                <button class="od-btn od-btn-danger-ghost od-btn-sm" type="button" data-od-lvm-quick-action="vgRemove" data-od-lvm-vg="${attr(item.name)}" ${lvmBusy || item.lvCount || !actionReady("vgRemove") ? "disabled" : ""}>${icon("trash", 11)} ${t("移除", "Remove")}</button>
              </div></td>
            </tr>`).join("")}</tbody>
          </table></div>`
        : tableMessage(t("没有卷组", "No volume groups"));
      const lvTable = lvs.length
        ? `<div class="od-sys-table-wrap"><table class="od-sys-table od-lvm-table">
            <thead><tr><th>${t("逻辑卷", "LV")}</th><th>${t("卷组", "VG")}</th><th>${t("大小", "Size")}</th><th>${t("数据%", "Data %")}</th><th>${t("操作", "Actions")}</th></tr></thead>
            <tbody>${lvs.map((item) => `<tr>
              <td><code title="${attr(item.path)}">${escapeHtml(item.name)}</code></td>
              <td>${escapeHtml(item.vg || "—")}</td>
              <td>${escapeHtml(formatBytes(item.sizeBytes))}</td>
              <td>${item.dataPercent === null || item.dataPercent === undefined ? "—" : `${escapeHtml(item.dataPercent)}%`}</td>
              <td><div class="od-row-actions">
                <button class="od-btn od-btn-ghost od-btn-sm" type="button" data-od-lvm-fill-action="lvExtend" data-od-lvm-vg="${attr(item.vg)}" data-od-lvm-lv="${attr(item.name)}" ${lvmBusy || !actionReady("lvExtend") ? "disabled" : ""}>${icon("plus", 11)} ${t("扩展", "Extend")}</button>
                <button class="od-btn od-btn-danger-ghost od-btn-sm" type="button" data-od-lvm-quick-action="lvRemove" data-od-lvm-vg="${attr(item.vg)}" data-od-lvm-lv="${attr(item.name)}" ${lvmBusy || !actionReady("lvRemove") ? "disabled" : ""}>${icon("trash", 11)} ${t("移除", "Remove")}</button>
              </div></td>
            </tr>`).join("")}</tbody>
          </table></div>`
        : tableMessage(t("没有逻辑卷", "No logical volumes"));
      const luksTable = luks.length
        ? `<div class="od-sys-table-wrap"><table class="od-sys-table od-lvm-table">
            <thead><tr><th>${t("类型", "Kind")}</th><th>${t("名称", "Name")}</th><th>${t("路径 / 父设备", "Path / Parent")}</th><th>${t("大小", "Size")}</th><th>${t("挂载点", "Mounts")}</th><th>${t("操作", "Actions")}</th></tr></thead>
            <tbody>${luks.map((item) => {
              const mapping = item.kind === "mapping";
              const mounted = Array.isArray(item.mountpoints) && item.mountpoints.length > 0;
              return `<tr>
                <td><span class="od-sys-pill ${mapping ? "is-success" : "is-warning"}">${escapeHtml(mapping ? t("映射", "Mapping") : "LUKS")}</span></td>
                <td><code>${escapeHtml(item.name || "—")}</code></td>
                <td><code title="${attr(item.path || "")}">${escapeHtml(item.path || "—")}</code>${item.parent ? `<small>${escapeHtml(t(`父设备 ${item.parent}`, `Parent ${item.parent}`))}</small>` : ""}</td>
                <td>${escapeHtml(formatBytes(item.sizeBytes))}</td>
                <td>${mounted ? escapeHtml(item.mountpoints.join("、")) : "—"}</td>
                <td>${mapping
                  ? `<button class="od-btn od-btn-danger-ghost od-btn-sm" type="button" data-od-lvm-quick-action="luksClose" data-od-lvm-mapping="${attr(item.name)}" ${lvmBusy || mounted || !actionReady("luksClose") ? "disabled" : ""}>${icon("x", 11)} ${t("关闭映射", "Close")}</button>`
                  : `<button class="od-btn od-btn-ghost od-btn-sm" type="button" data-od-lvm-fill-action="luksOpen" data-od-lvm-device="${attr(item.path)}" ${lvmBusy || !actionReady("luksOpen") ? "disabled" : ""}>${icon("shield", 11)} ${t("打开", "Open")}</button>`}</td>
              </tr>`;
            }).join("")}</tbody>
          </table></div>`
        : tableMessage(t("未检测到 LUKS 设备或映射", "No LUKS devices or mappings"));
      return `<section class="od-sys-section od-lvm-section" data-od-lvm-panel>
        <div class="od-sys-section-head">
          <div><strong>${icon("layers", 13)} LVM / LUKS ${t("受控管理", "Controlled management")}</strong><small>${pvs.length} PV · ${vgs.length} VG · ${lvs.length} LV · ${luks.length} LUKS</small></div>
          <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-lvm-refresh ${lvmBusy ? "disabled" : ""}>${icon("refresh", 11)} ${t("刷新 LVM", "Refresh LVM")}</button>
        </div>
        ${warnings.map((warning) => `<div class="od-sys-inline-warning">${icon("info", 13)} ${escapeHtml(warning)}</div>`).join("")}
        <div class="od-lvm-overview">
          <div class="od-lvm-card"><h4>${t("物理卷 PV", "Physical volumes")}</h4>${pvTable}</div>
          <div class="od-lvm-card"><h4>${t("卷组 VG", "Volume groups")}</h4>${vgTable}</div>
          <div class="od-lvm-card"><h4>${t("逻辑卷 LV", "Logical volumes")}</h4>${lvTable}</div>
          <div class="od-lvm-card"><h4>${t("LUKS 加密卷", "LUKS volumes")}</h4>${luksTable}</div>
        </div>
        <form class="od-sys-form od-lvm-form" data-od-lvm-form novalidate>
          <div class="od-lvm-form-head">
            <div><strong>${t("受控 LVM/LUKS 操作", "Controlled LVM/LUKS action")}</strong><small>${t("所有写入均需确认；设备/卷名与挂载状态会在远端再次预检。", "Every write needs confirmation; device/name and mount state are preflighted remotely again.")}</small></div>
            <label class="od-lvm-action-select"><span>${t("操作", "Action")}</span>
              <select class="od-select" name="action" data-od-lvm-action-select ${lvmBusy ? "disabled" : ""}>
                ${lvmActionOptions.map(([value, zh, en]) => {
                  const available = actionReady(value);
                  return `<option value="${value}" ${form.action === value ? "selected" : ""} ${available ? "" : "disabled"}>${escapeHtml(t(zh, en))}</option>`;
                }).join("")}
              </select>
            </label>
          </div>
          <div class="od-lvm-fields">
            ${renderLvmFormFields(form)}
          </div>
          <p class="od-sys-note">${icon("shield", 12)} ${t("LUKS 口令仅随本次操作通过标准输入发送，不写入本地偏好或远程命令参数。格式化与删除操作不可恢复。", "LUKS passphrases are sent only through stdin for this action and are never stored in preferences or remote command arguments. Formatting and deletion are irreversible.")}</p>
          <label class="od-sys-check"><input type="checkbox" name="confirm" ${form.confirm ? "checked" : ""}> ${t("我确认执行上述 LVM/LUKS 操作并理解数据风险", "I confirm this LVM/LUKS operation and understand the data risk")}</label>
          <button class="od-btn od-btn-primary od-btn-sm" type="submit" ${lvmBusy || !actionReady(form.action) ? "disabled" : ""}>${lvmBusy ? t("正在执行…", "Running…") : escapeHtml(lvmActionLabel(form.action))}</button>
          ${deviceOptions.length ? `<datalist id="od-lvm-device-list">${deviceOptions.map((device) => `<option value="${attr(device)}"></option>`).join("")}</datalist>` : ""}
        </form>
      </section>`;
    };

    const render = () => {
      const entry = store.storage || {};
      if (entry.loading && !entry.data) {
        host.innerHTML = `<div class="od-sys-panel">${loadingMarkup("正在读取挂载点、容量、inode、Swap 与配置备份…")}</div>`;
        return;
      }
      if (entry.error && !entry.data) {
        host.innerHTML = `<div class="od-sys-panel">${errorMarkup(entry.error, "refresh-storage")}</div>`;
        return;
      }
      const data = entry.data || {};
      const mounts = Array.isArray(data.mounts) ? data.mounts : [];
      const favorites = normalizeMountFavorites(store.mountFavorites);
      const favoriteSet = new Set(favorites);
      const displayMounts = sortedMounts(mounts, favorites);
      const swap = data.swap || {};
      const swapDevices = Array.isArray(data.swapDevices) ? data.swapDevices : [];
      const backups = Array.isArray(data.backups) ? data.backups : [];
      const blockEntry = store.blockDevices || {};
      const blockData = blockEntry.data || {};
      const blockDevices = Array.isArray(blockData.devices) ? blockData.devices : [];
      const blockError = blockEntry.error || (blockData.ok === false ? (blockData.error || "无法读取块设备") : "");
      const lvmEntry = store.lvm || {};
      const lvmData = normalizeLvmUiData(lvmEntry.data || {});
      const lvmError = lvmEntry.error ||
        (lvmData.ok ? "" : (lvmData.error || t("无法读取 LVM/LUKS 信息", "Unable to read LVM/LUKS information")));
      const lvmBusy = store.lvmBusy || "";
      const lvmForm = store.lvmForm;
      const alertThreshold = normalizeStorageAlertThreshold(store.storageAlertThreshold);
      const alertHistory = normalizeStorageAlertHistory(store.storageAlertHistory);
      const recentAlertHistory = alertHistory.slice(0, 40);
      const alertMounts = mounts.filter((item) =>
        (mountUsePercent(item) ?? 0) >= alertThreshold
      );
      const capacity = storageCapacityTotals(mounts);
      const totalBytes = capacity.totalBytes;
      const usedBytes = capacity.usedBytes;
      const swapPercent = percentOf(swap.usedBytes, swap.totalBytes);
      const busy = store.storageBusy || "";
      const mountForm = store.storageForm;
      const swapForm = store.swapForm;
      const fstypeOptions = [...new Set([
        mountForm.fstype,
        "ext4",
        "xfs",
        "btrfs",
        "vfat",
        "exfat",
        "ntfs",
        "tmpfs"
      ].filter((item) => item && item !== "auto"))];
      const tmpfsSelected = mountForm.fstype === "tmpfs";

      host.innerHTML = `<div class="od-sys-panel od-storage-panel">
        <header class="od-sys-header">
          <div>
            <span class="od-pane-eyebrow">STORAGE & SWAP</span>
            <h3>存储与交换</h3>
            <p>查看挂载点容量、文件系统、inode 与只读状态，并通过显式确认执行挂载、卸载、Swap 创建/移除和配置回滚。</p>
          </div>
          <div class="od-sys-header-actions">
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-sys-action="copy-storage">${icon("copy", 12)} 复制摘要</button>
            <button class="od-btn od-btn-secondary od-btn-sm ${entry.refreshing ? "is-busy" : ""}" type="button" data-od-sys-action="refresh-storage" ${entry.refreshing || busy || lvmBusy ? "disabled" : ""}>${icon("refresh", 12)} ${entry.refreshing ? "刷新中…" : "刷新"}</button>
          </div>
        </header>
        ${entry.error ? `<div class="od-sys-inline-warning">${icon("warning", 13)} ${escapeHtml(entry.error)}（显示上次结果）</div>` : ""}
        ${store.storageError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.storageError)}</div>` : ""}
        ${store.storageResult ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(store.storageResult)}</div>` : ""}
        ${alertMounts.length ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(t(`${alertMounts.length} 个挂载点使用率达到或超过 ${alertThreshold}%：${alertMounts.map((item) => item.mountpoint || "—").join("、")}`, `${alertMounts.length} mount(s) at or above ${alertThreshold}%: ${alertMounts.map((item) => item.mountpoint || "—").join(", ")}`))}</div>` : ""}
        <div class="od-sys-summary-grid">
          <article><span>${icon("disk", 14)} 挂载点</span><strong>${mounts.length}</strong><small>${mounts.filter((item) => item.readOnly).length} 个只读 · ${alertMounts.length} 个容量告警</small></article>
          <article><span>${icon("database", 14)} 总容量</span><strong class="is-wide-value">${escapeHtml(formatBytes(usedBytes))} / ${escapeHtml(formatBytes(totalBytes))}</strong><small>${totalBytes ? `${formatPercent(percentOf(usedBytes, totalBytes))} · ${t(`${capacity.deviceCount} 个设备`, `${capacity.deviceCount} device(s)`)}` : t("容量未知", "Capacity unknown")}</small></article>
          <article><span>${icon("memory", 14)} Swap</span><strong class="is-wide-value">${escapeHtml(formatBytes(swap.usedBytes))} / ${escapeHtml(formatBytes(swap.totalBytes))}</strong><small>${swapPercent === null ? "未启用或未知" : `${formatPercent(swapPercent)} 已使用`}</small></article>
          <article><span>${icon("shield", 14)} 配置备份</span><strong>${backups.length}</strong><small>可回滚的存储配置</small></article>
        </div>
        <section class="od-sys-section">
          <div class="od-sys-section-head">
            <div><strong>${icon("disk", 13)} 挂载点</strong><small>${mounts.length} 个文件系统 · ${alertMounts.length} 个达到告警阈值</small></div>
            <label class="od-storage-threshold">${t("当前节点告警阈值", "Node alert threshold")}
              <select class="od-select" data-od-storage-alert-threshold aria-label="${attr(t("挂载容量告警阈值", "Mount capacity alert threshold"))}">
                ${[80, 90, 95].map((value) => `<option value="${value}" ${alertThreshold === value ? "selected" : ""}>${value}%</option>`).join("")}
              </select>
            </label>
          </div>
          ${displayMounts.length ? `<div class="od-sys-table-wrap"><table class="od-sys-table">
            <thead><tr><th>设备</th><th>挂载点</th><th>类型</th><th>容量</th><th>使用率</th><th>inode</th><th>模式</th><th>操作</th></tr></thead>
            <tbody>${displayMounts.map((item) => {
              const usePercent = mountUsePercent(item);
              const inodePercent = item.inodeUsePercent !== null &&
                item.inodeUsePercent !== undefined &&
                Number.isFinite(Number(item.inodeUsePercent))
                ? Number(item.inodeUsePercent)
                : null;
              const rootMount = String(item.mountpoint || "") === "/";
              const alert = usePercent !== null && usePercent >= alertThreshold;
              const favorite = favoriteSet.has(String(item.mountpoint || ""));
              return `<tr class="${alert ? "is-alert" : ""} ${favorite ? "is-favorite" : ""}">
                <td><code title="${attr(item.device)}">${escapeHtml(item.device || "—")}</code></td>
                <td><code title="${attr(item.mountpoint)}">${favorite ? `${icon("pin", 10)} ` : ""}${escapeHtml(item.mountpoint || "—")}</code></td>
                <td>${escapeHtml(item.fstype || "—")}</td>
                <td>${escapeHtml(formatBytes(item.usedBytes))} / ${escapeHtml(formatBytes(item.totalBytes))}</td>
                <td><div class="od-table-progress">${progressBar(usePercent ?? 0, alert ? "danger" : "teal")}<span>${escapeHtml(formatPercent(usePercent))}</span></div>${alert ? `<span class="od-sys-pill is-danger od-storage-alert-pill">${t("告警", "Alert")}</span>` : ""}</td>
                <td>${inodePercent === null ? "—" : `<div class="od-table-progress">${progressBar(inodePercent, inodePercent >= 90 ? "danger" : "amber")}<span>${escapeHtml(formatPercent(inodePercent))}</span></div>`}</td>
                <td><span class="od-sys-pill ${item.readOnly ? "is-warning" : "is-success"}">${item.readOnly ? "只读" : "读写"}</span></td>
                <td><div class="od-row-actions"><button class="od-btn od-btn-ghost od-btn-sm od-mount-favorite ${favorite ? "is-active" : ""}" type="button" data-od-mount-favorite="${attr(item.mountpoint)}" aria-pressed="${favorite}" title="${attr(favorite ? t("取消收藏挂载点", "Remove favorite") : t("收藏挂载点", "Favorite mount point"))}" aria-label="${attr(favorite ? t("取消收藏挂载点", "Remove favorite") : t("收藏挂载点", "Favorite mount point"))}">${icon("pin", 11)}</button><button class="od-btn od-btn-danger-ghost od-btn-sm" type="button" data-od-storage-unmount="${attr(item.mountpoint)}" ${busy || rootMount ? "disabled" : ""} title="${rootMount ? "根目录不可卸载" : "卸载此挂载点"}">${icon("x", 11)} 卸载</button></div></td>
              </tr>`;
            }).join("")}</tbody>
          </table></div>` : `<div class="od-sys-empty">${icon("disk", 24)}<strong>未读取到挂载点</strong></div>`}
        </section>
        <section class="od-sys-section od-storage-alert-history" data-od-storage-alert-history>
          <div class="od-sys-section-head">
            <div><strong>${icon("bell", 13)} ${t("容量告警历史", "Capacity alert history")}</strong><small>${t(`当前节点最近 ${alertHistory.length} 条（最多 200 条）`, `${alertHistory.length} recent event(s) for this node (up to 200)`)}</small></div>
            <div class="od-row-actions">
              <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-storage-alert-history-copy ${alertHistory.length ? "" : "disabled"}>${icon("copy", 11)} ${t("复制历史", "Copy history")}</button>
              <button class="od-btn od-btn-danger-ghost od-btn-sm" type="button" data-od-storage-alert-history-clear ${alertHistory.length ? "" : "disabled"}>${icon("trash", 11)} ${t("清空历史", "Clear history")}</button>
            </div>
          </div>
          ${recentAlertHistory.length
            ? `<div class="od-sys-table-wrap"><table class="od-sys-table od-storage-history-table">
                <thead><tr><th>${t("时间", "Time")}</th><th>${t("事件", "Event")}</th><th>${t("阈值", "Threshold")}</th><th>${t("挂载点", "Mounts")}</th></tr></thead>
                <tbody>${recentAlertHistory.map((entry) => {
                  const label = entry.type === "recovered"
                    ? t("已恢复", "Recovered")
                    : entry.type === "changed"
                      ? t("告警变化", "Changed")
                      : t("触发告警", "Triggered");
                  const tone = entry.type === "recovered"
                    ? "is-success"
                    : entry.type === "changed"
                      ? "is-warning"
                      : "is-danger";
                  return `<tr>
                    <td><code>${escapeHtml(formatDate(entry.at))}</code></td>
                    <td><span class="od-sys-pill ${tone}">${escapeHtml(label)}</span></td>
                    <td><strong>${escapeHtml(entry.threshold)}%</strong></td>
                    <td>${entry.mounts.length
                      ? escapeHtml(entry.mounts.map((item) => `${item.mountpoint} (${item.usePercent}%)`).join("、"))
                      : `<span class="od-sys-muted">${t("全部挂载点已低于阈值", "All mount points are below the threshold")}</span>`}</td>
                  </tr>`;
                }).join("")}</tbody>
              </table></div>`
            : `<div class="od-sys-empty">${icon("bell", 22)}<strong>${t("暂无容量告警历史", "No capacity alert history yet")}</strong><span>${t("告警首次触发、阈值/挂载集合变化以及恢复时会记录在这里。", "Initial alerts, threshold or mount-set changes, and recoveries are recorded here.")}</span></div>`}
        </section>
        <section class="od-sys-section">
          <div class="od-sys-section-head">
            <div><strong>${icon("layers", 13)} 块设备 / LVM / 加密卷</strong><small>${blockDevices.length} 个块设备 · 只读盘点</small></div>
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-storage-blocks-retry>${icon("refresh", 11)} ${t("刷新块设备", "Refresh block devices")}</button>
          </div>
          ${blockError
            ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(blockError)}</div>`
            : blockDevices.length
              ? `<div class="od-sys-table-wrap"><table class="od-sys-table">
                  <thead><tr><th>${t("名称", "Name")}</th><th>${t("类型", "Type")}</th><th>${t("文件系统", "Filesystem")}</th><th>${t("大小", "Size")}</th><th>${t("挂载点", "Mount point")}</th><th>${t("标记", "Tags")}</th></tr></thead>
                  <tbody>${blockDevices.map((item) => `<tr>
                    <td><code>${escapeHtml(item.name || "—")}</code></td>
                    <td><span class="od-sys-pill">${escapeHtml(item.type || "—")}</span></td>
                    <td>${escapeHtml(item.fstype || "—")}</td>
                    <td>${escapeHtml(formatBytes(item.sizeBytes))}</td>
                    <td><code>${escapeHtml(item.mountpoint || "—")}</code></td>
                    <td><div class="od-block-flags">${item.isLvm ? `<span class="od-sys-pill is-warning">LVM</span>` : ""}${item.isEncrypted ? `<span class="od-sys-pill is-danger">LUKS</span>` : ""}${!item.isLvm && !item.isEncrypted ? `<span class="od-sys-muted">—</span>` : ""}</div></td>
                  </tr>`).join("")}</tbody>
                </table></div>`
              : `<div class="od-sys-empty">${icon("layers", 22)}<strong>${t("未读取到块设备信息", "No block device information")}</strong><span>${t("远端可能缺少 lsblk，或没有可展示的块设备。", "lsblk may be unavailable on the remote host, or there are no block devices.")}</span></div>`}
        </section>
        ${lvmError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(lvmError)}</div>` : ""}
        ${store.lvmError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.lvmError)}</div>` : ""}
        ${store.lvmResult ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(store.lvmResult)}</div>` : ""}
        ${lvmEntry.loading && !lvmEntry.data
          ? `<section class="od-sys-section od-lvm-section">${loadingMarkup(t("正在读取 LVM / LUKS 信息…", "Loading LVM/LUKS information…"))}</section>`
          : renderLvmInventory(lvmData, lvmForm, blockDevices, lvmBusy)}
        <div class="od-sys-two-column">
          <section class="od-sys-section">
            <div class="od-sys-section-head"><div><strong>${icon("memory", 13)} Swap 状态</strong><small>${swapDevices.length} 个交换设备</small></div></div>
            <div class="od-resource-row">
              <div><span>Swap 使用</span><strong>${escapeHtml(formatBytes(swap.usedBytes))} / ${escapeHtml(formatBytes(swap.totalBytes))}</strong></div>
              ${progressBar(swapPercent ?? 0, (swapPercent ?? 0) >= 90 ? "danger" : "amber")}
              <small>空闲 ${escapeHtml(formatBytes(swap.freeBytes))}</small>
            </div>
            ${swapDevices.length ? `<div class="od-sys-table-wrap"><table class="od-sys-table">
              <thead><tr><th>设备</th><th>类型</th><th>大小</th><th>已用</th><th>操作</th></tr></thead>
              <tbody>${swapDevices.map((item) => `<tr>
                <td><code>${escapeHtml(item.name || "—")}</code></td>
                <td>${escapeHtml(item.type || "—")}</td>
                <td>${escapeHtml(formatBytes(item.sizeBytes))}</td>
                <td>${escapeHtml(formatBytes(item.usedBytes))}</td>
                <td><button class="od-btn od-btn-danger-ghost od-btn-sm" type="button" data-od-swap-remove="${attr(item.name)}" ${busy ? "disabled" : ""}>${icon("trash", 11)} 移除</button></td>
              </tr>`).join("")}</tbody>
            </table></div>` : `<div class="od-sys-empty">${icon("memory", 22)}<strong>当前没有 Swap 设备</strong></div>`}
            <form class="od-sys-form" data-od-swap-form>
              <div class="od-sys-form-row">
                <label><span>Swap 文件路径</span><input class="od-input" name="path" value="${attr(swapForm.path)}" placeholder="/swapfile" autocomplete="off" spellcheck="false"></label>
                <label><span>大小（MiB）</span><input class="od-input" name="sizeMb" value="${attr(swapForm.sizeMb)}" inputmode="numeric" placeholder="1024" autocomplete="off"></label>
              </div>
              <label class="od-sys-check"><input type="checkbox" name="confirm" ${swapForm.confirm ? "checked" : ""}> 我确认创建或调整远程 Swap 文件</label>
              <button class="od-btn od-btn-primary od-btn-sm" type="submit" ${busy ? "disabled" : ""}>${icon("plus", 12)} ${busy === "swapCreate" ? "正在创建…" : "创建 Swap"}</button>
            </form>
          </section>
          <section class="od-sys-section">
            <div class="od-sys-section-head"><div><strong>${icon("plus", 13)} 挂载文件系统</strong><small>挂载前请确认设备与挂载点</small></div></div>
            <form class="od-sys-form" data-od-storage-mount-form>
              <div class="od-sys-form-row">
                <label><span>设备</span><input class="od-input" name="device" value="${attr(mountForm.device)}" placeholder="/dev/sdb1 或 UUID=..." autocomplete="off" spellcheck="false"></label>
                <label><span>挂载点</span><input class="od-input" name="mountpoint" value="${attr(mountForm.mountpoint)}" placeholder="/mnt/data" autocomplete="off" spellcheck="false"></label>
              </div>
              <div class="od-sys-form-row">
                <label><span>文件系统</span>
                  <select class="od-select" name="fstype" data-od-storage-fstype>
                    ${fstypeOptions.map((item) => `<option value="${attr(item)}" ${item === mountForm.fstype ? "selected" : ""}>${escapeHtml(item)}${item === "tmpfs" ? "（内存盘）" : ""}</option>`).join("")}
                  </select>
                </label>
                <label><span>挂载选项</span><input class="od-input" name="options" value="${attr(mountForm.options)}" placeholder="defaults" autocomplete="off" spellcheck="false"></label>
              </div>
              <p class="od-sys-note" data-od-tmpfs-hint ${tmpfsSelected ? "" : "hidden"}>${icon("info", 12)} tmpfs 为内存盘，设备会自动设为 tmpfs；可在挂载选项中设置 size=512M 等容量上限。</p>
              <label class="od-sys-check"><input type="checkbox" name="persist" ${mountForm.persist ? "checked" : ""}> 写入 /etc/fstab（自动备份，可回滚）</label>
              <label class="od-sys-check"><input type="checkbox" name="confirm" ${mountForm.confirm ? "checked" : ""}> 我确认在远程节点执行挂载操作</label>
              <button class="od-btn od-btn-primary od-btn-sm" type="submit" ${busy ? "disabled" : ""}>${icon("check", 12)} ${busy === "mount" ? "正在挂载…" : "挂载"}</button>
            </form>
          </section>
        </div>
        <section class="od-sys-section">
          <div class="od-sys-section-head"><div><strong>${icon("shield", 13)} 存储配置备份</strong><small>${backups.length} 个可回滚备份</small></div></div>
          ${backups.length ? `<div class="od-sys-table-wrap"><table class="od-sys-table">
            <thead><tr><th>备份 ID</th><th>时间</th><th>后端</th><th>接口</th><th>大小</th><th>操作</th></tr></thead>
            <tbody>${backups.map((item) => `<tr>
              <td><code title="${attr(item.id)}">${escapeHtml(item.id || "—")}</code></td>
              <td>${escapeHtml(formatDate(item.createdAt))}</td>
              <td>${escapeHtml(item.backend || "—")}</td>
              <td>${escapeHtml(item.interfaceName || item.interface || "—")}</td>
              <td>${escapeHtml(formatBytes(item.size))}</td>
              <td><button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-storage-rollback="${attr(item.id)}" ${busy ? "disabled" : ""}>${icon("refresh", 11)} 回滚</button></td>
            </tr>`).join("")}</tbody>
          </table></div>` : `<div class="od-sys-empty">${icon("shield", 22)}<strong>暂无配置备份</strong><span>挂载或 Swap 操作写入配置前会自动创建备份。</span></div>`}
        </section>
      </div>`;
    };

    host.addEventListener("click", async (event) => {
      const action = event.target.closest?.("[data-od-sys-action]")?.dataset.odSysAction;
      if (action === "refresh-storage") {
        if (store.lvmBusy) return;
        store.storageError = "";
        store.storageResult = "";
        store.lvmError = "";
        store.lvmResult = "";
        void load(true);
        void loadLvm(true);
        return;
      }
      if (action === "copy-storage") {
        copyText(
          storageSummary(store.storage?.data, store.storageAlertThreshold),
          notify
        );
        return;
      }
      if (event.target.closest?.("[data-od-storage-alert-history-copy]")) {
        copyText(storageAlertHistoryText(store.storageAlertHistory), notify);
        return;
      }
      if (event.target.closest?.("[data-od-storage-alert-history-clear]")) {
        if (!await confirmAction(t(
          "确定清空当前节点的容量告警历史？\n\n不会修改挂载点或告警阈值。",
          "Clear capacity alert history for this node?\n\nMounts and alert thresholds are not changed."
        ))) {
          return;
        }
        store.storageAlertHistory = writeStorageAlertState(machineId, {
          lastSignature: store.storageAlertSignature,
          events: []
        }).events;
        render();
        notify?.(t("容量告警历史已清空", "Capacity alert history cleared"), "success");
        return;
      }
      if (event.target.closest?.("[data-od-storage-blocks-retry]")) {
        store.storage = { ...(store.storage || {}), at: 0 };
        store.lvm = { ...(store.lvm || {}), at: 0 };
        void load(true);
        void loadLvm(true);
        return;
      }
      if (event.target.closest?.("[data-od-lvm-refresh]")) {
        store.lvmError = "";
        store.lvmResult = "";
        void loadLvm(true);
        return;
      }
      const lvmFill = event.target.closest?.("[data-od-lvm-fill-action]");
      if (lvmFill) {
        if (store.lvmBusy) return;
        const action = String(lvmFill.dataset.odLvmFillAction || "");
        if (!lvmActionOptions.some((item) => item[0] === action)) return;
        if (!ensureLvmActionAvailable(action)) return;
        const next = {
          ...store.lvmForm,
          action,
          confirm: false
        };
        if (lvmFill.dataset.odLvmDevice) next.device = lvmFill.dataset.odLvmDevice;
        if (lvmFill.dataset.odLvmVg) next.vg = lvmFill.dataset.odLvmVg;
        if (lvmFill.dataset.odLvmLv) next.lv = lvmFill.dataset.odLvmLv;
        if (lvmFill.dataset.odLvmMapping) next.mappingName = lvmFill.dataset.odLvmMapping;
        store.lvmForm = next;
        store.lvmError = "";
        store.lvmResult = "";
        render();
        setTimeout(() => {
          const preferred = host.querySelector?.(
            action === "luksFormat" || action === "luksOpen"
              ? '[data-od-lvm-form] input[name="passphrase"]'
              : action === "lvCreate" || action === "lvExtend"
                ? '[data-od-lvm-form] input[name="lv"]'
                : '[data-od-lvm-form] input'
          );
          preferred?.focus?.();
        }, 0);
        return;
      }
      const lvmQuick = event.target.closest?.("[data-od-lvm-quick-action]");
      if (lvmQuick) {
        if (store.lvmBusy) return;
        const action = String(lvmQuick.dataset.odLvmQuickAction || "");
        let payload = null;
        if (action === "pvRemove") {
          payload = { device: String(lvmQuick.dataset.odLvmDevice || "") };
        } else if (action === "vgRemove") {
          payload = { name: String(lvmQuick.dataset.odLvmVg || "") };
        } else if (action === "lvRemove") {
          payload = {
            vg: String(lvmQuick.dataset.odLvmVg || ""),
            lv: String(lvmQuick.dataset.odLvmLv || "")
          };
        } else if (action === "luksClose") {
          payload = {
            mappingName: String(lvmQuick.dataset.odLvmMapping || "")
          };
        }
        if (payload) {
          void runLvmAction(
            action,
            payload,
            t(`${lvmActionLabel(action)}已完成`, `${lvmActionLabel(action)} completed`)
          );
        }
        return;
      }
      const favoriteMount = event.target.closest?.("[data-od-mount-favorite]")?.dataset.odMountFavorite;
      if (favoriteMount) {
        const next = new Set(normalizeMountFavorites(store.mountFavorites));
        if (next.has(favoriteMount)) next.delete(favoriteMount);
        else next.add(favoriteMount);
        store.mountFavorites = writeMountFavorites(machineId, [...next]);
        render();
        return;
      }
      const unmount = event.target.closest?.("[data-od-storage-unmount]")?.dataset.odStorageUnmount;
      if (unmount) {
        void runAction(
          "unmount",
          "/node/system/unmount",
          { mountpoint: unmount },
          `确定卸载远程挂载点 ${unmount}？\n\n请确认没有进程正在使用该目录。`,
          `已卸载 ${unmount}`
        );
        return;
      }
      const rollback = event.target.closest?.("[data-od-storage-rollback]")?.dataset.odStorageRollback;
      if (rollback) {
        void runAction(
          "rollback",
          "/node/system/storage/rollback",
          { backupId: rollback },
          `确定回滚到存储配置备份 ${rollback}？`,
          `已回滚存储配置 ${rollback}`
        );
        return;
      }
      const swapRemove = event.target.closest?.("[data-od-swap-remove]")?.dataset.odSwapRemove;
      if (swapRemove) {
        void runAction(
          "swapRemove",
          "/node/system/swap/remove",
          { path: swapRemove },
          `确定移除 Swap 设备 ${swapRemove}？\n\n该操作会执行 swapoff 并清理配置。`,
          `已移除 Swap ${swapRemove}`
        );
      }
    });
    host.addEventListener("input", (event) => {
      const lvmForm = event.target.closest?.("[data-od-lvm-form]");
      if (lvmForm) {
        store.lvmForm = readLvmFormState(lvmForm);
        return;
      }
      const mountForm = event.target.closest?.("[data-od-storage-mount-form]");
      if (mountForm) {
        store.storageForm = {
          device: String(mountForm.elements?.device?.value || ""),
          mountpoint: String(mountForm.elements?.mountpoint?.value || ""),
          fstype: String(mountForm.elements?.fstype?.value || ""),
          options: String(mountForm.elements?.options?.value || ""),
          persist: Boolean(mountForm.elements?.persist?.checked),
          confirm: Boolean(mountForm.elements?.confirm?.checked)
        };
        return;
      }
      const swapForm = event.target.closest?.("[data-od-swap-form]");
      if (swapForm) {
        store.swapForm = {
          path: String(swapForm.elements?.path?.value || ""),
          sizeMb: String(swapForm.elements?.sizeMb?.value || ""),
          confirm: Boolean(swapForm.elements?.confirm?.checked)
        };
      }
    });
    host.addEventListener("change", (event) => {
      if (event.target.matches?.("[data-od-storage-alert-threshold]")) {
        store.storageAlertThreshold = writeStorageAlertThreshold(
          event.target.value,
          machineId
        );
        notifyStorageAlerts(store.storage?.data);
        render();
        return;
      }
      const lvmForm = event.target.closest?.("[data-od-lvm-form]");
      if (lvmForm) {
        const next = readLvmFormState(lvmForm);
        if (event.target.matches?.("[data-od-lvm-action-select]")) {
          const requested = String(event.target.value || next.action || "");
          next.action = lvmActionOptions.some(([value]) => value === requested)
            ? requested
            : (store.lvmForm.action || "lvCreate");
          next.confirm = false;
          store.lvmForm = next;
          store.lvmError = "";
          store.lvmResult = "";
          render();
          return;
        }
        store.lvmForm = next;
        return;
      }
      const mountForm = event.target.closest?.("[data-od-storage-mount-form]");
      if (mountForm) {
        const fstype = String(mountForm.elements?.fstype?.value || "");
        if (event.target.matches?.("[data-od-storage-fstype]")) {
          const deviceInput = mountForm.elements?.device;
          const optionsInput = mountForm.elements?.options;
          if (fstype === "tmpfs") {
            if (deviceInput) deviceInput.value = "tmpfs";
            if (optionsInput && (!optionsInput.value.trim() || optionsInput.value.trim() === "defaults")) {
              optionsInput.value = "size=512M";
            }
          } else {
            if (deviceInput && deviceInput.value.trim() === "tmpfs") deviceInput.value = "";
            if (optionsInput && optionsInput.value.trim() === "size=512M") optionsInput.value = "defaults";
          }
          const hint = mountForm.querySelector("[data-od-tmpfs-hint]");
          if (hint) hint.hidden = fstype !== "tmpfs";
        }
        store.storageForm = {
          device: String(mountForm.elements?.device?.value || ""),
          mountpoint: String(mountForm.elements?.mountpoint?.value || ""),
          fstype: String(mountForm.elements?.fstype?.value || ""),
          options: String(mountForm.elements?.options?.value || ""),
          persist: Boolean(mountForm.elements?.persist?.checked),
          confirm: Boolean(mountForm.elements?.confirm?.checked)
        };
        return;
      }
      const swapForm = event.target.closest?.("[data-od-swap-form]");
      if (swapForm) {
        store.swapForm = {
          path: String(swapForm.elements?.path?.value || ""),
          sizeMb: String(swapForm.elements?.sizeMb?.value || ""),
          confirm: Boolean(swapForm.elements?.confirm?.checked)
        };
      }
    });
    host.addEventListener("submit", async (event) => {
      const lvmForm = event.target.closest?.("[data-od-lvm-form]");
      if (lvmForm) {
        event.preventDefault();
        if (store.lvmBusy) return;
        const elements = lvmForm.elements || {};
        const state = readLvmFormState(lvmForm);
        const passphrase = String(elements.passphrase?.value || "");
        if (elements.passphrase) elements.passphrase.value = "";
        store.lvmForm = state;
        store.lvmResult = "";
        const fail = (message) => {
          store.lvmError = message;
          render();
        };
        const action = state.action;
        if (!lvmActionOptions.some(([value]) => value === action)) {
          store.lvmForm.action = "lvCreate";
          fail("不支持的 LVM/LUKS 操作");
          return;
        }
        const lvmData = currentLvmData();
        if (!lvmActionAvailable(action, lvmData)) {
          fail(lvmActionUnavailableMessage(action, lvmData) ||
            "当前操作所需的远端工具不可用。");
          return;
        }
        if (!state.confirm) {
          fail("请先勾选确认执行上述 LVM/LUKS 操作");
          return;
        }
        const device = state.device.trim();
        const vg = state.vg.trim();
        const lv = state.lv.trim();
        const name = state.name.trim();
        const mappingName = state.mappingName.trim();
        let sizeMiB = null;
        let payload = null;
        const needsPassphrase = action === "luksFormat" || action === "luksOpen";
        if (needsPassphrase &&
            (passphrase.length < 8 ||
             passphrase.length > 1024 ||
             /[\u0000\r\n]/.test(passphrase))) {
          fail("LUKS 口令必须为 8–1024 个字符且不能包含换行或空字符");
          return;
        }
        if (action === "pvCreate" || action === "pvRemove" || action === "luksFormat") {
          if (!device) {
            fail("请填写块设备路径");
            return;
          }
          payload = action === "luksFormat"
            ? { device, passphrase }
            : { device };
        } else if (action === "vgCreate") {
          const devices = state.devices.split(/[\s,]+/).filter(Boolean);
          if (!name) {
            fail("请填写卷组名");
            return;
          }
          if (!devices.length || devices.length > 8) {
            fail("物理卷列表必须包含 1–8 个设备");
            return;
          }
          payload = { name, devices };
        } else if (action === "vgRemove") {
          if (!name) {
            fail("请填写卷组名");
            return;
          }
          payload = { name };
        } else if (action === "lvCreate" || action === "lvExtend") {
          sizeMiB = Number(state.sizeMiB);
          if (!vg || !lv) {
            fail("请填写卷组名和逻辑卷名");
            return;
          }
          if (!Number.isInteger(sizeMiB) || sizeMiB < 64 || sizeMiB > 16777216) {
            fail("容量必须是 64–16777216 之间的整数 MiB");
            return;
          }
          payload = action === "lvExtend"
            ? { vg, lv, sizeMiB, resizeFilesystem: Boolean(state.resizeFilesystem) }
            : { vg, lv, sizeMiB };
        } else if (action === "lvRemove") {
          if (!vg || !lv) {
            fail("请填写卷组名和逻辑卷名");
            return;
          }
          payload = { vg, lv };
        } else if (action === "luksOpen") {
          if (!device || !mappingName) {
            fail("请填写 LUKS 设备和映射名");
            return;
          }
          payload = { device, mappingName, passphrase };
        } else if (action === "luksClose") {
          if (!mappingName) {
            fail("请填写映射名");
            return;
          }
          payload = { mappingName };
        }
        if (!payload) {
          fail("不支持的 LVM/LUKS 操作");
          return;
        }
        store.lvmError = "";
        const label = lvmActionLabel(action);
        await runLvmAction(
          action,
          payload,
          t(`${label}已完成`, `${label} completed`)
        );
        return;
      }
      const mountForm = event.target.closest?.("[data-od-storage-mount-form]");
      if (mountForm) {
        event.preventDefault();
        if (store.storageBusy) return;
        const device = String(mountForm.elements?.device?.value || "").trim();
        const mountpoint = String(mountForm.elements?.mountpoint?.value || "").trim();
        const fstype = String(mountForm.elements?.fstype?.value || "").trim();
        const options = String(mountForm.elements?.options?.value || "").trim();
        const persist = Boolean(mountForm.elements?.persist?.checked);
        const confirmed = Boolean(mountForm.elements?.confirm?.checked);
        const effectiveDevice = fstype === "tmpfs" ? (device || "tmpfs") : device;
        if (!effectiveDevice || !mountpoint || !fstype) {
          store.storageError = fstype === "tmpfs"
            ? "请填写挂载点和文件系统类型"
            : "请填写设备、挂载点和文件系统类型";
          render();
          return;
        }
        if (!mountpoint.startsWith("/")) {
          store.storageError = "挂载点必须是绝对路径";
          render();
          return;
        }
        if (!confirmed) {
          store.storageError = "请先勾选确认挂载操作";
          render();
          return;
        }
        await runAction(
          "mount",
          "/node/system/mount",
          {
            device: effectiveDevice,
            mountpoint,
            fstype,
            options: fstype === "tmpfs" && !options ? "size=512M" : options,
            persist
          },
          `确定将 ${effectiveDevice} 挂载到 ${mountpoint}？${persist ? "\n\n将写入 /etc/fstab 并自动备份原配置。" : ""}`,
          `已挂载 ${mountpoint}`
        );
        return;
      }
      const swapForm = event.target.closest?.("[data-od-swap-form]");
      if (swapForm) {
        event.preventDefault();
        if (store.storageBusy) return;
        const pathValue = String(swapForm.elements?.path?.value || "").trim();
        const sizeMb = Number(swapForm.elements?.sizeMb?.value);
        const confirmed = Boolean(swapForm.elements?.confirm?.checked);
        if (!pathValue.startsWith("/") || pathValue.includes("..")) {
          store.storageError = "Swap 文件路径必须是安全的绝对路径";
          render();
          return;
        }
        if (!Number.isInteger(sizeMb) || sizeMb < 64 || sizeMb > 1048576) {
          store.storageError = "Swap 大小必须是 64–1048576 之间的整数 MiB";
          render();
          return;
        }
        if (!confirmed) {
          store.storageError = "请先勾选确认创建 Swap";
          render();
          return;
        }
        await runAction(
          "swapCreate",
          "/node/system/swap/create",
          { path: pathValue, sizeMb },
          `确定在 ${pathValue} 创建 ${sizeMb} MiB Swap？`,
          `已创建 Swap ${pathValue}`
        );
      }
    });

    render();
    void load(false);
    void loadLvm(false);
    return () => {
      disposed = true;
      requestSeq += 1;
      lvmRequestSeq += 1;
      store.storageBusy = "";
      store.lvmBusy = "";
    };
  }

  function mountNetwork(win, host, context) {
    const store = win.data.systemCenter || (win.data.systemCenter = {});
    store.networkConfigForm = {
      backend: "",
      interface: "",
      mode: "static",
      address: "",
      prefix: "24",
      gateway: "",
      dns: "",
      confirm: false,
      ...(store.networkConfigForm || {})
    };
    store.networkConfigBusy = store.networkConfigBusy || "";
    store.networkConfigError = store.networkConfigError || "";
    store.networkConfigResult = store.networkConfigResult || "";
    store.routing = store.routing || null;
    store.routeForm = {
      action: "add",
      destination: "",
      gateway: "",
      device: "",
      metric: "",
      persist: true,
      ...(store.routeForm || {})
    };
    store.vlanForm = {
      action: "create",
      parent: "",
      vlanId: "",
      ...(store.vlanForm || {})
    };
    store.routeBusy = store.routeBusy || "";
    store.routeError = store.routeError || "";
    store.routeResult = store.routeResult || "";
    store.networkConfigBusy = store.networkConfigBusy || "";
    store.vlanBusy = store.vlanBusy || "";
    store.vlanError = store.vlanError || "";
    store.vlanResult = store.vlanResult || "";
    store.networkProfiles = store.networkProfiles || null;
    store.networkProfileName = store.networkProfileName || "";
    store.networkProfileDescription = store.networkProfileDescription || "";
    store.networkProfileBusy = store.networkProfileBusy || "";
    store.networkProfileError = store.networkProfileError || "";
    store.networkProfileResult = store.networkProfileResult || "";
    store.routePolicyText = store.routePolicyText || "";
    store.routePolicyMode = ["replace", "append", "delete"].includes(store.routePolicyMode)
      ? store.routePolicyMode
      : "replace";
    store.routePolicyPersist = store.routePolicyPersist === true;
    store.routePolicyBusy = store.routePolicyBusy || "";
    store.routePolicyError = store.routePolicyError || "";
    store.routePolicyResult = store.routePolicyResult || "";
    const previousCompare = store.routeCompare && typeof store.routeCompare === "object"
      ? store.routeCompare
      : {};
    store.routeCompare = {
      nodes: Array.isArray(previousCompare.nodes) ? previousCompare.nodes : [],
      nodesLoaded: previousCompare.nodesLoaded === true,
      nodesLoading: false,
      nodesError: "",
      selectedIds: Array.isArray(previousCompare.selectedIds)
        ? previousCompare.selectedIds.map(String)
        : [],
      loading: false,
      error: "",
      result: previousCompare.result && typeof previousCompare.result === "object"
        ? previousCompare.result
        : null,
      view: ["routes", "vlans"].includes(previousCompare.view)
        ? previousCompare.view
        : "routes",
      onlyDifferences: previousCompare.onlyDifferences !== false,
      snapshots: Array.isArray(previousCompare.snapshots)
        ? previousCompare.snapshots
        : [],
      snapshotsLoaded: previousCompare.snapshotsLoaded === true,
      snapshotsLoading: false,
      snapshotsError: "",
      snapshotBusy: "",
      snapshotMessage: "",
      snapshotLimit: Number(previousCompare.snapshotLimit) > 0
        ? Number(previousCompare.snapshotLimit)
        : 40
    };
    let disposed = false;
    let requestSeq = 0;
    let configSeq = 0;
    let profileSeq = 0;
    let compareSeq = 0;
    let snapshotsSeq = 0;
    const alive = () => !disposed && host.isConnected && (!context.isCurrent || context.isCurrent());
    const api = context.api;
    const machineId = String(context.machineId);
    const confirmAction = async (message) =>
      typeof context.confirm === "function"
        ? Boolean(await context.confirm(message))
        : false;

    const load = async (force = false) => {
      const cached = store.network;
      if (!force && cached && !cached.error && Date.now() - cached.at < 30000) {
        render();
        return;
      }
      const seq = ++requestSeq;
      if (!cached?.data) {
        store.network = { ...(cached || {}), loading: true, error: "" };
        render();
      } else {
        store.network = { ...cached, refreshing: true };
        render();
      }
      try {
        const [result, routing] = await Promise.all([
          api.multiPost("/node/system/network", { id: machineId }),
          api.multiPost("/node/system/routing", { id: machineId }).catch((error) => ({
            ok: false,
            error: error?.message || String(error),
            vlans: [],
            routes: [],
            backend: "unsupported"
          }))
        ]);
        if (!alive() || seq !== requestSeq) return;
        store.network = {
          data: result,
          loading: false,
          refreshing: false,
          error: "",
          at: Date.now()
        };
        store.routing = {
          data: routing || { ok: true, vlans: [], routes: [], backend: "unsupported" },
          loading: false,
          error: routing?.ok === false ? (routing.error || "") : "",
          at: Date.now()
        };
      } catch (error) {
        if (!alive() || seq !== requestSeq) return;
        store.network = {
          ...(store.network || {}),
          loading: false,
          refreshing: false,
          error: error?.message || String(error)
        };
      }
      render();
    };

    const loadProfiles = async (force = false) => {
      const cached = store.networkProfiles;
      if (!force && cached && !cached.error && Date.now() - Number(cached.at || 0) < 30000) {
        render();
        return;
      }
      const seq = ++profileSeq;
      store.networkProfiles = {
        ...(cached || {}),
        loading: !cached?.data,
        refreshing: Boolean(cached?.data)
      };
      render();
      try {
        const result = await api.multiPost("/node/system/networkProfiles", {
          id: machineId
        });
        if (!alive() || seq !== profileSeq) return;
        store.networkProfiles = {
          data: {
            profiles: Array.isArray(result?.profiles) ? result.profiles : [],
            total: Number(result?.total) || 0
          },
          loading: false,
          refreshing: false,
          error: "",
          at: Date.now()
        };
      } catch (error) {
        if (!alive() || seq !== profileSeq) return;
        store.networkProfiles = {
          ...(store.networkProfiles || {}),
          loading: false,
          refreshing: false,
          error: error?.message || String(error)
        };
      }
      render();
    };

    const loadConfig = async (force = false) => {
      const cached = store.networkConfig;
      if (!force && cached && !cached.error && Date.now() - Number(cached.at || 0) < 30000) {
        render();
        return;
      }
      const seq = ++configSeq;
      store.networkConfig = {
        ...(cached || {}),
        loading: !cached?.data,
        refreshing: Boolean(cached?.data)
      };
      render();
      try {
        const result = await api.multiPost("/node/system/networkConfig", { id: machineId });
        if (!alive() || seq !== configSeq) return;
        const config = result || {};
        store.networkConfig = {
          data: config,
          loading: false,
          refreshing: false,
          error: "",
          at: Date.now()
        };
        store.networkConfigForm.backend = String(config.backend || "");
        const availableInterfaces = Array.isArray(config.interfaces)
          ? config.interfaces
              .map((item) => String(item?.name || ""))
              .filter((name) => name && !["lo", "all", "default"].includes(name.toLowerCase()))
          : [];
        if (!store.networkConfigForm.interface ||
            !availableInterfaces.includes(String(store.networkConfigForm.interface))) {
          store.networkConfigForm.interface = availableInterfaces[0] || "";
        }
      } catch (error) {
        if (!alive() || seq !== configSeq) return;
        store.networkConfig = {
          ...(store.networkConfig || {}),
          loading: false,
          refreshing: false,
          error: error?.message || String(error)
        };
      }
      render();
    };

    const runConfigAction = async (kind, endpoint, payload, confirmMessage, successMessage) => {
      if (store.networkConfigBusy) return;
      if (!await confirmAction(confirmMessage)) return;
      if (store.networkConfigBusy) return;
      store.networkConfigBusy = kind;
      store.networkConfigError = "";
      store.networkConfigResult = "";
      render();
      try {
        const result = await api.multiPost(endpoint, {
          id: machineId,
          confirm: true,
          ...payload
        });
        if (!alive()) return;
        const error = actionResultError(result, "网络配置操作失败");
        if (error) throw new Error(error);
        store.networkConfigBusy = "";
        store.networkConfigResult = successMessage;
        store.networkConfigForm.confirm = false;
        notify?.(successMessage, "success");
        store.networkConfig = { ...(store.networkConfig || {}), at: 0 };
        store.network = { ...(store.network || {}), at: 0 };
        await Promise.all([loadConfig(true), load(true)]);
      } catch (error) {
        if (!alive()) return;
        store.networkConfigBusy = "";
        store.networkConfigError = error?.message || String(error);
        render();
      }
    };

    const currentNetworkBackend = () => String(
      store.routing?.data?.backend ||
      store.networkConfig?.data?.backend ||
      "unsupported"
    ).trim().toLowerCase();

    const currentPolicyRoutes = () => {
      const routingRoutes = store.routing?.data?.ok === false
        ? []
        : store.routing?.data?.routes;
      if (Array.isArray(routingRoutes) && routingRoutes.length) {
        return routingRoutes;
      }
      return Array.isArray(store.network?.data?.routes)
        ? store.network.data.routes
        : [];
    };

    const currentNetworkInterfaces = () => (
      Array.isArray(store.network?.data?.interfaces)
        ? store.network.data.interfaces
        : []
    );

    const currentVlans = () => (
      Array.isArray(store.routing?.data?.vlans)
        ? store.routing.data.vlans
        : []
    );

    const defaultVlanParent = () => {
      const names = currentNetworkInterfaces()
        .map((item) => String(item?.name || "").trim())
        .filter((name) => name && !["lo", "all", "default"].includes(name.toLowerCase()));
      return names[0] || "";
    };

    const currentRouteDiff = () => buildRoutePolicyDiff({
      text: store.routePolicyText,
      mode: store.routePolicyMode,
      persist: store.routePolicyPersist === true,
      backend: currentNetworkBackend(),
      currentRoutes: currentPolicyRoutes()
    });

    const currentVlanDiff = () => {
      const form = store.vlanForm || {};
      return buildVlanPolicyDiff({
        parent: String(form.parent || defaultVlanParent()),
        vlanId: form.vlanId || "",
        vlans: currentVlans()
      });
    };

    const updateRoutePolicyDiffPreview = () => {
      const node = host.querySelector?.("[data-od-route-policy-diff]");
      if (node && "innerHTML" in node) {
        node.innerHTML = routePolicyDiffMarkup(currentRouteDiff());
      }
    };

    const updateVlanDiffPreview = () => {
      const node = host.querySelector?.("[data-od-vlan-diff]");
      if (node && "innerHTML" in node) {
        node.innerHTML = vlanPolicyDiffMarkup(currentVlanDiff());
      }
    };

    const readRouteForm = (form) => ({
      action: form.elements?.action?.value === "delete" ? "delete" : "add",
      destination: String(form.elements?.destination?.value || "").trim(),
      gateway: String(form.elements?.gateway?.value || "").trim(),
      device: String(form.elements?.device?.value || "").trim(),
      metric: String(form.elements?.metric?.value || "").trim(),
      persist: Boolean(form.elements?.persist?.checked)
    });

    const readVlanForm = (form, actionInput = "create") => ({
      action: actionInput === "delete" ? "delete" : "create",
      parent: String(form.elements?.parent?.value || "").trim(),
      vlanId: String(form.elements?.vlanId?.value || "").trim()
    });

    const refreshNetworkManagement = async () => {
      store.network = { ...(store.network || {}), at: 0 };
      store.routing = { ...(store.routing || {}), at: 0 };
      store.networkConfig = { ...(store.networkConfig || {}), at: 0 };
      await Promise.all([load(true), loadConfig(true)]);
    };

    const runRouteAction = async (values) => {
      if (store.routeBusy || store.networkConfigBusy || store.vlanBusy) return;
      const backend = currentNetworkBackend();
      const built = buildRouteSubmitPayload(values, backend);
      store.routeForm = {
        action: values.action === "delete" ? "delete" : "add",
        destination: String(values.destination || "").trim(),
        gateway: String(values.gateway || "").trim(),
        device: String(values.device || "").trim(),
        metric: String(values.metric ?? "").trim(),
        persist: Boolean(values.persist)
      };
      if (!built.ok) {
        store.routeError = built.error || "静态路由参数无效";
        store.routeResult = "";
        render();
        return;
      }
      const actionLabel = built.payload.action === "add" ? "添加" : "删除";
      const persistNote = built.payload.persist
        ? "该操作会写入系统网络配置并持久化。"
        : "该操作仅对当前运行状态生效，重启后可能失效。";
      if (!await confirmAction(
        `确定${actionLabel}静态路由 ${built.payload.destination}？\n\n${persistNote}\n\n修改路由可能短暂中断当前 SSH 连接，请确保有带外访问方式。`
      )) return;
      if (store.routeBusy || store.networkConfigBusy || store.vlanBusy) return;
      store.routeBusy = built.payload.action;
      store.routeError = "";
      store.routeResult = "";
      render();
      try {
        const result = await api.multiPost("/node/system/route", {
          id: machineId,
          confirm: true,
          ...built.payload
        });
        if (!alive()) return;
        const error = actionResultError(result, "静态路由操作失败");
        if (error) throw new Error(error);
        store.routeBusy = "";
        store.routeResult = `已${actionLabel}静态路由 ${built.payload.destination}${built.payload.persist ? "（已持久化）" : "（临时）"}`;
        notify?.(store.routeResult, "success");
        await refreshNetworkManagement();
      } catch (error) {
        if (!alive()) return;
        store.routeBusy = "";
        store.routeError = error?.message || String(error) || "静态路由操作失败";
        render();
      }
    };

    const runVlanAction = async (values) => {
      if (store.vlanBusy || store.networkConfigBusy || store.routeBusy) return;
      const backend = currentNetworkBackend();
      const built = buildVlanSubmitPayload(values, backend);
      store.vlanForm = {
        action: values.action === "delete" ? "delete" : "create",
        parent: String(values.parent || "").trim(),
        vlanId: String(values.vlanId ?? "").trim()
      };
      if (!built.ok) {
        store.vlanError = built.error || "VLAN 参数无效";
        store.vlanResult = "";
        render();
        return;
      }
      const actionLabel = built.payload.action === "create" ? "创建" : "删除";
      if (!await confirmAction(
        `确定在父接口 ${built.payload.parent} 上${actionLabel} VLAN ${built.payload.vlanId}？\n\n修改 VLAN 配置可能短暂中断当前 SSH 连接，请确认已准备带外访问方式。`
      )) return;
      if (store.vlanBusy || store.networkConfigBusy || store.routeBusy) return;
      store.vlanBusy = built.payload.action;
      store.vlanError = "";
      store.vlanResult = "";
      render();
      try {
        const result = await api.multiPost("/node/system/vlan", {
          id: machineId,
          confirm: true,
          ...built.payload
        });
        if (!alive()) return;
        const error = actionResultError(result, "VLAN 操作失败");
        if (error) throw new Error(error);
        store.vlanBusy = "";
        store.vlanResult = `已${actionLabel} VLAN ${built.payload.vlanId}（父接口 ${built.payload.parent}）`;
        notify?.(store.vlanResult, "success");
        await refreshNetworkManagement();
      } catch (error) {
        if (!alive()) return;
        store.vlanBusy = "";
        store.vlanError = error?.message || String(error) || "VLAN 操作失败";
        render();
      }
    };

    const routeCompareData = (result) => {
      if (result &&
          typeof result === "object" &&
          Object.prototype.hasOwnProperty.call(result, "data") &&
          (Object.prototype.hasOwnProperty.call(result, "code") ||
            Object.prototype.hasOwnProperty.call(result, "msg"))) {
        return result.data;
      }
      return result;
    };

    const routeCompareErrorText = (result, fallback) => {
      if (result && typeof result === "object" && Number(result.code) >= 400) {
        return String(result.msg || result.message || fallback);
      }
      const data = routeCompareData(result);
      if (data && data.ok === false) {
        return String(data.error || data.msg || fallback);
      }
      return "";
    };

    const routeCompareRegionHtml = () => {
      const compare = store.routeCompare;
      const nodeIds = compare.nodes.map((node) => String(node.id || ""));
      const selected = normalizeRouteCompareSelection(
        compare.selectedIds,
        nodeIds
      );
      const selectedSet = new Set(selected);
      const selectionFull = selected.length >= 8;
      const nodesLoading = compare.nodesLoading && !compare.nodesLoaded;
      const nodeGrid = nodesLoading
        ? `<div class="od-route-compare-loading"><span class="tfiles-spinner is-small"></span> ${t("正在读取可对比节点…", "Loading nodes for comparison…")}</div>`
        : compare.nodes.length
          ? `<div class="od-route-compare-nodes" role="group" aria-label="${attr(t("选择对比节点", "Select nodes to compare"))}">
              ${compare.nodes.map((node) => {
                const id = String(node.id || "");
                const checked = selectedSet.has(id);
                const status = String(node.status || "unchecked");
                const disabled = compare.loading || (!checked && selectionFull);
                const statusLabel = status === "online"
                  ? t("在线", "Online")
                  : status === "offline"
                    ? t("离线", "Offline")
                    : t("未检测", "Unchecked");
                return `<label class="od-route-compare-node ${checked ? "is-selected" : ""} is-${attr(status)}">
                  <input type="checkbox" data-od-route-compare-node="${attr(id)}" ${checked ? "checked" : ""} ${disabled ? "disabled" : ""}>
                  <span>
                    <strong>${escapeHtml(node.name || id)}</strong>
                    <small><i class="od-route-compare-dot is-${attr(status)}"></i>${escapeHtml(statusLabel)}</small>
                  </span>
                </label>`;
              }).join("")}
            </div>`
          : `<div class="od-sys-empty is-compact">${icon("servers", 18)}
              <strong>${t("还没有可对比的节点", "No nodes available")}</strong>
              <span>${t("请先在机群中添加节点，再返回此页面选择至少两个节点。", "Add nodes in the fleet first, then return and select at least two.")}</span>
            </div>`;
      const controlsDisabled = compare.loading || selected.length < 2;
      const saveDisabled = controlsDisabled || Boolean(compare.snapshotBusy);
      const nodeError = compare.nodesError
        ? `<div class="od-sys-inline-warning is-error">${icon("warning", 12)} ${escapeHtml(compare.nodesError)} <button class="od-inline-link" type="button" data-od-route-compare-refresh-nodes>${t("重试", "Retry")}</button></div>`
        : "";
      const compareError = compare.error
        ? `<div class="od-sys-inline-warning is-error" role="alert">${icon("warning", 12)} ${escapeHtml(compare.error)}</div>`
        : "";
      const resultMarkup = compare.loading
        ? `<div class="od-route-compare-loading"><span class="tfiles-spinner is-small"></span> ${t("正在并行读取所选节点的路由与 VLAN…", "Reading routes and VLANs from the selected nodes…")}</div>`
        : compare.result
          ? routeCompareMarkup(compare.result, {
              view: compare.view,
              onlyDifferences: compare.onlyDifferences
            })
          : routeCompareMarkup(null);
      return `<section class="od-sys-section od-route-compare-section" data-od-route-compare>
        <div class="od-sys-section-head">
          <div>
            <strong>${icon("layers", 13)} ${t("跨节点路由差异", "Cross-node route comparison")}</strong>
            <small>${t("选择 2–8 个节点，对比路由表与 VLAN；只读操作，不会修改远端配置。", "Select 2–8 nodes to compare routing tables and VLANs; read-only and never changes remote configuration.")}</small>
          </div>
          <div class="od-row-actions">
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-route-compare-refresh-nodes ${compare.nodesLoading || compare.loading ? "disabled" : ""}>${icon("refresh", 11)} ${t("刷新节点", "Refresh nodes")}</button>
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-route-compare-save ${saveDisabled ? "disabled" : ""}>${compare.snapshotBusy === "save" ? escapeHtml(t("保存中…", "Saving…")) : icon("download", 11) + " " + escapeHtml(t("保存快照并对比", "Save snapshot & compare"))}</button>
            <button class="od-btn od-btn-primary od-btn-sm" type="button" data-od-route-compare-run ${controlsDisabled ? "disabled" : ""}>${compare.loading ? t("对比中…", "Comparing…") : icon("layers", 11) + " " + t("对比所选节点", "Compare selected")}</button>
          </div>
        </div>
        ${nodeError}
        ${nodeGrid}
        <div class="od-route-compare-selection" role="status" aria-live="polite">
          <span class="od-sys-muted">${t(`已选择 ${selected.length} / 8 个节点`, `${selected.length} of 8 nodes selected`)}</span>
          ${selectionFull ? `<span class="od-sys-muted">${t("已达上限，取消一个节点后可继续选择", "Limit reached; deselect one node to choose another")}</span>` : ""}
          ${selected.length < 2 && compare.nodesLoaded ? `<span class="od-sys-muted">${t("至少选择 2 个节点", "Select at least 2 nodes")}</span>` : ""}
        </div>
        ${compareError}
        <div class="od-route-compare-output" data-od-route-compare-output>${resultMarkup}</div>
        ${routeCompareSnapshotsMarkup({
          snapshots: compare.snapshots,
          selectedIds: selected,
          loading: compare.snapshotsLoading,
          loaded: compare.snapshotsLoaded,
          error: compare.snapshotsError,
          busy: compare.snapshotBusy,
          message: compare.snapshotMessage,
          limit: compare.snapshotLimit
        })}
      </section>`;
    };

    const updateRouteCompareRegion = () => {
      const region = host.querySelector?.("[data-od-route-compare-region]");
      if (region) region.innerHTML = routeCompareRegionHtml();
    };

    const loadRouteCompareNodes = async (force = false) => {
      const compare = store.routeCompare;
      if (compare.nodesLoading || (compare.nodesLoaded && !force)) return;
      const hadLoaded = compare.nodesLoaded;
      compare.nodesLoading = true;
      compare.nodesError = "";
      updateRouteCompareRegion();
      try {
        const result = await api.multiPost("/node/list", {
          pageNum: 1,
          pageSize: 200
        });
        if (!alive() || store.routeCompare !== compare) return;
        const error = routeCompareErrorText(
          result,
          t("读取节点列表失败", "Unable to load nodes")
        );
        if (error) throw new Error(error);
        const data = routeCompareData(result);
        const rawNodes = Array.isArray(data?.list)
          ? data.list
          : Array.isArray(data?.machines)
            ? data.machines
            : Array.isArray(data)
              ? data
              : [];
        compare.nodes = rawNodes.map((item) => {
          const id = String(item?.id || item?.machineId || "").trim();
          const explicitStatus = ["online", "offline", "unchecked"].includes(
            String(item?.statusState || "").toLowerCase()
          )
            ? String(item.statusState).toLowerCase()
            : item?.online === true
              ? "online"
              : item?.online === false
                ? "offline"
                : "unchecked";
          return {
            id,
            name: String(item?.name || item?.ip || id || "节点"),
            status: explicitStatus
          };
        }).filter((item) => item.id);
        compare.nodesLoaded = true;
        const ids = compare.nodes.map((node) => node.id);
        compare.selectedIds = normalizeRouteCompareSelection(
          compare.selectedIds,
          ids
        );
        if (!hadLoaded && ids.length >= 2) {
          const defaults = defaultRouteCompareSelection(compare.nodes, machineId);
          compare.selectedIds = normalizeRouteCompareSelection(
            [...compare.selectedIds, ...defaults],
            ids
          );
        }
      } catch (error) {
        if (!alive() || store.routeCompare !== compare) return;
        compare.nodesError = error?.message || String(error) ||
          t("读取节点列表失败", "Unable to load nodes");
      } finally {
        if (store.routeCompare === compare) compare.nodesLoading = false;
        if (alive()) updateRouteCompareRegion();
      }
    };

    const loadRouteCompareSnapshots = async (force = false) => {
      const compare = store.routeCompare;
      if (compare.snapshotsLoading ||
          (compare.snapshotsLoaded && !force)) return;
      compare.snapshotsLoading = true;
      compare.snapshotsError = "";
      updateRouteCompareRegion();
      const seq = ++snapshotsSeq;
      try {
        const result = await api.multiPost("/node/system/routeCompareSnapshots", {
          id: machineId,
          action: "list"
        });
        if (!alive() || seq !== snapshotsSeq || store.routeCompare !== compare) return;
        const error = routeCompareErrorText(
          result,
          t("读取路由对比快照失败", "Unable to load route comparison snapshots")
        );
        if (error) throw new Error(error);
        const data = routeCompareData(result);
        if (!data || typeof data !== "object") {
          throw new Error(t(
            "路由对比快照返回无效数据",
            "Invalid route comparison snapshot response"
          ));
        }
        compare.snapshots = Array.isArray(data.snapshots) ? data.snapshots : [];
        compare.snapshotLimit = Number(data.limit) > 0
          ? Number(data.limit)
          : compare.snapshotLimit;
        compare.snapshotsLoaded = true;
      } catch (error) {
        if (!alive() || seq !== snapshotsSeq || store.routeCompare !== compare) return;
        compare.snapshotsError = error?.message || String(error) ||
          t("读取路由对比快照失败", "Unable to load route comparison snapshots");
      } finally {
        if (seq === snapshotsSeq && store.routeCompare === compare) {
          compare.snapshotsLoading = false;
        }
        if (alive()) updateRouteCompareRegion();
      }
    };

    const runRouteCompare = async (save = false) => {
      const compare = store.routeCompare;
      if (compare.loading) return;
      if (save && compare.snapshotBusy) return;
      const ids = normalizeRouteCompareSelection(
        compare.selectedIds,
        compare.nodes.map((node) => node.id)
      );
      if (ids.length < 2) {
        compare.error = t(
          "请至少选择 2 个节点进行对比",
          "Select at least 2 nodes to compare"
        );
        updateRouteCompareRegion();
        return;
      }
      compare.selectedIds = ids;
      compare.loading = true;
      compare.error = "";
      compare.snapshotMessage = "";
      if (save) {
        compare.snapshotBusy = "save";
      } else {
        compare.result = null;
      }
      updateRouteCompareRegion();
      const seq = ++compareSeq;
      try {
        const result = await api.multiPost(
          "/node/system/routeCompare",
          save ? { ids, save: true } : { ids }
        );
        if (!alive() || seq !== compareSeq || store.routeCompare !== compare) return;
        const error = routeCompareErrorText(
          result,
          t("跨节点路由对比失败", "Cross-node route comparison failed")
        );
        if (error) throw new Error(error);
        const data = routeCompareData(result);
        if (!data || typeof data !== "object") {
          throw new Error(t("跨节点路由对比返回无效数据", "Invalid route comparison response"));
        }
        compare.result = data;
        if (save) {
          compare.snapshotMessage = data.snapshotCreated === true
            ? t("已保存新的对比快照", "Saved a new comparison snapshot")
            : data.snapshotDuplicate === true
              ? t(
                  "与上次快照一致，未重复创建",
                  "Identical to the previous snapshot; no duplicate was created"
                )
              : t("对比完成", "Comparison complete");
        }
      } catch (error) {
        if (!alive() || seq !== compareSeq || store.routeCompare !== compare) return;
        compare.error = error?.message || String(error) ||
          t("跨节点路由对比失败", "Cross-node route comparison failed");
      } finally {
        if (seq === compareSeq && store.routeCompare === compare) {
          compare.loading = false;
          if (save) compare.snapshotBusy = "";
        }
        if (alive()) updateRouteCompareRegion();
      }
      if (save && alive() && store.routeCompare === compare && !compare.error) {
        await loadRouteCompareSnapshots(true);
      }
    };

    const deleteRouteCompareSnapshot = async (snapshotId) => {
      const compare = store.routeCompare;
      const snapshot = compare.snapshots.find((item) =>
        String(item?.id || "") === snapshotId
      );
      if (!snapshot || compare.snapshotBusy || compare.loading) return;
      const label = formatDate(snapshot.createdAt);
      if (!await confirmAction(t(
        `确定删除 ${label} 的路由对比快照？\n\n仅删除本地保存的摘要，不会修改远端路由。`,
        `Delete the route comparison snapshot from ${label}?\n\nOnly the locally stored summary is removed; remote routes are unchanged.`
      ))) return;
      compare.snapshotBusy = `delete:${snapshotId}`;
      compare.snapshotMessage = "";
      compare.snapshotsError = "";
      updateRouteCompareRegion();
      let failed = false;
      try {
        const result = await api.multiPost("/node/system/routeCompareSnapshots", {
          id: machineId,
          action: "delete",
          snapshotId,
          confirm: true
        });
        if (!alive() || store.routeCompare !== compare) return;
        const error = routeCompareErrorText(
          result,
          t("删除路由对比快照失败", "Unable to delete the route comparison snapshot")
        );
        if (error) throw new Error(error);
        compare.snapshots = compare.snapshots.filter((item) =>
          String(item?.id || "") !== snapshotId
        );
        compare.snapshotMessage = t("快照已删除", "Snapshot deleted");
      } catch (error) {
        if (!alive() || store.routeCompare !== compare) return;
        failed = true;
        compare.snapshotsError = error?.message || String(error) ||
          t("删除路由对比快照失败", "Unable to delete the route comparison snapshot");
      } finally {
        if (store.routeCompare === compare) compare.snapshotBusy = "";
        if (alive()) updateRouteCompareRegion();
      }
      if (!failed && alive() && store.routeCompare === compare) {
        await loadRouteCompareSnapshots(true);
      }
    };

    const clearRouteCompareSnapshots = async () => {
      const compare = store.routeCompare;
      if (compare.snapshotBusy || compare.loading ||
          !Array.isArray(compare.snapshots) || !compare.snapshots.length) return;
      if (!await confirmAction(t(
        `确定清空当前节点参与的全部 ${compare.snapshots.length} 个路由对比快照？\n\n此操作无法撤销，不会修改远端路由。`,
        `Clear all ${compare.snapshots.length} route comparison snapshots that include this node?\n\nThis cannot be undone and does not change remote routes.`
      ))) return;
      compare.snapshotBusy = "clear";
      compare.snapshotMessage = "";
      compare.snapshotsError = "";
      updateRouteCompareRegion();
      let failed = false;
      try {
        const result = await api.multiPost("/node/system/routeCompareSnapshots", {
          id: machineId,
          action: "clear",
          confirm: true
        });
        if (!alive() || store.routeCompare !== compare) return;
        const error = routeCompareErrorText(
          result,
          t("清空路由对比快照失败", "Unable to clear route comparison snapshots")
        );
        if (error) throw new Error(error);
        const data = routeCompareData(result) || {};
        const cleared = Math.max(0, Number(data.cleared) || 0);
        compare.snapshots = [];
        compare.snapshotMessage = t(`已清空 ${cleared} 个快照`, `Cleared ${cleared} snapshot(s)`);
      } catch (error) {
        if (!alive() || store.routeCompare !== compare) return;
        failed = true;
        compare.snapshotsError = error?.message || String(error) ||
          t("清空路由对比快照失败", "Unable to clear route comparison snapshots");
      } finally {
        if (store.routeCompare === compare) compare.snapshotBusy = "";
        if (alive()) updateRouteCompareRegion();
      }
      if (!failed && alive() && store.routeCompare === compare) {
        await loadRouteCompareSnapshots(true);
      }
    };

    const saveNetworkProfile = async (configValues) => {
      if (store.networkProfileBusy) return;
      const name = String(store.networkProfileName || "").trim();
      if (!name) {
        store.networkProfileError = t("请填写配置档案名称", "Enter a profile name");
        render();
        return;
      }
      if (!await confirmAction(t(
        `保存网络配置档案“${name}”？\n\n档案仅保存在远端受控目录，不会立即修改当前网络。`,
        `Save network profile “${name}”?\n\nThe profile is stored in the controlled remote directory and does not change the current network.`
      ))) return;
      store.networkProfileBusy = "create";
      store.networkProfileError = "";
      store.networkProfileResult = "";
      render();
      try {
        const result = await api.multiPost("/node/system/networkProfileCreate", {
          id: machineId,
          confirm: true,
          name,
          description: store.networkProfileDescription,
          backend: configValues.backend || store.networkConfig?.data?.backend || "",
          interface: configValues.interfaceName || configValues.interface,
          mode: configValues.mode,
          address: configValues.address,
          prefix: Number(configValues.prefix) || undefined,
          gateway: configValues.gateway,
          dns: parseDnsList(configValues.dns)
        });
        if (!alive()) return;
        if (result?.ok === false) {
          throw new Error(result.error || t("保存网络配置档案失败", "Unable to save network profile"));
        }
        store.networkProfileResult = t(
          `网络配置档案“${name}”已保存`,
          `Network profile “${name}” saved`
        );
        store.networkProfileName = "";
        store.networkProfileDescription = "";
        notify?.(store.networkProfileResult, "success");
        await loadProfiles(true);
      } catch (error) {
        if (!alive()) return;
        store.networkProfileError = error?.message || t("保存网络配置档案失败", "Unable to save network profile");
      } finally {
        if (alive()) {
          store.networkProfileBusy = "";
          render();
        }
      }
    };

    const applyNetworkProfile = async (profileInput) => {
      if (!profileInput || store.networkConfigBusy || store.networkProfileBusy) return;
      const profile = profileInput;
      const modeLabel = profile.mode === "dhcp"
        ? "DHCP"
        : `${profile.address}/${profile.prefix}`;
      const dns = Array.isArray(profile.dns) ? profile.dns.join(", ") : String(profile.dns || "");
      if (!await confirmAction(t(
        `将网络配置档案“${profile.name}”应用到接口 ${profile.interfaceName || profile.interface}？\n\n模式：${modeLabel}${profile.gateway ? ` · 网关：${profile.gateway}` : ""}${dns ? ` · DNS：${dns}` : ""}\n\n修改可能导致当前 SSH 连接短暂中断。`,
        `Apply network profile “${profile.name}” to interface ${profile.interfaceName || profile.interface}?\n\nMode: ${modeLabel}${profile.gateway ? ` · Gateway: ${profile.gateway}` : ""}${dns ? ` · DNS: ${dns}` : ""}\n\nThis may briefly interrupt the current SSH connection.`
      ))) return;
      store.networkProfileBusy = `apply:${profile.id || ""}`;
      store.networkProfileError = "";
      store.networkProfileResult = "";
      render();
      try {
        const result = await api.multiPost("/node/system/networkConfig/apply", {
          id: machineId,
          confirm: true,
          backend: profile.backend || store.networkConfig?.data?.backend,
          interface: profile.interfaceName || profile.interface,
          mode: profile.mode,
          address: profile.address,
          prefix: profile.prefix,
          gateway: profile.gateway,
          dns: Array.isArray(profile.dns)
            ? profile.dns
            : parseDnsList(profile.dns)
        });
        if (!alive()) return;
        const error = actionResultError(result, t("应用网络配置档案失败", "Unable to apply network profile"));
        if (error) throw new Error(error);
        store.networkProfileResult = t(
          `已应用网络配置档案“${profile.name}”`,
          `Applied network profile “${profile.name}”`
        );
        notify?.(store.networkProfileResult, "success");
        store.network = { ...(store.network || {}), at: 0 };
        store.networkConfig = { ...(store.networkConfig || {}), at: 0 };
        await Promise.all([load(true), loadConfig(true)]);
      } catch (error) {
        if (!alive()) return;
        store.networkProfileError = error?.message || t("应用网络配置档案失败", "Unable to apply network profile");
      } finally {
        if (alive()) {
          store.networkProfileBusy = "";
          render();
        }
      }
    };

    const deleteNetworkProfile = async (profileInput) => {
      if (!profileInput?.id || store.networkProfileBusy) return;
      if (!await confirmAction(t(
        `删除网络配置档案“${profileInput.name || profileInput.id}”？\n\n不会修改当前网络配置。`,
        `Delete network profile “${profileInput.name || profileInput.id}”?\n\nThe current network configuration is not changed.`
      ))) return;
      store.networkProfileBusy = `delete:${profileInput.id}`;
      store.networkProfileError = "";
      store.networkProfileResult = "";
      render();
      try {
        const result = await api.multiPost("/node/system/networkProfileDelete", {
          id: machineId,
          confirm: true,
          profileId: profileInput.id
        });
        if (!alive()) return;
        if (result?.ok === false) {
          throw new Error(result.error || t("删除网络配置档案失败", "Unable to delete network profile"));
        }
        store.networkProfileResult = t(
          `已删除网络配置档案“${profileInput.name || profileInput.id}”`,
          `Deleted network profile “${profileInput.name || profileInput.id}”`
        );
        notify?.(store.networkProfileResult, "success");
        await loadProfiles(true);
      } catch (error) {
        if (!alive()) return;
        store.networkProfileError = error?.message || t("删除网络配置档案失败", "Unable to delete network profile");
      } finally {
        if (alive()) {
          store.networkProfileBusy = "";
          render();
        }
      }
    };

    const runRoutePolicy = async () => {
      if (store.routePolicyBusy || store.routeBusy || store.vlanBusy || store.networkConfigBusy) return;
      const backend = currentNetworkBackend();
      const built = buildRoutePolicyPayload({
        text: store.routePolicyText,
        mode: store.routePolicyMode,
        persist: store.routePolicyPersist === true
      }, backend);
      if (!built.ok) {
        store.routePolicyError = built.error || "批量路由策略无效";
        store.routePolicyResult = "";
        render();
        return;
      }
      const actionLabel = built.payload.mode === "delete"
        ? t("删除", "delete")
        : built.payload.mode === "append"
          ? t("追加", "append")
          : t("替换", "replace");
      if (!await confirmAction(t(
        `批量${actionLabel} ${built.payload.routes.length} 条路由${built.payload.persist ? "并写入持久化配置" : "（临时生效）"}？\n\n批量执行不会自动回滚已完成项；失败时会列出每条路由的结果。`,
        `${actionLabel} ${built.payload.routes.length} route(s)${built.payload.persist ? " in persistent configuration" : " temporarily"}?\n\nBatch execution does not automatically roll back completed items; per-route results are reported on failure.`
      ))) return;
      store.routePolicyBusy = built.payload.mode;
      store.routePolicyError = "";
      store.routePolicyResult = "";
      render();
      try {
        const result = await api.multiPost("/node/system/routeBatch", {
          id: machineId,
          confirm: true,
          ...built.payload
        });
        if (!alive()) return;
        const failed = Number(result?.failed) || 0;
        if (failed > 0 || result?.ok === false) {
          const details = (Array.isArray(result?.results) ? result.results : [])
            .filter((item) => !item.ok)
            .slice(0, 3)
            .map((item) => `${item.destination}: ${item.error || t("失败", "failed")}`)
            .join("；");
          store.routePolicyError = t(
            `批量路由部分失败：成功 ${Number(result?.succeeded) || 0}，失败 ${failed}${details ? `；${details}` : ""}`,
            `Batch routes partially failed: ${Number(result?.succeeded) || 0} succeeded, ${failed} failed${details ? `; ${details}` : ""}`
          );
        } else {
          store.routePolicyResult = t(
            `已批量应用 ${Number(result?.succeeded) || built.payload.routes.length} 条路由`,
            `Applied ${Number(result?.succeeded) || built.payload.routes.length} route(s)`
          );
          notify?.(store.routePolicyResult, "success");
        }
        await refreshNetworkManagement();
      } catch (error) {
        if (!alive()) return;
        store.routePolicyError = error?.message || t("批量路由策略失败", "Route policy failed");
      } finally {
        if (alive()) {
          store.routePolicyBusy = "";
          render();
        }
      }
    };

    const networkSummary = (data) => {
      const lines = [
        `主机: ${data?.host || "—"}`,
        `系统: ${data?.kernel || "—"}`,
        `网卡: ${(data?.interfaces || []).length}`,
        `DNS: ${(data?.dns?.servers || []).join(", ") || "—"}`,
        `默认网关: ${(data?.defaultGateways || []).map((item) => `${item.gateway} (${item.interface || "—"})`).join(", ") || "—"}`,
        `监听端口: ${(data?.listeners || []).length}`,
        "",
        ...(data?.interfaces || []).flatMap((iface) => [
          `[${iface.name}] ${iface.state} · ${iface.mac || "无 MAC"} · MTU ${iface.mtu || "—"}`,
          ...(iface.addresses || []).map((address) => `  ${address.family.toUpperCase()} ${address.cidr}`)
        ]),
        "",
        "监听端口:",
        ...(data?.listeners || []).map((item) =>
          `${item.protocol.toUpperCase()} ${item.address}:${item.port}${item.process ? ` · ${item.process}` : ""}`
        )
      ];
      return lines.join("\n");
    };

    const renderTestResult = () => {
      const result = store.networkTest;
      if (!result) return "";
      if (result.loading) {
        return `<div class="od-sys-test-result is-loading"><span class="tfiles-spinner is-small"></span>正在从远程节点执行 DNS、ICMP${result.port ? " 与 TCP" : ""} 检测…</div>`;
      }
      if (result.error) {
        return `<div class="od-sys-test-result is-error">${icon("warning", 15)}<span>${escapeHtml(result.error)}</span></div>`;
      }
      const data = result.data || {};
      const states = [
        { label: "DNS 解析", pass: Boolean(data.dns?.length) },
        { label: "ICMP Ping", pass: Boolean(data.ping) },
        ...(data.tcpTested ? [{ label: `TCP ${result.port}`, pass: Boolean(data.tcp) }] : [])
      ];
      return `<div class="od-sys-test-result ${data.reachable ? "is-success" : "is-error"}">
        <div class="od-sys-test-head">
          ${icon(data.reachable ? "check" : "warning", 15)}
          <strong>${escapeHtml(result.host)}</strong>
          <span>${data.reachable ? "诊断通过" : "目标不可达"}</span>
          <small>${escapeHtml(result.durationMs ? `${result.durationMs} ms` : "")}</small>
        </div>
        <div class="od-sys-test-steps">
          ${states.map((item) => `<span class="od-sys-test-step ${item.pass ? "is-pass" : "is-fail"}">${item.pass ? "✓" : "×"} ${escapeHtml(item.label)}</span>`).join("")}
        </div>
        ${(data.dns || []).length ? `<pre class="od-sys-test-dns">${escapeHtml(data.dns.join("\n"))}</pre>` : ""}
      </div>`;
    };

    const renderNetworkConfig = () => {
      const entry = store.networkConfig || {};
      if (entry.loading && !entry.data) {
        return `<section class="od-sys-section od-network-config-section">
          <div class="od-sys-section-head"><div><strong>${icon("sliders", 13)} 网络配置写入与回滚</strong><small>正在检测 NetworkManager / netplan / systemd-networkd…</small></div></div>
          ${loadingMarkup("正在读取网络配置后端与备份…")}
        </section>`;
      }
      if (entry.error && !entry.data) {
        return `<section class="od-sys-section od-network-config-section">
          <div class="od-sys-section-head"><div><strong>${icon("sliders", 13)} 网络配置写入与回滚</strong><small>配置后端读取失败</small></div></div>
          <div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(entry.error)} <button class="od-inline-link" type="button" data-od-sys-action="refresh-network-config">重试</button></div>
        </section>`;
      }
      const data = entry.data || {};
      const backend = String(data.backend || "unsupported");
      const backendLabels = {
        netplan: "Netplan",
        networkmanager: "NetworkManager",
        "systemd-networkd": "systemd-networkd",
        unsupported: "未检测到受支持后端"
      };
      const writable = Boolean(data.writable) && backend !== "unsupported";
      const interfaces = (Array.isArray(data.interfaces) ? data.interfaces : [])
        .filter((item) => {
          const name = String(item?.name || "").toLowerCase();
          return name && !["lo", "all", "default"].includes(name);
        });
      const backups = Array.isArray(data.backups) ? data.backups : [];
      const configFiles = Array.isArray(data.configFiles) ? data.configFiles : [];
      const form = store.networkConfigForm;
      const busy = store.networkConfigBusy || "";
      const selectedInterface = form.interface || interfaces[0]?.name || "";
      const mode = form.mode === "dhcp" ? "dhcp" : "static";
      const staticHidden = mode !== "static";
      const profilesEntry = store.networkProfiles || {};
      const profiles = Array.isArray(profilesEntry.data?.profiles)
        ? profilesEntry.data.profiles
        : [];
      const profileBusy = String(store.networkProfileBusy || "");
      const profileDisabled = Boolean(busy || profileBusy);
      const profileNameReady = String(store.networkProfileName || "").trim().length > 0;
      return `<section class="od-sys-section od-network-config-section">
        <div class="od-sys-section-head">
          <div><strong>${icon("sliders", 13)} 网络配置写入与回滚</strong><small>检测到 ${escapeHtml(backendLabels[backend] || backend)} · 写入前自动备份，可随时回滚</small></div>
          <div class="od-sys-header-actions">
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-sys-action="copy-network-config">${icon("copy", 11)} 复制配置摘要</button>
            <button class="od-btn od-btn-secondary od-btn-sm ${entry.refreshing ? "is-busy" : ""}" type="button" data-od-sys-action="refresh-network-config" ${entry.refreshing || busy ? "disabled" : ""}>${icon("refresh", 11)} ${entry.refreshing ? "刷新中…" : "刷新配置"}</button>
          </div>
        </div>
        ${entry.error ? `<div class="od-sys-inline-warning">${icon("warning", 13)} ${escapeHtml(entry.error)}（显示上次结果）</div>` : ""}
        ${store.networkConfigError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.networkConfigError)}</div>` : ""}
        ${store.networkConfigResult ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(store.networkConfigResult)}</div>` : ""}
        <div class="od-network-config-summary">
          <span class="od-sys-pill ${writable ? "is-success" : "is-warning"}">${writable ? "可写入" : "只读/不支持"}</span>
          <span class="od-sys-pill">${escapeHtml(backendLabels[backend] || backend)}</span>
          <span class="od-sys-pill">${interfaces.length} 个接口</span>
          <span class="od-sys-pill">${configFiles.length} 个配置文件</span>
          <span class="od-sys-pill">${backups.length} 个备份</span>
        </div>
        ${data.error ? `<div class="od-sys-inline-warning">${icon("warning", 13)} ${escapeHtml(data.error)}</div>` : ""}
        ${!writable
          ? `<div class="od-sys-empty">${icon("shield", 24)}<strong>当前节点未检测到可写的网络配置后端</strong><span>${escapeHtml(data.error || "OrbitDesk 仅支持 NetworkManager、netplan 与 systemd-networkd；未检测到时不会尝试修改网络配置。")}</span></div>`
          : `<form class="od-sys-form od-network-config-form" data-od-network-config-form>
              <input type="hidden" name="backend" value="${attr(form.backend || backend)}">
              <div class="od-sys-form-row">
                <label><span>网络接口</span>
                  ${interfaces.length
                    ? `<select class="od-select" name="interface">${interfaces.map((item) => {
                        const addressText = (Array.isArray(item.addresses) ? item.addresses : [])
                          .map((address) => typeof address === "string"
                            ? address
                            : address?.cidr || address?.address || "")
                          .filter(Boolean)
                          .join(", ");
                        return `<option value="${attr(item.name)}" ${String(item.name) === String(selectedInterface) ? "selected" : ""}>${escapeHtml(item.name)}${item.state ? ` · ${escapeHtml(item.state)}` : ""}${addressText ? ` · ${escapeHtml(addressText)}` : ""}</option>`;
                      }).join("")}</select>`
                    : `<input class="od-input" name="interface" value="${attr(selectedInterface)}" placeholder="eth0" autocomplete="off" spellcheck="false">`}
                </label>
                <label><span>配置模式</span>
                  <select class="od-select" name="mode" data-od-network-config-mode>
                    <option value="static" ${mode === "static" ? "selected" : ""}>静态地址</option>
                    <option value="dhcp" ${mode === "dhcp" ? "selected" : ""}>DHCP 自动获取</option>
                  </select>
                </label>
              </div>
              <div class="od-sys-form-row" data-od-network-static-fields ${staticHidden ? "hidden" : ""}>
                <label><span>IPv4 地址</span><input class="od-input" name="address" value="${attr(form.address)}" placeholder="192.168.1.50" autocomplete="off" spellcheck="false"></label>
                <label><span>前缀长度</span><input class="od-input" name="prefix" value="${attr(form.prefix)}" inputmode="numeric" placeholder="24" autocomplete="off"></label>
                <label><span>默认网关</span><input class="od-input" name="gateway" value="${attr(form.gateway)}" placeholder="192.168.1.1" autocomplete="off" spellcheck="false"></label>
                <label><span>DNS（逗号或空格分隔）</span><input class="od-input" name="dns" value="${attr(form.dns)}" placeholder="1.1.1.1, 8.8.8.8" autocomplete="off" spellcheck="false"></label>
              </div>
              <label class="od-sys-check"><input type="checkbox" name="confirm" ${form.confirm ? "checked" : ""}> 我确认修改远程网络配置；若连接中断，将尝试自动回滚</label>
              <div class="od-sys-form-actions">
                <button class="od-btn od-btn-primary od-btn-sm" type="submit" ${busy ? "disabled" : ""}>${icon("check", 12)} ${busy === "apply" ? "正在应用…" : "应用网络配置"}</button>
                <span class="od-sys-note">${icon("info", 12)} 修改网络可能导致当前 SSH 连接短暂中断，请确保有带外访问方式。</span>
              </div>
            </form>`}
        ${writable ? `<div class="od-sys-subsection od-network-profile-section" data-od-network-profiles>
          <div class="od-sys-section-head">
            <div><strong>${icon("book", 13)} ${t("多连接配置档案", "Multiple connection profiles")}</strong><small>${t(`由 OrbitDesk 管理的接口配置，保存到当前节点受控目录（${profiles.length}/100）`, `OrbitDesk-managed interface configurations stored in the node's controlled directory (${profiles.length}/100)`)}</small></div>
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-network-profiles-refresh ${profileBusy ? "disabled" : ""}>${icon("refresh", 11)} ${profilesEntry.refreshing ? t("刷新中…", "Refreshing…") : t("刷新档案", "Refresh profiles")}</button>
          </div>
          <div class="od-network-profile-form">
            <div class="od-sys-form-row">
              <label><span>${t("档案名称", "Profile name")}</span><input class="od-input" data-od-network-profile-name value="${attr(store.networkProfileName || "")}" maxlength="48" placeholder="${attr(t("例如：办公室有线", "e.g. Office Ethernet"))}" autocomplete="off"></label>
              <label><span>${t("说明（可选）", "Description (optional)")}</span><input class="od-input" data-od-network-profile-description value="${attr(store.networkProfileDescription || "")}" maxlength="160" autocomplete="off"></label>
            </div>
            <div class="od-sys-form-actions">
              <button class="od-btn od-btn-primary od-btn-sm" type="button" data-od-network-profile-save ${profileDisabled || !profileNameReady ? "disabled" : ""}>${icon("check", 12)} ${profileBusy === "create" ? t("保存中…", "Saving…") : t("将当前表单保存为档案", "Save current form as profile")}</button>
              <span class="od-sys-note">${icon("info", 12)} ${t("保存不会修改网络；可从下方档案列表确认后应用。", "Saving does not change the network; apply a profile from the list below after confirmation.")}</span>
            </div>
          </div>
          ${store.networkProfileError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.networkProfileError)}</div>` : ""}
          ${store.networkProfileResult ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(store.networkProfileResult)}</div>` : ""}
          ${profilesEntry.error ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(profilesEntry.error)}</div>` : ""}
          ${profilesEntry.loading && !profilesEntry.data
            ? loadingMarkup(t("正在读取网络配置档案…", "Loading network profiles…"))
            : profiles.length
              ? `<div class="od-sys-table-wrap"><table class="od-sys-table">
                  <thead><tr><th>${t("名称", "Name")}</th><th>${t("接口", "Interface")}</th><th>${t("模式 / 地址", "Mode / address")}</th><th>${t("网关 / DNS", "Gateway / DNS")}</th><th>${t("操作", "Actions")}</th></tr></thead>
                  <tbody>${profiles.map((profile) => `<tr>
                    <td><strong>${escapeHtml(profile.name || profile.id)}</strong>${profile.description ? `<small class="od-sys-muted">${escapeHtml(profile.description)}</small>` : ""}</td>
                    <td><code>${escapeHtml(profile.interfaceName || "—")}</code></td>
                    <td><span class="od-sys-pill">${escapeHtml(profile.mode === "dhcp" ? "DHCP" : "STATIC")}</span>${profile.mode === "static" ? ` <code>${escapeHtml(`${profile.address}/${profile.prefix}`)}</code>` : ""}</td>
                    <td><code>${escapeHtml([profile.gateway || "—", (profile.dns || []).join(", ") || "—"].join(" · "))}</code></td>
                    <td><div class="od-row-actions"><button class="od-btn od-btn-primary od-btn-sm" type="button" data-od-network-profile-apply="${attr(profile.id)}" ${profileDisabled ? "disabled" : ""}>${icon("check", 11)} ${profileBusy === `apply:${profile.id}` ? t("应用中…", "Applying…") : t("应用", "Apply")}</button><button class="od-btn od-btn-danger-ghost od-btn-sm" type="button" data-od-network-profile-delete="${attr(profile.id)}" ${profileBusy ? "disabled" : ""}>${icon("trash", 11)} ${t("删除", "Delete")}</button></div></td>
                  </tr>`).join("")}</tbody>
                </table></div>`
              : `<div class="od-sys-empty">${icon("book", 22)}<strong>${t("暂无网络配置档案", "No network profiles yet")}</strong><span>${t("填写上方档案名称并保存当前表单，可快速切换不同网络环境。", "Name the current form above and save it to switch between network environments quickly.")}</span></div>`}
        </div>` : ""}
        <div class="od-sys-subsection">
          <div class="od-sys-section-head"><div><strong>配置备份</strong><small>${backups.length} 个可回滚备份</small></div></div>
          ${backups.length ? `<div class="od-sys-table-wrap"><table class="od-sys-table">
            <thead><tr><th>备份 ID</th><th>时间</th><th>后端</th><th>接口</th><th>大小</th><th>操作</th></tr></thead>
            <tbody>${backups.map((item) => `<tr>
              <td><code title="${attr(item.id)}">${escapeHtml(item.id || "—")}</code></td>
              <td>${escapeHtml(formatDate(item.createdAt))}</td>
              <td>${escapeHtml(item.backend || "—")}</td>
              <td>${escapeHtml(item.interfaceName || item.interface || "—")}</td>
              <td>${escapeHtml(formatBytes(item.size))}</td>
              <td><button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-network-config-rollback="${attr(item.id)}" ${busy ? "disabled" : ""}>${icon("refresh", 11)} 回滚</button></td>
            </tr>`).join("")}</tbody>
          </table></div>` : `<div class="od-sys-empty">${icon("shield", 22)}<strong>暂无网络配置备份</strong><span>首次应用网络配置前会自动创建备份。</span></div>`}
        </div>
      </section>`;
    };

    const renderNetworkManagement = (interfaces, backend, policyRoutes, vlans) => {
      const backendSupported = ["networkmanager", "netplan", "systemd-networkd"].includes(backend);
      const backendLabels = {
        netplan: "Netplan",
        networkmanager: "NetworkManager",
        "systemd-networkd": "systemd-networkd",
        unsupported: "未检测到配置后端"
      };
      const interfaceNames = (Array.isArray(interfaces) ? interfaces : [])
        .map((item) => String(item?.name || "").trim())
        .filter((name) => name && !["lo", "all", "default"].includes(name.toLowerCase()));
      const routeForm = store.routeForm || {};
      const vlanForm = store.vlanForm || {};
      const routeBusy = Boolean(store.routeBusy);
      const vlanBusy = Boolean(store.vlanBusy);
      const routePolicyBusy = Boolean(store.routePolicyBusy);
      const anyBusy = routeBusy || vlanBusy || routePolicyBusy || Boolean(store.networkConfigBusy);
      const parentValue = String(vlanForm.parent || interfaceNames[0] || "");
      const parentOptions = [...new Set([parentValue, ...interfaceNames].filter(Boolean))];
      const persistChecked = backendSupported && routeForm.persist !== false;
      const routeDiff = buildRoutePolicyDiff({
        text: store.routePolicyText,
        mode: store.routePolicyMode,
        persist: store.routePolicyPersist === true,
        backend,
        currentRoutes: policyRoutes
      });
      const vlanDiff = buildVlanPolicyDiff({
        parent: vlanForm.parent || parentValue,
        vlanId: vlanForm.vlanId || "",
        vlans
      });
      return `<section class="od-sys-section od-network-management-section">
        <div class="od-sys-section-head">
          <div>
            <strong>${icon("sliders", 13)} ${t("静态路由与 VLAN 管理", "Static routes & VLAN management")}</strong>
            <small>${t(`当前后端：${backendLabels[backend] || backend} · 所有写入均需二次确认`, `Backend: ${backendLabels[backend] || backend} · every change requires confirmation`)}</small>
          </div>
        </div>
        ${!backendSupported ? `<div class="od-sys-inline-warning">${icon("warning", 13)} ${t("当前节点未检测到 NetworkManager、netplan 或 systemd-networkd：可执行临时静态路由（重启后失效），VLAN 管理不可写。", "No supported network backend was detected: temporary static routes are available, VLAN management is unavailable.")}</div>` : ""}
        <div class="od-route-management-grid">
          <form class="od-sys-form od-route-form" data-od-route-form>
            <div class="od-sys-subsection-title">
              <strong>${t("静态路由", "Static route")}</strong>
              <small>${t("添加/删除目标网段路由；持久化会写入当前网络后端配置。", "Add or remove a destination route; persistent mode writes to the active network backend.")}</small>
            </div>
            <div class="od-sys-form-row">
              <label><span>${t("操作", "Action")}</span>
                <select class="od-select" name="action" data-od-route-action>
                  <option value="add" ${routeForm.action !== "delete" ? "selected" : ""}>${t("添加/替换", "Add / replace")}</option>
                  <option value="delete" ${routeForm.action === "delete" ? "selected" : ""}>${t("删除", "Delete")}</option>
                </select>
              </label>
              <label><span>${t("目标", "Destination")}</span>
                <input class="od-input" name="destination" value="${attr(routeForm.destination || "")}" placeholder="default / 10.0.0.0/8" autocomplete="off" spellcheck="false">
              </label>
            </div>
            <div class="od-sys-form-row">
              <label><span>${t("网关", "Gateway")}</span>
                <input class="od-input" name="gateway" value="${attr(routeForm.gateway || "")}" placeholder="${t("可选，如 10.0.0.1", "Optional, e.g. 10.0.0.1")}" autocomplete="off" spellcheck="false">
              </label>
              <label><span>${t("接口", "Interface")}</span>
                <input class="od-input" name="device" list="od-route-device-options" value="${attr(routeForm.device || "")}" placeholder="${attr(interfaceNames[0] || "eth0")}" autocomplete="off" spellcheck="false">
              </label>
              <label><span>Metric</span>
                <input class="od-input" name="metric" value="${attr(routeForm.metric || "")}" inputmode="numeric" placeholder="100" autocomplete="off">
              </label>
            </div>
            <datalist id="od-route-device-options">${interfaceNames.map((name) => `<option value="${attr(name)}"></option>`).join("")}</datalist>
            <label class="od-sys-check">
              <input type="checkbox" name="persist" ${persistChecked ? "checked" : ""} ${!backendSupported ? "disabled" : ""}>
              ${t("写入网络配置并持久化（取消则临时生效，重启后失效）", "Persist to network configuration (uncheck for temporary route)")}
            </label>
            <div class="od-sys-form-actions">
              <button class="od-btn od-btn-primary od-btn-sm" type="submit" ${anyBusy ? "disabled" : ""}>${icon("check", 12)} ${routeBusy ? t("正在应用路由…", "Applying route…") : t("应用静态路由", "Apply route")}</button>
              <span class="od-sys-note">${icon("warning", 12)} ${t("修改路由可能短暂中断当前 SSH 连接。", "Changing routes may briefly interrupt the current SSH connection.")}</span>
            </div>
            ${store.routeError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.routeError)}</div>` : ""}
            ${store.routeResult ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(store.routeResult)}</div>` : ""}
          </form>
          <form class="od-sys-form od-vlan-form" data-od-vlan-form>
            <div class="od-sys-subsection-title">
              <strong>${t("VLAN 管理", "VLAN management")}</strong>
              <small>${t("创建或删除由 OrbitDesk 管理的 VLAN 接口（ID 1–4094）。", "Create or delete OrbitDesk-managed VLAN interfaces (ID 1–4094).")}</small>
            </div>
            <div class="od-sys-form-row">
              <label><span>${t("父接口", "Parent interface")}</span>
                ${parentOptions.length
                  ? `<select class="od-select" name="parent">${parentOptions.map((name) => `<option value="${attr(name)}" ${name === parentValue ? "selected" : ""}>${escapeHtml(name)}</option>`).join("")}</select>`
                  : `<input class="od-input" name="parent" value="${attr(parentValue)}" placeholder="eth0" autocomplete="off" spellcheck="false">`}
              </label>
              <label><span>VLAN ID</span>
                <input class="od-input" name="vlanId" value="${attr(vlanForm.vlanId || "")}" inputmode="numeric" placeholder="10" autocomplete="off">
              </label>
            </div>
            <div class="od-sys-form-actions">
              <button class="od-btn od-btn-primary od-btn-sm" type="submit" data-od-vlan-submit="create" ${anyBusy || !backendSupported ? "disabled" : ""}>${icon("plus", 12)} ${vlanBusy === "create" ? t("正在创建…", "Creating…") : t("创建 VLAN", "Create VLAN")}</button>
              <button class="od-btn od-btn-danger-ghost od-btn-sm" type="submit" data-od-vlan-submit="delete" ${anyBusy || !backendSupported ? "disabled" : ""}>${icon("trash", 12)} ${vlanBusy === "delete" ? t("正在删除…", "Deleting…") : t("删除 VLAN", "Delete VLAN")}</button>
              <span class="od-sys-note">${icon("warning", 12)} ${t("VLAN 变更可能影响当前网络连接。", "VLAN changes may affect the current connection.")}</span>
            </div>
            <div class="od-vlan-diff" data-od-vlan-diff role="region" aria-label="${attr(t("VLAN 操作差异预览", "VLAN operation diff preview"))}">${vlanPolicyDiffMarkup(vlanDiff)}</div>
            ${store.vlanError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.vlanError)}</div>` : ""}
            ${store.vlanResult ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(store.vlanResult)}</div>` : ""}
          </form>
        </div>
        <form class="od-sys-form od-route-policy-form" data-od-route-policy-form>
          <div class="od-sys-subsection-title">
            <strong>${icon("layers", 12)} ${t("批量路由策略", "Batch route policy")}</strong>
            <small>${t("每行一条：destination via gateway dev interface metric N（可前置 delete；1–64 行）。临时或持久化写入当前后端。", "One route per line: destination via gateway dev interface metric N (optional leading delete; 1–64 lines). Applied temporarily or persisted to the active backend.")}</small>
          </div>
          <div class="od-sys-form-row od-route-policy-row">
            <label><span>${t("模式", "Mode")}</span>
              <select class="od-select" name="mode" data-od-route-policy-mode>
                <option value="replace" ${store.routePolicyMode === "replace" ? "selected" : ""}>${t("应用所列路由", "Apply listed routes")}</option>
                <option value="append" ${store.routePolicyMode === "append" ? "selected" : ""}>${t("追加性质执行", "Append-oriented")}</option>
                <option value="delete" ${store.routePolicyMode === "delete" ? "selected" : ""}>${t("删除所列路由", "Delete listed routes")}</option>
              </select>
            </label>
          </div>
          <label class="od-route-policy-field">
            <span>${t("路由策略文本", "Route policy text")}</span>
            <textarea class="od-input od-shortcut-target" name="routes" rows="4" data-od-route-policy-text spellcheck="false" placeholder="10.10.0.0/16 via 10.0.0.1 dev eth0 metric 100&#10;delete default via 10.0.0.1">${escapeHtml(store.routePolicyText)}</textarea>
          </label>
          <label class="od-sys-check">
            <input type="checkbox" name="persist" ${backendSupported && store.routePolicyPersist ? "checked" : ""} ${!backendSupported ? "disabled" : ""}>
            ${t("写入网络配置并持久化（取消则仅临时生效）", "Persist to network configuration (uncheck for temporary only)")}
          </label>
          <div class="od-route-policy-diff" data-od-route-policy-diff role="region" aria-label="${attr(t("批量路由策略差异预览", "Batch route policy diff preview"))}">${routePolicyDiffMarkup(routeDiff)}</div>
          <div class="od-sys-form-actions">
            <button class="od-btn od-btn-primary od-btn-sm" type="submit" ${anyBusy ? "disabled" : ""}>${icon("check", 12)} ${routePolicyBusy ? t("批量应用中…", "Applying batch…") : t("应用批量路由策略", "Apply route policy")}</button>
            <span class="od-sys-note">${icon("warning", 12)} ${t("批量执行按顺序进行，部分失败会逐条报告且不自动回滚已完成项。", "Routes run sequentially; partial failures are reported per route and completed entries are not automatically rolled back.")}</span>
          </div>
          ${store.routePolicyError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.routePolicyError)}</div>` : ""}
          ${store.routePolicyResult ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(store.routePolicyResult)}</div>` : ""}
        </form>
      </section>`;
    };

    const render = () => {
      const entry = store.network || {};
      if (entry.loading && !entry.data) {
        host.innerHTML = `<div class="od-sys-panel">${loadingMarkup("正在读取网卡、地址、DNS、路由与监听端口…")}</div>`;
        return;
      }
      if (entry.error && !entry.data) {
        host.innerHTML = `<div class="od-sys-panel">${errorMarkup(entry.error)}</div>`;
        return;
      }
      const data = entry.data || {};
      const interfaces = Array.isArray(data.interfaces) ? data.interfaces : [];
      const dns = data.dns || {};
      const listeners = Array.isArray(data.listeners) ? data.listeners : [];
      const gateways = Array.isArray(data.defaultGateways) ? data.defaultGateways : [];
      const routes = Array.isArray(data.routes) ? data.routes : [];
      const testForm = store.networkTestForm || { host: "", port: "" };
      const routingEntry = store.routing || {};
      const routingData = routingEntry.data || {};
      const vlans = Array.isArray(routingData.vlans) ? routingData.vlans : [];
      const routingError = routingEntry.error || (routingData.ok === false ? (routingData.error || "无法读取 VLAN 与路由信息") : "");
      const routingBackend = String(routingData.backend || "unsupported");
      const policyCurrentRoutes = (Array.isArray(routingData.routes) && routingData.routes.length)
        ? routingData.routes
        : routes;
      const backendLabels = {
        netplan: "Netplan",
        networkmanager: "NetworkManager",
        "systemd-networkd": "systemd-networkd",
        unsupported: "未检测到配置后端"
      };

      host.innerHTML = `<div class="od-sys-panel od-network-panel">
        <header class="od-sys-header">
          <div>
            <span class="od-pane-eyebrow">NETWORK DIAGNOSTICS</span>
            <h3>网络与诊断</h3>
            <p>实时读取远程节点网卡、地址、DNS、路由与监听端口，所有数据来自当前 SSH 连接。</p>
          </div>
          <div class="od-sys-header-actions">
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-sys-action="copy-network">${icon("copy", 12)} 复制摘要</button>
            <button class="od-btn od-btn-secondary od-btn-sm ${entry.refreshing ? "is-busy" : ""}" type="button" data-od-sys-action="refresh" ${entry.refreshing ? "disabled" : ""}>${icon("refresh", 12)} ${entry.refreshing ? "刷新中…" : "刷新"}</button>
          </div>
        </header>
        ${entry.error ? `<div class="od-sys-inline-warning">${icon("warning", 13)} ${escapeHtml(entry.error)}（显示上次结果）</div>` : ""}
        <div class="od-sys-summary-grid">
          <article><span>${icon("servers", 14)} 主机</span><strong>${escapeHtml(data.host || "—")}</strong><small>${escapeHtml(data.kernel || "—")}</small></article>
          <article><span>${icon("globe", 14)} 网卡</span><strong>${interfaces.length}</strong><small>${interfaces.filter((item) => ["up", "active"].includes(String(item.state).toLowerCase())).length} 个在线</small></article>
          <article><span>${icon("shield", 14)} DNS</span><strong>${(dns.servers || []).length}</strong><small>${escapeHtml((dns.servers || []).slice(0, 2).join(" · ") || "未配置")}</small></article>
          <article><span>${icon("activity", 14)} 监听端口</span><strong>${listeners.length}</strong><small>${gateways[0] ? `默认网关 ${gateways[0].gateway}` : "未发现默认网关"}</small></article>
        </div>
        <section class="od-sys-section">
          <div class="od-sys-section-head">
            <div><strong>远程连通性测试</strong><small>从服务器发起 DNS 解析、ICMP Ping 和可选 TCP 端口探测，不是在本机发起。</small></div>
          </div>
          <form class="od-sys-test-form" data-od-network-test-form>
            <input class="od-input" name="host" value="${attr(testForm.host || "")}" placeholder="example.com / 1.1.1.1 / 内网域名" autocomplete="off" spellcheck="false" aria-label="测试目标主机">
            <input class="od-input" name="port" value="${attr(testForm.port || "")}" inputmode="numeric" placeholder="TCP 端口（可选）" aria-label="测试 TCP 端口">
            <button class="od-btn od-btn-primary od-btn-sm" type="submit" ${store.networkTest?.loading ? "disabled" : ""}>${icon("bolt", 12)} ${store.networkTest?.loading ? "检测中…" : "开始检测"}</button>
          </form>
          ${renderTestResult()}
        </section>
        <section class="od-sys-section">
          <div class="od-sys-section-head"><div><strong>网络接口</strong><small>${interfaces.length} 个接口</small></div></div>
          ${interfaces.length ? `<div class="od-interface-grid">${interfaces.map((iface) => {
            const up = ["up", "active"].includes(String(iface.state || "").toLowerCase());
            return `<article class="od-interface-card ${up ? "is-up" : "is-down"}">
              <div class="od-interface-head">
                <strong>${escapeHtml(iface.name)}</strong>
                ${statusPill(iface.state)}
              </div>
              <div class="od-interface-meta">
                <span>MTU ${escapeHtml(iface.mtu ?? "—")}</span>
                <span>${escapeHtml(iface.mac || "无 MAC 地址")}</span>
              </div>
              <div class="od-interface-flags">${(iface.flags || []).slice(0, 8).map((flag) => `<span>${escapeHtml(flag)}</span>`).join("")}</div>
              <div class="od-address-list">
                ${(iface.addresses || []).length
                  ? iface.addresses.map((address) => `<code class="is-${attr(address.family)}">${escapeHtml(address.family.toUpperCase())} ${escapeHtml(address.cidr)}${address.scope ? ` <small>${escapeHtml(address.scope)}</small>` : ""}</code>`).join("")
                  : `<span class="od-sys-muted">尚未分配地址</span>`}
              </div>
            </article>`;
          }).join("")}</div>` : `<div class="od-sys-empty">未读取到网络接口</div>`}
        </section>
        <section class="od-sys-section od-vlan-section">
          <div class="od-sys-section-head">
            <div><strong>${icon("layers", 13)} VLAN 接口</strong><small>${vlans.length} 个 VLAN · ${escapeHtml(backendLabels[routingBackend] || routingBackend)}</small></div>
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-routing-retry>${icon("refresh", 11)} ${t("刷新 VLAN / 路由", "Refresh VLAN / routes")}</button>
          </div>
          ${routingError
            ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(routingError)}</div>`
            : vlans.length
              ? `<div class="od-vlan-grid">${vlans.map((vlan) => `<article class="od-vlan-card">
                  <div class="od-vlan-card-head"><strong>${escapeHtml(vlan.name || "vlan")}</strong>${statusPill(vlan.state)}</div>
                  <div class="od-vlan-meta"><span>VLAN ID</span><code>${escapeHtml(vlan.id ?? "—")}</code></div>
                  <div class="od-vlan-meta"><span>父接口</span><code>${escapeHtml(vlan.parent || "—")}</code></div>
                </article>`).join("")}</div>`
              : `<div class="od-sys-empty">${icon("layers", 22)}<strong>${t("当前没有 VLAN 接口", "No VLAN interfaces")}</strong><span>${t("ip -d link show type vlan 未返回 VLAN。", "ip -d link show type vlan returned no VLAN interfaces.")}</span></div>`}
        </section>
        ${renderNetworkManagement(interfaces, routingBackend, policyCurrentRoutes, vlans)}
        <div data-od-route-compare-region>${routeCompareRegionHtml()}</div>
        ${renderNetworkConfig()}
        <div class="od-sys-two-column">
          <section class="od-sys-section">
            <div class="od-sys-section-head"><div><strong>DNS 配置</strong><small>/etc/resolv.conf</small></div></div>
            <div class="od-key-value-list">
              <span>DNS 服务器</span><strong>${(dns.servers || []).map((server) => `<code>${escapeHtml(server)}</code>`).join("") || "—"}</strong>
              <span>搜索域</span><strong>${(dns.search || []).map((item) => `<code>${escapeHtml(item)}</code>`).join("") || "—"}</strong>
              <span>解析选项</span><strong>${(dns.options || []).map((item) => `<code>${escapeHtml(item)}</code>`).join("") || "—"}</strong>
            </div>
          </section>
          <section class="od-sys-section">
            <div class="od-sys-section-head"><div><strong>默认路由</strong><small>${routes.length} 条路由</small></div></div>
            <div class="od-gateway-list">
              ${gateways.length
                ? gateways.map((item) => `<div><span>${icon("arrowUpRight", 12)} 默认网关</span><code>${escapeHtml(item.gateway)}</code><small>${escapeHtml(item.interface || "—")}</small></div>`).join("")
                : `<div class="od-sys-muted">未发现默认网关</div>`}
            </div>
            <details class="od-route-details">
              <summary>查看路由表</summary>
              <pre>${escapeHtml(routes.join("\n") || "无路由信息")}</pre>
            </details>
          </section>
        </div>
        <section class="od-sys-section">
          <div class="od-sys-section-head"><div><strong>监听端口</strong><small>${listeners.length} 个 TCP / UDP 监听项</small></div></div>
          ${listeners.length ? `<div class="od-sys-table-wrap"><table class="od-sys-table">
            <thead><tr><th>协议</th><th>监听地址</th><th>端口</th><th>进程</th><th>状态</th></tr></thead>
            <tbody>${listeners.map((item) => `<tr>
              <td><span class="od-proto-tag is-${attr(item.protocol)}">${escapeHtml(String(item.protocol || "").toUpperCase())}</span></td>
              <td><code>${escapeHtml(item.address)}</code></td>
              <td><strong>${escapeHtml(item.port)}</strong></td>
              <td>${escapeHtml(item.process || "—")}</td>
              <td>${escapeHtml(item.state || "—")}</td>
            </tr>`).join("")}</tbody>
          </table></div>` : `<div class="od-sys-empty">未读取到监听端口</div>`}
        </section>
      </div>`;
    };

    const readConfigForm = (form) => ({
      backend: String(form.elements?.backend?.value || store.networkConfig?.data?.backend || ""),
      interface: String(form.elements?.interface?.value || "").trim(),
      mode: form.elements?.mode?.value === "dhcp" ? "dhcp" : "static",
      address: String(form.elements?.address?.value || "").trim(),
      prefix: String(form.elements?.prefix?.value || "").trim(),
      gateway: String(form.elements?.gateway?.value || "").trim(),
      dns: String(form.elements?.dns?.value || "").trim(),
      confirm: Boolean(form.elements?.confirm?.checked)
    });

    host.addEventListener("click", (event) => {
      const action = event.target.closest?.("[data-od-sys-action]")?.dataset.odSysAction;
      if (action === "refresh") {
        void load(true);
        return;
      }
      if (event.target.closest?.("[data-od-routing-retry]")) {
        store.network = { ...(store.network || {}), at: 0 };
        void load(true);
        return;
      }
      if (action === "refresh-network-config") {
        store.networkConfigError = "";
        store.networkConfigResult = "";
        void loadConfig(true);
        void loadProfiles(true);
        return;
      }
      if (action === "copy-network-config") {
        copyText(networkConfigSummary(store.networkConfig?.data), notify);
        return;
      }
      if (action === "copy-network") {
        copyText(networkSummary(store.network?.data), notify);
        return;
      }
      if (event.target.closest?.("[data-od-route-compare-refresh-nodes]")) {
        void loadRouteCompareNodes(true);
        return;
      }
      if (event.target.closest?.("[data-od-route-compare-run]")) {
        void runRouteCompare(false);
        return;
      }
      if (event.target.closest?.("[data-od-route-compare-save]")) {
        void runRouteCompare(true);
        return;
      }
      if (event.target.closest?.("[data-od-route-compare-snapshots-refresh]")) {
        void loadRouteCompareSnapshots(true);
        return;
      }
      if (event.target.closest?.("[data-od-route-compare-snapshots-clear]")) {
        void clearRouteCompareSnapshots();
        return;
      }
      const snapshotDeleteId = event.target.closest?.(
        "[data-od-route-compare-snapshot-delete]"
      )?.dataset?.odRouteCompareSnapshotDelete;
      if (snapshotDeleteId) {
        void deleteRouteCompareSnapshot(String(snapshotDeleteId));
        return;
      }
      if (event.target.closest?.("[data-od-route-compare-copy]")) {
        if (store.routeCompare?.result) {
          copyText(formatRouteCompareSummary(store.routeCompare.result), notify);
        }
        return;
      }
      const compareView = event.target.closest?.("[data-od-route-compare-view]");
      if (compareView) {
        const view = compareView.dataset?.odRouteCompareView === "vlans"
          ? "vlans"
          : "routes";
        store.routeCompare.view = view;
        updateRouteCompareRegion();
        const refocus = [...(host.querySelectorAll?.("[data-od-route-compare-view]") || [])]
          .find((node) => node.dataset?.odRouteCompareView === view);
        refocus?.focus?.();
        return;
      }
      if (event.target.closest?.("[data-od-network-profiles-refresh]")) {
        store.networkProfileError = "";
        store.networkProfileResult = "";
        void loadProfiles(true);
        return;
      }
      if (event.target.closest?.("[data-od-network-profile-save]")) {
        const form = host.querySelector?.("[data-od-network-config-form]");
        const values = form ? readConfigForm(form) : store.networkConfigForm;
        void saveNetworkProfile(values || {});
        return;
      }
      const applyProfileId = event.target.closest?.(
        "[data-od-network-profile-apply]"
      )?.dataset.odNetworkProfileApply;
      if (applyProfileId) {
        const profile = (store.networkProfiles?.data?.profiles || [])
          .find((item) => String(item.id) === String(applyProfileId));
        if (profile) void applyNetworkProfile(profile);
        return;
      }
      const deleteProfileId = event.target.closest?.(
        "[data-od-network-profile-delete]"
      )?.dataset.odNetworkProfileDelete;
      if (deleteProfileId) {
        const profile = (store.networkProfiles?.data?.profiles || [])
          .find((item) => String(item.id) === String(deleteProfileId));
        if (profile) void deleteNetworkProfile(profile);
        return;
      }
      const rollbackId = event.target.closest?.("[data-od-network-config-rollback]")?.dataset.odNetworkConfigRollback;
      if (rollbackId) {
        void runConfigAction(
          "rollback",
          "/node/system/networkConfig/rollback",
          { backupId: rollbackId },
          `确定回滚到网络配置备份 ${rollbackId}？\n\n回滚可能短暂中断当前 SSH 连接。`,
          `已回滚网络配置 ${rollbackId}`
        );
      }
    });
    host.addEventListener("input", (event) => {
      const testForm = event.target.closest?.("[data-od-network-test-form]");
      if (testForm) {
        store.networkTestForm = {
          host: String(testForm.elements?.host?.value || ""),
          port: String(testForm.elements?.port?.value || "")
        };
        return;
      }
      const routeForm = event.target.closest?.("[data-od-route-form]");
      if (routeForm) {
        store.routeForm = readRouteForm(routeForm);
        store.routeError = "";
        return;
      }
      const vlanForm = event.target.closest?.("[data-od-vlan-form]");
      if (vlanForm) {
        store.vlanForm = readVlanForm(
          vlanForm,
          String(event.target.closest?.("[data-od-vlan-submit]")?.dataset?.odVlanSubmit || store.vlanForm?.action || "create")
        );
        store.vlanError = "";
        updateVlanDiffPreview();
        return;
      }
      const configForm = event.target.closest?.("[data-od-network-config-form]");
      if (configForm) {
        store.networkConfigForm = readConfigForm(configForm);
      }
      if (event.target.matches?.("[data-od-network-profile-name]")) {
        store.networkProfileName = String(event.target.value || "").slice(0, 48);
        store.networkProfileError = "";
        const saveButton = host.querySelector?.("[data-od-network-profile-save]");
        if (saveButton) saveButton.disabled = !String(store.networkProfileName).trim();
        return;
      }
      if (event.target.matches?.("[data-od-network-profile-description]")) {
        store.networkProfileDescription = String(event.target.value || "").slice(0, 160);
        return;
      }
      const policyForm = event.target.closest?.("[data-od-route-policy-form]");
      if (policyForm) {
        store.routePolicyText = String(policyForm.elements?.routes?.value || "");
        store.routePolicyPersist = Boolean(policyForm.elements?.persist?.checked);
        store.routePolicyError = "";
        updateRoutePolicyDiffPreview();
      }
    });
    host.addEventListener("change", (event) => {
      if (event.target.matches?.("[data-od-route-compare-node]")) {
        const compare = store.routeCompare;
        const nodeId = String(event.target.dataset?.odRouteCompareNode || "");
        const remaining = compare.selectedIds.filter((id) => id !== nodeId);
        if (event.target.checked) remaining.push(nodeId);
        compare.selectedIds = normalizeRouteCompareSelection(
          remaining,
          compare.nodes.map((node) => node.id)
        );
        compare.error = "";
        compare.result = null;
        compare.snapshotMessage = "";
        updateRouteCompareRegion();
        const refocus = [...(host.querySelectorAll?.("[data-od-route-compare-node]") || [])]
          .find((node) => node.dataset?.odRouteCompareNode === nodeId);
        refocus?.focus?.();
        return;
      }
      if (event.target.matches?.("[data-od-route-compare-only-diff]")) {
        store.routeCompare.onlyDifferences = Boolean(event.target.checked);
        updateRouteCompareRegion();
        const refocus = host.querySelector?.("[data-od-route-compare-only-diff]");
        refocus?.focus?.();
        return;
      }
      const routeForm = event.target.closest?.("[data-od-route-form]");
      if (routeForm) {
        store.routeForm = readRouteForm(routeForm);
        store.routeError = "";
        return;
      }
      const vlanForm = event.target.closest?.("[data-od-vlan-form]");
      if (vlanForm) {
        store.vlanForm = readVlanForm(
          vlanForm,
          event.submitter?.dataset?.odVlanSubmit || store.vlanForm?.action || "create"
        );
        store.vlanError = "";
        updateVlanDiffPreview();
        return;
      }
      const configForm = event.target.closest?.("[data-od-network-config-form]");
      if (configForm) {
        store.networkConfigForm = readConfigForm(configForm);
        if (event.target.matches?.("[data-od-network-config-mode]")) {
          const staticFields = configForm.querySelector("[data-od-network-static-fields]");
          if (staticFields) staticFields.hidden = store.networkConfigForm.mode !== "static";
        }
      }
      const policyForm = event.target.closest?.("[data-od-route-policy-form]");
      if (policyForm) {
        store.routePolicyMode = ["replace", "append", "delete"].includes(
          policyForm.elements?.mode?.value
        )
          ? policyForm.elements.mode.value
          : "replace";
        store.routePolicyPersist = Boolean(policyForm.elements?.persist?.checked);
        store.routePolicyError = "";
        updateRoutePolicyDiffPreview();
      }
    });
    host.addEventListener("submit", async (event) => {
      const policyForm = event.target.closest?.("[data-od-route-policy-form]");
      if (policyForm) {
        event.preventDefault();
        if (store.routePolicyBusy || store.routeBusy || store.vlanBusy || store.networkConfigBusy) return;
        store.routePolicyText = String(policyForm.elements?.routes?.value || "");
        store.routePolicyMode = ["replace", "append", "delete"].includes(
          policyForm.elements?.mode?.value
        )
          ? policyForm.elements.mode.value
          : "replace";
        store.routePolicyPersist = Boolean(policyForm.elements?.persist?.checked);
        await runRoutePolicy();
        return;
      }
      const routeForm = event.target.closest?.("[data-od-route-form]");
      if (routeForm) {
        event.preventDefault();
        if (store.routeBusy || store.vlanBusy || store.networkConfigBusy) return;
        const values = readRouteForm(routeForm);
        store.routeForm = values;
        await runRouteAction(values);
        return;
      }
      const vlanForm = event.target.closest?.("[data-od-vlan-form]");
      if (vlanForm) {
        event.preventDefault();
        if (store.vlanBusy || store.routeBusy || store.networkConfigBusy) return;
        const action = String(
          event.submitter?.dataset?.odVlanSubmit ||
          store.vlanForm?.action ||
          "create"
        ) === "delete" ? "delete" : "create";
        const values = readVlanForm(vlanForm, action);
        store.vlanForm = values;
        await runVlanAction(values);
        return;
      }
      const testForm = event.target.closest?.("[data-od-network-test-form]");
      if (testForm) {
        event.preventDefault();
        if (store.networkTest?.loading) return;
        const hostValue = String(testForm.elements?.host?.value || "").trim();
        const portValue = String(testForm.elements?.port?.value || "").trim();
        store.networkTestForm = { host: hostValue, port: portValue };
        if (!hostValue) {
          notify?.("请输入要检测的主机名或 IP", "warning");
          testForm.elements?.host?.focus();
          return;
        }
        const port = portValue ? Number(portValue) : null;
        if (portValue && (!Number.isInteger(port) || port < 1 || port > 65535)) {
          notify?.("TCP 端口必须是 1-65535 的整数", "warning");
          testForm.elements?.port?.focus();
          return;
        }
        const startedAt = Date.now();
        store.networkTest = { loading: true, host: hostValue, port, error: "", data: null };
        render();
        try {
          const result = await api.multiPost("/node/system/networkTest", {
            id: machineId,
            host: hostValue,
            port: port === null ? undefined : port
          });
          if (!alive()) return;
          store.networkTest = {
            loading: false,
            host: result?.host || hostValue,
            port,
            error: "",
            data: result,
            durationMs: Number(result?.durationMs || Date.now() - startedAt)
          };
        } catch (error) {
          if (!alive()) return;
          store.networkTest = {
            loading: false,
            host: hostValue,
            port,
            error: error?.message || String(error),
            data: null
          };
        }
        render();
        return;
      }
      const configForm = event.target.closest?.("[data-od-network-config-form]");
      if (!configForm) return;
      event.preventDefault();
      if (store.networkConfigBusy) return;
      const form = readConfigForm(configForm);
      store.networkConfigForm = form;
      store.networkConfigError = "";
      store.networkConfigResult = "";
      if (!form.interface) {
        store.networkConfigError = "请选择或填写网络接口";
        render();
        return;
      }
      if (form.mode === "static") {
        if (!form.address) {
          store.networkConfigError = "静态模式需要填写 IPv4 地址";
          render();
          return;
        }
        const prefix = Number(form.prefix);
        if (!Number.isInteger(prefix) || prefix < 1 || prefix > 32) {
          store.networkConfigError = "前缀长度必须是 1–32 的整数";
          render();
          return;
        }
      }
      if (!form.confirm) {
        store.networkConfigError = "请先勾选确认修改远程网络配置";
        render();
        return;
      }
      const payload = {
        backend: form.backend || store.networkConfig?.data?.backend || "",
        interface: form.interface,
        mode: form.mode
      };
      if (form.mode === "static") {
        payload.address = form.address;
        payload.prefix = Number(form.prefix);
        payload.gateway = form.gateway;
      }
      const dns = parseDnsList(form.dns);
      if (dns.length) payload.dns = dns;
      await runConfigAction(
        "apply",
        "/node/system/networkConfig/apply",
        payload,
        `确定将接口 ${form.interface} 切换为${form.mode === "dhcp" ? " DHCP" : `静态地址 ${form.address}/${form.prefix}`}？\n\n修改网络配置可能导致当前 SSH 连接短暂中断。`,
        `已应用网络配置：${form.interface}（${form.mode === "dhcp" ? "DHCP" : "静态"}）`
      );
    });

    render();
    void load(false);
    void loadConfig(false);
    void loadProfiles(false);
    void loadRouteCompareNodes(false);
    void loadRouteCompareSnapshots(false);
    return () => {
      disposed = true;
      requestSeq += 1;
      configSeq += 1;
      compareSeq += 1;
      snapshotsSeq += 1;
      store.routeCompare.loading = false;
      store.routeCompare.nodesLoading = false;
      store.routeCompare.snapshotsLoading = false;
      store.routeCompare.snapshotBusy = "";
      store.networkConfigBusy = "";
      store.routeBusy = "";
      store.vlanBusy = "";
      store.routePolicyBusy = "";
      store.networkProfileBusy = "";
    };
  }

  function mountTime(win, host, context) {
    const store = win.data.systemCenter || (win.data.systemCenter = {});
    const api = context.api;
    const machineId = String(context.machineId);
    let disposed = false;
    let requestSeq = 0;
    const alive = () => !disposed && host.isConnected && (!context.isCurrent || context.isCurrent());

    const load = async (force = false) => {
      const cached = store.time;
      if (!force && cached && !cached.error && Date.now() - cached.at < 30000) {
        render();
        return;
      }
      const seq = ++requestSeq;
      store.time = { ...(cached || {}), loading: !cached?.data, refreshing: Boolean(cached?.data) };
      render();
      try {
        const result = await api.multiPost("/node/system/time", { id: machineId });
        if (!alive() || seq !== requestSeq) return;
        store.time = {
          data: result,
          loading: false,
          refreshing: false,
          error: "",
          at: Date.now()
        };
      } catch (error) {
        if (!alive() || seq !== requestSeq) return;
        store.time = {
          ...(store.time || {}),
          loading: false,
          refreshing: false,
          error: error?.message || String(error)
        };
      }
      render();
    };

    const runAction = async (kind, payload) => {
      if (store.timeAction) return;
      store.timeAction = kind;
      render();
      try {
        const result = await api.multiPost(
          kind === "sync" ? "/node/system/timeSync" : "/node/system/timezone",
          { id: machineId, confirm: true, ...payload }
        );
        if (!alive()) return;
        if (result?.ok === false) {
          throw new Error(result.error || result.stderr || "操作失败");
        }
        notify?.(
          kind === "sync" ? "已开启远程网络自动校时" : `远程时区已切换为 ${payload.timezone}`,
          "success"
        );
        store.timeAction = "";
        store.time = { ...(store.time || {}), at: 0 };
        await load(true);
      } catch (error) {
        if (!alive()) return;
        store.timeAction = "";
        store.timeError = error?.message || String(error);
        render();
      }
    };

    const render = () => {
      const entry = store.time || {};
      const data = entry.data || {};
      const activeAction = store.timeAction || "";
      if (entry.loading && !entry.data) {
        host.innerHTML = `<div class="od-sys-panel">${loadingMarkup("正在读取远程时间、时区与 NTP 状态…")}</div>`;
        return;
      }
      if (entry.error && !entry.data) {
        host.innerHTML = `<div class="od-sys-panel">${errorMarkup(entry.error, "refresh-time")}</div>`;
        return;
      }
      const timezone = String(data.timezone || "");
      const timezoneOptions = [...new Set([timezone, ...TIMEZONES].filter(Boolean))];
      const draftTimezone = store.timezoneDraft || timezone || "UTC";
      const diffMs = Number.isFinite(Number(data.epoch))
        ? Number(data.epoch) * 1000 - Date.now()
        : null;
      const signedDiff = diffMs === null
        ? "—"
        : `${diffMs >= 0 ? "+" : ""}${Math.round(diffMs / 1000)} 秒`;
      const ntpState = data.ntpSynchronized === true
        ? { label: "已同步", kind: "is-success" }
        : data.ntpSynchronized === false
          ? { label: "未同步", kind: "is-warning" }
          : { label: "状态未知", kind: "is-muted" };
      const enabled = data.ntpEnabled === true
        ? "已开启"
        : data.ntpEnabled === false
          ? "未开启"
          : "未知";

      host.innerHTML = `<div class="od-sys-panel od-time-panel">
        <header class="od-sys-header">
          <div>
            <span class="od-pane-eyebrow">TIME & TIMEZONE</span>
            <h3>时间与时区</h3>
            <p>检查远程节点系统时钟、IANA 时区与 NTP 同步状态；校时和时区修改需要显式确认并使用已保存的 sudo 凭据（root 除外）。</p>
          </div>
          <div class="od-sys-header-actions">
            <button class="od-btn od-btn-secondary od-btn-sm ${entry.refreshing ? "is-busy" : ""}" type="button" data-od-sys-action="refresh-time" ${entry.refreshing ? "disabled" : ""}>${icon("refresh", 12)} ${entry.refreshing ? "刷新中…" : "刷新"}</button>
          </div>
        </header>
        ${entry.error ? `<div class="od-sys-inline-warning">${icon("warning", 13)} ${escapeHtml(entry.error)}（显示上次结果）</div>` : ""}
        ${store.timeError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.timeError)}</div>` : ""}
        <div class="od-sys-summary-grid">
          <article><span>${icon("clock", 14)} 远程本地时间</span><strong class="is-wide-value">${escapeHtml(data.localTime || "—")}</strong><small>UTC ${escapeHtml(data.utcTime || "—")}</small></article>
          <article><span>${icon("globe", 14)} 当前时区</span><strong class="is-wide-value">${escapeHtml(timezone || "未识别")}</strong><small>IANA 时区</small></article>
          <article><span>${icon("activity", 14)} NTP 同步</span><strong class="is-wide-value"><span class="od-sys-pill ${ntpState.kind}">${ntpState.label}</span></strong><small>自动校时${enabled}</small></article>
          <article><span>${icon("sliders", 14)} 与本机时间差</span><strong class="is-wide-value">${escapeHtml(signedDiff)}</strong><small>含 SSH 往返延迟，仅供参考</small></article>
        </div>
        <div class="od-sys-two-column">
          <section class="od-sys-section">
            <div class="od-sys-section-head"><div><strong>NTP 自动校时</strong><small>启用远程系统的网络时间协议同步。</small></div></div>
            <div class="od-key-value-list">
              <span>自动校时</span><strong>${escapeHtml(enabled)}</strong>
              <span>同步状态</span><strong>${escapeHtml(ntpState.label)}</strong>
              <span>运行中的服务</span><strong>${(data.ntpDaemons || []).map((item) => `<code>${escapeHtml(item)}</code>`).join("") || "—"}</strong>
            </div>
            <button class="od-btn od-btn-primary od-btn-sm ${activeAction === "sync" ? "is-busy" : ""}" type="button" data-od-sys-action="sync-time" ${activeAction ? "disabled" : ""}>${icon("refresh", 12)} ${activeAction === "sync" ? "正在开启校时…" : "开启网络自动校时"}</button>
          </section>
          <section class="od-sys-section">
            <div class="od-sys-section-head"><div><strong>修改时区</strong><small>对业务有影响，应用前会再次确认。</small></div></div>
            <div class="od-timezone-form">
              <select class="od-select" data-od-timezone-select aria-label="目标时区">
                ${timezoneOptions.map((item) => `<option value="${attr(item)}" ${item === draftTimezone ? "selected" : ""}>${escapeHtml(item)}${item === timezone ? "（当前）" : ""}</option>`).join("")}
              </select>
              <button class="od-btn od-btn-secondary od-btn-sm ${activeAction === "timezone" ? "is-busy" : ""}" type="button" data-od-sys-action="apply-timezone" ${activeAction ? "disabled" : ""}>${icon("check", 12)} ${activeAction === "timezone" ? "正在应用…" : "应用时区"}</button>
            </div>
            <p class="od-sys-note">${icon("info", 12)} 若当前用户不是 root 且尚未保存 sudo 凭据，请先到“此电脑 → sudo 凭据”保存。</p>
          </section>
        </div>
      </div>`;
    };

    host.addEventListener("click", (event) => {
      const action = event.target.closest?.("[data-od-sys-action]")?.dataset.odSysAction;
      if (action === "refresh-time") {
        store.timeError = "";
        void load(true);
        return;
      }
      if (action === "sync-time") {
        if (!(context.confirm?.("确定开启当前节点的网络自动校时？\n\n该操作可能会调整远程系统时钟。") ?? true)) return;
        store.timeError = "";
        void runAction("sync", {});
        return;
      }
      if (action === "apply-timezone") {
        const timezone = host.querySelector("[data-od-timezone-select]")?.value || "";
        if (!timezone) return;
        if (!(context.confirm?.(`确定将当前节点时区切换为 ${timezone}？\n\n该操作不会修改业务数据，但会影响日志与定时任务时间。`) ?? true)) return;
        store.timeError = "";
        void runAction("timezone", { timezone });
      }
    });
    host.addEventListener("change", (event) => {
      if (event.target.matches?.("[data-od-timezone-select]")) {
        store.timezoneDraft = event.target.value;
      }
    });

    render();
    void load(false);
    return () => {
      disposed = true;
      requestSeq += 1;
    };
  }

  function mountLogs(win, host, context) {
    const store = win.data.systemCenter || (win.data.systemCenter = {});
    store.logFiltersByScope = store.logFiltersByScope || {};
    for (const scopeName of ["system", "login", "access"]) {
      store.logFiltersByScope[scopeName] = {
        range: "all",
        level: "all",
        keyword: "",
        ...(store.logFiltersByScope[scopeName] || {})
      };
    }
    if (!["system", "login", "access"].includes(store.logScope)) store.logScope = "system";
    store.logMask = Boolean(store.logMask);
    store.logs = store.logs || {};
    const api = context.api;
    const machineId = String(context.machineId);
    const machineName = String(context.machine?.name || machineId);
    let disposed = false;
    let requestSeq = 0;
    const alive = () => !disposed && host.isConnected && (!context.isCurrent || context.isCurrent());
    const ipLocationCache = new Map();
    const ipLocationPending = new Map();
    const extractIPs = (line) => {
      const text = String(line || "");
      const matches = text.match(/\b(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.(?:25[0-5]|2[0-4]\d|1?\d?\d)){3}\b/g) || [];
      return [...new Set(matches)];
    };
    const isPrivateIP = (ip) => {
      const [a, b] = String(ip || "").split(".").map(Number);
      return a === 10 || a === 127 || a === 0 ||
        (a === 172 && b >= 16 && b <= 31) ||
        (a === 192 && b === 168) ||
        (a === 169 && b === 254);
    };
    const locationLabel = (ip) => {
      if (!ip) return "";
      if (isPrivateIP(ip)) return t("本地 / 内网", "Local / private network");
      const cached = ipLocationCache.get(ip);
      if (cached !== undefined) {
        return cached || t("归属地未知", "Location unknown");
      }
      if (ipLocationPending.has(ip)) return t("归属地查询中…", "Looking up location…");
      return t("归属地未知", "Location unknown");
    };
    const requestLocations = (lines) => {
      if (typeof window.orbit?.lookupIpLocation !== "function") return;
      const ips = new Set();
      for (const line of lines || []) {
        for (const ip of extractIPs(line)) {
          if (!isPrivateIP(ip)) ips.add(ip);
        }
      }
      for (const ip of ips) {
        if (ipLocationCache.has(ip) || ipLocationPending.has(ip)) continue;
        const task = Promise.resolve(window.orbit.lookupIpLocation(ip))
          .then((result) => {
            const label = String(result?.label || "").trim();
            ipLocationCache.set(ip, label);
          })
          .catch(() => {})
          .finally(() => {
            ipLocationPending.delete(ip);
            if (alive()) render();
          });
        ipLocationPending.set(ip, task);
      }
    };
    const analyzeLogLine = (line, scope) => {
      const text = String(line || "");
      const ips = extractIPs(text);
      const primaryIp = ips[0] || "";
      const quoted = [...text.matchAll(/"([^"]{3,400})"/g)].map((match) => match[1]);
      let userAgent = quoted.find((value) =>
        /Mozilla|AppleWebKit|Chrome|Safari|Firefox|Edg\/|curl|Wget|Go-http|python|git\/|Postman/i.test(value)
      ) || "";
      if (!userAgent) {
        userAgent = text.match(/user[-_ ]?agent["'\s:=]+([^",;\s]+)/i)?.[1] || "";
      }
      if (scope === "access") {
        const statusCode = text.match(/"\s+(\d{3})(?:\s|$)/)?.[1] ||
          text.match(/\b(?:status|code)["'=:\s]+(\d{3})\b/i)?.[1] || "";
        const request = text.match(/"([A-Z]{3,8}\s+[^"]+?\s+HTTP\/[\d.]+)"/)?.[1] || "";
        const accessUa = quoted.find((value) =>
          /Mozilla|AppleWebKit|Chrome|Safari|Firefox|Edg\/|curl|Wget|Go-http|python|git\/|Postman/i.test(value)
        ) || quoted[quoted.length - 1] || userAgent;
        const status = /^5/.test(statusCode)
          ? t("服务端错误", "Server error")
          : /^4/.test(statusCode)
            ? t("客户端错误", "Client error")
            : /^3/.test(statusCode)
              ? t("重定向", "Redirect")
              : /^2/.test(statusCode)
                ? t("成功", "Success")
                : "";
        return {
          ip: primaryIp,
          location: primaryIp ? locationLabel(primaryIp) : "",
          request,
          statusCode,
          status,
          userAgent: accessUa
        };
      }
      if (scope === "login") {
        const lastLike = /^(?:[A-Za-z0-9_.@-]+)\s+(?:pts\/|tty\S*|:\S*)/.test(text) ||
          /still logged in|gone - no logout/i.test(text);
        let user = "";
        let tty = "";
        let status = "";
        let method = "";
        let source = primaryIp;
        if (lastLike) {
          const tokens = text.split(/\s+/);
          user = tokens[0] || "";
          tty = tokens[1] || "";
          if (!source && tokens[2] && !/^(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun)$/i.test(tokens[2])) {
            source = tokens[2];
          }
          status = /still logged in/i.test(text)
            ? t("在线", "Online")
            : /gone - no logout/i.test(text)
              ? t("异常中断", "Interrupted")
              : /\(\d{2}:\d{2}\)/.test(text)
                ? t("已结束", "Ended")
                : t("会话记录", "Session");
        } else {
          user = text.match(/for (?:invalid user )?([A-Za-z0-9_.@-]+)(?: from|$)/i)?.[1] ||
            text.match(/^(?:sudo|su)(?:\[\d+\])?:\s+(\S+)/i)?.[1] || "";
          if (/Accepted/i.test(text)) {
            status = t("成功", "Success");
            method = text.match(/Accepted (\S+)/i)?.[1] || "";
          } else if (/Failed|invalid user|authentication failure/i.test(text)) {
            status = t("失败", "Failed");
            method = text.match(/Failed (\S+)/i)?.[1] || "";
          } else if (/sudo:/i.test(text)) {
            status = "sudo";
            method = "sudo";
          } else if (/session (opened|closed)/i.test(text)) {
            status = /opened/i.test(text) ? t("会话建立", "Session opened") : t("会话关闭", "Session closed");
            method = "session";
          }
        }
        return {
          ip: primaryIp,
          source,
          location: primaryIp ? locationLabel(primaryIp) : "",
          user,
          tty,
          status,
          method,
          userAgent
        };
      }
      return {
        ip: primaryIp,
        location: primaryIp ? locationLabel(primaryIp) : "",
        userAgent
      };
    };
    const logTagsMarkup = (line, scope) => {
      const info = analyzeLogLine(line, scope);
      const tags = [];
      if (info.user) tags.push([t("用户", "User"), info.user]);
      if (info.tty) tags.push([t("终端", "TTY"), info.tty]);
      if (info.source || info.ip) {
        tags.push([t("来源地址", "Source address"), store.logMask ? "[IP]" : (info.source || info.ip)]);
      }
      if (info.location) {
        tags.push([t("归属地", "Location"), store.logMask ? t("已脱敏", "Redacted") : info.location]);
      }
      if (info.status) tags.push([t("状态", "Status"), info.status]);
      if (info.statusCode) tags.push(["HTTP", info.statusCode]);
      if (info.method) tags.push([t("认证方式", "Auth method"), info.method]);
      if (info.request) tags.push([t("请求", "Request"), info.request]);
      if (info.userAgent) tags.push(["User-Agent", info.userAgent]);
      if (!tags.length) return "";
      return `<div class="od-log-tags">${tags.map(([label, value]) =>
        `<span class="od-log-tag"><em>${escapeHtml(label)}</em>${escapeHtml(value)}</span>`
      ).join("")}</div>`;
    };
    const renderLogRows = (lines, scope) => lines.slice(-320).map((entry) => `<div class="od-log-row is-${entry.level}">
        <span class="od-log-level" title="${entry.level === "error" ? "错误" : entry.level === "warning" ? "警告" : "信息"}">${entry.level === "error" ? "E" : entry.level === "warning" ? "W" : "I"}</span>
        <div class="od-log-main">
          ${logTagsMarkup(entry.line, scope)}
          <code>${escapeHtml(displayLogLine(entry.line))}</code>
        </div>
      </div>`).join("");

    const loadScope = async (scope, force = false) => {
      const cached = store.logs[scope];
      if (!force && cached && !cached.error && Date.now() - Number(cached.at || 0) < 30000) {
        render();
        return;
      }
      const seq = ++requestSeq;
      store.logs[scope] = { ...(cached || {}), loading: !cached?.data, refreshing: Boolean(cached?.data) };
      render();
      try {
        const result = await api.multiPost("/node/system/logs", {
          id: machineId,
          scope
        });
        if (!alive() || seq !== requestSeq) return;
        store.logs[scope] = {
          data: {
            lines: Array.isArray(result?.lines) ? result.lines : [],
            sections: Array.isArray(result?.sections) ? result.sections : []
          },
          loading: false,
          refreshing: false,
          error: "",
          at: Date.now()
        };
      } catch (error) {
        if (!alive() || seq !== requestSeq) return;
        store.logs[scope] = {
          ...(store.logs[scope] || {}),
          loading: false,
          refreshing: false,
          error: error?.message || String(error)
        };
      }
      render();
    };

    const currentLines = () => filterLogEntries(
      store.logs[store.logScope]?.data?.lines || [],
      store.logFiltersByScope[store.logScope]
    );
    const displayLogLine = (line) => store.logMask
      ? maskSensitiveLogLine(line)
      : String(line || "");

    const updateLogRows = () => {
      const lines = currentLines();
      requestLocations(lines.map((item) => item.line));
      const rowsHost = host.querySelector("[data-od-log-rows]");
      const count = host.querySelector("[data-od-log-count]");
      if (count) count.textContent = `${lines.length} 条`;
      if (!rowsHost) return;
      if (!lines.length) {
        const entry = store.logs[store.logScope] || {};
        rowsHost.innerHTML = entry.loading
          ? loadingMarkup("正在读取日志…")
          : `<div class="od-sys-empty">${icon("file", 24)}<strong>没有符合条件的日志</strong><span>调整时间范围、级别或关键词后重试。</span></div>`;
        return;
      }
      rowsHost.innerHTML = renderLogRows(lines, store.logScope);
    };

    const render = () => {
      const scope = store.logScope;
      const entry = store.logs[scope] || {};
      const filters = store.logFiltersByScope[scope];
      const filtered = currentLines();
      requestLocations(entry.data?.lines || []);
      const rawCount = entry.data?.lines?.length || 0;
      host.innerHTML = `<div class="od-sys-panel od-logs-panel">
        <header class="od-sys-header">
          <div>
            <span class="od-pane-eyebrow">SYSTEM & LOGIN LOGS</span>
            <h3>系统与登录日志</h3>
            <p>读取最近系统日志、登录会话与 SSH/sudo 认证日志；在本地进行时间、级别和关键词过滤，不上传日志内容。</p>
          </div>
          <div class="od-sys-header-actions">
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-log-action="copy">${icon("copy", 12)} 复制</button>
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-log-action="download">${icon("download", 12)} 导出</button>
            <button class="od-btn od-btn-secondary od-btn-sm ${store.logMask ? "is-active" : ""}" type="button" data-od-log-action="mask" aria-pressed="${store.logMask}" title="在显示与导出时遮蔽 IP、密码、令牌等敏感值">${icon(store.logMask ? "eyeOff" : "eye", 12)} ${store.logMask ? "已脱敏" : "脱敏"}</button>
            <button class="od-btn od-btn-secondary od-btn-sm ${entry.refreshing ? "is-busy" : ""}" type="button" data-od-log-action="refresh" ${entry.refreshing ? "disabled" : ""}>${icon("refresh", 12)} ${entry.refreshing ? "读取中…" : "刷新"}</button>
          </div>
        </header>
        <div class="od-log-toolbar">
          <div class="od-segment od-log-scope" role="group" aria-label="日志范围">
            <button type="button" class="${scope === "system" ? "is-active" : ""}" data-od-log-scope="system">系统日志</button>
            <button type="button" class="${scope === "login" ? "is-active" : ""}" data-od-log-scope="login">登录与认证</button>
            <button type="button" class="${scope === "access" ? "is-active" : ""}" data-od-log-scope="access">访问日志</button>
          </div>
          <label class="od-log-filter-select"><span>时间</span>
            <select class="od-select" data-od-log-filter="range">
              <option value="all" ${filters.range === "all" ? "selected" : ""}>全部</option>
              <option value="15m" ${filters.range === "15m" ? "selected" : ""}>最近 15 分钟</option>
              <option value="1h" ${filters.range === "1h" ? "selected" : ""}>最近 1 小时</option>
              <option value="24h" ${filters.range === "24h" ? "selected" : ""}>最近 24 小时</option>
              <option value="7d" ${filters.range === "7d" ? "selected" : ""}>最近 7 天</option>
            </select>
          </label>
          <label class="od-log-filter-select"><span>级别</span>
            <select class="od-select" data-od-log-filter="level">
              <option value="all" ${filters.level === "all" ? "selected" : ""}>全部</option>
              <option value="error" ${filters.level === "error" ? "selected" : ""}>错误</option>
              <option value="warning" ${filters.level === "warning" ? "selected" : ""}>警告</option>
              <option value="info" ${filters.level === "info" ? "selected" : ""}>信息</option>
            </select>
          </label>
          <label class="od-log-search">${icon("search", 13)}
            <input type="search" data-od-log-keyword value="${attr(filters.keyword)}" placeholder="筛选关键词，例如 ssh、error、nginx" autocomplete="off">
          </label>
          <span class="od-log-count" data-od-log-count>${filtered.length} 条</span>
        </div>
        ${entry.error ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(entry.error)} <button class="od-inline-link" type="button" data-od-log-action="refresh">重试</button></div>` : ""}
        <div class="od-log-meta">
          <span>${scope === "system"
            ? "journalctl / /var/log/syslog / messages"
            : scope === "access"
              ? "nginx / apache / httpd / caddy access log"
              : "last 登录会话 + journalctl / auth.log / secure"}</span>
          <span>原始 ${rawCount} 行 · 最多显示最近 320 行 · ${entry.at ? `读取于 ${escapeHtml(formatDate(entry.at))}` : "尚未读取"}</span>
        </div>
        <div class="od-log-rows" data-od-log-rows>
          ${entry.loading && !entry.data
            ? loadingMarkup("正在读取远程日志…")
            : filtered.length
              ? renderLogRows(filtered, scope)
              : `<div class="od-sys-empty">${icon("file", 24)}<strong>${entry.loading ? "正在读取日志…" : "没有符合条件的日志"}</strong><span>调整时间范围、级别或关键词后重试。</span></div>`}
        </div>
      </div>`;
    };

    host.addEventListener("click", (event) => {
      const scopeButton = event.target.closest?.("[data-od-log-scope]");
      if (scopeButton) {
        const scope = scopeButton.dataset.odLogScope;
        if (!["system", "login", "access"].includes(scope)) return;
        store.logScope = scope;
        render();
        void loadScope(scope, false);
        return;
      }
      const action = event.target.closest?.("[data-od-log-action]")?.dataset.odLogAction;
      if (action === "refresh") {
        void loadScope(store.logScope, true);
        return;
      }
      if (action === "mask") {
        store.logMask = !store.logMask;
        render();
        return;
      }
      if (action === "copy" || action === "download") {
        const lines = currentLines().map((item) => displayLogLine(item.line));
        const filter = store.logFiltersByScope[store.logScope];
        const header = [
          `# OrbitDesk 远程日志`,
          `# 节点: ${machineName}`,
          `# 范围: ${store.logScope === "login" ? "登录与认证" : store.logScope === "access" ? "访问日志" : "系统日志"}`,
          `# 时间筛选: ${filter.range} · 级别: ${filter.level}${filter.keyword ? ` · 关键词: ${filter.keyword}` : ""}`,
          `# 脱敏: ${store.logMask ? "已启用" : "未启用"}`,
          `# 导出时间: ${new Date().toISOString()}`,
          ""
        ].join("\n");
        const content = `${header}${lines.join("\n")}`;
        if (action === "copy") copyText(content, notify);
        else downloadText(
          `${safeFilePart(machineName)}-${store.logScope}-logs-${Date.now()}.log`,
          content,
          notify
        );
      }
    });
    host.addEventListener("input", (event) => {
      if (!event.target.matches?.("[data-od-log-keyword]")) return;
      store.logFiltersByScope[store.logScope].keyword = event.target.value || "";
      updateLogRows();
    });
    host.addEventListener("change", (event) => {
      const filter = event.target.dataset?.odLogFilter;
      if (!filter || !["range", "level"].includes(filter)) return;
      store.logFiltersByScope[store.logScope][filter] = event.target.value;
      updateLogRows();
    });

    render();
    void loadScope(store.logScope, false);
    return () => {
      disposed = true;
      requestSeq += 1;
    };
  }

  function mountServices(win, host, context) {
    const dockerOnly = context.dockerOnly === true;
    const store = win.data.systemCenter || (win.data.systemCenter = {});
    store.serviceFilter = store.serviceFilter || "";
    store.serviceActionBusy = store.serviceActionBusy || "";
    store.serviceActionError = store.serviceActionError || "";
    store.containerLogs = store.containerLogs || null;
    store.containerLogsOpen = false;
    store.containerLogsReturnId = store.containerLogsReturnId || "";
    store.compose = store.compose || null;
    store.composeActionBusy = store.composeActionBusy || "";
    store.composeActionError = store.composeActionError || "";
    store.composeActionResult = store.composeActionResult || "";
    store.composeSelection = store.composeSelection instanceof Set
      ? store.composeSelection
      : new Set();
    store.composeBatchBusy = store.composeBatchBusy || "";
    store.composeBatchError = store.composeBatchError || "";
    store.composeBatchResult = store.composeBatchResult || "";
    store.composeScheduleDrawer = null;
    store.composeScheduleReturnButton = store.composeScheduleReturnButton || false;
    store.composeSnapshotDrawer = null;
    store.composeSnapshotReturnProject = store.composeSnapshotReturnProject || "";
    const previousWindowBeforeClose = typeof win.beforeClose === "function"
      ? win.beforeClose
      : null;
    const composeSnapshotBeforeClose = () => {
      if (store.composeSnapshotDrawer?.restoring) {
        notify?.(
          t(
            "正在恢复 Compose 配置快照，完成前无法关闭系统设置窗口",
            "A Compose configuration restore is running; the settings window cannot close until it finishes"
          ),
          "warning"
        );
        return false;
      }
      return previousWindowBeforeClose ? previousWindowBeforeClose() : true;
    };
    win.beforeClose = composeSnapshotBeforeClose;
    store.containerSelection = store.containerSelection instanceof Set
      ? store.containerSelection
      : new Set();
    store.containerBatchBusy = store.containerBatchBusy || "";
    store.containerBatchError = store.containerBatchError || "";
    store.containerBatchResult = store.containerBatchResult || "";
    store.containerBatchLogs = store.containerBatchLogs || null;
    store.containerBatchLogsOpen = false;
    store.containerDetail = store.containerDetail || null;
    store.containerDetailOpen = false;
    store.containerDetailReturnId = store.containerDetailReturnId || "";
    const api = context.api;
    const machineId = String(context.machineId);
    let disposed = false;
    let requestSeq = 0;
    let logsSeq = 0;
    let batchLogsSeq = 0;
    let detailSeq = 0;
    let composeSnapshotSessionSeq = 0;
    let composeSnapshotListSeq = 0;
    let composeSnapshotDiffSeq = 0;
    let composeSnapshotActionSeq = 0;
    let composeScheduleSessionSeq = 0;
    let composeScheduleListSeq = 0;
    let composeScheduleHistorySeq = 0;
    let composeScheduleActionSeq = 0;
    const alive = () => !disposed && host.isConnected && (!context.isCurrent || context.isCurrent());
    const confirmAction = async (message) =>
      typeof context.confirm === "function"
        ? Boolean(await context.confirm(message))
        : false;

    const load = async (force = false) => {
      const cached = store.services;
      if (!force && cached && !cached.error && Date.now() - cached.at < 30000 && store.network?.data) {
        render();
        return;
      }
      const seq = ++requestSeq;
      store.services = { ...(cached || {}), loading: !cached?.data, refreshing: Boolean(cached?.data) };
      render();
      try {
        const [services, network, compose] = await Promise.all([
          force || !store.services?.data
            ? api.multiPost("/node/system/services", { id: machineId })
            : Promise.resolve(store.services.data),
          force || !store.network?.data
            ? api.multiPost("/node/system/network", { id: machineId })
            : Promise.resolve(store.network.data),
          force || !store.compose?.data
            ? api.multiPost("/node/system/compose", { id: machineId }).catch((error) => ({
                ok: false,
                available: false,
                error: error?.message || String(error),
                projects: []
              }))
            : Promise.resolve(store.compose.data)
        ]);
        if (!alive() || seq !== requestSeq) return;
        store.services = {
          data: services,
          loading: false,
          refreshing: false,
          error: "",
          at: Date.now()
        };
        store.network = {
          data: network,
          loading: false,
          refreshing: false,
          error: "",
          at: Date.now()
        };
        store.compose = {
          data: compose || { available: false, error: "", projects: [] },
          loading: false,
          error: "",
          at: Date.now()
        };
        const scheduleDrawer = activeComposeScheduleDrawer();
        if (scheduleDrawer) {
          const projects = currentComposeProjects()
            .map((item) => String(item?.name || "").trim())
            .filter(Boolean);
          if (scheduleDrawer.form.project &&
              !scheduleDrawer.form.editingId &&
              !projects.includes(scheduleDrawer.form.project)) {
            scheduleDrawer.form = defaultComposeScheduleForm(currentComposeProjects()[0]);
            scheduleDrawer.actionError = t(
              "当前 Compose 项目列表已变化，请重新选择项目",
              "The Compose project list changed; select a project again"
            );
          }
        }
      } catch (error) {
        if (!alive() || seq !== requestSeq) return;
        store.services = {
          ...(store.services || {}),
          loading: false,
          refreshing: false,
          error: error?.message || String(error)
        };
      }
      render();
    };

    const runServiceAction = async (unit, action) => {
      if (store.serviceActionBusy) return;
      const labels = { start: "启动", stop: "停止", restart: "重启" };
      if (!await confirmAction(`确定${labels[action] || action}远程服务 ${unit}？`)) return;
      if (store.serviceActionBusy) return;
      store.serviceActionBusy = `service:${unit}:${action}`;
      store.serviceActionError = "";
      render();
      try {
        const result = await api.multiPost("/node/system/serviceAction", {
          id: machineId,
          confirm: true,
          unit,
          action
        });
        if (!alive()) return;
        const error = actionResultError(result, "服务操作失败");
        if (error) throw new Error(error);
        store.serviceActionBusy = "";
        notify?.(`服务 ${unit} 已${labels[action] || action}`, "success");
        store.services = { ...(store.services || {}), at: 0 };
        await load(true);
      } catch (error) {
        if (!alive()) return;
        store.serviceActionBusy = "";
        store.serviceActionError = error?.message || String(error);
        render();
      }
    };

    const runContainerAction = async (containerId, action) => {
      if (store.serviceActionBusy || store.containerBatchBusy) return;
      const labels = { start: "启动", stop: "停止", restart: "重启" };
      if (!await confirmAction(`确定${labels[action] || action} Docker 容器 ${containerId}？`)) return;
      if (store.serviceActionBusy || store.containerBatchBusy) return;
      store.serviceActionBusy = `container:${containerId}:${action}`;
      store.serviceActionError = "";
      render();
      try {
        const result = await api.multiPost("/node/system/containerAction", {
          id: machineId,
          confirm: true,
          containerId,
          action
        });
        if (!alive()) return;
        const error = actionResultError(result, "容器操作失败");
        if (error) throw new Error(error);
        store.serviceActionBusy = "";
        notify?.(`容器 ${containerId} 已${labels[action] || action}`, "success");
        store.services = { ...(store.services || {}), at: 0 };
        await load(true);
      } catch (error) {
        if (!alive()) return;
        store.serviceActionBusy = "";
        store.serviceActionError = error?.message || String(error);
        render();
      }
    };

    const currentContainers = () => {
      const containers = store.services?.data?.docker?.containers;
      return Array.isArray(containers) ? containers : [];
    };

    const currentComposeProjects = () => {
      const projects = store.compose?.data?.projects;
      return Array.isArray(projects) ? projects : [];
    };

    const composeSnapshotDrawerActive = (session) => {
      const drawer = store.composeSnapshotDrawer;
      return Boolean(
        alive() &&
        drawer?.open &&
        drawer.session === session
      );
    };

    const activeComposeSnapshotDrawer = () => {
      const drawer = store.composeSnapshotDrawer;
      return drawer?.open ? drawer : null;
    };

    const focusComposeSnapshotClose = () => {
      const close = host.querySelector?.("button[data-od-compose-snapshot-close]");
      const target = close && close.disabled !== true
        ? close
        : host.querySelector?.("[data-od-compose-snapshot-drawer]");
      target?.focus?.();
    };

    const focusComposeSnapshotSelection = (snapshotId) => {
      if (typeof host.querySelectorAll !== "function") return;
      for (const node of host.querySelectorAll("[data-od-compose-snapshot-select]")) {
        const value = String(
          node.dataset?.odComposeSnapshotSelect ||
          node.value ||
          ""
        );
        if (value === String(snapshotId || "")) {
          node.focus?.();
          break;
        }
      }
    };

    const trapComposeSnapshotFocus = (event) => {
      const drawer = activeComposeSnapshotDrawer();
      if (!drawer || event.key !== "Tab") return false;
      const panel = host.querySelector?.("[data-od-compose-snapshot-drawer]");
      if (!panel) return false;
      const focusable = [...panel.querySelectorAll(
        'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])'
      )].filter((node) =>
        node.hidden !== true &&
        node.getAttribute?.("aria-hidden") !== "true" &&
        node.tabIndex >= 0
      );
      if (!focusable.length) {
        event.preventDefault();
        panel.focus?.();
        return true;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      if (!panel.contains?.(active)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus?.();
        return true;
      }
      if (event.shiftKey && active === first) {
        event.preventDefault();
        last.focus?.();
        return true;
      }
      if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus?.();
        return true;
      }
      return false;
    };

    const loadComposeSnapshotList = async (session) => {
      const drawer = activeComposeSnapshotDrawer();
      if (!drawer || drawer.session !== session || !composeSnapshotDrawerActive(session)) {
        return;
      }
      const listSeq = ++composeSnapshotListSeq;
      const hadItems = drawer.items.length > 0;
      drawer.loading = true;
      drawer.error = "";
      render();
      if (!hadItems) focusComposeSnapshotClose();
      try {
        const result = await api.multiPost("/node/system/composeSnapshotList", {
          id: machineId,
          project: drawer.project
        });
        if (!composeSnapshotDrawerActive(session) ||
            listSeq !== composeSnapshotListSeq ||
            store.composeSnapshotDrawer !== drawer) {
          return;
        }
        if (result?.ok === false) {
          throw new Error(result?.error || t("读取 Compose 配置快照失败", "Unable to load Compose configuration snapshots"));
        }
        const items = (Array.isArray(result?.snapshots) ? result.snapshots : [])
          .filter((item) => item && typeof item === "object")
          .map((item) => ({
            ...item,
            snapshotId: String(item.snapshotId || item.id || "")
          }))
          .filter((item) => item.snapshotId);
        const validIds = new Set(items.map((item) => item.snapshotId));
        drawer.items = items;
        drawer.loading = false;
        drawer.error = "";
        drawer.at = Date.now();
        if (!validIds.has(String(drawer.selectedId || ""))) {
          drawer.selectedId = items[0]?.snapshotId || "";
        }
        composeSnapshotDiffSeq += 1;
        drawer.diffLoading = false;
        drawer.diffError = "";
        drawer.diff = null;
      } catch (error) {
        if (!composeSnapshotDrawerActive(session) ||
            listSeq !== composeSnapshotListSeq ||
            store.composeSnapshotDrawer !== drawer) {
          return;
        }
        drawer.loading = false;
        drawer.error = error?.message || String(error) || t("读取 Compose 配置快照失败", "Unable to load Compose configuration snapshots");
      }
      render();
      focusComposeSnapshotClose();
    };

    const openComposeSnapshots = async (projectItem) => {
      const project = String(projectItem?.name || "").trim();
      const configFiles = Array.isArray(projectItem?.configFiles)
        ? projectItem.configFiles.map(String).filter(Boolean)
        : [];
      if (!project || !configFiles.length) {
        store.composeActionError = t("Compose 项目缺少名称或配置文件路径", "The Compose project is missing its name or configuration paths");
        render();
        return;
      }
      composeSnapshotSessionSeq += 1;
      composeSnapshotListSeq += 1;
      composeSnapshotDiffSeq += 1;
      composeSnapshotActionSeq += 1;
      const session = composeSnapshotSessionSeq;
      store.composeSnapshotReturnProject = project;
      store.composeSnapshotDrawer = {
        open: true,
        session,
        project,
        configFiles: [...configFiles],
        returnProject: project,
        loading: true,
        error: "",
        items: [],
        selectedId: "",
        creating: false,
        diffLoading: false,
        diffError: "",
        diff: null,
        restoring: false,
        actionError: "",
        success: "",
        at: 0
      };
      render();
      focusComposeSnapshotClose();
      await loadComposeSnapshotList(session);
    };

    const refreshComposeSnapshots = async () => {
      const drawer = activeComposeSnapshotDrawer();
      if (!drawer || drawer.loading || drawer.creating || drawer.restoring ||
          drawer.diffLoading) {
        return;
      }
      drawer.actionError = "";
      await loadComposeSnapshotList(drawer.session);
    };

    const createComposeSnapshot = async () => {
      const drawer = activeComposeSnapshotDrawer();
      if (!drawer || drawer.loading || drawer.creating || drawer.restoring ||
          drawer.diffLoading) {
        return;
      }
      const project = String(drawer.project || "");
      if (!await confirmAction(t(
        `确定为 Compose 项目“${project}”创建配置快照？\n\n快照会保存到远端受控目录，不会修改当前配置。`,
        `Create a configuration snapshot for Compose project “${project}”?\n\nThe snapshot is stored in the controlled remote directory and does not change the current configuration.`
      ))) {
        return;
      }
      if (drawer.creating) return;
      const session = drawer.session;
      const actionSeq = ++composeSnapshotActionSeq;
      drawer.creating = true;
      drawer.actionError = "";
      drawer.success = "";
      render();
      focusComposeSnapshotClose();
      try {
        const result = await api.multiPost("/node/system/composeSnapshotCreate", {
          id: machineId,
          project: drawer.project,
          configFiles: [...drawer.configFiles],
          confirm: true
        });
        if (!composeSnapshotDrawerActive(session) ||
            actionSeq !== composeSnapshotActionSeq ||
            store.composeSnapshotDrawer !== drawer) {
          return;
        }
        const error = actionResultError(
          result,
          t("创建 Compose 配置快照失败", "Unable to create the Compose configuration snapshot")
        );
        if (error) throw new Error(error);
        const snapshotId = String(
          result?.snapshotId ||
          result?.snapshot?.snapshotId ||
          result?.id ||
          ""
        );
        drawer.creating = false;
        drawer.actionError = "";
        drawer.diff = null;
        drawer.diffError = "";
        composeSnapshotDiffSeq += 1;
        if (snapshotId) drawer.selectedId = snapshotId;
        if (result?.snapshot && snapshotId) {
          drawer.items = [
            { ...result.snapshot, snapshotId },
            ...drawer.items.filter((item) => item.snapshotId !== snapshotId)
          ];
        }
        drawer.success = snapshotId
          ? t(`已创建配置快照 ${snapshotId}`, `Configuration snapshot ${snapshotId} created`)
          : t("配置快照已创建", "Configuration snapshot created");
        notify?.(drawer.success, "success");
        await loadComposeSnapshotList(session);
      } catch (error) {
        if (!composeSnapshotDrawerActive(session) ||
            actionSeq !== composeSnapshotActionSeq ||
            store.composeSnapshotDrawer !== drawer) {
          return;
        }
        drawer.creating = false;
        drawer.actionError = error?.message || String(error) || t("创建 Compose 配置快照失败", "Unable to create the Compose configuration snapshot");
        render();
        focusComposeSnapshotClose();
      }
    };

    const loadComposeSnapshotDiff = async () => {
      const drawer = activeComposeSnapshotDrawer();
      const snapshotId = String(drawer?.selectedId || "");
      if (!drawer || !snapshotId || drawer.loading || drawer.creating ||
          drawer.restoring || drawer.diffLoading) {
        return;
      }
      const session = drawer.session;
      const diffSeq = ++composeSnapshotDiffSeq;
      drawer.diffLoading = true;
      drawer.diffError = "";
      drawer.diff = null;
      drawer.actionError = "";
      render();
      focusComposeSnapshotClose();
      try {
        const result = await api.multiPost("/node/system/composeSnapshotDiff", {
          id: machineId,
          project: drawer.project,
          configFiles: [...drawer.configFiles],
          snapshotId
        });
        if (!composeSnapshotDrawerActive(session) ||
            diffSeq !== composeSnapshotDiffSeq ||
            store.composeSnapshotDrawer !== drawer ||
            String(drawer.selectedId || "") !== snapshotId) {
          return;
        }
        const error = actionResultError(
          result,
          t("计算 Compose 配置差异失败", "Unable to calculate Compose configuration differences")
        );
        if (error) throw new Error(error);
        drawer.diff = result || {
          ok: true,
          hasChanges: false,
          noChanges: true,
          files: []
        };
        drawer.diffLoading = false;
        drawer.diffError = "";
      } catch (error) {
        if (!composeSnapshotDrawerActive(session) ||
            diffSeq !== composeSnapshotDiffSeq ||
            store.composeSnapshotDrawer !== drawer ||
            String(drawer.selectedId || "") !== snapshotId) {
          return;
        }
        drawer.diffLoading = false;
        drawer.diffError = error?.message || String(error) || t("计算 Compose 配置差异失败", "Unable to calculate Compose configuration differences");
      }
      render();
      focusComposeSnapshotClose();
    };

    const restoreComposeSnapshot = async () => {
      const drawer = activeComposeSnapshotDrawer();
      const snapshotId = String(drawer?.selectedId || "");
      if (!drawer || !snapshotId || drawer.loading || drawer.creating ||
          drawer.restoring || drawer.diffLoading) {
        return;
      }
      const snapshot = drawer.items.find((item) => item.snapshotId === snapshotId) || {};
      const project = String(drawer.project || "");
      const targetPaths = Array.isArray(snapshot.files)
        ? snapshot.files.map((file) => String(file?.path || "")).filter(Boolean)
        : drawer.configFiles;
      const shownPaths = targetPaths.slice(0, 6);
      const pathLines = shownPaths.join("\n");
      const remainingPaths = Math.max(0, targetPaths.length - shownPaths.length);
      const zhPaths = pathLines
        ? `\n\n目标文件：\n${pathLines}${remainingPaths ? `\n… 另有 ${remainingPaths} 个` : ""}`
        : "";
      const enPaths = pathLines
        ? `\n\nTarget files:\n${pathLines}${remainingPaths ? `\n… ${remainingPaths} more` : ""}`
        : "";
      const hash = String(snapshot.hash || snapshot.contentHash || "").slice(0, 12);
      if (!await confirmAction(t(
        `确定将 Compose 项目“${project}”恢复到此配置快照？\n\n快照：${snapshotId}${hash ? `\n哈希：${hash}…` : ""}${zhPaths}\n\n恢复前会自动创建 pre-restore 快照；仅写入该快照记录的配置文件，失败时自动回滚。`,
        `Restore Compose project “${project}” from this configuration snapshot?\n\nSnapshot: ${snapshotId}${hash ? `\nHash: ${hash}…` : ""}${enPaths}\n\nA pre-restore snapshot is created automatically. Only files recorded in this snapshot are written, and failures trigger an automatic rollback.`
      ))) {
        return;
      }
      const session = drawer.session;
      const actionSeq = ++composeSnapshotActionSeq;
      drawer.restoring = true;
      drawer.actionError = "";
      drawer.success = "";
      render();
      focusComposeSnapshotClose();
      let failedResult = null;
      try {
        const result = await api.multiPost("/node/system/composeSnapshotRestore", {
          id: machineId,
          project: drawer.project,
          configFiles: [...drawer.configFiles],
          snapshotId,
          confirm: true
        });
        if (!composeSnapshotDrawerActive(session) ||
            actionSeq !== composeSnapshotActionSeq ||
            store.composeSnapshotDrawer !== drawer) {
          return;
        }
        failedResult = result;
        const error = actionResultError(
          result,
          t("恢复 Compose 配置快照失败", "Unable to restore the Compose configuration snapshot")
        );
        if (error || result?.restored === false) {
          const rollbackNote = result?.rolledBack
            ? t("（已自动回滚到恢复前状态）", " (automatically rolled back to the pre-restore state)")
            : "";
          throw new Error(`${error || t("恢复 Compose 配置快照失败", "Unable to restore the Compose configuration snapshot")}${rollbackNote}`);
        }
        const preRestoreId = String(
          result?.preRestoreSnapshotId ||
          result?.preId ||
          ""
        );
        drawer.restoring = false;
        drawer.actionError = "";
        drawer.diff = null;
        drawer.diffError = "";
        composeSnapshotDiffSeq += 1;
        if (preRestoreId) drawer.selectedId = preRestoreId;
        drawer.success = preRestoreId
          ? t(`Compose 项目 ${project} 已恢复配置快照；恢复前快照为 ${preRestoreId}`, `Compose project ${project} restored; pre-restore snapshot: ${preRestoreId}`)
          : t(`Compose 项目 ${project} 已恢复配置快照`, `Compose project ${project} restored from the configuration snapshot`);
        notify?.(drawer.success, "success");
        store.compose = { ...(store.compose || {}), at: 0 };
        await loadComposeSnapshotList(session);
      } catch (error) {
        if (!composeSnapshotDrawerActive(session) ||
            actionSeq !== composeSnapshotActionSeq ||
            store.composeSnapshotDrawer !== drawer) {
          return;
        }
        drawer.restoring = false;
        let message = error?.message || String(error) || t("恢复 Compose 配置快照失败", "Unable to restore the Compose configuration snapshot");
        if (failedResult?.rolledBack && !/回滚|rollback/i.test(message)) {
          message += t("（已自动回滚到恢复前状态）", " (automatically rolled back to the pre-restore state)");
        }
        drawer.actionError = message;
        render();
        focusComposeSnapshotClose();
      }
    };

    const closeComposeSnapshots = () => {
      const drawer = activeComposeSnapshotDrawer();
      if (drawer?.restoring) {
        notify?.(
          t(
            "正在恢复 Compose 配置快照，完成前无法关闭此面板",
            "A Compose configuration restore is running; this panel cannot close until it finishes"
          ),
          "warning"
        );
        return false;
      }
      const returnProject = String(
        drawer?.returnProject ||
        store.composeSnapshotReturnProject ||
        ""
      );
      composeSnapshotSessionSeq += 1;
      composeSnapshotListSeq += 1;
      composeSnapshotDiffSeq += 1;
      composeSnapshotActionSeq += 1;
      store.composeSnapshotDrawer = null;
      store.composeSnapshotReturnProject = "";
      render();
      if (typeof host.querySelectorAll === "function") {
        const triggers = [...host.querySelectorAll("[data-od-compose-snapshots]")];
        const trigger =
          triggers.find((node) =>
            String(node.dataset?.odComposeSnapshots || node.dataset?.odComposeProject || "") === returnProject
          ) ||
          triggers[0];
        trigger?.focus?.();
      }
      return true;
    };

    const activeComposeScheduleDrawer = () => {
      const drawer = store.composeScheduleDrawer;
      return drawer?.open ? drawer : null;
    };

    const composeScheduleDrawerActive = (session) => Boolean(
      alive() &&
      store.composeScheduleDrawer?.open &&
      store.composeScheduleDrawer.session === session
    );

    const composeScheduleResultData = (result) => {
      if (result &&
          typeof result === "object" &&
          Object.prototype.hasOwnProperty.call(result, "data") &&
          (Object.prototype.hasOwnProperty.call(result, "code") ||
            Object.prototype.hasOwnProperty.call(result, "msg"))) {
        return result.data;
      }
      return result;
    };

    const composeScheduleResultError = (result, fallback) => {
      if (result &&
          typeof result === "object" &&
          Number(result.code) >= 400) {
        return String(result.msg || result.message || fallback || "Compose 计划任务操作失败");
      }
      return actionResultError(composeScheduleResultData(result), fallback);
    };

    const focusComposeScheduleClose = () => {
      const close = host.querySelector?.("button[data-od-compose-schedule-close]");
      const target = close && close.disabled !== true
        ? close
        : host.querySelector?.("[data-od-compose-schedule-drawer]");
      target?.focus?.();
    };

    const trapComposeScheduleFocus = (event) => {
      const drawer = activeComposeScheduleDrawer();
      if (!drawer || event.key !== "Tab") return false;
      const panel = host.querySelector?.("[data-od-compose-schedule-drawer]");
      if (!panel) return false;
      const focusable = [...panel.querySelectorAll(
        'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])'
      )].filter((node) =>
        node.hidden !== true &&
        node.getAttribute?.("aria-hidden") !== "true" &&
        node.tabIndex >= 0
      );
      if (!focusable.length) {
        event.preventDefault();
        panel.focus?.();
        return true;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      if (!panel.contains?.(active)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus?.();
        return true;
      }
      if (event.shiftKey && active === first) {
        event.preventDefault();
        last.focus?.();
        return true;
      }
      if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus?.();
        return true;
      }
      return false;
    };

    const composeScheduleResolvedProjects = () => {
      const projects = currentComposeProjects()
        .map((item) => ({
          name: String(item?.name || "").trim(),
          configFiles: Array.isArray(item?.configFiles)
            ? item.configFiles.map(String).filter(Boolean)
            : []
        }))
        .filter((item) => item.name && item.configFiles.length);
      const drawer = activeComposeScheduleDrawer();
      if (!drawer) return projects;
      const seen = new Set(projects.map((item) => item.name));
      for (const schedule of Array.isArray(drawer.schedules) ? drawer.schedules : []) {
        const candidates = [{
          name: String(schedule?.project || "").trim(),
          configFiles: Array.isArray(schedule?.configFiles)
            ? schedule.configFiles.map(String).filter(Boolean)
            : []
        }];
        for (const target of Array.isArray(schedule?.targets) ? schedule.targets : []) {
          if (String(target?.nodeId || "") === machineId) {
            candidates.push({
              name: String(target?.project || "").trim(),
              configFiles: Array.isArray(target?.configFiles)
                ? target.configFiles.map(String).filter(Boolean)
                : []
            });
          }
        }
        for (const candidate of candidates) {
          if (candidate.name && candidate.configFiles.length &&
              !seen.has(candidate.name)) {
            seen.add(candidate.name);
            projects.push(candidate);
          }
        }
      }
      return projects;
    };

    const defaultComposeScheduleForm = (projectItem = currentComposeProjects()[0]) => ({
      editingId: "",
      name: "",
      project: String(projectItem?.name || ""),
      configFiles: Array.isArray(projectItem?.configFiles)
        ? projectItem.configFiles.map(String).filter(Boolean)
        : [],
      targets: [{
        nodeId: machineId,
        project: String(projectItem?.name || ""),
        configFiles: Array.isArray(projectItem?.configFiles)
          ? projectItem.configFiles.map(String).filter(Boolean)
          : [],
        dependsOn: []
      }],
      action: "restart",
      intervalMinutes: "30",
      maxRetries: "0",
      enabled: true,
      failurePolicy: "stop"
    });

    const scheduleFormFor = (schedule) => {
      const mappedTargets = (Array.isArray(schedule?.targets) && schedule.targets.length
        ? schedule.targets
        : [{
            nodeId: String(schedule?.nodeId || machineId),
            project: String(schedule?.project || ""),
            configFiles: Array.isArray(schedule?.configFiles)
              ? schedule.configFiles.map(String).filter(Boolean)
              : [],
            dependsOn: []
          }])
        .map((target) => ({
          nodeId: String(target?.nodeId || machineId),
          project: String(target?.project || ""),
          configFiles: Array.isArray(target?.configFiles)
            ? target.configFiles.map(String).filter(Boolean)
            : [],
          dependsOn: Array.isArray(target?.dependsOn)
            ? [...new Set(target.dependsOn.map(String).filter(Boolean))]
            : []
        }));
      const currentIndex = mappedTargets.findIndex((target) =>
        target.nodeId === String(machineId)
      );
      const targets = currentIndex > 0
        ? [
            mappedTargets[currentIndex],
            ...mappedTargets.slice(0, currentIndex),
            ...mappedTargets.slice(currentIndex + 1)
          ]
        : mappedTargets;
      const primary = targets[0] || {
        project: String(schedule?.project || ""),
        configFiles: Array.isArray(schedule?.configFiles)
          ? schedule.configFiles.map(String).filter(Boolean)
          : []
      };
      return {
        editingId: String(schedule?.id || ""),
        name: String(schedule?.name || ""),
        project: String(primary.project || ""),
        configFiles: Array.isArray(primary.configFiles)
          ? primary.configFiles.map(String).filter(Boolean)
          : [],
        action: String(schedule?.action || "restart"),
        intervalMinutes: String(schedule?.intervalMinutes ?? 30),
        maxRetries: String(schedule?.maxRetries ?? 0),
        enabled: schedule?.enabled !== false,
        failurePolicy: schedule?.failurePolicy === "continue" ? "continue" : "stop",
        targets
      };
    };

    const composeScheduleNodeOptions = (drawer) => {
      const nodes = [];
      const seen = new Set();
      const push = (id, name, status = "unchecked") => {
        const nodeId = String(id || "").trim();
        if (!nodeId || seen.has(nodeId)) return;
        seen.add(nodeId);
        nodes.push({
          id: nodeId,
          name: String(name || nodeId),
          status: ["online", "offline", "unchecked"].includes(status)
            ? status
            : "unchecked"
        });
      };
      push(machineId, t("当前节点", "Current node"), "online");
      for (const node of Array.isArray(drawer?.nodes) ? drawer.nodes : []) {
        push(node.id, node.name || node.id, node.status || "unchecked");
      }
      for (const schedule of Array.isArray(drawer?.schedules) ? drawer.schedules : []) {
        for (const target of Array.isArray(schedule?.targets) ? schedule.targets : []) {
          push(
            target.nodeId,
            target.nodeName || target.nodeId,
            "unchecked"
          );
        }
      }
      return nodes;
    };

    const composeScheduleProjectSuggestions = (drawer, nodeId) => {
      const suggestions = [];
      const seen = new Set();
      const push = (name, configFiles = []) => {
        const project = String(name || "").trim();
        if (!project || seen.has(project)) return;
        seen.add(project);
        suggestions.push({
          name: project,
          configFiles: Array.isArray(configFiles)
            ? configFiles.map(String).filter(Boolean)
            : []
        });
      };
      if (String(nodeId) === machineId) {
        for (const item of currentComposeProjects()) {
          push(item?.name, item?.configFiles);
        }
      }
      for (const schedule of Array.isArray(drawer?.schedules) ? drawer.schedules : []) {
        for (const target of Array.isArray(schedule?.targets) ? schedule.targets : []) {
          if (String(target?.nodeId || "") === String(nodeId)) {
            push(target.project, target.configFiles);
          }
        }
      }
      return suggestions;
    };

    const parseComposeScheduleFiles = (value) =>
      String(value || "")
        .split(/[\n,]+/)
        .map((item) => item.trim())
        .filter(Boolean)
        .slice(0, 16);

    const composeScheduleImportMaxBytes = 512 * 1024;

    const remapComposeScheduleDependencies = (targets, oldKey, newKey) => {
      if (!oldKey || !newKey || oldKey === newKey) return targets;
      return (Array.isArray(targets) ? targets : []).map((target) => ({
        ...target,
        dependsOn: Array.isArray(target?.dependsOn)
          ? [...new Set(target.dependsOn
              .map((key) => String(key) === oldKey ? newKey : String(key))
              .filter(Boolean))]
          : []
      }));
    };

    const removeComposeScheduleDependency = (targets, removedKey) => {
      if (!removedKey) return targets;
      return (Array.isArray(targets) ? targets : []).map((target) => ({
        ...target,
        dependsOn: Array.isArray(target?.dependsOn)
          ? [...new Set(target.dependsOn
              .map(String)
              .filter((key) => key && key !== removedKey))]
          : []
      }));
    };

    const loadComposeScheduleNodes = async (session) => {
      const drawer = activeComposeScheduleDrawer();
      if (!drawer || drawer.session !== session || !composeScheduleDrawerActive(session)) {
        return;
      }
      try {
        const result = await api.multiPost("/node/list", {
          pageNum: 1,
          pageSize: 200
        });
        if (!composeScheduleDrawerActive(session) ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        const error = composeScheduleResultError(
          result,
          t("读取节点列表失败", "Unable to load nodes")
        );
        if (error) throw new Error(error);
        const data = composeScheduleResultData(result);
        const list = Array.isArray(data?.list)
          ? data.list
          : Array.isArray(data?.machines)
            ? data.machines
            : [];
        drawer.nodes = list.map((item) => {
          const status = ["online", "offline", "unchecked"].includes(
            String(item?.statusState || "").toLowerCase()
          )
            ? String(item.statusState).toLowerCase()
            : item?.online === true
              ? "online"
              : item?.online === false
                ? "offline"
                : "unchecked";
          return {
            id: String(item?.id || item?.machineId || ""),
            name: String(item?.name || item?.ip || item?.id || "节点"),
            status
          };
        }).filter((item) => item.id);
        drawer.nodesLoaded = true;
        if (drawer.open) render();
      } catch (error) {
        if (!composeScheduleDrawerActive(session) ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        drawer.nodesError = error?.message || String(error) ||
          t("读取节点列表失败", "Unable to load nodes");
        if (drawer.open) render();
      }
    };

    const loadComposeScheduleHistory = async (session, scheduleId = "") => {
      const drawer = activeComposeScheduleDrawer();
      if (!drawer || drawer.session !== session || !composeScheduleDrawerActive(session)) {
        return;
      }
      const historySeq = ++composeScheduleHistorySeq;
      drawer.historyLoading = true;
      drawer.historyError = "";
      drawer.historyScheduleId = String(scheduleId || "");
      render();
      try {
        const result = await api.multiPost("/node/system/composeSchedules/history", {
          id: machineId,
          ...(scheduleId ? { scheduleId } : {}),
          limit: 200
        });
        if (!composeScheduleDrawerActive(session) ||
            historySeq !== composeScheduleHistorySeq ||
            store.composeScheduleDrawer !== drawer ||
            String(drawer.historyScheduleId || "") !== String(scheduleId || "")) {
          return;
        }
        const data = composeScheduleResultData(result);
        const error = composeScheduleResultError(
          result,
          t("读取 Compose 计划历史失败", "Unable to load Compose schedule history")
        );
        if (error) throw new Error(error);
        drawer.history = Array.isArray(data?.history) ? data.history : [];
        drawer.historyTotal = Number.isFinite(Number(data?.total))
          ? Number(data.total)
          : drawer.history.length;
        drawer.historyLoading = false;
        drawer.historyError = "";
      } catch (error) {
        if (!composeScheduleDrawerActive(session) ||
            historySeq !== composeScheduleHistorySeq ||
            store.composeScheduleDrawer !== drawer ||
            String(drawer.historyScheduleId || "") !== String(scheduleId || "")) {
          return;
        }
        drawer.historyLoading = false;
        drawer.historyError = error?.message || String(error) ||
          t("读取 Compose 计划历史失败", "Unable to load Compose schedule history");
      }
      render();
    };

    const loadComposeScheduleList = async (session, options = {}) => {
      const drawer = activeComposeScheduleDrawer();
      if (!drawer || drawer.session !== session || !composeScheduleDrawerActive(session)) {
        return;
      }
      const listSeq = ++composeScheduleListSeq;
      const hadItems = drawer.schedules.length > 0;
      drawer.loading = true;
      drawer.error = "";
      if (!options.keepMessage) drawer.actionError = "";
      render();
      if (!hadItems) focusComposeScheduleClose();
      try {
        const result = await api.multiPost("/node/system/composeSchedules/list", {
          id: machineId
        });
        if (!composeScheduleDrawerActive(session) ||
            listSeq !== composeScheduleListSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        const data = composeScheduleResultData(result);
        const error = composeScheduleResultError(
          result,
          t("读取 Compose 计划任务失败", "Unable to load Compose schedules")
        );
        if (error) throw new Error(error);
        const schedules = (Array.isArray(data?.schedules) ? data.schedules : [])
          .filter((item) => item && typeof item === "object")
          .map((item) => ({
            ...item,
            id: String(item.id || ""),
            nodeId: String(item.nodeId || ""),
            name: String(item.name || ""),
            project: String(item.project || ""),
            configFiles: Array.isArray(item.configFiles)
              ? item.configFiles.map(String).filter(Boolean)
              : [],
            failurePolicy: item.failurePolicy === "continue" ? "continue" : "stop",
            targets: (Array.isArray(item.targets) && item.targets.length
              ? item.targets
              : [{
                  nodeId: String(item.nodeId || machineId),
                  project: String(item.project || ""),
                  configFiles: Array.isArray(item.configFiles)
                    ? item.configFiles.map(String).filter(Boolean)
                    : [],
                  dependsOn: []
                }])
              .map((target) => ({
                nodeId: String(target?.nodeId || ""),
                nodeName: String(target?.nodeName || ""),
                project: String(target?.project || ""),
                configFiles: Array.isArray(target?.configFiles)
                  ? target.configFiles.map(String).filter(Boolean)
                  : [],
                dependsOn: Array.isArray(target?.dependsOn)
                  ? [...new Set(target.dependsOn.map(String).filter(Boolean))]
                  : []
              }))
              .filter((target) => target.nodeId)
          }))
          .filter((item) => item.id);
        drawer.schedules = schedules;
        drawer.retentionLimit = Number.isFinite(Number(data?.retentionLimit))
          ? Number(data.retentionLimit)
          : 200;
        drawer.loading = false;
        drawer.error = "";
        drawer.at = Date.now();
        const validProjects = new Set(
          currentComposeProjects()
            .map((item) => String(item?.name || ""))
            .filter(Boolean)
        );
        for (const schedule of schedules) {
          if (schedule.project) validProjects.add(schedule.project);
        }
        if (drawer.form.project &&
            !validProjects.has(drawer.form.project) &&
            !drawer.form.editingId) {
          drawer.form = defaultComposeScheduleForm();
        }
        if (drawer.editingId &&
            !schedules.some((item) => item.id === drawer.editingId)) {
          drawer.editingId = "";
          drawer.form = defaultComposeScheduleForm();
        }
        if (drawer.historyScheduleId &&
            !schedules.some((item) => item.id === drawer.historyScheduleId)) {
          drawer.historyScheduleId = "";
          drawer.history = [];
          drawer.historyTotal = 0;
        }
      } catch (error) {
        if (!composeScheduleDrawerActive(session) ||
            listSeq !== composeScheduleListSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        drawer.loading = false;
        drawer.error = error?.message || String(error) ||
          t("读取 Compose 计划任务失败", "Unable to load Compose schedules");
      }
      render();
      focusComposeScheduleClose();
    };

    const openComposeSchedules = async () => {
      if (!(store.composeScheduleDrawer?.open)) {
        store.composeScheduleReturnButton = true;
      }
      composeScheduleSessionSeq += 1;
      composeScheduleListSeq += 1;
      composeScheduleHistorySeq += 1;
      composeScheduleActionSeq += 1;
      const session = composeScheduleSessionSeq;
      const form = defaultComposeScheduleForm();
      store.composeScheduleDrawer = {
        open: true,
        session,
        loading: true,
        submitting: false,
        exportBusy: "",
        actionBusy: "",
        error: "",
        actionError: "",
        success: "",
        schedules: [],
        nodes: [],
        nodesLoaded: false,
        nodesError: "",
        retentionLimit: 200,
        form,
        editingId: "",
        historyScheduleId: "",
        history: [],
        historyTotal: 0,
        historyLoading: false,
        historyError: "",
        importOpen: false,
        importText: "",
        importBusy: false,
        importAllowDuplicates: false,
        importError: "",
        importResult: "",
        depEditorOpen: {},
        at: 0
      };
      render();
      focusComposeScheduleClose();
      void loadComposeScheduleNodes(session);
      await loadComposeScheduleList(session);
    };

    const closeComposeSchedules = () => {
      if (store.composeScheduleDrawer?.submitting ||
          store.composeScheduleDrawer?.actionBusy) {
        notify?.(
          t(
            "正在执行 Compose 计划任务，完成前无法关闭此面板",
            "A Compose schedule action is running; this panel cannot close until it finishes"
          ),
          "warning"
        );
        return false;
      }
      composeScheduleSessionSeq += 1;
      composeScheduleListSeq += 1;
      composeScheduleHistorySeq += 1;
      composeScheduleActionSeq += 1;
      store.composeScheduleDrawer = null;
      store.composeScheduleReturnButton = false;
      render();
      host.querySelector?.("[data-od-compose-schedules]")?.focus?.();
      return true;
    };

    const readComposeScheduleForm = (drawer) => {
      const form = drawer.form || {};
      const project = String(form.project || "").trim();
      const projectItem = composeScheduleResolvedProjects()
        .find((item) => item.name === project);
      const configFiles = Array.isArray(form.configFiles) && form.configFiles.length
        ? form.configFiles.map(String).filter(Boolean)
        : (projectItem?.configFiles || []).map(String);
      const formTargets = Array.isArray(form.targets) ? form.targets : [];
      const primaryTarget = {
        nodeId: String(formTargets[0]?.nodeId || machineId),
        project,
        configFiles: [...configFiles],
        dependsOn: Array.isArray(formTargets[0]?.dependsOn)
          ? [...new Set(formTargets[0].dependsOn.map(String).filter(Boolean))]
          : []
      };
      const extraTargets = formTargets.slice(1).map((target) => ({
        nodeId: String(target?.nodeId || ""),
        project: String(target?.project || "").trim(),
        configFiles: Array.isArray(target?.configFiles)
          ? target.configFiles.map(String).filter(Boolean)
          : [],
        dependsOn: Array.isArray(target?.dependsOn)
          ? [...new Set(target.dependsOn.map(String).filter(Boolean))]
          : []
      }));
      return {
        name: String(form.name || "").trim(),
        nodeId: primaryTarget.nodeId,
        project,
        configFiles,
        targets: [primaryTarget, ...extraTargets],
        action: String(form.action || "restart"),
        intervalMinutes: Number(form.intervalMinutes),
        maxRetries: Number(form.maxRetries),
        enabled: form.enabled !== false,
        failurePolicy: form.failurePolicy === "continue" ? "continue" : "stop"
      };
    };

    const submitComposeSchedule = async () => {
      const drawer = activeComposeScheduleDrawer();
      if (!drawer || drawer.loading || drawer.submitting || drawer.actionBusy) return;
      const session = drawer.session;
      const payload = readComposeScheduleForm(drawer);
      if (!payload.project || !payload.configFiles.length) {
        drawer.actionError = t(
          "请选择包含配置文件的现有 Compose 项目",
          "Select an existing Compose project with configuration files"
        );
        render();
        focusComposeScheduleClose();
        return;
      }
      if (!Array.isArray(payload.targets) || !payload.targets.length ||
          payload.targets.length > 12) {
        drawer.actionError = t(
          "Compose 编排目标数量必须在 1–12 个之间",
          "A Compose plan must contain between 1 and 12 targets"
        );
        render();
        focusComposeScheduleClose();
        return;
      }
      const targetKeys = new Set();
      const invalidTarget = payload.targets.find((target) => {
        const key = composeScheduleTargetKey(target);
        if (!target.nodeId ||
            !target.project ||
            !target.configFiles.length ||
            targetKeys.has(key)) {
          return true;
        }
        targetKeys.add(key);
        return false;
      });
      if (invalidTarget) {
        drawer.actionError = t(
          "请为每个编排目标填写节点、唯一项目名和至少一个配置文件",
          "Every target needs a node, a unique project name, and at least one configuration file"
        );
        render();
        focusComposeScheduleClose();
        return;
      }
      if (!payload.targets.some((target) => target.nodeId === String(machineId))) {
        drawer.actionError = t(
          "编排目标必须包含当前节点，否则无法在本节点管理该计划",
          "The targets must include the current node so this plan remains manageable from it"
        );
        render();
        focusComposeScheduleClose();
        return;
      }
      if (!Number.isInteger(payload.intervalMinutes) ||
          payload.intervalMinutes < 5 ||
          payload.intervalMinutes > 1440) {
        drawer.actionError = t(
          "计划频率必须是 5–1440 分钟的整数",
          "The interval must be an integer from 5 to 1440 minutes"
        );
        render();
        focusComposeScheduleClose();
        return;
      }
      if (!Number.isInteger(payload.maxRetries) ||
          payload.maxRetries < 0 ||
          payload.maxRetries > 3) {
        drawer.actionError = t(
          "失败重试次数必须是 0–3 的整数",
          "Retries must be an integer from 0 to 3"
        );
        render();
        focusComposeScheduleClose();
        return;
      }
      const dependencyCheck = validateComposeScheduleDependencies(payload.targets);
      if (!dependencyCheck.ok) {
        drawer.actionError = dependencyCheck.error === "cycle"
          ? t("编排目标依赖存在循环，请调整依赖关系", "Target dependencies contain a cycle")
          : dependencyCheck.error === "self"
            ? t("编排目标不能依赖自身", "A target cannot depend on itself")
            : t(
                "编排目标依赖了不存在的目标，请刷新依赖选项",
                "A target depends on a missing target; refresh the dependency options"
              );
        render();
        focusComposeScheduleClose();
        return;
      }
      const editingId = String(drawer.editingId || "");
      const label = payload.name || payload.project;
      const policyLabel = payload.failurePolicy === "continue"
        ? t("某个目标失败后继续执行后续目标", "Continue remaining targets after a failure")
        : t("某个目标失败后停止后续目标", "Stop remaining targets after a failure");
      const nodeOptions = composeScheduleNodeOptions(drawer);
      const targetLabelByKey = new Map();
      payload.targets.forEach((target) => {
        const node = nodeOptions.find((item) => item.id === target.nodeId);
        targetLabelByKey.set(
          composeScheduleTargetKey(target),
          `${node?.name || target.nodeId}/${target.project}`
        );
      });
      const targetLines = payload.targets.map((target, index) => {
        const node = nodeOptions.find((item) => item.id === target.nodeId);
        const dependencies = (target.dependsOn || [])
          .map((key) => targetLabelByKey.get(key) || key);
        return `${index + 1}. ${node?.name || target.nodeId} · ${target.project}` +
          (dependencies.length
            ? t(`（依赖：${dependencies.join("、")}）`, ` (depends on: ${dependencies.join(", ")})`)
            : "");
      }).join("\n");
      const dependencyNote = t(
        "依赖关系会由应用后台服务校验并按拓扑顺序执行；被依赖目标未成功时，依赖目标会跳过。",
        "Dependencies are validated and executed in topological order by the local service; a dependent target is skipped when its dependency does not succeed."
      );
      const confirmMessage = editingId
        ? t(
            `确定更新 Compose 计划任务“${label}”？\n\n编排目标（声明顺序）：\n${targetLines}\n\n${dependencyNote}\n\n动作：${payload.action}\n频率：每 ${payload.intervalMinutes} 分钟\n失败重试：${payload.maxRetries} 次\n失败策略：${policyLabel}`,
            `Update Compose schedule “${label}”?\n\nTargets (declared order):\n${targetLines}\n\n${dependencyNote}\n\nAction: ${payload.action}\nInterval: every ${payload.intervalMinutes} minutes\nRetries: ${payload.maxRetries}\nFailure policy: ${policyLabel}`
          )
        : t(
            `确定创建 Compose 计划任务“${label}”？\n\n编排目标（声明顺序）：\n${targetLines}\n\n${dependencyNote}\n\n动作：${payload.action}\n频率：每 ${payload.intervalMinutes} 分钟\n失败重试：${payload.maxRetries} 次\n失败策略：${policyLabel}\n\n计划由应用后台服务执行，仅对已确认在线的节点生效。`,
            `Create Compose schedule “${label}”?\n\nTargets (declared order):\n${targetLines}\n\n${dependencyNote}\n\nAction: ${payload.action}\nInterval: every ${payload.intervalMinutes} minutes\nRetries: ${payload.maxRetries}\nFailure policy: ${policyLabel}\n\nThe local service runs the plan only on nodes confirmed online.`
          );
      if (!await confirmAction(confirmMessage)) return;
      const actionSeq = ++composeScheduleActionSeq;
      drawer.submitting = true;
      drawer.actionError = "";
      drawer.success = "";
      render();
      focusComposeScheduleClose();
      try {
        const result = await api.multiPost(
          editingId
            ? "/node/system/composeSchedules/update"
            : "/node/system/composeSchedules/create",
          {
            id: machineId,
            confirm: true,
            ...(editingId ? { scheduleId: editingId } : {}),
            ...payload
          }
        );
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        const error = actionResultError(
          result,
          editingId
            ? t("更新 Compose 计划任务失败", "Unable to update the Compose schedule")
            : t("创建 Compose 计划任务失败", "Unable to create the Compose schedule")
        );
        if (error) throw new Error(error);
        drawer.submitting = false;
        drawer.actionError = "";
        drawer.success = editingId
          ? t("Compose 计划任务已更新", "Compose schedule updated")
          : t("Compose 计划任务已创建", "Compose schedule created");
        drawer.editingId = "";
        drawer.form = defaultComposeScheduleForm();
        drawer.depEditorOpen = {};
        notify?.(drawer.success, "success");
        await loadComposeScheduleList(session, { keepMessage: true });
      } catch (error) {
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        drawer.submitting = false;
        drawer.actionError = error?.message || String(error) ||
          t("保存 Compose 计划任务失败", "Unable to save the Compose schedule");
        render();
        focusComposeScheduleClose();
      }
    };

    const downloadComposeScheduleExport = (filename, content, mimeType) => {
      const doc = (typeof document !== "undefined" && document) ||
        (typeof window !== "undefined" ? window.document : null);
      const urlApi = (typeof window !== "undefined" && window.URL) ||
        (typeof URL !== "undefined" ? URL : null);
      const BlobCtor = (typeof window !== "undefined" && window.Blob) ||
        (typeof Blob !== "undefined" ? Blob : null);
      if (!doc?.createElement ||
          typeof BlobCtor !== "function" ||
          !urlApi?.createObjectURL) {
        return false;
      }
      try {
        const blob = new BlobCtor([content], {
          type: mimeType || "application/json;charset=utf-8"
        });
        const url = urlApi.createObjectURL(blob);
        const link = doc.createElement("a");
        link.href = url;
        link.download = filename;
        link.rel = "noopener";
        link.style.display = "none";
        doc.body?.appendChild?.(link);
        link.click?.();
        link.remove?.();
        if (typeof urlApi.revokeObjectURL === "function") {
          setTimeout(() => {
            try {
              urlApi.revokeObjectURL(url);
            } catch {
              // Ignore cleanup errors after download.
            }
          }, 0);
        }
        return true;
      } catch {
        return false;
      }
    };

    const exportComposeSchedules = async (formatInput) => {
      const drawer = activeComposeScheduleDrawer();
      const format = formatInput === "csv" ? "csv" : "json";
      if (!drawer || drawer.loading || drawer.submitting ||
          drawer.actionBusy || drawer.exportBusy) {
        return;
      }
      const session = drawer.session;
      const actionSeq = ++composeScheduleActionSeq;
      drawer.exportBusy = format;
      drawer.actionError = "";
      drawer.success = "";
      render();
      focusComposeScheduleClose();
      try {
        const result = await api.multiPost("/node/system/composeSchedules/export", {
          id: machineId,
          format
        });
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        const error = composeScheduleResultError(
          result,
          t("导出 Compose 计划失败", "Unable to export Compose schedules")
        );
        if (error) throw new Error(error);
        const data = composeScheduleResultData(result) || {};
        if (typeof data.content !== "string" || !data.filename) {
          throw new Error(t("导出接口返回无效内容", "Invalid export response"));
        }
        const mimeType = String(data.mimeType || "").trim() ||
          (format === "csv"
            ? "text/csv;charset=utf-8"
            : "application/json;charset=utf-8");
        if (!downloadComposeScheduleExport(data.filename, data.content, mimeType)) {
          throw new Error(t("当前环境无法创建下载文件", "This environment cannot create the download"));
        }
        drawer.exportBusy = "";
        drawer.success = t(
          `已导出 ${Number(data.scheduleCount) || 0} 个 Compose 计划（${format.toUpperCase()}）`,
          `Exported ${Number(data.scheduleCount) || 0} Compose schedule(s) (${format.toUpperCase()})`
        );
        notify?.(drawer.success, "success");
        render();
        focusComposeScheduleClose();
      } catch (error) {
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        drawer.exportBusy = "";
        drawer.actionError = error?.message || String(error) ||
          t("导出 Compose 计划失败", "Unable to export Compose schedules");
        render();
        focusComposeScheduleClose();
      }
    };

    const loadComposeScheduleImportFile = async (file) => {
      const drawer = activeComposeScheduleDrawer();
      if (!drawer || !file || drawer.importBusy || drawer.submitting ||
          drawer.actionBusy || drawer.exportBusy) {
        return;
      }
      const session = drawer.session;
      try {
        if (Number(file.size) > composeScheduleImportMaxBytes) {
          throw new Error(t(
            "导入文件不能超过 512 KiB",
            "The import file cannot exceed 512 KiB"
          ));
        }
        if (typeof file.text !== "function") {
          throw new Error(t(
            "当前环境无法读取所选文件",
            "This environment cannot read the selected file"
          ));
        }
        const content = String(await file.text() || "");
        if (!composeScheduleDrawerActive(session) ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        if (content.length > composeScheduleImportMaxBytes) {
          throw new Error(t(
            "导入文件不能超过 512 KiB",
            "The import file cannot exceed 512 KiB"
          ));
        }
        drawer.importText = content;
        drawer.importError = "";
        drawer.importResult = "";
        render();
      } catch (error) {
        if (!composeScheduleDrawerActive(session) ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        drawer.importError = error?.message || String(error) ||
          t("读取导入文件失败", "Unable to read the import file");
        drawer.importResult = "";
        render();
      }
    };

    const importComposeSchedules = async () => {
      const drawer = activeComposeScheduleDrawer();
      if (!drawer || drawer.loading || drawer.submitting || drawer.actionBusy ||
          drawer.exportBusy || drawer.importBusy) {
        return;
      }
      const raw = String(drawer.importText || "").trim();
      if (!raw) {
        drawer.importError = t(
          "请粘贴 JSON 模板内容或选择导出的 JSON 文件",
          "Paste JSON template content or choose an exported JSON file"
        );
        drawer.importResult = "";
        render();
        return;
      }
      if (raw.length > composeScheduleImportMaxBytes) {
        drawer.importError = t(
          "导入文件不能超过 512 KiB",
          "The import file cannot exceed 512 KiB"
        );
        drawer.importResult = "";
        render();
        return;
      }
      if (!await confirmAction(t(
        "确定导入模板中的 Compose 计划？\n\n将忽略原始 ID 与时间戳并重新生成计划，校验当前节点必须包含在编排目标中；默认跳过完全相同的重复计划。",
        "Import Compose schedules from this template?\n\nOriginal IDs and timestamps are ignored and regenerated; the current node must be included in each plan's targets. Identical duplicates are skipped by default."
      ))) {
        return;
      }
      const session = drawer.session;
      const actionSeq = ++composeScheduleActionSeq;
      drawer.importBusy = true;
      drawer.importError = "";
      drawer.importResult = "";
      drawer.actionError = "";
      drawer.success = "";
      render();
      focusComposeScheduleClose();
      try {
        const result = await api.multiPost("/node/system/composeSchedules/import", {
          id: machineId,
          confirm: true,
          template: raw,
          allowDuplicates: drawer.importAllowDuplicates === true
        });
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        const error = composeScheduleResultError(
          result,
          t("导入 Compose 计划失败", "Unable to import Compose schedules")
        );
        if (error) throw new Error(error);
        const data = composeScheduleResultData(result) || {};
        const created = Array.isArray(data.created)
          ? data.created.length
          : Math.max(0, Number(data.count) || 0);
        const skipped = Math.max(
          0,
          Number(data.skippedDuplicates ?? data.skipped ?? 0) || 0
        );
        drawer.importBusy = false;
        drawer.importText = "";
        drawer.importError = "";
        drawer.importResult = skipped > 0
          ? t(
              `已导入 ${created} 个 Compose 计划，跳过 ${skipped} 个重复计划`,
              `Imported ${created} Compose schedule(s); skipped ${skipped} duplicate(s)`
            )
          : t(
              `已导入 ${created} 个 Compose 计划`,
              `Imported ${created} Compose schedule(s)`
            );
        notify?.(drawer.importResult, "success");
        await loadComposeScheduleList(session, { keepMessage: true });
      } catch (error) {
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        drawer.importBusy = false;
        drawer.importError = error?.message || String(error) ||
          t("导入 Compose 计划失败", "Unable to import Compose schedules");
        drawer.importResult = "";
        render();
        focusComposeScheduleClose();
      }
    };

    const toggleComposeSchedule = async (scheduleId) => {
      const drawer = activeComposeScheduleDrawer();
      const schedule = drawer?.schedules.find((item) => item.id === scheduleId);
      if (!drawer || !schedule || drawer.loading || drawer.submitting || drawer.actionBusy) {
        return;
      }
      const enabled = !schedule.enabled;
      if (!await confirmAction(t(
        `确定${enabled ? "启用" : "停用"} Compose 计划任务“${schedule.name || schedule.project}”？`,
        `${enabled ? "Enable" : "Disable"} Compose schedule “${schedule.name || schedule.project}”?`
      ))) {
        return;
      }
      const session = drawer.session;
      const actionSeq = ++composeScheduleActionSeq;
      drawer.actionBusy = `toggle:${scheduleId}`;
      drawer.actionError = "";
      drawer.success = "";
      render();
      focusComposeScheduleClose();
      try {
        const result = await api.multiPost("/node/system/composeSchedules/toggle", {
          id: machineId,
          scheduleId,
          enabled,
          confirm: true
        });
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        const error = actionResultError(
          result,
          t("切换 Compose 计划任务失败", "Unable to toggle the Compose schedule")
        );
        if (error) throw new Error(error);
        drawer.actionBusy = "";
        drawer.actionError = "";
        drawer.success = enabled
          ? t("Compose 计划任务已启用", "Compose schedule enabled")
          : t("Compose 计划任务已停用", "Compose schedule disabled");
        notify?.(drawer.success, "success");
        await loadComposeScheduleList(session, { keepMessage: true });
      } catch (error) {
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        drawer.actionBusy = "";
        drawer.actionError = error?.message || String(error) ||
          t("切换 Compose 计划任务失败", "Unable to toggle the Compose schedule");
        render();
        focusComposeScheduleClose();
      }
    };

    const runComposeScheduleNow = async (scheduleId) => {
      const drawer = activeComposeScheduleDrawer();
      const schedule = drawer?.schedules.find((item) => item.id === scheduleId);
      if (!drawer || !schedule || drawer.loading || drawer.submitting || drawer.actionBusy) {
        return;
      }
      if (!await confirmAction(t(
        `确定立即运行 Compose 计划任务“${schedule.name || schedule.project}”？\n\n将按顺序对 ${Number(schedule.targetCount) || 1} 个目标执行一次“${schedule.action}”，可能短暂中断服务。`,
        `Run Compose schedule “${schedule.name || schedule.project}” now?\n\nThis performs “${schedule.action}” once across ${Number(schedule.targetCount) || 1} target(s) in order and may briefly interrupt services.`
      ))) {
        return;
      }
      const session = drawer.session;
      const actionSeq = ++composeScheduleActionSeq;
      drawer.actionBusy = `run:${scheduleId}`;
      drawer.actionError = "";
      drawer.success = "";
      render();
      focusComposeScheduleClose();
      try {
        const result = await api.multiPost("/node/system/composeSchedules/runNow", {
          id: machineId,
          scheduleId,
          confirm: true
        });
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        const data = composeScheduleResultData(result) || {};
        const responseError = composeScheduleResultError(
          result,
          t("Compose 计划任务执行失败", "Compose schedule failed")
        ) || (data?.ok === false
          ? (data?.error || data?.schedule?.lastError ||
              t("Compose 计划任务执行失败", "Compose schedule failed"))
          : "");
        if (responseError) {
          const failureHistory = data?.history && typeof data.history === "object"
            ? [data.history]
            : null;
          drawer.actionBusy = "";
          drawer.actionError = responseError;
          drawer.success = "";
          drawer.historyScheduleId = scheduleId;
          drawer.history = failureHistory || drawer.history;
          drawer.historyTotal = failureHistory ? 1 : drawer.historyTotal;
          render();
          focusComposeScheduleClose();
          return;
        }
        drawer.actionBusy = "";
        drawer.actionError = "";
        const totalTargets = Number(data?.targetCount) || schedule.targets?.length || 1;
        const succeededTargets = Number(data?.succeededCount) || totalTargets;
        drawer.success = totalTargets > 1
          ? t(
              `Compose 计划任务“${schedule.name || schedule.project}”执行成功（${succeededTargets}/${totalTargets} 个目标）`,
              `Compose schedule “${schedule.name || schedule.project}” completed (${succeededTargets}/${totalTargets} targets)`
            )
          : t(
              `Compose 计划任务“${schedule.name || schedule.project}”执行成功`,
              `Compose schedule “${schedule.name || schedule.project}” completed`
            );
        notify?.(drawer.success, "success");
        store.compose = { ...(store.compose || {}), at: 0 };
        store.services = { ...(store.services || {}), at: 0 };
        await loadComposeScheduleList(session, { keepMessage: true });
        await loadComposeScheduleHistory(session, scheduleId);
      } catch (error) {
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        drawer.actionBusy = "";
        drawer.actionError = error?.message || String(error) ||
          t("Compose 计划任务执行失败", "Compose schedule failed");
        render();
        focusComposeScheduleClose();
      }
    };

    const deleteComposeSchedule = async (scheduleId) => {
      const drawer = activeComposeScheduleDrawer();
      const schedule = drawer?.schedules.find((item) => item.id === scheduleId);
      if (!drawer || !schedule || drawer.loading || drawer.submitting || drawer.actionBusy) {
        return;
      }
      if (!await confirmAction(t(
        `确定删除 Compose 计划任务“${schedule.name || schedule.project}”及其历史？\n\n此操作无法撤销，不会删除远端 Compose 项目或容器。`,
        `Delete Compose schedule “${schedule.name || schedule.project}” and its history?\n\nThis cannot be undone and does not delete the remote Compose project or containers.`
      ))) {
        return;
      }
      const session = drawer.session;
      const actionSeq = ++composeScheduleActionSeq;
      drawer.actionBusy = `delete:${scheduleId}`;
      drawer.actionError = "";
      drawer.success = "";
      render();
      focusComposeScheduleClose();
      try {
        const result = await api.multiPost("/node/system/composeSchedules/delete", {
          id: machineId,
          scheduleId,
          confirm: true
        });
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        const error = actionResultError(
          result,
          t("删除 Compose 计划任务失败", "Unable to delete the Compose schedule")
        );
        if (error) throw new Error(error);
        drawer.actionBusy = "";
        drawer.actionError = "";
        drawer.success = t("Compose 计划任务已删除", "Compose schedule deleted");
        if (drawer.editingId === scheduleId) {
          drawer.editingId = "";
          drawer.form = defaultComposeScheduleForm();
        }
        if (drawer.historyScheduleId === scheduleId) {
          drawer.historyScheduleId = "";
          drawer.history = [];
          drawer.historyTotal = 0;
        }
        notify?.(drawer.success, "success");
        await loadComposeScheduleList(session, { keepMessage: true });
      } catch (error) {
        if (!composeScheduleDrawerActive(session) ||
            actionSeq !== composeScheduleActionSeq ||
            store.composeScheduleDrawer !== drawer) {
          return;
        }
        drawer.actionBusy = "";
        drawer.actionError = error?.message || String(error) ||
          t("删除 Compose 计划任务失败", "Unable to delete the Compose schedule");
        render();
        focusComposeScheduleClose();
      }
    };

    const refreshComposeScheduleHistory = async () => {
      const drawer = activeComposeScheduleDrawer();
      if (!drawer || drawer.historyLoading || drawer.actionBusy ||
          drawer.submitting || drawer.loading) {
        return;
      }
      await loadComposeScheduleHistory(drawer.session, drawer.historyScheduleId || "");
    };

    const containerIdOf = (item) => String(item?.id || item?.name || "");

    const syncContainerSelectionUi = () => {
      const selected = store.containerSelection instanceof Set
        ? store.containerSelection
        : new Set();
      const containers = currentContainers();
      const validIds = new Set(containers.map(containerIdOf).filter(Boolean));
      for (const id of [...selected]) {
        if (!validIds.has(id)) selected.delete(id);
      }
      if (typeof host.querySelectorAll === "function") {
        for (const input of host.querySelectorAll("[data-od-container-select]")) {
          const id = String(input.dataset?.odContainerSelect || "");
          const checked = selected.has(id);
          input.checked = checked;
          input.closest?.(".od-container-card")?.classList.toggle("is-selected", checked);
        }
        const selectAll = host.querySelector?.("[data-od-container-select-all]");
        if (selectAll) {
          selectAll.checked = validIds.size > 0 && selected.size === validIds.size;
          selectAll.indeterminate = selected.size > 0 && selected.size < validIds.size;
        }
        const count = host.querySelector?.("[data-od-container-selected-count]");
        if (count) count.textContent = `已选 ${selected.size} 个`;
        const busy = Boolean(store.containerBatchBusy || store.serviceActionBusy);
        for (const button of host.querySelectorAll("[data-od-container-batch-action]")) {
          button.disabled = busy || selected.size === 0;
        }
        for (const button of host.querySelectorAll("[data-od-container-batch-terminal]")) {
          button.disabled = busy || selected.size === 0;
        }
        for (const button of host.querySelectorAll("[data-od-container-batch-logs]")) {
          button.disabled = busy || selected.size === 0;
        }
      }
    };

    const runContainerBatch = async (action) => {
      if (store.containerBatchBusy || store.serviceActionBusy) return;
      if (!["start", "stop", "restart"].includes(action)) return;
      const containers = currentContainers();
      const validIds = new Set(containers.map(containerIdOf).filter(Boolean));
      const containerIds = [...(store.containerSelection instanceof Set
        ? store.containerSelection
        : [])].filter((id) => validIds.has(id));
      if (!containerIds.length) return;
      const labels = { start: "启动", stop: "停止", restart: "重启" };
      const label = labels[action] || action;
      if (!await confirmAction(`确定批量${label} ${containerIds.length} 个 Docker 容器？`)) return;
      if (store.containerBatchBusy || store.serviceActionBusy) return;
      store.containerBatchBusy = `containerBatch:${action}`;
      store.containerBatchError = "";
      store.containerBatchResult = "";
      render();
      try {
        const result = await api.multiPost("/node/system/containerBatch", {
          id: machineId,
          confirm: true,
          containerIds,
          action
        });
        if (!alive()) return;
        const results = Array.isArray(result?.results) ? result.results : [];
        const succeeded = Number.isFinite(Number(result?.succeeded))
          ? Number(result.succeeded)
          : results.filter((item) => item?.ok).length;
        const failed = Number.isFinite(Number(result?.failed))
          ? Number(result.failed)
          : results.filter((item) => item && item.ok === false).length;
        if (result?.ok === false && !results.length && !failed) {
          throw new Error(result?.error || `批量${label}容器失败`);
        }
        const failedIds = results
          .filter((item) => item && item.ok === false)
          .map((item) => String(item.containerId || ""))
          .filter(Boolean);
        const firstError = results.find((item) => item && item.ok === false)?.error || "";
        store.containerBatchBusy = "";
        if (failed > 0) {
          store.containerSelection = new Set(failedIds);
          store.containerBatchResult = `批量${label}完成：成功 ${succeeded} 个，失败 ${failed} 个${firstError ? `；${firstError}` : ""}`;
          notify?.(store.containerBatchResult, "warning");
        } else {
          store.containerSelection.clear();
          store.containerBatchResult = `已批量${label} ${succeeded} 个容器`;
          notify?.(store.containerBatchResult, "success");
        }
        store.services = { ...(store.services || {}), at: 0 };
        store.compose = { ...(store.compose || {}), at: 0 };
        await load(true);
      } catch (error) {
        if (!alive()) return;
        store.containerBatchBusy = "";
        store.containerBatchError = error?.message || String(error);
        render();
      }
    };

    const openContainerBatchLogs = async () => {
      const selected = store.containerSelection instanceof Set
        ? store.containerSelection
        : new Set();
      const containers = currentContainers().filter((item) =>
        selected.has(containerIdOf(item))
      );
      const chosen = containers.slice(0, 20).map((item) => ({
        containerId: containerIdOf(item),
        containerName: String(item.name || containerIdOf(item))
      })).filter((item) => item.containerId);
      if (!chosen.length) return;
      if (containers.length > chosen.length) {
        notify?.(
          t(`批量日志最多同时读取 20 个容器，已忽略其余 ${containers.length - chosen.length} 个`, `Batch logs load at most 20 containers; ${containers.length - chosen.length} were skipped`),
          "warning"
        );
      }
      const seq = ++batchLogsSeq;
      store.containerBatchLogsOpen = true;
      store.containerBatchLogs = {
        loading: true,
        error: "",
        items: chosen.map((item) => ({
          ...item,
          loading: true,
          logs: "",
          truncated: false,
          error: ""
        }))
      };
      render();
      try {
        const result = await api.multiPost("/node/system/containerLogsBatch", {
          id: machineId,
          containerIds: chosen.map((item) => item.containerId)
        });
        if (!alive() || seq !== batchLogsSeq) return;
        const results = Array.isArray(result?.results) ? result.results : [];
        const byId = new Map(results.map((item) => [String(item?.containerId || ""), item]));
        store.containerBatchLogs = {
          loading: false,
          error: result?.ok === false && !results.length
            ? (result?.error || t("读取批量容器日志失败", "Unable to read batch container logs"))
            : "",
          items: chosen.map((item) => {
            const entry = byId.get(item.containerId);
            const entryError = entry?.ok === false
              ? (entry.error || t("读取日志失败", "Unable to read logs"))
              : (!entry ? t("未返回该容器日志", "No logs returned for this container") : "");
            return {
              ...item,
              loading: false,
              logs: String(entry?.logs || ""),
              truncated: Boolean(entry?.truncated),
              error: entryError
            };
          })
        };
      } catch (error) {
        if (!alive() || seq !== batchLogsSeq) return;
        store.containerBatchLogs = {
          loading: false,
          error: error?.message || String(error) || t("读取批量容器日志失败", "Unable to read batch container logs"),
          items: chosen.map((item) => ({
            ...item,
            loading: false,
            logs: "",
            truncated: false,
            error: ""
          }))
        };
      }
      render();
      host.querySelector("button[data-od-container-batch-log-close]")?.focus?.();
    };

    const closeContainerBatchLogs = () => {
      batchLogsSeq += 1;
      store.containerBatchLogsOpen = false;
      store.containerBatchLogs = null;
      render();
      const trigger = host.querySelector?.("[data-od-container-batch-logs]");
      trigger?.focus?.();
    };

    const runComposeBatch = async (action) => {
      if (store.composeBatchBusy || store.composeActionBusy) return;
      if (!["start", "stop", "restart", "up", "pull", "build", "recreate"].includes(action)) {
        return;
      }
      const selected = store.composeSelection instanceof Set
        ? store.composeSelection
        : new Set();
      const projects = currentComposeProjects()
        .filter((item) => selected.has(String(item?.name || "")))
        .map((item) => ({
          project: String(item.name || ""),
          configFiles: Array.isArray(item.configFiles)
            ? item.configFiles.map(String).filter(Boolean)
            : []
        }))
        .filter((item) => item.project && item.configFiles.length);
      if (!projects.length) return;
      const labels = {
        start: "启动",
        stop: "停止",
        restart: "重启",
        up: "启动项目",
        pull: "拉取镜像",
        build: "构建镜像",
        recreate: "强制重建"
      };
      const label = labels[action] || action;
      const confirmMessage = action === "build"
        ? `确定批量构建 ${projects.length} 个 Compose 项目的镜像？\n\n构建过程可能下载基础镜像或依赖。`
        : action === "recreate"
          ? `确定批量强制重建 ${projects.length} 个 Compose 项目？\n\n现有容器会被重新创建，可能出现短暂服务中断。`
          : `确定批量${label} ${projects.length} 个 Compose 项目？`;
      if (!await confirmAction(confirmMessage)) return;
      if (store.composeBatchBusy || store.composeActionBusy) return;
      store.composeBatchBusy = `composeBatch:${action}`;
      store.composeBatchError = "";
      store.composeBatchResult = "";
      render();
      try {
        const result = await api.multiPost("/node/system/composeBatch", {
          id: machineId,
          confirm: true,
          projects,
          action
        });
        if (!alive()) return;
        const results = Array.isArray(result?.results) ? result.results : [];
        const succeeded = Number.isFinite(Number(result?.succeeded))
          ? Number(result.succeeded)
          : results.filter((item) => item?.ok).length;
        const failed = Number.isFinite(Number(result?.failed))
          ? Number(result.failed)
          : results.filter((item) => item && item.ok === false).length;
        if (result?.ok === false && !results.length && !failed) {
          throw new Error(result?.error || `批量${label} Compose 项目失败`);
        }
        const failedNames = results
          .filter((item) => item && item.ok === false)
          .map((item) => String(item.project || ""))
          .filter(Boolean);
        const firstError = results.find((item) => item && item.ok === false)?.error || "";
        store.composeBatchBusy = "";
        if (failed > 0) {
          store.composeSelection = new Set(failedNames);
          store.composeBatchResult = `批量${label}完成：成功 ${succeeded} 个项目，失败 ${failed} 个${firstError ? `；${firstError}` : ""}`;
          notify?.(store.composeBatchResult, "warning");
        } else {
          store.composeSelection.clear();
          store.composeBatchResult = `已批量${label} ${succeeded} 个 Compose 项目`;
          notify?.(store.composeBatchResult, "success");
        }
        store.compose = { ...(store.compose || {}), at: 0 };
        store.services = { ...(store.services || {}), at: 0 };
        await load(true);
      } catch (error) {
        if (!alive()) return;
        store.composeBatchBusy = "";
        store.composeBatchError = error?.message || String(error);
        render();
      }
    };

    const runComposeAction = async (projectItem, action) => {
      if (store.composeActionBusy || !projectItem) return;
      const project = String(projectItem.name || "").trim();
      const configFiles = Array.isArray(projectItem.configFiles)
        ? projectItem.configFiles.map(String).filter(Boolean)
        : [];
      if (!project || !configFiles.length) {
        store.composeActionError = "Compose 项目缺少名称或配置文件路径";
        render();
        return;
      }
      const labels = {
        start: "启动",
        stop: "停止",
        restart: "重启",
        up: "启动项目",
        down: "停止并移除",
        pull: "拉取镜像",
        build: "构建镜像",
        recreate: "强制重建"
      };
      const label = labels[action] || action;
      const confirmMessage = action === "down"
        ? `确定停止并移除 Compose 项目 ${project}？\n\n该操作会移除项目容器与网络（默认保留数据卷），请确认已备份重要数据。`
        : action === "build"
          ? `确定构建 Compose 项目 ${project} 的镜像？\n\n构建过程会读取项目配置并可能下载基础镜像或依赖。`
          : action === "recreate"
            ? `确定强制重建 Compose 项目 ${project} 的所有容器？\n\n现有容器会被重新创建，短暂服务中断可能出现。`
            : `确定对 Compose 项目 ${project} 执行“${label}”？`;
      if (!await confirmAction(confirmMessage)) return;
      if (store.composeActionBusy) return;
      store.composeActionBusy = `compose:${project}:${action}`;
      store.composeActionError = "";
      store.composeActionResult = "";
      render();
      try {
        const result = await api.multiPost("/node/system/composeAction", {
          id: machineId,
          confirm: true,
          project,
          configFiles,
          action
        });
        if (!alive()) return;
        const error = actionResultError(result, "Compose 操作失败");
        if (error) throw new Error(error);
        store.composeActionBusy = "";
        store.composeActionResult = `Compose 项目 ${project} 已${label}`;
        notify?.(store.composeActionResult, "success");
        store.compose = { ...(store.compose || {}), at: 0 };
        store.services = { ...(store.services || {}), at: 0 };
        await load(true);
      } catch (error) {
        if (!alive()) return;
        store.composeActionBusy = "";
        store.composeActionError = error?.message || String(error);
        render();
      }
    };

    const openContainerLogs = async (containerId, containerName = "") => {
      if (!containerId) return;
      const seq = ++logsSeq;
      store.containerLogsReturnId = containerId;
      store.containerLogsOpen = true;
      store.containerLogs = {
        containerId,
        containerName: containerName || containerId,
        loading: true,
        error: "",
        logs: "",
        truncated: false
      };
      render();
      try {
        const result = await api.multiPost("/node/system/containerLogs", {
          id: machineId,
          containerId,
          tail: 200
        });
        if (!alive() || seq !== logsSeq) return;
        const error = actionResultError(result, "读取容器日志失败");
        if (error) throw new Error(error);
        store.containerLogs = {
          containerId,
          containerName: containerName || containerId,
          loading: false,
          error: "",
          logs: String(result?.logs || ""),
          truncated: Boolean(result?.truncated)
        };
      } catch (error) {
        if (!alive() || seq !== logsSeq) return;
        store.containerLogs = {
          containerId,
          containerName: containerName || containerId,
          loading: false,
          error: error?.message || String(error),
          logs: "",
          truncated: false
        };
      }
      render();
      host.querySelector("button[data-od-container-log-close]")?.focus?.();
    };

    const closeContainerLogs = () => {
      const returnId = String(store.containerLogsReturnId || "");
      logsSeq += 1;
      store.containerLogsOpen = false;
      store.containerLogs = null;
      store.containerLogsReturnId = "";
      render();
      if (returnId) {
        const trigger = [...host.querySelectorAll("[data-od-container-logs]")]
          .find((node) => node.dataset.odContainerLogs === returnId);
        trigger?.focus?.();
      }
    };

    const openContainerDetail = async (containerId, containerName = "") => {
      if (!containerId) return;
      const seq = ++detailSeq;
      store.containerDetailReturnId = containerId;
      store.containerDetailOpen = true;
      store.containerDetail = {
        containerId,
        containerName: containerName || containerId,
        loading: true,
        error: "",
        data: null
      };
      render();
      try {
        const result = await api.multiPost("/node/system/containerInspect", {
          id: machineId,
          containerId
        });
        if (!alive() || seq !== detailSeq) return;
        const error = actionResultError(result, "读取容器详情失败");
        if (error) throw new Error(error);
        store.containerDetail = {
          containerId,
          containerName: containerName || result?.name || containerId,
          loading: false,
          error: "",
          data: result || {}
        };
      } catch (error) {
        if (!alive() || seq !== detailSeq) return;
        store.containerDetail = {
          containerId,
          containerName: containerName || containerId,
          loading: false,
          error: error?.message || String(error),
          data: null
        };
      }
      render();
      host.querySelector("button[data-od-container-detail-close]")?.focus?.();
    };

    const closeContainerDetail = () => {
      const returnId = String(store.containerDetailReturnId || "");
      detailSeq += 1;
      store.containerDetailOpen = false;
      store.containerDetail = null;
      store.containerDetailReturnId = "";
      render();
      if (returnId) {
        const trigger = [...host.querySelectorAll("[data-od-container-inspect]")]
          .find((node) => node.dataset.odContainerInspect === returnId);
        trigger?.focus?.();
      }
    };

    const filteredRunning = () => {
      const keyword = String(store.serviceFilter || "").trim().toLowerCase();
      const running = store.services?.data?.running || [];
      if (!keyword) return running;
      return running.filter((item) =>
        `${item.unit} ${item.description} ${item.active} ${item.sub}`.toLowerCase().includes(keyword)
      );
    };

    const serviceActionButtons = (item, failed = false) => {
      const busy = Boolean(store.serviceActionBusy);
      const actions = failed ? ["start", "restart"] : ["stop", "restart"];
      const labels = { start: "启动", stop: "停止", restart: "重启" };
      return `<div class="od-row-actions">${actions.map((action) => `<button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-service-action="${action}" data-od-service-unit="${attr(item.unit)}" ${busy ? "disabled" : ""}>${escapeHtml(labels[action])}</button>`).join("")}<button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-service-detail="${attr(item.unit)}">${icon("info", 11)} ${t("详情", "Details")}</button></div>`;
    };

    const containerActionButtons = (item) => {
      const busy = Boolean(store.serviceActionBusy || store.containerBatchBusy);
      const running = /^up\b/i.test(String(item.status || ""));
      const actions = running ? ["stop", "restart"] : ["start", "restart"];
      const labels = { start: "启动", stop: "停止", restart: "重启" };
      const containerId = String(item.id || item.name || "");
      return `<div class="od-row-actions">${actions.map((action) => `<button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-container-action="${action}" data-od-container-id="${attr(containerId)}" data-od-container-name="${attr(item.name || containerId)}" ${busy ? "disabled" : ""}>${escapeHtml(labels[action])}</button>`).join("")}<button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-container-logs="${attr(containerId)}" data-od-container-name="${attr(item.name || containerId)}" ${busy ? "disabled" : ""}>${icon("file", 11)} 日志</button><button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-container-inspect="${attr(containerId)}" data-od-container-name="${attr(item.name || containerId)}" ${busy ? "disabled" : ""}>${icon("info", 11)} 详情</button><button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-container-terminal="${attr(containerId)}" data-od-container-name="${attr(item.name || containerId)}" ${busy ? "disabled" : ""}>${icon("terminal", 11)} 终端</button></div>`;
    };

    const composeActionButtons = (item) => {
      const busy = Boolean(store.composeActionBusy);
      const project = String(item.name || "");
      const hasConfig = Array.isArray(item.configFiles) && item.configFiles.length > 0;
      const disabled = busy || !hasConfig;
      const snapshotBusy = Boolean(
        store.composeSnapshotDrawer?.creating ||
        store.composeSnapshotDrawer?.restoring
      );
      const actions = [
        ["start", "启动"],
        ["stop", "停止"],
        ["restart", "重启"],
        ["up", "启动项目"],
        ["down", "停止并移除"],
        ["pull", "拉取"],
        ["build", "构建"],
        ["recreate", "重建"]
      ];
      return `<div class="od-row-actions od-compose-actions">${actions.map(([action, label]) =>
        `<button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-action="${action}" data-od-compose-project="${attr(project)}" ${disabled ? "disabled" : ""} title="${attr(hasConfig ? `${label} ${project}` : "缺少 Compose 配置文件路径")}">${escapeHtml(label)}</button>`
      ).join("")}<button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-snapshots="${attr(project)}" data-od-compose-project="${attr(project)}" ${disabled || snapshotBusy ? "disabled" : ""} title="${attr(hasConfig ? t(`配置快照与回滚 ${project}`, `Configuration snapshots and rollback: ${project}`) : t("缺少 Compose 配置文件路径", "Missing Compose configuration paths"))}">${icon("layers", 11)} ${escapeHtml(t("配置快照/回滚", "Config snapshots / rollback"))}</button></div>`;
    };

    const renderContainerLogsDrawer = () => {
      if (!store.containerLogsOpen || !store.containerLogs) return "";
      const current = store.containerLogs;
      return `<div class="od-sys-drawer-backdrop" data-od-container-log-close></div>
        <aside class="od-sys-log-drawer" role="dialog" aria-modal="true" aria-label="${attr(`容器日志 ${current.containerName || current.containerId}`)}" tabindex="-1">
          <header class="od-sys-log-drawer-head">
            <div>
              <span class="od-pane-eyebrow">CONTAINER LOGS</span>
              <strong>${escapeHtml(current.containerName || current.containerId)}</strong>
              <small>${escapeHtml(current.containerId)} · 最近 200 行</small>
            </div>
            <button class="od-icon-tool" type="button" data-od-container-log-close aria-label="关闭容器日志">${icon("x", 13)}</button>
          </header>
          <div class="od-sys-log-drawer-body">
            ${current.loading
              ? loadingMarkup("正在读取容器日志…")
              : current.error
                ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(current.error)}</div>`
                : `${current.truncated ? `<div class="od-sys-inline-warning">${icon("info", 13)} 日志已按安全上限截断。</div>` : ""}<pre>${escapeHtml(current.logs || "（无日志输出）")}</pre>`}
          </div>
        </aside>`;
    };

    const renderContainerBatchLogsDrawer = () => {
      if (!store.containerBatchLogsOpen || !store.containerBatchLogs) return "";
      const current = store.containerBatchLogs;
      const items = Array.isArray(current.items) ? current.items : [];
      return `<div class="od-sys-drawer-backdrop" data-od-container-batch-log-close></div>
        <aside class="od-sys-log-drawer od-container-batch-logs-drawer" role="dialog" aria-modal="true" aria-label="批量容器日志" tabindex="-1" data-od-container-batch-logs-drawer>
          <header class="od-sys-log-drawer-head">
            <div>
              <span class="od-pane-eyebrow">BATCH CONTAINER LOGS</span>
              <strong>批量容器日志</strong>
              <small>${escapeHtml(items.length)} 个容器 · 每个容器最近 200 行</small>
            </div>
            <button class="od-icon-tool" type="button" data-od-container-batch-log-close aria-label="关闭批量容器日志">${icon("x", 13)}</button>
          </header>
          <div class="od-sys-log-drawer-body">
            ${current.loading
              ? loadingMarkup("正在读取所选容器日志…")
              : current.error
                ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(current.error)}</div>`
                : `<div class="od-batch-log-list">${items.map((item) => `<section class="od-batch-log-card">
                    <header>
                      <div>
                        <strong>${escapeHtml(item.containerName || item.containerId)}</strong>
                        <small>${escapeHtml(item.containerId)}</small>
                      </div>
                      ${item.loading ? `<span class="tfiles-spinner is-small"></span>` : item.error ? `<span class="od-sys-pill is-danger">失败</span>` : item.truncated ? `<span class="od-sys-pill is-warning">已截断</span>` : ""}
                    </header>
                    ${item.error
                      ? `<div class="od-sys-inline-warning is-error">${icon("warning", 12)} ${escapeHtml(item.error)}</div>`
                      : `<pre>${escapeHtml(item.logs || "（无日志输出）")}</pre>`}
                  </section>`).join("")}</div>`}
          </div>
        </aside>`;
    };

    const renderContainerDetailDrawer = () => {
      if (!store.containerDetailOpen || !store.containerDetail) return "";
      const current = store.containerDetail;
      const data = current.data || {};
      const rows = [
        ["名称", data.name || current.containerName || current.containerId],
        ["状态", data.status || "—"],
        ["运行中", data.running === true ? "是" : data.running === false ? "否" : "—"],
        ["镜像", data.image || "—"],
        ["重启次数", data.restartCount ?? "—"],
        ["重启策略", data.restartPolicy || "—"],
        ["容器 IP", data.ipAddress || "—"],
        ["工作目录", data.workingDir || "—"],
        ["启动时间", data.startedAt || "—"],
        ["结束时间", data.finishedAt || "—"]
      ];
      return `<div class="od-sys-drawer-backdrop" data-od-container-detail-close></div>
        <aside class="od-sys-log-drawer od-container-detail-drawer" role="dialog" aria-modal="true" aria-label="${attr(`容器详情 ${current.containerName || current.containerId}`)}" tabindex="-1">
          <header class="od-sys-log-drawer-head">
            <div>
              <span class="od-pane-eyebrow">CONTAINER INSPECT</span>
              <strong>${escapeHtml(current.containerName || current.containerId)}</strong>
              <small>${escapeHtml(current.containerId)} · 只读详情</small>
            </div>
            <button class="od-icon-tool" type="button" data-od-container-detail-close aria-label="关闭容器详情">${icon("x", 13)}</button>
          </header>
          <div class="od-sys-log-drawer-body">
            ${current.loading
              ? loadingMarkup("正在读取容器详情…")
              : current.error
                ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(current.error)}</div>`
                : `<div class="od-container-detail-list">${rows.map(([label, value]) =>
                    `<div><span>${escapeHtml(label)}</span><strong>${escapeHtml(value)}</strong></div>`
                  ).join("")}</div>`}
          </div>
        </aside>`;
    };

    const renderServiceDetailDrawer = () => {
      const item = store.serviceDetail;
      if (!item || !item.unit) return "";
      const rows = [
        [t("服务单元", "Service unit"), item.unit],
        [t("描述", "Description"), item.description || "—"],
        [t("活跃状态", "Active state"), item.active || "—"],
        [t("子状态", "Sub state"), item.sub || "—"],
        [t("加载状态", "Load state"), item.load || "—"],
        [t("来源", "Source"), item.failed ? "systemctl --failed" : "systemctl list-units"],
        [t("说明", "Note"), t("启停/重启操作会先确认，并在当前节点的 SSH 连接上执行。", "Start/stop/restart requires confirmation and runs over the current node SSH connection.")]
      ];
      return `<div class="od-sys-drawer-backdrop" data-od-service-detail-close></div>
        <aside class="od-sys-log-drawer od-service-detail-drawer" role="dialog" aria-modal="true" aria-label="${attr(`${t("服务详情", "Service details")} ${item.unit}`)}" tabindex="-1">
          <header class="od-sys-log-drawer-head">
            <div>
              <span class="od-pane-eyebrow">SERVICE DETAILS</span>
              <strong>${escapeHtml(item.unit)}</strong>
              <small>${escapeHtml(item.active || "—")} · ${escapeHtml(item.sub || "—")}</small>
            </div>
            <button class="od-icon-tool" type="button" data-od-service-detail-close aria-label="${attr(t("关闭服务详情", "Close service details"))}">${icon("x", 13)}</button>
          </header>
          <div class="od-sys-log-drawer-body">
            <div class="od-container-detail-list">${rows.map(([label, value]) =>
              `<div><span>${escapeHtml(label)}</span><strong>${escapeHtml(value)}</strong></div>`
            ).join("")}</div>
          </div>
        </aside>`;
    };

    const renderListenerDetailDrawer = () => {
      const item = store.listenerDetail;
      if (!item) return "";
      const address = String(item.address || "—");
      const exposure = address === "0.0.0.0" || address === "::" || address === "*"
        ? t("所有网络接口", "All network interfaces")
        : address === "127.0.0.1" || address === "::1"
          ? t("仅本机回环", "Loopback only")
          : t("指定地址", "Specific address");
      const rows = [
        [t("监听端口", "Port"), String(item.port ?? "—")],
        [t("协议", "Protocol"), String(item.protocol || "—").toUpperCase()],
        [t("监听地址", "Listen address"), address],
        [t("状态", "State"), item.state || "—"],
        [t("进程", "Process"), item.process || "—"],
        [t("暴露范围", "Exposure"), exposure],
        [t("端点", "Endpoint"), `${address}:${item.port ?? "—"}`]
      ];
      return `<div class="od-sys-drawer-backdrop" data-od-listener-detail-close></div>
        <aside class="od-sys-log-drawer od-listener-detail-drawer" role="dialog" aria-modal="true" aria-label="${attr(`${t("端口详情", "Port details")} ${item.port}`)}" tabindex="-1">
          <header class="od-sys-log-drawer-head">
            <div>
              <span class="od-pane-eyebrow">LISTENER DETAILS</span>
              <strong>${escapeHtml(item.port)} / ${escapeHtml(String(item.protocol || "—").toUpperCase())}</strong>
              <small>${escapeHtml(exposure)}</small>
            </div>
            <button class="od-icon-tool" type="button" data-od-listener-detail-close aria-label="${attr(t("关闭端口详情", "Close port details"))}">${icon("x", 13)}</button>
          </header>
          <div class="od-sys-log-drawer-body">
            <div class="od-container-detail-list">${rows.map(([label, value]) =>
              `<div><span>${escapeHtml(label)}</span><strong>${escapeHtml(value)}</strong></div>`
            ).join("")}</div>
          </div>
        </aside>`;
    };

    const renderComposeSnapshotDrawer = () => {
      const drawer = activeComposeSnapshotDrawer();
      if (!drawer) return "";
      const busy = Boolean(
        drawer.loading ||
        drawer.creating ||
        drawer.restoring ||
        drawer.diffLoading
      );
      const mutationBusy = Boolean(drawer.creating || drawer.restoring);
      const items = Array.isArray(drawer.items) ? drawer.items : [];
      const selectedId = String(drawer.selectedId || "");
      const selected = items.find((item) => item.snapshotId === selectedId) || null;
      const kindLabel = (item) => String(item?.kind || "") === "pre-restore"
        ? t("恢复前自动快照", "Automatic pre-restore")
        : t("手动快照", "Manual snapshot");
      const snapshotTime = (item) => {
        const raw = Number(item?.createdAt || 0);
        return raw > 0 && raw < 1e12 ? raw * 1000 : raw;
      };
      const listMarkup = drawer.loading && !items.length
        ? loadingMarkup(t("正在读取 Compose 配置快照…", "Loading Compose configuration snapshots…"))
        : drawer.error && !items.length
          ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(drawer.error)}</div>`
          : items.length
            ? `<div class="od-compose-snapshot-list" role="radiogroup" aria-label="${attr(t("Compose 配置快照", "Compose configuration snapshots"))}">${items.map((item) => {
                const id = String(item.snapshotId || "");
                const checked = id === selectedId;
                const hash = String(item.hash || item.contentHash || "");
                const fileCount = Number(item.fileCount || (Array.isArray(item.files) ? item.files.length : 0));
                const sizeBytes = Number(item.sizeBytes ?? item.totalBytes ?? 0);
                return `<label class="od-compose-snapshot-item ${checked ? "is-selected" : ""}">
                  <input type="radio" name="od-compose-snapshot-select" value="${attr(id)}" data-od-compose-snapshot-select="${attr(id)}" ${checked ? "checked" : ""} ${busy ? "disabled" : ""} aria-label="${attr(t(`选择快照 ${id}`, `Select snapshot ${id}`))}">
                  <span class="od-compose-snapshot-copy">
                    <span class="od-compose-snapshot-line">
                      <strong>${escapeHtml(formatDate(snapshotTime(item)))}</strong>
                      <span class="od-sys-pill ${item.kind === "pre-restore" ? "is-warning" : "is-success"}">${escapeHtml(kindLabel(item))}</span>
                    </span>
                    <code title="${attr(hash || t("无哈希", "No hash"))}">${escapeHtml(hash || "—")}</code>
                    <small>${escapeHtml(id)} · ${escapeHtml(t(`${fileCount} 个文件`, `${fileCount} file(s)`))} · ${escapeHtml(formatBytes(sizeBytes))}</small>
                  </span>
                </label>`;
              }).join("")}</div>`
            : `<div class="od-sys-empty">${icon("layers", 22)}<strong>${escapeHtml(t("暂无配置快照", "No configuration snapshots yet"))}</strong><span>${escapeHtml(t("创建快照后，可在这里查看差异并确认恢复。", "Create a snapshot to review differences and restore it here."))}</span></div>`;
      const renderDiff = () => {
        if (drawer.diffLoading) {
          return `<section class="od-compose-snapshot-diff">${loadingMarkup(t("正在计算当前配置与快照的差异…", "Comparing current configuration with the snapshot…"))}</section>`;
        }
        if (drawer.diffError) {
          return `<section class="od-compose-snapshot-diff"><div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(drawer.diffError)}</div></section>`;
        }
        if (!drawer.diff) return "";
        const diff = drawer.diff;
        const files = Array.isArray(diff.files) ? diff.files : [];
        const summary = diff.summary || {};
        if (diff.noChanges || (!diff.hasChanges && !files.length)) {
          return `<section class="od-compose-snapshot-diff">
            <div class="od-compose-snapshot-no-diff">${icon("check", 16)}<div><strong>${escapeHtml(t("当前配置与所选快照一致", "Current configuration matches the selected snapshot"))}</strong><span>${escapeHtml(t("没有需要恢复的文件差异。", "There are no file differences to restore."))}</span></div></div>
          </section>`;
        }
        const statusLabels = {
          added: t("恢复后新增", "Added by restore"),
          changed: t("内容变更", "Changed"),
          removed: t("仅当前配置存在", "Only in current configuration")
        };
        const added = Number(summary.added || files.filter((item) => item.status === "added").length);
        const changed = Number(summary.changed || files.filter((item) => item.status === "changed").length);
        const removed = Number(summary.removed || files.filter((item) => item.status === "removed").length);
        return `<section class="od-compose-snapshot-diff">
          <div class="od-compose-snapshot-diff-head">
            <div>
              <strong>${escapeHtml(t("恢复差异预览", "Restore difference preview"))}</strong>
              <small>${escapeHtml(t(`当前配置 → 所选快照 · 变更 ${changed} · 新增 ${added} · 移除 ${removed}`, `Current → selected snapshot · changed ${changed} · added ${added} · removed ${removed}`))}</small>
            </div>
            ${diff.truncated ? `<span class="od-sys-pill is-warning">${escapeHtml(t("已按上限截断", "Truncated at safety limits"))}</span>` : ""}
          </div>
          ${diff.truncated ? `<div class="od-sys-inline-warning">${icon("info", 13)} ${escapeHtml(t("差异内容较大，已按大小与行数上限截断。", "The diff is large and has been truncated to byte and line limits."))}</div>` : ""}
          <div class="od-compose-diff-list">${files.map((file) => {
            const status = ["added", "changed", "removed"].includes(file.status) ? file.status : "changed";
            const statusLabel = status === "removed"
              ? (file.snapshotTracked === true
                  ? t("恢复后移除", "Removed by restore")
                  : statusLabels[status])
              : statusLabels[status];
            const currentHash = String(file.currentSha256 || "");
            const snapshotHash = String(file.snapshotSha256 || "");
            return `<article class="od-compose-diff-card is-${attr(status)}">
              <header>
                <div>
                  <strong>${escapeHtml(file.path || "—")}</strong>
                  <small>${escapeHtml(t(
                    `当前 ${currentHash ? currentHash.slice(0, 12) : "—"} → 快照 ${snapshotHash ? snapshotHash.slice(0, 12) : "—"}`,
                    `Current ${currentHash ? currentHash.slice(0, 12) : "—"} → snapshot ${snapshotHash ? snapshotHash.slice(0, 12) : "—"}`
                  ))}</small>
                </div>
                <span class="od-sys-pill ${status === "added" ? "is-success" : status === "removed" ? "is-danger" : "is-warning"}">${escapeHtml(statusLabel)}</span>
              </header>
              ${file.truncated ? `<div class="od-sys-inline-warning">${icon("info", 12)} ${escapeHtml(t("此文件差异已按上限截断。", "This file diff was truncated at the safety limit."))}</div>` : ""}
              <pre tabindex="0">${escapeHtml(file.diff || file.unifiedDiff || (file.truncated
                ? t("差异超出总预览上限，未展示正文。", "The diff exceeded the total preview limit and no body was rendered.")
                : t("（仅权限或元数据发生变化）", "(Only permissions or metadata changed)")))}</pre>
            </article>`;
          }).join("")}</div>
        </section>`;
      };
      return `<div class="od-sys-drawer-backdrop" data-od-compose-snapshot-close></div>
        <aside class="od-sys-log-drawer od-compose-snapshot-drawer" role="dialog" aria-modal="true" aria-label="${attr(t(`Compose 配置快照与回滚 ${drawer.project}`, `Compose configuration snapshots and rollback: ${drawer.project}`))}" tabindex="-1" data-od-compose-snapshot-drawer>
          <header class="od-sys-log-drawer-head">
            <div>
              <span class="od-pane-eyebrow">COMPOSE CONFIG SNAPSHOTS</span>
              <strong>${escapeHtml(t(`配置快照 / 回滚 · ${drawer.project}`, `Config snapshots / rollback · ${drawer.project}`))}</strong>
              <small>${escapeHtml(t(`${drawer.configFiles.length} 个受控配置文件 · 恢复前自动快照`, `${drawer.configFiles.length} controlled config file(s) · automatic pre-restore snapshot`))}</small>
            </div>
            <button class="od-icon-tool" type="button" data-od-compose-snapshot-close ${drawer.restoring ? "disabled" : ""} aria-label="${attr(t("关闭 Compose 配置快照", "Close Compose configuration snapshots"))}">${icon("x", 13)}</button>
          </header>
          <div class="od-sys-log-drawer-body od-compose-snapshot-body">
            <div class="od-compose-snapshot-toolbar">
              <button class="od-btn od-btn-primary od-btn-sm" type="button" data-od-compose-snapshot-create ${busy ? "disabled" : ""}>${icon("plus", 12)} ${escapeHtml(drawer.creating ? t("创建中…", "Creating…") : t("创建快照", "Create snapshot"))}</button>
              <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-snapshot-refresh ${busy ? "disabled" : ""}>${icon("refresh", 12)} ${escapeHtml(drawer.loading ? t("读取中…", "Loading…") : t("刷新", "Refresh"))}</button>
              <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-snapshot-diff ${busy || !selected ? "disabled" : ""}>${icon("file", 12)} ${escapeHtml(drawer.diffLoading ? t("对比中…", "Comparing…") : t("查看差异", "View differences"))}</button>
              <button class="od-btn od-btn-danger-ghost od-btn-sm" type="button" data-od-compose-snapshot-restore ${busy || !selected ? "disabled" : ""}>${icon("warning", 12)} ${escapeHtml(drawer.restoring ? t("恢复中…", "Restoring…") : t("确认恢复", "Restore"))}</button>
            </div>
            ${drawer.actionError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(drawer.actionError)}</div>` : ""}
            ${drawer.success ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(drawer.success)}</div>` : ""}
            ${drawer.error && items.length ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(drawer.error)}</div>` : ""}
            ${drawer.loading && items.length ? `<div class="od-compose-snapshot-refreshing"><span class="tfiles-spinner is-small"></span> ${escapeHtml(t("正在刷新快照列表…", "Refreshing snapshots…"))}</div>` : ""}
            ${listMarkup}
            ${selected ? `<div class="od-compose-snapshot-selected">${escapeHtml(t("当前选择", "Selected"))}：<code>${escapeHtml(selected.snapshotId)}</code></div>` : ""}
            ${renderDiff()}
            <p class="od-compose-snapshot-note">${escapeHtml(t("快照保存在远端受控目录并使用严格权限。创建与恢复均需确认；恢复失败时会尝试回滚并报告结果。", "Snapshots stay in a controlled remote directory with strict permissions. Create and restore require confirmation; failed restores attempt rollback and report the outcome."))}</p>
          </div>
        </aside>`;
    };

    const renderComposeScheduleDrawer = () => {
      const drawer = activeComposeScheduleDrawer();
      if (!drawer) return "";
      const schedules = Array.isArray(drawer.schedules) ? drawer.schedules : [];
      const form = drawer.form || defaultComposeScheduleForm();
      const nodes = composeScheduleNodeOptions(drawer);
      const nodesById = new Map(nodes.map((node) => [node.id, node]));
      const formTargets = Array.isArray(form.targets) && form.targets.length
        ? form.targets
        : [{
            nodeId: machineId,
            project: form.project,
            configFiles: Array.isArray(form.configFiles) ? form.configFiles : []
          }];
      const primaryTarget = formTargets[0] || {
        nodeId: machineId,
        project: form.project,
        configFiles: []
      };
      const extraTargets = formTargets.slice(1);
      const projects = composeScheduleResolvedProjects();
      const selectedProject = projects.find((item) => item.name === form.project);
      const formFiles = Array.isArray(form.configFiles) && form.configFiles.length
        ? form.configFiles
        : (selectedProject?.configFiles || []);
      const editing = Boolean(drawer.editingId);
      const mutationBusy = Boolean(
        drawer.submitting || drawer.actionBusy || drawer.exportBusy ||
        drawer.importBusy
      );
      const historyFilter = String(drawer.historyScheduleId || "");
      const actionLabels = {
        start: t("启动", "Start"),
        stop: t("停止", "Stop"),
        restart: t("重启", "Restart"),
        up: t("启动项目", "Bring up"),
        pull: t("拉取镜像", "Pull"),
        build: t("构建镜像", "Build"),
        recreate: t("强制重建", "Recreate")
      };
      const statusLabel = (schedule) => {
        if (schedule.running) return `<span class="od-sys-pill is-warning">${escapeHtml(t("执行中", "Running"))}</span>`;
        if (schedule.lastStatus === "success") return `<span class="od-sys-pill is-success">${escapeHtml(t("上次成功", "Last run OK"))}</span>`;
        if (schedule.lastStatus === "failed") return `<span class="od-sys-pill is-danger">${escapeHtml(t("上次失败", "Last run failed"))}</span>`;
        return `<span class="od-sys-pill is-muted">${escapeHtml(t("尚未运行", "Not run yet"))}</span>`;
      };
      const scheduleRows = schedules.map((schedule) => {
        const busyFor = (key) => mutationBusy || drawer.loading
          ? "disabled"
          : "";
        const historySelected = historyFilter === schedule.id;
        const scheduleTargets = Array.isArray(schedule.targets) ? schedule.targets : [];
        const targetCount = Number(schedule.targetCount) ||
          (scheduleTargets.length || 1);
        const targetSummary = scheduleTargets
          .map((target) =>
            target.nodeName || nodesById.get(String(target.nodeId))?.name || target.nodeId
          )
          .slice(0, 3)
          .join(" → ");
        const dependencyLinks = [];
        scheduleTargets.forEach((target) => {
          const targetLabel = `${target.nodeName || nodesById.get(String(target.nodeId))?.name || target.nodeId}/${target.project || "—"}`;
          for (const dependencyKey of Array.isArray(target.dependsOn) ? target.dependsOn : []) {
            const dependency = scheduleTargets.find((item) =>
              composeScheduleTargetKey(item) === String(dependencyKey)
            );
            const dependencyLabel = dependency
              ? `${dependency.nodeName || nodesById.get(String(dependency.nodeId))?.name || dependency.nodeId}/${dependency.project || "—"}`
              : String(dependencyKey);
            dependencyLinks.push(`${dependencyLabel} → ${targetLabel}`);
          }
        });
        const dependencySummary = dependencyLinks.length
          ? `<small class="od-compose-schedule-sub od-compose-schedule-dep-summary-line">${icon("layers", 10)} ${escapeHtml(t(
              `依赖 ${dependencyLinks.length} 项：${dependencyLinks.slice(0, 2).join(" · ")}${dependencyLinks.length > 2 ? " …" : ""}`,
              `Dependencies (${dependencyLinks.length}): ${dependencyLinks.slice(0, 2).join(" · ")}${dependencyLinks.length > 2 ? " …" : ""}`
            ))}</small>`
          : "";
        return `<tr class="${historySelected ? "is-selected" : ""}">
          <td>
            <strong>${escapeHtml(schedule.name || schedule.project)}</strong>
            <small class="od-compose-schedule-sub">${escapeHtml(schedule.project)}${targetCount > 1 ? ` · ${escapeHtml(t(`${targetCount} 个目标`, `${targetCount} targets`))}` : ""} · ${escapeHtml(actionLabels[schedule.action] || schedule.action)}</small>
            ${targetCount > 1 ? `<small class="od-compose-schedule-sub">${escapeHtml(targetSummary)}${targetCount > 3 ? " …" : ""} · ${escapeHtml(schedule.failurePolicy === "continue" ? t("失败后继续", "Continue on failure") : t("失败即停止", "Stop on failure"))}</small>` : ""}
            ${dependencySummary}
          </td>
          <td><span class="od-sys-pill ${schedule.enabled ? "is-success" : "is-muted"}">${escapeHtml(schedule.enabled ? t("已启用", "Enabled") : t("已停用", "Disabled"))}</span></td>
          <td><code>${escapeHtml(schedule.intervalMinutes)} ${escapeHtml(t("分钟", "min"))}</code><small class="od-compose-schedule-sub">${escapeHtml(t(`重试 ${schedule.maxRetries} 次`, `${schedule.maxRetries} retries`))}</small></td>
          <td>${statusLabel(schedule)}<small class="od-compose-schedule-sub">${escapeHtml(t("下次", "Next"))} ${escapeHtml(schedule.enabled ? formatDate(schedule.nextRunAt) : "—")}</small></td>
          <td>${escapeHtml(t("上次", "Last"))} ${escapeHtml(formatDate(schedule.lastRunAt))}<small class="od-compose-schedule-sub">${escapeHtml(schedule.lastDurationMs ? `${schedule.lastDurationMs} ms` : "—")}</small></td>
          <td>
            <div class="od-row-actions od-compose-schedule-actions">
              <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-toggle="${attr(schedule.id)}" ${busyFor("toggle")}>${escapeHtml(schedule.enabled ? t("停用", "Disable") : t("启用", "Enable"))}</button>
              <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-run="${attr(schedule.id)}" ${busyFor("run")}>${escapeHtml(t("立即运行", "Run now"))}</button>
              <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-history="${attr(schedule.id)}" ${drawer.loading ? "disabled" : ""}>${escapeHtml(t("历史", "History"))}</button>
              <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-edit="${attr(schedule.id)}" ${busyFor("edit")}>${escapeHtml(t("编辑", "Edit"))}</button>
              <button class="od-btn od-btn-danger-ghost od-btn-sm" type="button" data-od-compose-schedule-delete="${attr(schedule.id)}" ${busyFor("delete")}>${escapeHtml(t("删除", "Delete"))}</button>
            </div>
          </td>
        </tr>`;
      }).join("");
      const history = Array.isArray(drawer.history) ? drawer.history : [];
      const historyRows = history.map((entry) => {
        const ok = entry.status === "success";
        const entryTargets = Array.isArray(entry.targets) ? entry.targets : [];
        const multiTarget = entryTargets.length > 1;
        const targetMarkup = multiTarget
          ? `<div class="od-compose-schedule-history-targets">${entryTargets.map((target) => {
              const targetOk = target.status === "success";
              const skipped = target.status === "skipped";
              return `<article class="od-compose-schedule-history-target ${targetOk ? "is-success" : skipped ? "is-skipped" : "is-failed"}">
                <header>
                  <strong>${escapeHtml(target.nodeName || nodesById.get(String(target.nodeId))?.name || target.nodeId)} · ${escapeHtml(target.project || "—")}</strong>
                  <span class="od-sys-pill ${targetOk ? "is-success" : skipped ? "is-muted" : "is-danger"}">${escapeHtml(targetOk ? t("成功", "Success") : skipped ? t("已跳过", "Skipped") : t("失败", "Failed"))}</span>
                </header>
                <small>${escapeHtml(t(`尝试 ${target.attempts || 0} 次 · ${target.durationMs || 0} ms`, `${target.attempts || 0} attempt(s) · ${target.durationMs || 0} ms`))}</small>
                ${target.error ? `<div class="od-sys-inline-warning is-error">${icon("warning", 11)} ${escapeHtml(target.error)}</div>` : ""}
                ${target.outputSummary ? `<pre>${escapeHtml(target.outputSummary)}</pre>` : ""}
              </article>`;
            }).join("")}</div>`
          : "";
        return `<article class="od-compose-schedule-history-card ${ok ? "is-success" : "is-failed"}">
          <header>
            <div>
              <strong>${escapeHtml(entry.scheduleName || entry.project || taskHistoryLabel(entry))}</strong>
              <small>${escapeHtml(entry.project)} · ${escapeHtml(actionLabels[entry.action] || entry.action)} · ${escapeHtml(formatDate(entry.finishedAt || entry.startedAt))}</small>
            </div>
            <span class="od-sys-pill ${ok ? "is-success" : "is-danger"}">${escapeHtml(ok ? t("成功", "Success") : t("失败", "Failed"))}</span>
          </header>
          <div class="od-compose-schedule-history-meta">
            <span>${escapeHtml(t(`耗时 ${entry.durationMs || 0} ms`, `Duration ${entry.durationMs || 0} ms`))}</span>
            <span>${escapeHtml(t(`尝试 ${entry.attempts || 0} 次`, `${entry.attempts || 0} attempt(s)`))}</span>
            <span>${escapeHtml(entry.trigger === "schedule" ? t("定时触发", "Scheduled") : t("手动触发", "Manual"))}</span>
            ${multiTarget ? `<span>${escapeHtml(t(`成功 ${entry.succeededCount || 0} · 失败 ${entry.failedCount || 0} · 跳过 ${entry.skippedCount || 0}`, `${entry.succeededCount || 0} ok · ${entry.failedCount || 0} failed · ${entry.skippedCount || 0} skipped`))}</span>` : ""}
          </div>
          ${multiTarget
            ? targetMarkup
            : `${entry.error ? `<div class="od-sys-inline-warning is-error">${icon("warning", 12)} ${escapeHtml(entry.error)}</div>` : ""}${entry.outputSummary ? `<pre>${escapeHtml(entry.outputSummary)}</pre>` : ""}`}
        </article>`;
      }).join("");
      const historyName = schedules.find((item) => item.id === historyFilter)?.name || "";
      const currentNodeName = nodesById.get(machineId)?.name ||
        t("当前节点", "Current node");
      const primaryNodeName = nodesById.get(String(primaryTarget.nodeId || machineId))?.name ||
        (String(primaryTarget.nodeId || machineId) === machineId
          ? currentNodeName
          : String(primaryTarget.nodeId || machineId));
      const formTargetKeys = formTargets.map((target, index) => composeScheduleTargetKey({
        nodeId: target?.nodeId || (index === 0 ? machineId : ""),
        project: index === 0 ? (form.project || target?.project || "") : (target?.project || "")
      }));
      const formTargetLabels = new Map();
      formTargets.forEach((target, index) => {
        const nodeId = String(target?.nodeId || (index === 0 ? machineId : ""));
        const project = String(index === 0
          ? (form.project || target?.project || "")
          : (target?.project || "")).trim();
        formTargetLabels.set(
          formTargetKeys[index],
          `${nodesById.get(nodeId)?.name || nodeId || t("未选择节点", "No node")} · ${project || t("未填项目", "No project")}`
        );
      });
      const composeDependencyEditorMarkup = (index) => {
        const target = formTargets[index] || {};
        const ownKey = formTargetKeys[index];
        const dependsOn = Array.isArray(target.dependsOn)
          ? [...new Set(target.dependsOn.map(String).filter(Boolean))]
          : [];
        const options = formTargets.map((other, otherIndex) => {
          if (otherIndex === index) return null;
          const key = formTargetKeys[otherIndex];
          const nodeId = String(other?.nodeId || (otherIndex === 0 ? machineId : ""));
          const project = String(otherIndex === 0
            ? (form.project || other?.project || "")
            : (other?.project || "")).trim();
          if (!key || !nodeId || !project || key === ownKey) return null;
          return {
            key,
            label: formTargetLabels.get(key) || key,
            checked: dependsOn.includes(key)
          };
        }).filter(Boolean);
        const selectedLabels = dependsOn.map((key) => formTargetLabels.get(key) || key);
        const open = Boolean(drawer.depEditorOpen?.[index]) || dependsOn.length > 0;
        return `<details class="od-compose-schedule-deps" data-od-compose-schedule-deps="${index}" ${open ? "open" : ""}>
          <summary>${icon("layers", 10)} ${escapeHtml(t("依赖其他目标", "Depends on other targets"))} <span class="${dependsOn.length ? "is-set" : ""}">${escapeHtml(dependsOn.length
            ? t(`${dependsOn.length} 项：${selectedLabels.join("、")}`, `${dependsOn.length}: ${selectedLabels.join(", ")}`)
            : t("无", "None"))}</span></summary>
          ${options.length
            ? `<div class="od-compose-schedule-dep-options" role="group" aria-label="${attr(t("选择前置依赖目标", "Select dependency targets"))}">${options.map((option) =>
                `<label class="od-compose-schedule-dep-option"><input type="checkbox" data-od-compose-schedule-dep="${index}" value="${attr(option.key)}" ${option.checked ? "checked" : ""} ${mutationBusy ? "disabled" : ""}><span>${escapeHtml(option.label)}</span></label>`
              ).join("")}</div>
              <small class="od-compose-schedule-dep-note">${escapeHtml(t("被勾选的目标会先执行；依赖失败时当前目标会跳过。", "Checked targets run first; this target is skipped if a dependency does not succeed."))}</small>`
            : `<small class="od-compose-schedule-dep-note">${escapeHtml(t("请先为其他目标填写项目名，才能设置依赖。", "Fill in project names for other targets before setting dependencies."))}</small>`}
        </details>`;
      };
      const targetEditorMarkup = `<div class="od-compose-schedule-targets" data-od-compose-schedule-targets>
        <div class="od-compose-schedule-targets-head">
          <strong>${icon("layers", 12)} ${escapeHtml(t("编排目标（声明顺序，按依赖拓扑执行）", "Targets (declared order, executed in dependency order)"))}</strong>
          <small>${escapeHtml(t("首个目标为计划锚点节点；可在每个目标下设置前置依赖，保存后由应用后台服务按拓扑顺序执行，最多 12 个。", "The first target anchors the plan; set prerequisite dependencies under each target and the app service executes them in topological order, up to 12."))}</small>
        </div>
        <div class="od-compose-schedule-target is-primary">
          <span class="od-compose-schedule-target-index">1</span>
          <div class="od-compose-schedule-target-copy">
            <strong>${escapeHtml(primaryNodeName)}</strong>
            <small>${escapeHtml(primaryTarget.project || t("请选择上方项目", "Select a project above"))}</small>
          </div>
          <code>${escapeHtml(formFiles.join(", ") || "—")}</code>
          ${composeDependencyEditorMarkup(0)}
        </div>
        ${extraTargets.map((target, extraIndex) => {
          const index = extraIndex + 1;
          const suggestions = composeScheduleProjectSuggestions(drawer, target.nodeId);
          const listId = `od-schedule-target-projects-${index}`;
          return `<div class="od-compose-schedule-target" data-od-compose-schedule-target="${index}">
            <span class="od-compose-schedule-target-index">${index + 1}</span>
            <label class="od-compose-schedule-target-node">
              <span>${escapeHtml(t("节点", "Node"))}</span>
              <select class="od-select" data-od-compose-schedule-target-node="${index}" ${mutationBusy ? "disabled" : ""}>
                ${nodes.map((nodeItem) => `<option value="${attr(nodeItem.id)}" ${nodeItem.id === target.nodeId ? "selected" : ""}>${escapeHtml(nodeItem.name)}</option>`).join("")}
              </select>
            </label>
            <label>
              <span>${escapeHtml(t("Compose 项目", "Compose project"))}</span>
              <input class="od-input" data-od-compose-schedule-target-project="${index}" list="${attr(listId)}" value="${attr(target.project || "")}" placeholder="${attr(t("例如：api-stack", "e.g. api-stack"))}" autocomplete="off" spellcheck="false" ${mutationBusy ? "disabled" : ""}>
            </label>
            <label>
              <span>${escapeHtml(t("配置文件（逗号分隔）", "Config files (comma separated)"))}</span>
              <input class="od-input" data-od-compose-schedule-target-files="${index}" value="${attr((target.configFiles || []).join(", "))}" placeholder="/srv/api/docker-compose.yml" autocomplete="off" spellcheck="false" ${mutationBusy ? "disabled" : ""}>
            </label>
            <div class="od-row-actions od-compose-schedule-target-actions">
              <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-target-move="up" data-index="${index}" aria-label="${attr(t("上移目标", "Move target up"))}" ${mutationBusy || index <= 1 ? "disabled" : ""}>↑</button>
              <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-target-move="down" data-index="${index}" aria-label="${attr(t("下移目标", "Move target down"))}" ${mutationBusy || index >= formTargets.length - 1 ? "disabled" : ""}>↓</button>
              <button class="od-btn od-btn-danger-ghost od-btn-sm" type="button" data-od-compose-schedule-target-remove="${index}" aria-label="${attr(t("移除目标", "Remove target"))}" ${mutationBusy ? "disabled" : ""}>${icon("trash", 11)}</button>
            </div>
            <datalist id="${attr(listId)}">${suggestions.map((item) => `<option value="${attr(item.name)}"></option>`).join("")}</datalist>
            ${composeDependencyEditorMarkup(index)}
          </div>`;
        }).join("")}
        <div class="od-compose-schedule-targets-actions">
          <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-target-add ${mutationBusy || formTargets.length >= 12 ? "disabled" : ""}>${icon("plus", 11)} ${escapeHtml(t("添加跨节点目标", "Add cross-node target"))}</button>
          <small>${escapeHtml(t("跨节点项目名与配置文件路径按 Compose 约定填写，保存时由应用后台服务严格校验。", "Enter cross-node project names and Compose config paths; the app service validates them strictly when saving."))}</small>
        </div>
      </div>`;
      const importSectionMarkup = drawer.importOpen
        ? `<section class="od-compose-schedule-import-section" data-od-compose-schedule-import data-od-compose-schedule-import-section>
            <div class="od-compose-schedule-form-head">
              <strong>${icon("upload", 12)} ${escapeHtml(t("导入计划模板", "Import schedule template"))}</strong>
              <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-import-clear ${mutationBusy ? "disabled" : ""}>${escapeHtml(t("清空内容", "Clear"))}</button>
            </div>
            <p class="od-compose-schedule-import-note">${escapeHtml(t("粘贴导出的 JSON（支持 { schedules: [...] } 或计划数组），或选择 .json 文件。导入会忽略原始 ID，并要求每个计划包含当前节点目标。", "Paste exported JSON ({ schedules: [...] } or an array) or choose a .json file. Import regenerates IDs and requires each plan to include the current node."))}</p>
            <textarea class="od-input od-compose-schedule-import-text" data-od-compose-schedule-import-text rows="7" spellcheck="false" placeholder='{"schedules":[]}' ${mutationBusy ? "disabled" : ""}>${escapeHtml(drawer.importText || "")}</textarea>
            <div class="od-compose-schedule-import-row">
              <label class="od-compose-schedule-import-file"><span>${escapeHtml(t("选择 JSON 文件", "Choose JSON file"))}</span><input type="file" accept=".json,application/json" data-od-compose-schedule-import-file ${mutationBusy ? "disabled" : ""}></label>
              <label class="od-compose-schedule-import-option"><input type="checkbox" data-od-compose-schedule-import-allow-duplicates ${drawer.importAllowDuplicates ? "checked" : ""} ${mutationBusy ? "disabled" : ""}> ${escapeHtml(t("允许重复导入（默认跳过完全相同的计划）", "Allow duplicates (identical plans are skipped by default)"))}</label>
            </div>
            ${drawer.importError ? `<div class="od-sys-inline-warning is-error" role="alert">${icon("warning", 13)} ${escapeHtml(drawer.importError)}</div>` : ""}
            ${drawer.importResult ? `<div class="od-sys-inline-success" role="status">${icon("check", 13)} ${escapeHtml(drawer.importResult)}</div>` : ""}
            <div class="od-row-actions">
              <button class="od-btn od-btn-primary od-btn-sm" type="button" data-od-compose-schedule-import-submit ${mutationBusy || drawer.loading ? "disabled" : ""}>${icon("upload", 11)} ${escapeHtml(drawer.importBusy ? t("导入中…", "Importing…") : t("导入模板", "Import template"))}</button>
              <small class="od-compose-schedule-note">${escapeHtml(t("最多 50 个计划；所有计划先校验再一次性写入。", "Up to 50 schedules; all entries are validated before any are written."))}</small>
            </div>
          </section>`
        : "";
      return `<div class="od-sys-drawer-backdrop" data-od-compose-schedule-close></div>
        <aside class="od-sys-log-drawer od-compose-schedule-drawer" role="dialog" aria-modal="true" aria-label="${attr(t("Compose 计划任务", "Compose schedules"))}" tabindex="-1" data-od-compose-schedule-drawer>
          <header class="od-sys-log-drawer-head">
            <div>
              <span class="od-pane-eyebrow">COMPOSE SCHEDULES</span>
              <strong>${escapeHtml(t("Compose 计划任务", "Compose schedules"))}</strong>
              <small>${escapeHtml(t(`最多 50 个计划 · 保留最近 ${drawer.retentionLimit || 200} 条历史 · 支持 1–12 个跨节点目标、依赖拓扑排序与模板导入`, `Up to 50 schedules · ${drawer.retentionLimit || 200} history rows retained · 1–12 cross-node targets with dependency ordering and template import`))}</small>
            </div>
            <button class="od-icon-tool" type="button" data-od-compose-schedule-close ${mutationBusy ? "disabled" : ""} aria-label="${attr(t("关闭 Compose 计划任务", "Close Compose schedules"))}">${icon("x", 13)}</button>
          </header>
          <div class="od-sys-log-drawer-body od-compose-schedule-body">
            <section class="od-compose-schedule-form-card">
              <div class="od-compose-schedule-form-head">
                <strong>${icon(editing ? "edit" : "plus", 12)} ${escapeHtml(editing ? t("编辑计划任务", "Edit schedule") : t("新建计划任务", "New schedule"))}</strong>
                ${editing ? `<button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-cancel-edit ${mutationBusy ? "disabled" : ""}>${escapeHtml(t("取消编辑", "Cancel edit"))}</button>` : ""}
              </div>
              <form class="od-compose-schedule-form" data-od-compose-schedule-form>
                <label><span>${escapeHtml(t("计划名称", "Schedule name"))}</span><input class="od-input" name="name" value="${attr(form.name || "")}" maxlength="80" placeholder="${attr(t("例如：夜间重启", "e.g. Nightly restart"))}" autocomplete="off"></label>
                <label><span>${escapeHtml(t("现有 Compose 项目", "Existing Compose project"))}</span>
                  <select class="od-select" name="project" data-od-compose-schedule-project ${mutationBusy ? "disabled" : ""}>
                    <option value="">${escapeHtml(t("请选择项目", "Select a project"))}</option>
                    ${projects.map((item) => `<option value="${attr(item.name)}" ${item.name === form.project ? "selected" : ""}>${escapeHtml(item.name)}</option>`).join("")}
                  </select>
                </label>
                <label><span>${escapeHtml(t("动作", "Action"))}</span>
                  <select class="od-select" name="action" data-od-compose-schedule-action ${mutationBusy ? "disabled" : ""}>
                    ${["start", "stop", "restart", "up", "pull", "build", "recreate"].map((action) => `<option value="${action}" ${action === form.action ? "selected" : ""}>${escapeHtml(actionLabels[action])}</option>`).join("")}
                  </select>
                </label>
                <label><span>${escapeHtml(t("频率（分钟）", "Interval (minutes)"))}</span><input class="od-input" name="intervalMinutes" type="number" min="5" max="1440" step="1" value="${attr(form.intervalMinutes ?? "30")}" ${mutationBusy ? "disabled" : ""}></label>
                <label><span>${escapeHtml(t("失败重试次数", "Failure retries"))}</span><input class="od-input" name="maxRetries" type="number" min="0" max="3" step="1" value="${attr(form.maxRetries ?? "0")}" ${mutationBusy ? "disabled" : ""}></label>
                <label><span>${escapeHtml(t("目标失败后", "After a target fails"))}</span>
                  <select class="od-select" name="failurePolicy" data-od-compose-schedule-failure-policy ${mutationBusy ? "disabled" : ""}>
                    <option value="stop" ${form.failurePolicy !== "continue" ? "selected" : ""}>${escapeHtml(t("停止后续目标", "Stop remaining targets"))}</option>
                    <option value="continue" ${form.failurePolicy === "continue" ? "selected" : ""}>${escapeHtml(t("继续执行后续目标", "Continue remaining targets"))}</option>
                  </select>
                </label>
                <label class="od-compose-schedule-enabled"><input type="checkbox" name="enabled" ${form.enabled !== false ? "checked" : ""} ${mutationBusy ? "disabled" : ""}> ${escapeHtml(t("创建后立即启用", "Enable after saving"))}</label>
                <div class="od-compose-schedule-form-files"><span>${escapeHtml(t("配置文件", "Configuration files"))}</span><code>${escapeHtml(formFiles.join(", ") || "—")}</code></div>
                <input type="hidden" name="configFiles" value="${attr(JSON.stringify(formFiles))}">
                ${targetEditorMarkup}
                <div class="od-sys-form-actions">
                  <button class="od-btn od-btn-primary od-btn-sm" type="submit" ${!projects.length || mutationBusy || drawer.loading ? "disabled" : ""}>${icon(editing ? "check" : "plus", 12)} ${escapeHtml(drawer.submitting ? t("保存中…", "Saving…") : editing ? t("保存修改", "Save changes") : t("创建计划", "Create schedule"))}</button>
                  <span class="od-sys-note">${escapeHtml(t("所有目标的节点、项目、路径与动作均由应用后台服务严格校验；同一节点上的项目也只能按顺序执行。", "The app service validates every target's node, project, paths, and action; projects on the same node also run in order."))}</span>
                </div>
              </form>
            </section>
            ${importSectionMarkup}
            ${schedules.some((item) => item.lastError) ? `<div class="od-compose-schedule-list-errors">${schedules.filter((item) => item.lastError).map((item) => `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(item.lastError)}</div>`).join("")}</div>` : ""}
            ${drawer.actionError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(drawer.actionError)}</div>` : ""}
            ${drawer.success ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(drawer.success)}</div>` : ""}
            <section class="od-compose-schedule-list-section">
              <div class="od-compose-schedule-toolbar">
                <strong>${escapeHtml(t(`计划列表（${schedules.length}）`, `Schedules (${schedules.length})`))}</strong>
                <div class="od-row-actions od-compose-schedule-export-actions">
                  <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-import-toggle ${drawer.loading || mutationBusy ? "disabled" : ""}>${icon("upload", 11)} ${escapeHtml(drawer.importOpen ? t("收起导入", "Hide import") : t("导入模板", "Import template"))}</button>
                  <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-export="json" ${drawer.loading || mutationBusy ? "disabled" : ""} title="${attr(t("导出当前节点的计划定义（JSON）", "Export schedule definitions (JSON) for this node"))}">${icon("download", 11)} ${escapeHtml(drawer.exportBusy === "json" ? t("导出中…", "Exporting…") : t("导出 JSON", "Export JSON"))}</button>
                  <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-export="csv" ${drawer.loading || mutationBusy ? "disabled" : ""} title="${attr(t("导出当前节点的计划定义（CSV，逐目标行）", "Export schedule definitions (CSV, one row per target) for this node"))}">${icon("download", 11)} ${escapeHtml(drawer.exportBusy === "csv" ? t("导出中…", "Exporting…") : t("导出 CSV", "Export CSV"))}</button>
                  <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-refresh ${drawer.loading || mutationBusy ? "disabled" : ""}>${icon("refresh", 12)} ${escapeHtml(drawer.loading ? t("刷新中…", "Refreshing…") : t("刷新", "Refresh"))}</button>
                </div>
              </div>
              ${drawer.loading && !schedules.length
                ? `<div class="od-compose-schedule-loading"><span class="tfiles-spinner is-small"></span> ${escapeHtml(t("正在读取 Compose 计划任务…", "Loading Compose schedules…"))}</div>`
                : drawer.error && !schedules.length
                  ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(drawer.error)} <button class="od-inline-link" type="button" data-od-compose-schedule-refresh>${escapeHtml(t("重试", "Retry"))}</button></div>`
                  : schedules.length
                    ? `<div class="od-sys-table-wrap"><table class="od-sys-table od-compose-schedule-table">
                        <thead><tr><th>${escapeHtml(t("计划 / 项目", "Schedule / project"))}</th><th>${escapeHtml(t("状态", "Status"))}</th><th>${escapeHtml(t("频率", "Interval"))}</th><th>${escapeHtml(t("运行信息", "Run info"))}</th><th>${escapeHtml(t("上次", "Last run"))}</th><th>${escapeHtml(t("操作", "Actions"))}</th></tr></thead>
                        <tbody>${scheduleRows}</tbody>
                      </table></div>`
                    : `<div class="od-sys-empty">${icon("clock", 22)}<strong>${escapeHtml(t("暂无 Compose 计划任务", "No Compose schedules yet"))}</strong><span>${escapeHtml(t("从上方选择现有项目、动作、频率与重试次数创建第一个计划。", "Create your first schedule above with an existing project, action, interval, and retries."))}</span></div>`}
              ${drawer.error && schedules.length ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(drawer.error)}</div>` : ""}
              ${drawer.loading && schedules.length ? `<div class="od-compose-schedule-loading"><span class="tfiles-spinner is-small"></span> ${escapeHtml(t("正在刷新计划列表…", "Refreshing schedules…"))}</div>` : ""}
            </section>
            <section class="od-compose-schedule-history-section">
              <div class="od-compose-schedule-toolbar">
                <div>
                  <strong>${escapeHtml(t("运行历史", "Run history"))}</strong>
                  <small>${escapeHtml(historyFilter ? t(`仅显示 ${historyName || historyFilter} · ${drawer.historyTotal || history.length} 条`, `${historyName || historyFilter} only · ${drawer.historyTotal || history.length} row(s)`) : t(`全部计划 · ${drawer.historyTotal || history.length} 条`, `All schedules · ${drawer.historyTotal || history.length} row(s)`))}</small>
                </div>
                <div class="od-row-actions">
                  <select class="od-select od-compose-schedule-history-filter" data-od-compose-schedule-history-filter aria-label="${attr(t("筛选历史", "Filter history"))}" ${drawer.historyLoading || mutationBusy ? "disabled" : ""}>
                    <option value="">${escapeHtml(t("全部计划", "All schedules"))}</option>
                    ${schedules.map((schedule) => `<option value="${attr(schedule.id)}" ${historyFilter === schedule.id ? "selected" : ""}>${escapeHtml(schedule.name || schedule.project)}</option>`).join("")}
                  </select>
                  <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedule-history-refresh ${drawer.historyLoading || mutationBusy ? "disabled" : ""}>${icon("refresh", 12)} ${escapeHtml(drawer.historyLoading ? t("读取中…", "Loading…") : t("刷新历史", "Refresh history"))}</button>
                </div>
              </div>
              ${drawer.historyLoading && !history.length
                ? `<div class="od-compose-schedule-loading"><span class="tfiles-spinner is-small"></span> ${escapeHtml(t("正在读取运行历史…", "Loading run history…"))}</div>`
                : drawer.historyError && !history.length
                  ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(drawer.historyError)}</div>`
                  : history.length
                    ? `<div class="od-compose-schedule-history-list">${historyRows}</div>`
                    : `<div class="od-sys-empty">${icon("file", 22)}<strong>${escapeHtml(t("暂无运行历史", "No run history yet"))}</strong><span>${escapeHtml(t("立即运行或定时触发后会在这里记录状态、耗时、错误和输出摘要。", "Run a plan now or wait for its schedule; status, duration, errors, and output summaries will appear here."))}</span></div>`}
              ${drawer.historyError && history.length ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(drawer.historyError)}</div>` : ""}
              ${drawer.historyLoading && history.length ? `<div class="od-compose-schedule-loading"><span class="tfiles-spinner is-small"></span> ${escapeHtml(t("正在刷新运行历史…", "Refreshing run history…"))}</div>` : ""}
            </section>
            <p class="od-compose-schedule-note">${escapeHtml(t("计划由应用后台服务调度并持久化，不写入远端 cron。节点离线或尚未确认在线时会跳过并记录失败历史；同一项目操作互斥，失败时按配置有限重试。", "Schedules are persisted and dispatched by the app service without remote cron. Offline or unconfirmed nodes are skipped and logged as failures; project operations are mutex-protected and retry only within the configured limit."))}</p>
          </div>
        </aside>`;
    };

    const taskHistoryLabel = (entry) => String(entry?.scheduleId || "");

    const updateRunningRows = () => {
      const rows = filteredRunning();
      const tbody = host.querySelector("[data-od-service-rows]");
      const count = host.querySelector("[data-od-service-count]");
      if (count) count.textContent = `${rows.length} 个`;
      if (!tbody) return;
      tbody.innerHTML = rows.length
        ? rows.slice(0, 100).map((item) => `<tr>
            <td><code>${escapeHtml(item.unit)}</code></td>
            <td><span class="od-sys-pill is-success">${escapeHtml(item.active || "active")}</span></td>
            <td>${escapeHtml(item.sub || "running")}</td>
            <td title="${attr(item.description)}">${escapeHtml(item.description || "—")}</td>
            <td>${serviceActionButtons(item)}</td>
          </tr>`).join("")
        : `<tr><td colspan="5" class="od-sys-table-empty">没有匹配的运行服务</td></tr>`;
    };

    const render = () => {
      const entry = store.services || {};
      if (entry.loading && !entry.data) {
        host.innerHTML = `<div class="od-sys-panel">${loadingMarkup("正在读取系统服务、Docker 与监听端口…")}</div>`;
        return;
      }
      if (entry.error && !entry.data) {
        host.innerHTML = `<div class="od-sys-panel">${errorMarkup(entry.error, "refresh-services")}</div>`;
        return;
      }
      const data = entry.data || {};
      const failed = Array.isArray(data.failed) ? data.failed : [];
      const running = Array.isArray(data.running) ? data.running : [];
      const docker = data.docker || { available: false, containers: [], error: "" };
      const containers = Array.isArray(docker.containers) ? docker.containers : [];
      const containerIds = new Set(containers.map(containerIdOf).filter(Boolean));
      if (!(store.containerSelection instanceof Set)) {
        store.containerSelection = new Set();
      }
      for (const id of [...store.containerSelection]) {
        if (!containerIds.has(id)) store.containerSelection.delete(id);
      }
      const selectedContainerCount = store.containerSelection.size;
      const allContainersSelected = containers.length > 0 &&
        selectedContainerCount === containers.length;
      const containerBatchBusy = Boolean(store.containerBatchBusy);
      const compose = store.compose?.data || { available: false, projects: [], error: "" };
      const composeProjects = Array.isArray(compose.projects) ? compose.projects : [];
      const composeNames = new Set(composeProjects.map((item) => String(item?.name || "")).filter(Boolean));
      if (!(store.composeSelection instanceof Set)) {
        store.composeSelection = new Set();
      }
      for (const name of [...store.composeSelection]) {
        if (!composeNames.has(String(name))) store.composeSelection.delete(name);
      }
      const selectedComposeCount = store.composeSelection.size;
      const allComposeSelected = composeProjects.length > 0 &&
        selectedComposeCount === composeProjects.length;
      const composeBatchBusy = Boolean(store.composeBatchBusy);
      const listeners = store.network?.data?.listeners || [];
      const visibleRunning = filteredRunning();
      const runningContainerCount = containers.filter((item) => /^up\b/i.test(item.status || "")).length;
      const summaryMarkup = dockerOnly
        ? `<div class="od-sys-summary-grid od-docker-summary-grid">
          <article><span>${icon("package", 14)} 容器总数</span><strong>${containers.length}</strong><small>${docker.available ? `${runningContainerCount} 个运行中` : (docker.error ? "Docker 不可访问" : "未安装或无权限")}</small></article>
          <article><span>${icon("activity", 14)} 运行中容器</span><strong>${runningContainerCount}</strong><small>${docker.available ? "docker ps" : "Docker 不可用"}</small></article>
          <article><span>${icon("layers", 14)} Compose 项目</span><strong>${composeProjects.length}</strong><small>${compose.available ? "Compose 可用" : "Compose 不可用"}</small></article>
          <article><span>${icon("servers", 14)} 监听端口</span><strong>${listeners.length}</strong><small>TCP / UDP</small></article>
        </div>`
        : `<div class="od-sys-summary-grid">
          <article><span>${icon("warning", 14)} 失败服务</span><strong>${failed.length}</strong><small>${failed.length ? "需要立即关注" : "全部正常"}</small></article>
          <article><span>${icon("servers", 14)} 运行服务</span><strong>${running.length}</strong><small>${data.systemdAvailable ? "systemd" : "未检测到 systemd"}</small></article>
          <article><span>${icon("package", 14)} Docker 容器</span><strong>${containers.length}</strong><small>${docker.available ? `Docker 可用${composeProjects.length ? ` · ${composeProjects.length} 个 Compose 项目` : ""}` : (docker.error ? "Docker 不可访问" : "未安装或无权限")}</small></article>
          <article><span>${icon("activity", 14)} 监听端口</span><strong>${listeners.length}</strong><small>TCP / UDP</small></article>
        </div>`;

      host.innerHTML = `<div class="od-sys-panel od-services-panel${dockerOnly ? " od-docker-only" : ""}">
        <header class="od-sys-header">
          <div>
            <span class="od-pane-eyebrow">${dockerOnly ? "DOCKER" : "SERVICES & PORTS"}</span>
            <h3>${dockerOnly ? "Docker 管理" : "服务与端口"}</h3>
            <p>${dockerOnly ? "管理容器、Compose 项目、日志、快照与计划任务，全部通过当前节点的 SSH 连接执行。" : "查看 systemd 运行/失败服务、Docker 容器与远程监听端口，快速定位“端口在哪、由哪个服务占用”。"}</p>
          </div>
          <div class="od-sys-header-actions">
            <button class="od-btn od-btn-secondary od-btn-sm ${entry.refreshing ? "is-busy" : ""}" type="button" data-od-sys-action="refresh-services" ${entry.refreshing ? "disabled" : ""}>${icon("refresh", 12)} ${entry.refreshing ? "刷新中…" : "刷新"}</button>
          </div>
        </header>
        ${entry.error ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(entry.error)}</div>` : ""}
        ${store.serviceActionError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.serviceActionError)}</div>` : ""}
        ${store.composeActionError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.composeActionError)}</div>` : ""}
        ${store.composeActionResult ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(store.composeActionResult)}</div>` : ""}
        ${store.composeBatchError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.composeBatchError)}</div>` : ""}
        ${store.composeBatchResult ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(store.composeBatchResult)}</div>` : ""}
        ${store.containerBatchError ? `<div class="od-sys-inline-warning is-error">${icon("warning", 13)} ${escapeHtml(store.containerBatchError)}</div>` : ""}
        ${store.containerBatchResult ? `<div class="od-sys-inline-success">${icon("check", 13)} ${escapeHtml(store.containerBatchResult)}</div>` : ""}
        ${summaryMarkup}
        ${failed.length ? `<section class="od-sys-section od-failed-services">
          <div class="od-sys-section-head"><div><strong>${icon("warning", 13)} 失败服务</strong><small>来自 systemctl --failed</small></div></div>
          <div class="od-sys-list">${failed.map((item) => `<div class="od-service-item is-error">
            <code>${escapeHtml(item.unit)}</code>
            <span class="od-sys-pill is-danger">${escapeHtml(item.active || "failed")}</span>
            <small>${escapeHtml(item.description || "—")}</small>
            ${serviceActionButtons(item, true)}
          </div>`).join("")}</div>
        </section>` : ""}
        <section class="od-sys-section od-services-running">
          <div class="od-sys-section-head">
            <div><strong>运行中的系统服务</strong><small><span data-od-service-count>${visibleRunning.length} 个</span> · ${data.systemdAvailable ? "systemd" : "当前系统未使用 systemd"}</small></div>
            <label class="od-sys-search">${icon("search", 12)}<input type="search" data-od-service-filter value="${attr(store.serviceFilter || "")}" placeholder="筛选服务名或描述" autocomplete="off"></label>
          </div>
          <div class="od-sys-table-wrap"><table class="od-sys-table">
            <thead><tr><th>服务单元</th><th>状态</th><th>子状态</th><th>描述</th><th>操作</th></tr></thead>
            <tbody data-od-service-rows>${visibleRunning.length
              ? visibleRunning.slice(0, 100).map((item) => `<tr><td><code>${escapeHtml(item.unit)}</code></td><td><span class="od-sys-pill is-success">${escapeHtml(item.active || "active")}</span></td><td>${escapeHtml(item.sub || "running")}</td><td title="${attr(item.description)}">${escapeHtml(item.description || "—")}</td><td>${serviceActionButtons(item)}</td></tr>`).join("")
              : `<tr><td colspan="5" class="od-sys-table-empty">没有匹配的运行服务</td></tr>`}</tbody>
          </table></div>
        </section>
        <section class="od-sys-section od-docker-containers">
          <div class="od-sys-section-head"><div><strong>Docker 容器</strong><small>${docker.available ? `${containers.length} 个容器` : "docker ps"}</small></div></div>
          ${!docker.available
            ? `<div class="od-sys-empty">${icon("package", 22)}<strong>${escapeHtml(docker.error ? "Docker 当前不可访问" : "未检测到 Docker")}</strong><span>${escapeHtml(docker.error || "远端未安装 docker，或当前用户不在 docker 用户组中。")}</span></div>`
            : containers.length
              ? `<div class="od-container-batch-bar">
                  <label class="od-container-select-all-label"><input type="checkbox" data-od-container-select-all ${allContainersSelected ? "checked" : ""} ${containerBatchBusy || store.serviceActionBusy ? "disabled" : ""}> ${t("全选", "Select all")}</label>
                  <span class="od-container-selected-count" data-od-container-selected-count>${escapeHtml(t(`已选 ${selectedContainerCount} 个`, `${selectedContainerCount} selected`))}</span>
                  <div class="od-row-actions">
                    ${[["start", "启动"], ["stop", "停止"], ["restart", "重启"]].map(([action, label]) =>
                      `<button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-container-batch-action="${action}" ${containerBatchBusy || store.serviceActionBusy || selectedContainerCount === 0 ? "disabled" : ""}>${escapeHtml(label)}</button>`
                    ).join("")}
                    <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-container-batch-terminal ${containerBatchBusy || store.serviceActionBusy || selectedContainerCount === 0 ? "disabled" : ""}>${icon("terminal", 11)} ${t("批量终端", "Batch terminal")}</button>
                    <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-container-batch-logs ${containerBatchBusy || store.serviceActionBusy || selectedContainerCount === 0 ? "disabled" : ""}>${icon("file", 11)} ${t("批量日志", "Batch logs")}</button>
                  </div>
                </div>
                <div class="od-container-grid">${containers.map((item) => {
                  const containerId = containerIdOf(item);
                  const selected = store.containerSelection.has(containerId);
                  return `<article class="od-container-card ${selected ? "is-selected" : ""}">
                  <div class="od-container-card-head">
                    <label class="od-container-select"><input type="checkbox" data-od-container-select="${attr(containerId)}" ${selected ? "checked" : ""} ${containerBatchBusy || store.serviceActionBusy ? "disabled" : ""} aria-label="${attr(t(`选择容器 ${item.name || containerId}`, `Select container ${item.name || containerId}`))}"></label>
                    <strong>${escapeHtml(item.name || item.id)}</strong>
                    <span class="od-sys-pill ${/^up\b/i.test(item.status || "") ? "is-success" : "is-warning"}">${escapeHtml((item.status || "").split(/\s+/)[0] || "unknown")}</span>
                  </div>
                  <code>${escapeHtml(item.image || "—")}</code>
                  <small>${escapeHtml(item.status || "—")}</small>
                  <span>${escapeHtml(item.ports || "未映射端口")}</span>
                  ${containerActionButtons(item)}
                </article>`;
                }).join("")}</div>`
              : `<div class="od-sys-empty">${icon("package", 22)}<strong>当前没有运行中的 Docker 容器</strong></div>`}
        </section>
        <section class="od-sys-section od-compose-projects">
          <div class="od-sys-section-head"><div><strong>${icon("layers", 13)} Docker Compose 项目</strong><small>${compose.available ? `${composeProjects.length} 个项目` : "docker compose ls"}</small></div></div>
          ${!compose.available
            ? `<div class="od-sys-empty">${icon("layers", 22)}<strong>${escapeHtml(compose.error || "未检测到 Docker Compose")}</strong><span>远端未安装 Compose 插件或 docker-compose，或 Docker 当前不可访问。</span></div>`
            : composeProjects.length
              ? `<div class="od-container-batch-bar od-compose-batch-bar">
                  <label class="od-container-select-all-label"><input type="checkbox" data-od-compose-select-all ${allComposeSelected ? "checked" : ""} ${composeBatchBusy || store.composeActionBusy ? "disabled" : ""}> ${t("全选项目", "Select all")}</label>
                  <span class="od-container-selected-count" data-od-compose-selected-count>${escapeHtml(t(`已选 ${selectedComposeCount} 个项目`, `${selectedComposeCount} selected`))}</span>
                  <div class="od-row-actions">
                    ${[["start", "启动"], ["stop", "停止"], ["restart", "重启"], ["up", "启动项目"], ["pull", "拉取"], ["build", "构建"], ["recreate", "重建"]].map(([action, label]) =>
                      `<button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-batch-action="${action}" ${composeBatchBusy || store.composeActionBusy || selectedComposeCount === 0 ? "disabled" : ""}>${escapeHtml(label)}</button>`
                    ).join("")}
                  </div>
                </div>
                <div class="od-sys-table-wrap"><table class="od-sys-table">
                  <thead><tr><th></th><th>项目</th><th>状态</th><th>配置文件</th><th>工作目录</th><th>操作</th></tr></thead>
                  <tbody>${composeProjects.map((item) => {
                    const projectName = String(item.name || "");
                    const selected = store.composeSelection.has(projectName);
                    return `<tr class="${selected ? "is-selected" : ""}">
                    <td><label class="od-container-select"><input type="checkbox" data-od-compose-select="${attr(projectName)}" ${selected ? "checked" : ""} ${composeBatchBusy || store.composeActionBusy ? "disabled" : ""} aria-label="${attr(t(`选择 Compose 项目 ${projectName}`, `Select Compose project ${projectName}`))}"></label></td>
                    <td><strong>${escapeHtml(item.name || "—")}</strong></td>
                    <td><span class="od-sys-pill ${/running/i.test(item.status || "") ? "is-success" : "is-warning"}">${escapeHtml(item.status || "—")}</span></td>
                    <td><code title="${attr((item.configFiles || []).join(", "))}">${escapeHtml((item.configFiles || []).join(", ") || "—")}</code></td>
                    <td><code>${escapeHtml(item.workingDir || "—")}</code></td>
                    <td>${composeActionButtons(item)}</td>
                  </tr>`;
                  }).join("")}</tbody>
                </table></div>`
              : `<div class="od-sys-empty">${icon("layers", 22)}<strong>当前没有 Compose 项目</strong><span>docker compose ls 未返回项目。</span></div>`}
          <div class="od-compose-schedule-entry">
            <button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-compose-schedules ${Boolean(store.composeActionBusy || store.composeBatchBusy) ? "disabled" : ""}>${icon("clock", 12)} ${escapeHtml(t("计划任务", "Scheduled tasks"))}</button>
            <small>${escapeHtml(t("本地持久化调度 · 启停 / 立即运行 / 历史", "Persisted locally · toggle / run now / history"))}</small>
          </div>
        </section>
        <section class="od-sys-section od-listeners-section">
          <div class="od-sys-section-head"><div><strong>监听端口</strong><small>${listeners.length} 个监听项</small></div></div>
          ${listeners.length ? `<div class="od-sys-table-wrap"><table class="od-sys-table">
            <thead><tr><th>端口</th><th>协议</th><th>监听地址</th><th>进程</th><th>操作</th></tr></thead>
            <tbody>${listeners.map((item, index) => `<tr><td><strong>${escapeHtml(item.port)}</strong></td><td><span class="od-proto-tag is-${attr(item.protocol)}">${escapeHtml(String(item.protocol).toUpperCase())}</span></td><td><code>${escapeHtml(item.address)}</code></td><td>${escapeHtml(item.process || "—")}</td><td><button class="od-btn od-btn-secondary od-btn-sm" type="button" data-od-listener-detail="${index}">${icon("info", 11)} ${t("详情", "Details")}</button></td></tr>`).join("")}</tbody>
          </table></div>` : `<div class="od-sys-empty">没有可显示的监听端口</div>`}
        </section>
        ${renderContainerLogsDrawer()}
        ${renderContainerBatchLogsDrawer()}
        ${renderContainerDetailDrawer()}
        ${renderServiceDetailDrawer()}
        ${renderListenerDetailDrawer()}
        ${renderComposeSnapshotDrawer()}
        ${renderComposeScheduleDrawer()}
      </div>`;
    };

    host.addEventListener("click", (event) => {
      if (event.target.closest?.('[data-od-sys-action="refresh-services"]')) {
        store.serviceActionError = "";
        store.containerBatchError = "";
        void load(true);
        return;
      }
      if (event.target.closest?.("[data-od-container-log-close]")) {
        closeContainerLogs();
        return;
      }
      if (event.target.closest?.("[data-od-container-batch-log-close]")) {
        closeContainerBatchLogs();
        return;
      }
      if (event.target.closest?.("[data-od-container-detail-close]")) {
        closeContainerDetail();
        return;
      }
      if (event.target.closest?.("[data-od-service-detail-close]")) {
        store.serviceDetail = null;
        render();
        return;
      }
      if (event.target.closest?.("[data-od-listener-detail-close]")) {
        store.listenerDetail = null;
        render();
        return;
      }
      const serviceDetailButton = event.target.closest?.("[data-od-service-detail]");
      if (serviceDetailButton) {
        const unit = String(serviceDetailButton.dataset.odServiceDetail || "");
        const data = store.services?.data || {};
        const failed = (data.failed || []).find((item) => String(item.unit || "") === unit);
        const running = (data.running || []).find((item) => String(item.unit || "") === unit);
        store.serviceDetail = failed ? { ...failed, failed: true } : (running || null);
        render();
        return;
      }
      const listenerDetailButton = event.target.closest?.("[data-od-listener-detail]");
      if (listenerDetailButton) {
        const index = Number(listenerDetailButton.dataset.odListenerDetail);
        const listeners = store.network?.data?.listeners || [];
        store.listenerDetail = Number.isInteger(index) ? listeners[index] || null : null;
        render();
        return;
      }
      if (event.target.closest?.("[data-od-compose-snapshot-close]")) {
        closeComposeSnapshots();
        return;
      }
      if (event.target.closest?.("[data-od-compose-snapshot-create]")) {
        void createComposeSnapshot();
        return;
      }
      if (event.target.closest?.("[data-od-compose-snapshot-refresh]")) {
        void refreshComposeSnapshots();
        return;
      }
      if (event.target.closest?.("[data-od-compose-snapshot-diff]")) {
        void loadComposeSnapshotDiff();
        return;
      }
      if (event.target.closest?.("[data-od-compose-snapshot-restore]")) {
        void restoreComposeSnapshot();
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-close]")) {
        closeComposeSchedules();
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-refresh]")) {
        const drawer = activeComposeScheduleDrawer();
        if (drawer && !drawer.loading && !drawer.submitting && !drawer.actionBusy) {
          void loadComposeScheduleList(drawer.session);
        }
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-history-refresh]")) {
        void refreshComposeScheduleHistory();
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-import-toggle]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.loading || drawer.submitting || drawer.actionBusy ||
            drawer.exportBusy || drawer.importBusy) {
          return;
        }
        drawer.importOpen = !drawer.importOpen;
        drawer.importError = "";
        render();
        focusComposeScheduleClose();
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-import-submit]")) {
        void importComposeSchedules();
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-import-clear]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.submitting || drawer.actionBusy ||
            drawer.exportBusy || drawer.importBusy) {
          return;
        }
        drawer.importText = "";
        drawer.importError = "";
        drawer.importResult = "";
        render();
        return;
      }
      const exportFormat = event.target.closest?.(
        "[data-od-compose-schedule-export]"
      )?.dataset?.odComposeScheduleExport;
      if (exportFormat) {
        void exportComposeSchedules(exportFormat);
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-target-add]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.loading || drawer.submitting ||
            drawer.actionBusy || drawer.exportBusy) {
          return;
        }
        const currentTargets = Array.isArray(drawer.form.targets) &&
          drawer.form.targets.length
          ? drawer.form.targets.map((target) => ({
              nodeId: String(target?.nodeId || machineId),
              project: String(target?.project || ""),
              configFiles: Array.isArray(target?.configFiles)
                ? target.configFiles.map(String).filter(Boolean)
                : [],
              dependsOn: Array.isArray(target?.dependsOn)
                ? [...new Set(target.dependsOn.map(String).filter(Boolean))]
                : []
            }))
          : [{
              nodeId: machineId,
              project: String(drawer.form.project || ""),
              configFiles: Array.isArray(drawer.form.configFiles)
                ? drawer.form.configFiles.map(String).filter(Boolean)
                : [],
              dependsOn: []
            }];
        if (currentTargets.length >= 12) return;
        const usedNodes = new Set(currentTargets.map((target) => target.nodeId));
        const nodes = composeScheduleNodeOptions(drawer);
        const nextNode = nodes.find((node) =>
          node.id !== machineId && !usedNodes.has(node.id)
        ) || nodes.find((node) => !usedNodes.has(node.id)) || nodes[0];
        currentTargets.push({
          nodeId: String(nextNode?.id || machineId),
          project: "",
          configFiles: [],
          dependsOn: []
        });
        drawer.form = { ...drawer.form, targets: currentTargets };
        drawer.depEditorOpen = {};
        drawer.actionError = "";
        render();
        return;
      }
      const targetMove = event.target.closest?.(
        "[data-od-compose-schedule-target-move]"
      );
      if (targetMove) {
        const drawer = activeComposeScheduleDrawer();
        const index = Number(targetMove.dataset?.index);
        const direction = String(
          targetMove.dataset?.odComposeScheduleTargetMove || ""
        );
        const targets = Array.isArray(drawer?.form?.targets)
          ? [...drawer.form.targets]
          : [];
        if (!drawer || drawer.loading || drawer.submitting ||
            drawer.actionBusy || drawer.exportBusy ||
            !Number.isInteger(index) || index < 1 || index >= targets.length) {
          return;
        }
        const nextIndex = direction === "up" ? index - 1 : index + 1;
        if (nextIndex < 1 || nextIndex >= targets.length) return;
        [targets[index], targets[nextIndex]] = [targets[nextIndex], targets[index]];
        drawer.form = { ...drawer.form, targets };
        drawer.depEditorOpen = {};
        drawer.actionError = "";
        render();
        return;
      }
      const removeTargetIndex = Number(
        event.target.closest?.("[data-od-compose-schedule-target-remove]")
          ?.dataset?.odComposeScheduleTargetRemove
      );
      if (Number.isInteger(removeTargetIndex) && removeTargetIndex >= 1) {
        const drawer = activeComposeScheduleDrawer();
        const targets = Array.isArray(drawer?.form?.targets)
          ? [...drawer.form.targets]
          : [];
        if (!drawer || drawer.loading || drawer.submitting ||
            drawer.actionBusy || drawer.exportBusy ||
            removeTargetIndex >= targets.length) {
          return;
        }
        const removedTarget = targets[removeTargetIndex];
        const removedKey = composeScheduleTargetKey(removedTarget);
        targets.splice(removeTargetIndex, 1);
        drawer.form = {
          ...drawer.form,
          targets: removeComposeScheduleDependency(targets, removedKey)
        };
        drawer.depEditorOpen = {};
        drawer.actionError = "";
        render();
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-cancel-edit]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.submitting || drawer.actionBusy) return;
        drawer.editingId = "";
        drawer.form = defaultComposeScheduleForm();
        drawer.depEditorOpen = {};
        drawer.actionError = "";
        drawer.success = "";
        render();
        focusComposeScheduleClose();
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-toggle]")) {
        const scheduleId = String(event.target.closest?.("[data-od-compose-schedule-toggle]")?.dataset?.odComposeScheduleToggle || "");
        if (scheduleId) void toggleComposeSchedule(scheduleId);
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-run]")) {
        const scheduleId = String(event.target.closest?.("[data-od-compose-schedule-run]")?.dataset?.odComposeScheduleRun || "");
        if (scheduleId) void runComposeScheduleNow(scheduleId);
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-delete]")) {
        const scheduleId = String(event.target.closest?.("[data-od-compose-schedule-delete]")?.dataset?.odComposeScheduleDelete || "");
        if (scheduleId) void deleteComposeSchedule(scheduleId);
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-edit]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.loading || drawer.submitting || drawer.actionBusy) return;
        const scheduleId = String(event.target.closest?.("[data-od-compose-schedule-edit]")?.dataset?.odComposeScheduleEdit || "");
        const schedule = drawer.schedules.find((item) => item.id === scheduleId);
        if (schedule) {
          drawer.editingId = schedule.id;
          drawer.form = scheduleFormFor(schedule);
          drawer.depEditorOpen = {};
          drawer.actionError = "";
          drawer.success = "";
          render();
          host.querySelector?.("[data-od-compose-schedule-form] input[name='name']")?.focus?.();
        }
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedule-history]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.loading || drawer.historyLoading) return;
        const scheduleId = String(event.target.closest?.("[data-od-compose-schedule-history]")?.dataset?.odComposeScheduleHistory || "");
        if (scheduleId) {
          drawer.historyScheduleId = scheduleId;
          drawer.history = [];
          drawer.historyTotal = 0;
          drawer.historyError = "";
          void loadComposeScheduleHistory(drawer.session, scheduleId);
        }
        return;
      }
      if (event.target.closest?.("[data-od-compose-schedules]")) {
        void openComposeSchedules();
        return;
      }
      const composeSnapshotsButton = event.target.closest?.("[data-od-compose-snapshots]");
      if (composeSnapshotsButton) {
        const project = String(
          composeSnapshotsButton.dataset.odComposeSnapshots ||
          composeSnapshotsButton.dataset.odComposeProject ||
          ""
        );
        const projectItem = currentComposeProjects()
          .find((item) => String(item?.name || "") === project);
        if (projectItem) void openComposeSnapshots(projectItem);
        return;
      }
      const batchButton = event.target.closest?.("[data-od-container-batch-action]");
      if (batchButton) {
        const action = String(batchButton.dataset.odContainerBatchAction || "");
        if (["start", "stop", "restart"].includes(action)) {
          void runContainerBatch(action);
        }
        return;
      }
      const batchTerminalButton = event.target.closest?.("[data-od-container-batch-terminal]");
      if (batchTerminalButton) {
        const selectedIds = store.containerSelection instanceof Set
          ? store.containerSelection
          : new Set();
        const items = currentContainers()
          .filter((item) => selectedIds.has(containerIdOf(item)))
          .map((item) => ({
            containerId: containerIdOf(item),
            containerName: String(item.name || containerIdOf(item))
          }))
          .filter((item) => item.containerId);
        if (!items.length) return;
        if (typeof context.openContainerTerminals === "function") {
          context.openContainerTerminals(items);
        } else {
          notify?.("当前环境无法打开批量容器终端", "warning");
        }
        return;
      }
      const batchLogsButton = event.target.closest?.("[data-od-container-batch-logs]");
      if (batchLogsButton) {
        void openContainerBatchLogs();
        return;
      }
      const composeBatchButton = event.target.closest?.("[data-od-compose-batch-action]");
      if (composeBatchButton) {
        const action = String(composeBatchButton.dataset.odComposeBatchAction || "");
        if (["start", "stop", "restart", "up", "pull", "build", "recreate"].includes(action)) {
          void runComposeBatch(action);
        }
        return;
      }
      const composeButton = event.target.closest?.("[data-od-compose-action]");
      if (composeButton) {
        const project = String(composeButton.dataset.odComposeProject || "");
        const action = String(composeButton.dataset.odComposeAction || "");
        const projectItem = (store.compose?.data?.projects || [])
          .find((item) => String(item?.name || "") === project);
        if (projectItem && ["start", "stop", "restart", "up", "down", "pull", "build", "recreate"].includes(action)) {
          void runComposeAction(projectItem, action);
        }
        return;
      }
      const serviceButton = event.target.closest?.("[data-od-service-action]");
      if (serviceButton) {
        const unit = String(serviceButton.dataset.odServiceUnit || "");
        const action = String(serviceButton.dataset.odServiceAction || "");
        if (unit && ["start", "stop", "restart"].includes(action)) {
          void runServiceAction(unit, action);
        }
        return;
      }
      const containerButton = event.target.closest?.("[data-od-container-action]");
      if (containerButton) {
        const containerId = String(containerButton.dataset.odContainerId || "");
        const action = String(containerButton.dataset.odContainerAction || "");
        if (containerId && ["start", "stop", "restart"].includes(action)) {
          void runContainerAction(containerId, action);
        }
        return;
      }
      const logsButton = event.target.closest?.("[data-od-container-logs]");
      if (logsButton) {
        const containerId = String(logsButton.dataset.odContainerLogs || "");
        const containerName = String(logsButton.dataset.odContainerName || containerId);
        if (containerId) void openContainerLogs(containerId, containerName);
        return;
      }
      const inspectButton = event.target.closest?.("[data-od-container-inspect]");
      if (inspectButton) {
        const containerId = String(inspectButton.dataset.odContainerInspect || "");
        const containerName = String(inspectButton.dataset.odContainerName || containerId);
        if (containerId) void openContainerDetail(containerId, containerName);
        return;
      }
      const terminalButton = event.target.closest?.("[data-od-container-terminal]");
      if (terminalButton) {
        const containerId = String(terminalButton.dataset.odContainerTerminal || "");
        const containerName = String(terminalButton.dataset.odContainerName || containerId);
        if (containerId && typeof context.openContainerTerminal === "function") {
          context.openContainerTerminal({ containerId, containerName });
        } else {
          notify?.("当前环境无法打开容器终端", "warning");
        }
      }
    });
    host.addEventListener("input", (event) => {
      if (event.target.matches?.("[data-od-compose-schedule-import-text]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.submitting || drawer.actionBusy ||
            drawer.exportBusy || drawer.importBusy) {
          return;
        }
        const value = String(event.target.value || "");
        if (value.length > composeScheduleImportMaxBytes) {
          drawer.importError = t(
            "导入内容不能超过 512 KiB",
            "Import content cannot exceed 512 KiB"
          );
        } else {
          drawer.importText = value;
          drawer.importError = "";
        }
        return;
      }
      const targetProjectInput = event.target.closest?.(
        "[data-od-compose-schedule-target-project]"
      );
      if (targetProjectInput) {
        const drawer = activeComposeScheduleDrawer();
        const index = Number(
          targetProjectInput.dataset?.odComposeScheduleTargetProject
        );
        if (!drawer || drawer.submitting || drawer.actionBusy || drawer.exportBusy ||
            !Array.isArray(drawer.form.targets) ||
            !Number.isInteger(index) || index < 1 ||
            index >= drawer.form.targets.length) {
          return;
        }
        const targets = drawer.form.targets.map((target) => ({
          ...target,
          configFiles: Array.isArray(target.configFiles)
            ? [...target.configFiles]
            : [],
          dependsOn: Array.isArray(target.dependsOn)
            ? [...target.dependsOn]
            : []
        }));
        const oldKey = composeScheduleTargetKey(targets[index]);
        targets[index].project = String(event.target.value || "").trim();
        const newKey = composeScheduleTargetKey(targets[index]);
        drawer.form = {
          ...drawer.form,
          targets: remapComposeScheduleDependencies(targets, oldKey, newKey)
        };
        drawer.actionError = "";
        return;
      }
      const targetFilesInput = event.target.closest?.(
        "[data-od-compose-schedule-target-files]"
      );
      if (targetFilesInput) {
        const drawer = activeComposeScheduleDrawer();
        const index = Number(
          targetFilesInput.dataset?.odComposeScheduleTargetFiles
        );
        if (!drawer || drawer.submitting || drawer.actionBusy || drawer.exportBusy ||
            !Array.isArray(drawer.form.targets) ||
            !Number.isInteger(index) || index < 1 ||
            index >= drawer.form.targets.length) {
          return;
        }
        const targets = drawer.form.targets.map((target) => ({
          ...target,
          configFiles: Array.isArray(target.configFiles)
            ? [...target.configFiles]
            : []
        }));
        targets[index].configFiles = parseComposeScheduleFiles(event.target.value);
        drawer.form = { ...drawer.form, targets };
        drawer.actionError = "";
        return;
      }
      const scheduleInput = event.target.closest?.("[data-od-compose-schedule-form]") ||
        (event.target.matches?.("[data-od-compose-schedule-form]") ? event.target : null);
      if (scheduleInput) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.submitting || drawer.actionBusy) return;
        const name = event.target.name;
        if (["name", "intervalMinutes", "maxRetries", "enabled"].includes(name)) {
          drawer.form = {
            ...drawer.form,
            [name]: event.target.type === "checkbox"
              ? Boolean(event.target.checked)
              : (event.target.value ?? "")
          };
        }
        return;
      }
      if (!event.target.matches?.("[data-od-service-filter]")) return;
      store.serviceFilter = event.target.value || "";
      updateRunningRows();
    });
    host.addEventListener("change", (event) => {
      if (event.target.matches?.("[data-od-compose-schedule-import-allow-duplicates]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.submitting || drawer.actionBusy ||
            drawer.exportBusy || drawer.importBusy) {
          return;
        }
        drawer.importAllowDuplicates = Boolean(event.target.checked);
        return;
      }
      const importFileInput = event.target.closest?.(
        "[data-od-compose-schedule-import-file]"
      );
      if (importFileInput) {
        const file = event.target.files?.[0];
        if (file) void loadComposeScheduleImportFile(file);
        return;
      }
      if (event.target.matches?.("[data-od-compose-schedule-dep]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.submitting || drawer.actionBusy ||
            drawer.exportBusy || drawer.importBusy) {
          return;
        }
        const index = Number(event.target.dataset?.odComposeScheduleDep);
        const dependencyKey = String(event.target.value || "").trim();
        const targets = Array.isArray(drawer.form.targets)
          ? drawer.form.targets.map((target) => ({
              ...target,
              configFiles: Array.isArray(target?.configFiles)
                ? [...target.configFiles]
                : [],
              dependsOn: Array.isArray(target?.dependsOn)
                ? [...target.dependsOn]
                : []
            }))
          : [];
        if (!Number.isInteger(index) || index < 0 || index >= targets.length ||
            !dependencyKey) {
          return;
        }
        const targetKey = composeScheduleTargetKey({
          nodeId: targets[index].nodeId || (index === 0 ? machineId : ""),
          project: index === 0
            ? (drawer.form.project || targets[index].project || "")
            : targets[index].project
        });
        if (dependencyKey === targetKey) return;
        const selected = new Set(targets[index].dependsOn.map(String).filter(Boolean));
        if (event.target.checked) {
          selected.add(dependencyKey);
        } else {
          selected.delete(dependencyKey);
        }
        targets[index].dependsOn = [...selected];
        drawer.form = { ...drawer.form, targets };
        drawer.depEditorOpen = {
          ...(drawer.depEditorOpen || {}),
          [index]: true
        };
        drawer.actionError = "";
        render();
        return;
      }
      if (event.target.matches?.("[data-od-compose-schedule-project]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.submitting || drawer.actionBusy) return;
        const project = String(event.target.value || "");
        const projectItem = composeScheduleResolvedProjects()
          .find((item) => item.name === project);
        const nextTargets = Array.isArray(drawer.form.targets) && drawer.form.targets.length
          ? drawer.form.targets.map((target) => ({
              nodeId: String(target?.nodeId || machineId),
              project: String(target?.project || ""),
              configFiles: Array.isArray(target?.configFiles)
                ? [...target.configFiles]
                : [],
              dependsOn: Array.isArray(target?.dependsOn)
                ? [...target.dependsOn]
                : []
            }))
          : [{
              nodeId: machineId,
              project: "",
              configFiles: [],
              dependsOn: []
            }];
        const previousPrimaryKey = composeScheduleTargetKey({
          nodeId: nextTargets[0].nodeId || machineId,
          project: drawer.form.project || nextTargets[0].project || ""
        });
        nextTargets[0] = {
          ...nextTargets[0],
          nodeId: nextTargets[0].nodeId || machineId,
          project,
          configFiles: projectItem ? [...projectItem.configFiles] : [],
          dependsOn: Array.isArray(nextTargets[0].dependsOn)
            ? [...nextTargets[0].dependsOn]
            : []
        };
        drawer.form = {
          ...drawer.form,
          project,
          configFiles: projectItem ? [...projectItem.configFiles] : [],
          targets: remapComposeScheduleDependencies(
            nextTargets,
            previousPrimaryKey,
            composeScheduleTargetKey(nextTargets[0])
          )
        };
        drawer.actionError = "";
        render();
        host.querySelector?.("[data-od-compose-schedule-project]")?.focus?.();
        return;
      }
      if (event.target.matches?.("[data-od-compose-schedule-failure-policy]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.submitting || drawer.actionBusy) return;
        drawer.form = {
          ...drawer.form,
          failurePolicy: String(event.target.value || "") === "continue"
            ? "continue"
            : "stop"
        };
        drawer.actionError = "";
        return;
      }
      if (event.target.matches?.("[data-od-compose-schedule-target-node]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.submitting || drawer.actionBusy) return;
        const index = Number(event.target.dataset?.odComposeScheduleTargetNode);
        const targets = Array.isArray(drawer.form.targets)
          ? drawer.form.targets.map((target) => ({
              nodeId: String(target?.nodeId || ""),
              project: String(target?.project || ""),
              configFiles: Array.isArray(target?.configFiles)
                ? [...target.configFiles]
                : [],
              dependsOn: Array.isArray(target?.dependsOn)
                ? [...target.dependsOn]
                : []
            }))
          : [];
        if (!Number.isInteger(index) || index < 1 || index >= targets.length) return;
        const oldKey = composeScheduleTargetKey(targets[index]);
        targets[index].nodeId = String(event.target.value || "");
        drawer.form = {
          ...drawer.form,
          targets: remapComposeScheduleDependencies(
            targets,
            oldKey,
            composeScheduleTargetKey(targets[index])
          )
        };
        drawer.actionError = "";
        render();
        const refocus = [...(host.querySelectorAll?.(
          "[data-od-compose-schedule-target-node]"
        ) || [])].find((node) =>
          Number(node.dataset?.odComposeScheduleTargetNode) === index
        );
        refocus?.focus?.();
        return;
      }
      if (event.target.matches?.("[data-od-compose-schedule-action]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.submitting || drawer.actionBusy) return;
        drawer.form = {
          ...drawer.form,
          action: String(event.target.value || "restart")
        };
        return;
      }
      if (event.target.matches?.("[data-od-compose-schedule-history-filter]")) {
        const drawer = activeComposeScheduleDrawer();
        if (!drawer || drawer.historyLoading || drawer.submitting || drawer.actionBusy) return;
        const scheduleId = String(event.target.value || "");
        drawer.historyScheduleId = scheduleId;
        drawer.history = [];
        drawer.historyTotal = 0;
        drawer.historyError = "";
        void loadComposeScheduleHistory(drawer.session, scheduleId);
        return;
      }
      if (event.target.matches?.("[data-od-compose-snapshot-select]")) {
        const drawer = activeComposeSnapshotDrawer();
        const snapshotId = String(
          event.target.dataset?.odComposeSnapshotSelect ||
          event.target.value ||
          ""
        );
        if (!drawer || !snapshotId || drawer.selectedId === snapshotId) return;
        drawer.selectedId = snapshotId;
        drawer.diff = null;
        drawer.diffError = "";
        drawer.diffLoading = false;
        drawer.actionError = "";
        drawer.success = "";
        composeSnapshotDiffSeq += 1;
        render();
        focusComposeSnapshotSelection(snapshotId);
        return;
      }
      if (event.target.matches?.("[data-od-container-select]")) {
        const id = String(event.target.dataset.odContainerSelect || "");
        if (!id) return;
        if (!(store.containerSelection instanceof Set)) {
          store.containerSelection = new Set();
        }
        if (event.target.checked) store.containerSelection.add(id);
        else store.containerSelection.delete(id);
        syncContainerSelectionUi();
        return;
      }
      if (event.target.matches?.("[data-od-container-select-all]")) {
        if (!(store.containerSelection instanceof Set)) {
          store.containerSelection = new Set();
        }
        const ids = currentContainers().map(containerIdOf).filter(Boolean);
        if (event.target.checked) {
          for (const id of ids) store.containerSelection.add(id);
        } else {
          for (const id of ids) store.containerSelection.delete(id);
        }
        syncContainerSelectionUi();
        return;
      }
      if (event.target.matches?.("[data-od-compose-select]")) {
        const name = String(event.target.dataset.odComposeSelect || "");
        if (!name) return;
        if (!(store.composeSelection instanceof Set)) {
          store.composeSelection = new Set();
        }
        if (event.target.checked) store.composeSelection.add(name);
        else store.composeSelection.delete(name);
        render();
        return;
      }
      if (event.target.matches?.("[data-od-compose-select-all]")) {
        if (!(store.composeSelection instanceof Set)) {
          store.composeSelection = new Set();
        }
        const names = currentComposeProjects()
          .map((item) => String(item?.name || ""))
          .filter(Boolean);
        if (event.target.checked) {
          for (const name of names) store.composeSelection.add(name);
        } else {
          for (const name of names) store.composeSelection.delete(name);
        }
        render();
      }
    });
    host.addEventListener("submit", (event) => {
      if (event.target.matches?.("[data-od-compose-schedule-form]")) {
        event.preventDefault();
        const drawer = activeComposeScheduleDrawer();
        if (drawer && event.target.elements) {
          const elements = event.target.elements;
          const read = (name, fallback = "") => elements[name]
            ? (elements[name].type === "checkbox"
                ? Boolean(elements[name].checked)
                : (elements[name].value ?? fallback))
            : fallback;
          const projectValue = String(read("project", drawer.form.project));
          const projectItem = composeScheduleResolvedProjects()
            .find((entry) => entry.name === projectValue);
          const primaryFiles = projectItem
            ? [...projectItem.configFiles]
            : (Array.isArray(drawer.form.configFiles)
                ? [...drawer.form.configFiles]
                : []);
          const baseTargets = Array.isArray(drawer.form.targets) &&
            drawer.form.targets.length
            ? drawer.form.targets.map((target) => ({
                nodeId: String(target?.nodeId || machineId),
                project: String(target?.project || ""),
                configFiles: Array.isArray(target?.configFiles)
                  ? [...target.configFiles]
                  : [],
                dependsOn: Array.isArray(target?.dependsOn)
                  ? [...target.dependsOn]
                  : []
              }))
            : [{
                nodeId: machineId,
                project: String(drawer.form.project || ""),
                configFiles: [],
                dependsOn: []
              }];
          const previousPrimaryKey = composeScheduleTargetKey({
            nodeId: baseTargets[0].nodeId || machineId,
            project: drawer.form.project || baseTargets[0].project || ""
          });
          baseTargets[0] = {
            ...baseTargets[0],
            nodeId: String(baseTargets[0].nodeId || machineId),
            project: projectValue,
            configFiles: primaryFiles,
            dependsOn: Array.isArray(baseTargets[0].dependsOn)
              ? [...baseTargets[0].dependsOn]
              : []
          };
          const remappedTargets = remapComposeScheduleDependencies(
            baseTargets,
            previousPrimaryKey,
            composeScheduleTargetKey(baseTargets[0])
          );
          drawer.form = {
            ...drawer.form,
            name: String(read("name", drawer.form.name)),
            project: projectValue,
            configFiles: primaryFiles,
            targets: remappedTargets,
            action: String(read("action", drawer.form.action)),
            intervalMinutes: String(read("intervalMinutes", drawer.form.intervalMinutes)),
            maxRetries: String(read("maxRetries", drawer.form.maxRetries)),
            enabled: Boolean(read("enabled", drawer.form.enabled !== false)),
            failurePolicy: String(read("failurePolicy", drawer.form.failurePolicy || "stop")) === "continue"
              ? "continue"
              : "stop"
          };
        }
        void submitComposeSchedule();
      }
    });
    host.addEventListener("keydown", (event) => {
      if (activeComposeScheduleDrawer() && trapComposeScheduleFocus(event)) {
        return;
      }
      if (event.key === "Escape" && activeComposeScheduleDrawer()) {
        event.preventDefault();
        closeComposeSchedules();
        return;
      }
      if (activeComposeSnapshotDrawer() && trapComposeSnapshotFocus(event)) {
        return;
      }
      if (event.key === "Escape" && activeComposeSnapshotDrawer()) {
        event.preventDefault();
        closeComposeSnapshots();
        return;
      }
      if (event.key === "Escape" && store.containerBatchLogsOpen) {
        event.preventDefault();
        closeContainerBatchLogs();
        return;
      }
      if (event.key === "Escape" && store.containerDetailOpen) {
        event.preventDefault();
        closeContainerDetail();
        return;
      }
      if (event.key === "Escape" && store.containerLogsOpen) {
        event.preventDefault();
        closeContainerLogs();
      }
    });

    render();
    void load(false);
    return () => {
      disposed = true;
      requestSeq += 1;
      logsSeq += 1;
      batchLogsSeq += 1;
      detailSeq += 1;
      composeSnapshotSessionSeq += 1;
      composeSnapshotListSeq += 1;
      composeSnapshotDiffSeq += 1;
      composeSnapshotActionSeq += 1;
      composeScheduleSessionSeq += 1;
      composeScheduleListSeq += 1;
      composeScheduleHistorySeq += 1;
      composeScheduleActionSeq += 1;
      store.serviceActionBusy = "";
      store.composeActionBusy = "";
      store.composeBatchBusy = "";
      store.containerBatchBusy = "";
      store.containerLogsOpen = false;
      store.containerBatchLogsOpen = false;
      store.containerBatchLogs = null;
      store.containerDetailOpen = false;
      store.composeSnapshotDrawer = null;
      store.composeSnapshotReturnProject = "";
      store.composeScheduleDrawer = null;
      store.composeScheduleReturnButton = false;
      if (win.beforeClose === composeSnapshotBeforeClose) {
        win.beforeClose = previousWindowBeforeClose;
      }
    };
  }

  function mountPanel(win, host, context = {}) {
    if (!win?.data || !host) return () => {};
    icon = context.icon || icon;
    t = context.t || t;
    notify = typeof context.notify === "function" ? context.notify : () => {};
    const tab = ["overview", "network", "time", "logs", "services", "storage"].includes(context.tab)
      ? context.tab
      : "network";
    if (tab === "overview") return mountOverview(win, host, context);
    if (tab === "network") return mountNetwork(win, host, context);
    if (tab === "time") return mountTime(win, host, context);
    if (tab === "logs") return mountLogs(win, host, context);
    if (tab === "storage") return mountStorage(win, host, context);
    return mountServices(win, host, context);
  }

  window.OrbitDesktopSystem = {
    mountPanel,
    formatPercent,
    percentOf,
    mountUsePercent,
    normalizeStorageAlertThreshold,
    normalizeStorageAlertHistory,
    storageAlertSnapshot,
    storageAlertTransition,
    appendStorageAlertHistory,
    storageAlertHistoryText,
    buildRouteSubmitPayload,
    buildVlanSubmitPayload,
    normalizeRoutePolicyText,
    formatRoutePolicyText,
    buildRoutePolicyPayload,
    buildRoutePolicyDiff,
    buildVlanPolicyDiff,
    routePolicyDiffMarkup,
    vlanPolicyDiffMarkup,
    composeScheduleTargetKey,
    validateComposeScheduleDependencies,
    normalizeRouteCompareSelection,
    defaultRouteCompareSelection,
    formatRouteCompareSummary,
    routeCompareTrendMarkup,
    routeCompareSnapshotsMarkup,
    routeCompareMarkup,
    normalizeMountFavorites,
    sortedMounts,
    storageAlertSignature,
    gpuThermalText,
    parseDnsList,
    overviewSummary,
    storageSummary,
    storageCapacityTotals,
    normalizeLvmUiData,
    networkConfigSummary,
    filterLogEntries,
    classifyLogLevel,
    parseLogTimestamp,
    maskSensitiveLogLine,
    TIMEZONES
  };
})();
