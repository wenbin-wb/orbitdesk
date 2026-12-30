(function () {
  "use strict";

  const Api = window.OrbitApi;
  const Icons = window.OrbitIcons;
  const Utils = window.OrbitUtils || {};

  const IMAGE_EXTENSIONS = [
    ".png",
    ".jpg",
    ".jpeg",
    ".gif",
    ".webp",
    ".svg",
    ".bmp"
  ];
  const AUDIO_EXTENSIONS = [
    ".mp3",
    ".wav",
    ".ogg",
    ".oga",
    ".m4a",
    ".aac",
    ".flac",
    ".opus"
  ];
  const VIDEO_EXTENSIONS = [
    ".mp4",
    ".webm",
    ".mov",
    ".m4v",
    ".ogv",
    ".mkv"
  ];
  const SPREADSHEET_EXTENSIONS = [".xlsx", ".xlsm"];
  const PRESENTATION_EXTENSIONS = [".pptx", ".pptm"];
  const HEX_PREVIEW_BYTES = 4096;
  const MAX_PREVIEW_BYTES = 2 * 1024 * 1024;
  const MAX_PREVIEW_CHARS = 200_000;
  const PDF_CSS_UNITS = 96 / 72;
  const PDF_ZOOM_LEVELS = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4];
  const PDF_MIN_ZOOM = PDF_ZOOM_LEVELS[0];
  const PDF_MAX_ZOOM = PDF_ZOOM_LEVELS[PDF_ZOOM_LEVELS.length - 1];
  const PDF_MAX_CANVAS_PIXELS = 16 * 1024 * 1024;
  const PDF_MAX_CANVAS_SIDE = 16384;
  const PDF_WORKER_PATH = "./vendor/pdfjs/build/pdf.worker.min.js";
  const PDF_CMAP_PATH = "./vendor/pdfjs/cmaps/";
  const PDF_STANDARD_FONTS_PATH = "./vendor/pdfjs/standard_fonts/";
  const PDF_ANNOTATION_PREFIX = "orbitdesk:tfiles:pdf-annotations:v2:";
  const PDF_ANNOTATION_LEGACY_PREFIX = "orbitdesk:tfiles:pdf-annotations:v1:";
  const PDF_ANNOTATION_LIMIT = 500;
  const PDF_NOTE_LIMIT = 4000;
  const PDF_QUOTE_LIMIT = 1000;
  const PDF_SEARCH_DEBOUNCE_MS = 140;
  const TRANSFER_POLICIES = ["ask", "overwrite", "skip", "rename"];
  const EXTERNAL_EDIT_LIMIT = 64 * 1024 * 1024;
  const NAVIGATION_PREFIX = "orbitdesk:tfiles:nav:v1:";
  const RECENT_LIMIT = 8;
  const SORT_KEYS = ["name", "size", "modified"];
  const SEARCH_RESULT_LIMIT = 200;
  const SEARCH_FILTER_MAX_KB = 10 * 1024 * 1024;
  const SEARCH_MODIFIED_OPTIONS = Object.freeze([
    { value: 0, zh: "不限", en: "Any time" },
    { value: 1, zh: "24 小时", en: "24 hours" },
    { value: 7, zh: "7 天", en: "7 days" },
    { value: 30, zh: "30 天", en: "30 days" },
    { value: 90, zh: "90 天", en: "90 days" },
    { value: 365, zh: "365 天", en: "365 days" }
  ]);
  const TRANSFER_EVENT_LIMIT = 100;
  const TRANSFER_PROGRESS_POLL_MS = 600;
  const TRANSFER_RATE_KEY = "orbitdesk:files:transfer-rate-limit:v1";
  const TRANSFER_RATE_OPTIONS = Object.freeze([
    { value: 0, zh: "不限速", en: "Unlimited" },
    { value: 512, zh: "512 Kbps", en: "512 Kbps" },
    { value: 1000, zh: "1 Mbps", en: "1 Mbps" },
    { value: 2000, zh: "2 Mbps", en: "2 Mbps" },
    { value: 5000, zh: "5 Mbps", en: "5 Mbps" },
    { value: 10000, zh: "10 Mbps", en: "10 Mbps" },
    { value: 20000, zh: "20 Mbps", en: "20 Mbps" }
  ]);
  const TRANSFER_PRIORITIES = Object.freeze(["high", "normal", "low"]);
  const TRANSFER_PRIORITY_LABELS = Object.freeze({
    high: { zh: "高", en: "High" },
    normal: { zh: "普通", en: "Normal" },
    low: { zh: "低", en: "Low" }
  });
  const BATCH_RENAME_MODES = Object.freeze([
    "replace",
    "regex",
    "prefix",
    "suffix",
    "sequence"
  ]);
  const BATCH_RENAME_TEMPLATE_TOKEN =
    /\{\{(?:name|ext|index)\}\}|\{(?:name|ext|index)\}/;
  const transferQueues = new Map();
  const transferMachines = new Map();
  const transferEvents = [];
  const transferCenterListeners = new Set();
  const fileClipboards = new Map();
  const overwriteWaiters = [];
  let processingTransfers = false;
  const MAX_CONCURRENT_TRANSFERS = 3;
  const activeTransferMachines = new Set();
  let transferCenterRevision = 0;
  let transferCenterUpdatedAt = Date.now();
  let transferEventSequence = 0;
  let externalQueueController = null;

  const state = {
    root: null,
    hooks: {},
    machineId: "",
    machine: null,
    generation: 0,
    listRequest: 0,
    operationToken: 0,
    currentPath: "/",
    entries: [],
    cache: new Map(),
    expanded: new Set(["/"]),
    treeErrors: new Map(),
    treeLoading: new Set(),
    loadingPath: "",
    listError: "",
    filter: "",
    editingPath: false,
    searchRecursive: false,
    searchRequest: 0,
    searchQuery: "",
    searchType: "all",
    searchMinSizeKb: "",
    searchMaxSizeKb: "",
    searchModifiedWithinDays: 0,
    searchResults: [],
    searchLoading: false,
    searchError: "",
    searchWarning: "",
    searchCancelled: false,
    searchLimited: false,
    sortKey: "name",
    sortDir: "asc",
    favorites: new Set(),
    recent: [],
    clipboard: null,
    selectedPath: "",
    selectedPaths: new Set(),
    externalApps: [],
    externalAppsLoaded: false,
    externalQueueCollapsed: false,
    transferPolicy: "ask",
    transferRateLimitKbps: 0,
    transferRateLimitLoaded: false,
    transferPartials: [],
    transferPartialsLoading: false,
    transferPartialsLoaded: false,
    preview: null,
    previewRequest: 0,
    archivePreviewRequest: 0,
    archiveEntryRequest: 0,
    pdfPreview: createPdfPreviewState(),
    propertiesRequest: 0,
    busy: "",
    busyLabel: "",
    dialog: null,
    dialogError: "",
    dialogLoading: false,
    externalDialog: null,
    externalDialogError: "",
    externalDialogLoading: false,
    bound: false
  };

  function t(zh, en) {
    if (typeof state.hooks.translate === "function") {
      return state.hooks.translate(zh, en);
    }
    return document.documentElement?.lang?.toLowerCase().startsWith("en")
      ? en
      : zh;
  }

  function icon(name, size = 14) {
    if (Icons?.get) return Icons.get(name, size);
    return "";
  }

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

  function notify(message, kind = "info") {
    if (typeof state.hooks.toast === "function") {
      state.hooks.toast(message, kind);
    }
  }

  function api() {
    return state.hooks.api || Api || window.OrbitApi;
  }

  function normalizeRemotePath(value) {
    if (typeof Utils.normalizeRemotePath === "function") {
      return Utils.normalizeRemotePath(value);
    }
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
    if (typeof Utils.joinRemotePath === "function") {
      return Utils.joinRemotePath(directory, name);
    }
    const base = normalizeRemotePath(directory || "/").replace(/\/+$/, "");
    const leaf = String(name || "").replace(/^\/+/, "");
    return normalizeRemotePath(`${base}/${leaf}`);
  }

  function parentRemotePath(value) {
    if (typeof Utils.parentRemotePath === "function") {
      return Utils.parentRemotePath(value);
    }
    const normalized = normalizeRemotePath(value);
    if (normalized === "/" || normalized === ".") return normalized;
    const parts = normalized.split("/").filter(Boolean);
    parts.pop();
    return normalized.startsWith("/") ? `/${parts.join("/")}` : parts.join("/") || ".";
  }

  function baseNameRemotePath(value) {
    if (typeof Utils.baseNameRemotePath === "function") {
      return Utils.baseNameRemotePath(value);
    }
    const parts = normalizeRemotePath(value).split("/").filter(Boolean);
    return parts.pop() || "/";
  }

  function joinLocalPath(directory, name) {
    const base = String(directory || "").replace(/[\\/]+$/, "");
    const leaf = String(name || "").replace(/^[\\/]+/, "");
    return base ? `${base}/${leaf}` : leaf;
  }

  function baseNameLocalPath(value) {
    const parts = String(value || "").split(/[\\/]/).filter(Boolean);
    return parts.pop() || "file";
  }

  function renamedFileName(name, existingNames = new Set()) {
    const original = String(name || "file");
    const dot = original.lastIndexOf(".");
    const stem = dot > 0 ? original.slice(0, dot) : original;
    const extension = dot > 0 ? original.slice(dot) : "";
    if (!existingNames.has(original)) return original;
    for (let index = 1; index < 10_000; index += 1) {
      const candidate = `${stem} (${index})${extension}`;
      if (!existingNames.has(candidate)) return candidate;
    }
    return `${stem} (${Date.now()})${extension}`;
  }

  function navigationStorageKey(machineId) {
    return `${NAVIGATION_PREFIX}${encodeURIComponent(String(machineId || ""))}`;
  }

  function normalizeStoredPaths(values, limit) {
    const result = [];
    const seen = new Set();
    for (const value of Array.isArray(values) ? values : []) {
      if (typeof value !== "string" || !value.trim()) continue;
      const normalized = normalizeRemotePath(value);
      if (!normalized.startsWith("/") || seen.has(normalized)) continue;
      seen.add(normalized);
      result.push(normalized);
      if (result.length >= limit) break;
    }
    return result;
  }

  function loadNavigationState(machineId = state.machineId) {
    state.favorites = new Set();
    state.recent = [];
    if (!machineId) return;
    let stored = null;
    try {
      const raw = window.localStorage?.getItem(navigationStorageKey(machineId));
      stored = raw ? JSON.parse(raw) : null;
    } catch {
      stored = null;
    }
    if (!stored || typeof stored !== "object") return;
    state.favorites = new Set(normalizeStoredPaths(stored.favorites, 60));
    state.recent = normalizeStoredPaths(stored.recent, RECENT_LIMIT);
  }

  function persistNavigation() {
    if (!state.machineId) return;
    try {
      window.localStorage?.setItem(
        navigationStorageKey(state.machineId),
        JSON.stringify({
          favorites: [...state.favorites],
          recent: state.recent.slice(0, RECENT_LIMIT)
        })
      );
    } catch {}
  }

  function recordRecentPath(path) {
    if (!state.machineId) return;
    const normalized = normalizeRemotePath(path || state.currentPath);
    if (!normalized.startsWith("/")) return;
    const next = [
      normalized,
      ...state.recent.filter((item) => item !== normalized)
    ].slice(0, RECENT_LIMIT);
    const changed = next.length !== state.recent.length ||
      next.some((item, index) => item !== state.recent[index]);
    state.recent = next;
    if (changed) persistNavigation();
  }

  function toggleFavoritePath(path = state.currentPath) {
    if (!state.machineId) return false;
    const normalized = normalizeRemotePath(path || "/");
    const next = new Set(state.favorites);
    let active = true;
    if (next.has(normalized)) {
      next.delete(normalized);
      active = false;
    } else {
      next.add(normalized);
    }
    state.favorites = next;
    persistNavigation();
    render();
    return active;
  }

  function removeFavoritePath(path) {
    const normalized = normalizeRemotePath(path || "");
    if (!state.favorites.has(normalized)) return false;
    const next = new Set(state.favorites);
    next.delete(normalized);
    state.favorites = next;
    persistNavigation();
    render();
    return true;
  }

  function clearRecentPaths() {
    if (!state.recent.length) return false;
    state.recent = [];
    persistNavigation();
    render();
    return true;
  }

  function clipboardForMachine(machineId = state.machineId) {
    const id = String(machineId || "");
    if (!id) return null;
    const clipboard = fileClipboards.get(id);
    return clipboard && Array.isArray(clipboard.entries) && clipboard.entries.length
      ? clipboard
      : null;
  }

  function currentClipboard() {
    return state.clipboard || clipboardForMachine();
  }

  function setMachineClipboard(clipboard, machineId = state.machineId) {
    const id = String(machineId || "");
    if (!id) return;
    const normalized = clipboard && Array.isArray(clipboard.entries) && clipboard.entries.length
      ? clipboard
      : null;
    if (normalized) fileClipboards.set(id, normalized);
    else fileClipboards.delete(id);
    if (id === String(state.machineId)) {
      state.clipboard = normalized;
    }
  }

  function buildClipboard(mode, entries) {
    const items = (Array.isArray(entries) ? entries : [])
      .filter((entry) => entry?.path)
      .map((entry) => ({
        path: normalizeRemotePath(entry.path),
        name: String(entry.name || baseNameRemotePath(entry.path)),
        type: String(entry.type || "file")
      }));
    if (!items.length) return null;
    return {
      mode: mode === "cut" ? "cut" : "copy",
      entries: items,
      createdAt: Date.now()
    };
  }

  function queueForMachine(machineIdInput = state.machineId) {
    const machineId = String(machineIdInput || "").trim();
    if (!machineId) return null;
    if (!transferQueues.has(machineId)) {
      transferQueues.set(machineId, {
        machineId,
        machineName: transferMachines.get(machineId)?.name || "",
        items: [],
        sequence: 0,
        collapsed: false
      });
    }
    return transferQueues.get(machineId);
  }

  function currentTransferQueue() {
    return queueForMachine(state.machineId);
  }

  function registerTransferMachine(machine) {
    const machineId = String(machine?.id || "").trim();
    if (!machineId) return;
    transferMachines.set(machineId, {
      id: machineId,
      name: String(machine.name || machine.ip || machineId),
      ip: String(machine.ip || ""),
      userName: String(machine.userName || machine.user || "")
    });
    const queue = transferQueues.get(machineId);
    if (queue) queue.machineName = transferMachines.get(machineId).name;
  }

  function terminalTransferStatus(status) {
    return ["completed", "failed", "skipped", "cancelled"].includes(status);
  }

  function transferMachineName(machineId, fallback = "") {
    return transferMachines.get(String(machineId || ""))?.name || fallback || "";
  }

  function transferItemSnapshot(queue, item) {
    const size = Number.isFinite(Number(item.size)) ? Number(item.size) : 0;
    const bytesValue = Number(item.bytes);
    const transferredValue = Number(item.transferredBytes);
    return {
      id: item.id,
      machineId: queue.machineId,
      machineName: transferMachineName(queue.machineId, queue.machineName),
      name: item.name || "",
      folderName: String(item.folderName || ""),
      direction: item.direction === "download" ? "download" : "upload",
      priority: normalizeTransferPriority(item.priority),
      status: item.status || "queued",
      error: String(item.error || ""),
      bytes: Number.isFinite(bytesValue) && bytesValue >= 0 ? bytesValue : size,
      transferredBytes: Number.isFinite(transferredValue) && transferredValue >= 0
        ? transferredValue
        : 0,
      resumable: item.resumable === true,
      resumedFrom: Math.max(0, Number(item.resumedFrom) || 0),
      size,
      localPath: String(item.localPath || ""),
      remotePath: String(item.remotePath || ""),
      createdAt: Number(item.createdAt) || 0,
      startedAt: item.startedAt ?? null,
      completedAt: item.completedAt ?? null,
      finishedAt: item.finishedAt ?? null,
      cancellable: item.status === "queued",
      retryable: item.status === "failed" && transferQueues.has(queue.machineId)
    };
  }

  function recordTransferEvent(queue, item) {
    transferEventSequence += 1;
    const snapshot = transferItemSnapshot(queue, item);
    const finishedAt = Number(item.finishedAt ?? item.completedAt) || Date.now();
    const eventId = `transfer_event_${transferEventSequence}`;
    transferEvents.unshift({
      ...snapshot,
      id: eventId,
      eventId,
      itemId: item.id,
      timestamp: finishedAt,
      finishedAt
    });
    if (transferEvents.length > TRANSFER_EVENT_LIMIT) {
      transferEvents.length = TRANSFER_EVENT_LIMIT;
    }
  }

  function buildTransferCenterSnapshot() {
    const queues = [];
    const items = [];
    const counts = {
      total: 0,
      queued: 0,
      running: 0,
      completed: 0,
      failed: 0,
      skipped: 0,
      cancelled: 0,
      active: 0,
      finished: 0
    };
    for (const queue of transferQueues.values()) {
      const queueItems = queue.items.map((item) => transferItemSnapshot(queue, item));
      for (const item of queueItems) {
        items.push(item);
        counts.total += 1;
        if (Object.prototype.hasOwnProperty.call(counts, item.status)) {
          counts[item.status] += 1;
        }
        if (item.status === "queued" || item.status === "running") counts.active += 1;
        if (terminalTransferStatus(item.status)) counts.finished += 1;
      }
      queues.push({
        machineId: queue.machineId,
        machineName: transferMachineName(queue.machineId, queue.machineName),
        collapsed: Boolean(queue.collapsed),
        activeCount: transferActiveCount(queue),
        finishedCount: transferFinishedCount(queue),
        items: queueItems
      });
    }
    const events = transferEvents.slice(0, TRANSFER_EVENT_LIMIT).map((event) => {
      const queue = transferQueues.get(event.machineId);
      const item = queue?.items.find((entry) => entry.id === event.itemId);
      const machineExists = Boolean(queue);
      return {
        ...event,
        machineName: transferMachineName(event.machineId, event.machineName),
        machineExists,
        retryable: event.status === "failed" && machineExists && item?.status === "failed"
      };
    });
    return {
      version: 1,
      revision: transferCenterRevision,
      updatedAt: transferCenterUpdatedAt,
      queues,
      items,
      events,
      counts,
      activeCount: counts.active,
      queuedCount: counts.queued,
      runningCount: counts.running,
      completedCount: counts.completed,
      failedCount: counts.failed,
      skippedCount: counts.skipped,
      cancelledCount: counts.cancelled
    };
  }

  function emitTransferCenterChange() {
    transferCenterRevision += 1;
    transferCenterUpdatedAt = Date.now();
    const snapshot = buildTransferCenterSnapshot();
    for (const listener of [...transferCenterListeners]) {
      try {
        listener(buildTransferCenterSnapshot());
      } catch {}
    }
    return snapshot;
  }

  function getTransferCenterSnapshot() {
    return buildTransferCenterSnapshot();
  }

  function refreshTransferCenter() {
    return emitTransferCenterChange();
  }

  function subscribeTransferCenter(listener) {
    if (typeof listener !== "function") {
      throw new TypeError("Transfer center listener must be a function");
    }
    transferCenterListeners.add(listener);
    return () => transferCenterListeners.delete(listener);
  }

  function findTransferItemById(itemIdInput) {
    const requestedId = String(itemIdInput || "").trim();
    if (!requestedId) return null;
    for (const queue of transferQueues.values()) {
      const direct = queue.items.find((item) => item.id === requestedId);
      if (direct) return { queue, item: direct };
    }
    const event = transferEvents.find((entry) =>
      entry.id === requestedId || entry.itemId === requestedId
    );
    if (!event) return null;
    const queue = transferQueues.get(event.machineId);
    const item = queue?.items.find((entry) => entry.id === event.itemId);
    return queue && item ? { queue, item } : null;
  }

  function retryTransferItem(itemId) {
    const found = findTransferItemById(itemId);
    if (!found || !transferQueues.has(found.queue.machineId)) return false;
    return retryTransfer(found.queue.machineId, found.item.id);
  }

  function cancelTransferItem(itemId) {
    const found = findTransferItemById(itemId);
    if (!found) return false;
    return cancelQueuedTransfer(found.queue.machineId, found.item.id);
  }

  function dismissTransferEvent(eventIdInput) {
    const id = String(eventIdInput || "").trim();
    if (!id) return false;
    let changed = false;
    for (let index = transferEvents.length - 1; index >= 0; index -= 1) {
      const event = transferEvents[index];
      if (event.id === id || event.eventId === id || event.itemId === id) {
        transferEvents.splice(index, 1);
        changed = true;
      }
    }
    if (changed) emitTransferCenterChange();
    return changed;
  }

  function transferPolicyLabel(policy) {
    if (policy === "overwrite") return t("覆盖", "Overwrite");
    if (policy === "skip") return t("跳过", "Skip");
    if (policy === "rename") return t("自动重命名", "Auto rename");
    return t("每次询问", "Ask each time");
  }

  function normalizeTransferRateLimit(value) {
    const numeric = Number(value);
    return TRANSFER_RATE_OPTIONS.some((option) => option.value === numeric)
      ? numeric
      : 0;
  }

  function normalizeTransferPriority(value) {
    const normalized = String(value ?? "").trim().toLowerCase();
    return TRANSFER_PRIORITIES.includes(normalized) ? normalized : "normal";
  }

  function transferPriorityLabel(priority) {
    const normalized = normalizeTransferPriority(priority);
    const labels = TRANSFER_PRIORITY_LABELS[normalized];
    return labels ? t(labels.zh, labels.en) : t("普通", "Normal");
  }

  function normalizeTransferPartials(value) {
    return (Array.isArray(value) ? value : [])
      .slice(0, 500)
      .filter((entry) => entry && typeof entry === "object")
      .map((entry) => ({
        id: String(entry.id || ""),
        kind: entry.kind === "download" ? "download" : "upload",
        name: String(entry.name || "").slice(0, 255),
        size: Math.max(0, Number(entry.size) || 0),
        createdAt: Number(entry.createdAt) || 0,
        updatedAt: Number(entry.updatedAt) || 0,
        expired: entry.expired === true,
        attempts: Math.max(0, Number(entry.attempts) || 0),
        retryable: entry.retryable !== false
      }));
  }

  function downloadProgressPollInterval() {
    const raw = Number(
      state.hooks.downloadProgressPollMs ??
      state.hooks.transferProgressPollMs ??
      state.hooks.progressPollMs
    );
    return Number.isFinite(raw) && raw >= 10 && raw <= 5000
      ? Math.trunc(raw)
      : TRANSFER_PROGRESS_POLL_MS;
  }

  async function refreshTransferPartials(machineIdInput = state.machineId) {
    const machineId = String(machineIdInput || "");
    if (!machineId || typeof api()?.multiPost !== "function") return [];
    const generation = state.generation;
    if (state.machineId === machineId) {
      state.transferPartialsLoading = true;
      renderQueueUpdate(machineId);
    }
    let result;
    try {
      result = await api().multiPost("/node/files/transferPartials", {
        id: machineId,
        action: "list"
      });
    } catch {
      result = null;
    }
    if (generation !== state.generation || state.machineId !== machineId) {
      return [];
    }
    state.transferPartialsLoading = false;
    state.transferPartialsLoaded = true;
    state.transferPartials = result?.ok === false
      ? []
      : normalizeTransferPartials(result?.partials);
    renderQueueUpdate(machineId);
    return state.transferPartials;
  }

  async function cleanupExpiredTransferPartials(force = false) {
    const machineId = String(state.machineId || "");
    if (!machineId || state.transferPartialsLoading) return null;
    const confirmHandler = typeof window.confirm === "function"
      ? window.confirm.bind(window)
      : (typeof state.hooks.confirm === "function" ? state.hooks.confirm : null);
    if (confirmHandler && !confirmHandler(
      force
        ? t(
            "确定清除当前节点全部失败分片及其断点元数据？此操作不可撤销。",
            "Remove all failed partial files and resume metadata for this node? This cannot be undone."
          )
        : t(
            "确定清理当前节点所有过期的失败分片及其断点元数据？此操作不可撤销。",
            "Remove all expired failed partial files and resume metadata for this node? This cannot be undone."
          )
    )) {
      return null;
    }
    const generation = state.generation;
    state.transferPartialsLoading = true;
    renderQueueUpdate(machineId);
    let result;
    try {
      result = await api().multiPost("/node/files/transferPartials", {
        id: machineId,
        action: "cleanup",
        confirm: true,
        ...(force ? { force: true } : {})
      });
    } catch (error) {
      if (generation === state.generation && state.machineId === machineId) {
        state.transferPartialsLoading = false;
        renderQueueUpdate(machineId);
        notify(
          error?.message || t("清理过期分片失败", "Unable to clean expired partials"),
          "error"
        );
      }
      return null;
    }
    if (generation !== state.generation || state.machineId !== machineId) {
      return null;
    }
    const response = result?.data && typeof result.data === "object" &&
      result.code !== undefined
      ? result.data
      : result;
    if (response?.ok === false &&
        response.removed === undefined &&
        response.failed === undefined) {
      state.transferPartialsLoading = false;
      renderQueueUpdate(machineId);
      notify(
        response.error || t("清理过期分片失败", "Unable to clean expired partials"),
        "error"
      );
      return null;
    }
    const removed = Math.max(0, Number(response?.removed) || 0);
    const failed = Math.max(0, Number(response?.failed) || 0);
    notify(
      failed
        ? t(
            `已清理 ${removed} 个失败分片，${failed} 个清理失败`,
            `Cleaned ${removed} partial(s), ${failed} failed`
          )
        : t(
            `已清理 ${removed} 个失败分片`,
            `Cleaned ${removed} partial(s)`
          ),
      failed ? "warning" : removed ? "success" : "info"
    );
    await refreshTransferPartials(machineId);
    return response;
  }

  function loadTransferRateLimit() {
    try {
      const stored = window.localStorage?.getItem?.(TRANSFER_RATE_KEY);
      return normalizeTransferRateLimit(stored);
    } catch {
      return 0;
    }
  }

  function setTransferRateLimit(value) {
    const normalized = normalizeTransferRateLimit(value);
    state.transferRateLimitKbps = normalized;
    try {
      window.localStorage?.setItem?.(TRANSFER_RATE_KEY, String(normalized));
    } catch {}
    return normalized;
  }

  function transferRateLimitLabel(kbps) {
    const normalized = normalizeTransferRateLimit(kbps);
    const option = TRANSFER_RATE_OPTIONS.find((item) => item.value === normalized);
    return option ? t(option.zh, option.en) : t("不限速", "Unlimited");
  }

  function transferStatusLabel(status) {
    if (status === "queued") return t("排队中", "Queued");
    if (status === "running") return t("传输中", "Running");
    if (status === "completed") return t("已完成", "Completed");
    if (status === "failed") return t("失败", "Failed");
    if (status === "skipped") return t("已跳过", "Skipped");
    if (status === "cancelled") return t("已取消", "Cancelled");
    return status || "";
  }

  function transferActiveCount(queue) {
    if (!queue) return 0;
    return queue.items.filter((item) =>
      item.status === "queued" || item.status === "running"
    ).length;
  }

  function transferFinishedCount(queue) {
    if (!queue) return 0;
    return queue.items.filter((item) =>
      ["completed", "failed", "skipped", "cancelled"].includes(item.status)
    ).length;
  }

  function entryIsDirectory(entry) {
    return String(entry?.type || "").toLowerCase() === "directory";
  }

  function permissionsToMode(symbolic, isDirectory = false) {
    const raw = String(symbolic || "").trim();
    if (!/^[dl-][rwxstST-]{9}$/.test(raw)) {
      return isDirectory ? "755" : "644";
    }
    const bits = raw.slice(1);
    const digit = (offset) =>
      (bits[offset] === "r" ? 4 : 0) +
      (bits[offset + 1] === "w" ? 2 : 0) +
      (["x", "s", "t"].includes(bits[offset + 2]) ? 1 : 0);
    const permissionDigits = `${digit(0)}${digit(3)}${digit(6)}`;
    let special = 0;
    if (bits[2] === "s" || bits[2] === "S") special += 4;
    if (bits[5] === "s" || bits[5] === "S") special += 2;
    if (bits[8] === "t" || bits[8] === "T") special += 1;
    return special ? `${special}${permissionDigits}` : permissionDigits;
  }

  function normalizeEntry(entry, currentDirectory) {
    const safe = entry && typeof entry === "object" ? entry : {};
    const path = normalizeRemotePath(safe.path || joinRemotePath(currentDirectory, safe.name || ""));
    return {
      ...safe,
      name: String(safe.name || baseNameRemotePath(path)),
      path,
      type: String(safe.type || "file").toLowerCase(),
      size: Number(safe.size || 0),
      modified: String(safe.modified || "")
    };
  }

  function formatBytes(value) {
    if (typeof Utils.formatBytes === "function") {
      return Utils.formatBytes(value, { fallback: "—" });
    }
    const bytes = Number(value || 0);
    if (!Number.isFinite(bytes) || bytes <= 0) return "—";
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(2)} MB`;
    return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
  }

  function isArchiveName(value) {
    return /\.(?:zip|tar|tar\.gz|tgz)$/i.test(String(value || ""));
  }

  function formatPropertyTime(value) {
    const numeric = Number(value);
    if (!Number.isFinite(numeric) || numeric <= 0) return "—";
    try {
      return new Intl.DateTimeFormat(
        document.documentElement?.lang?.toLowerCase().startsWith("en")
          ? "en-US"
          : "zh-CN",
        {
          year: "numeric",
          month: "2-digit",
          day: "2-digit",
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
          hour12: false
        }
      ).format(new Date(numeric));
    } catch {
      return new Date(numeric).toISOString();
    }
  }

  function propertyTypeLabel(type) {
    if (type === "directory") return t("目录", "Folder");
    if (type === "symlink") return t("符号链接", "Symbolic link");
    if (type === "file") return t("普通文件", "Regular file");
    if (type === "fifo") return t("命名管道", "Named pipe");
    if (type === "socket") return t("套接字", "Socket");
    if (type === "char") return t("字符设备", "Character device");
    if (type === "block") return t("块设备", "Block device");
    return t("其他", "Other");
  }

  function safeArchiveStem(entry, multiple) {
    if (!multiple && entry?.name) {
      return String(entry.name)
        .replace(/\.(?:zip|tar|tar\.gz|tgz)$/i, "")
        .replace(/[\\/\u0000-\u001f\u007f]+/g, "-")
        .trim()
        .slice(0, 80) || "archive";
    }
    const leaf = baseNameRemotePath(state.currentPath) || "orbitdesk";
    if (leaf === "/" || leaf === ".") {
      return `${Math.max(1, Number(multiple) || 0)}-items`;
    }
    return String(leaf)
      .replace(/[\\/\u0000-\u001f\u007f]+/g, "-")
      .trim()
      .slice(0, 64) || "orbitdesk";
  }

  function defaultArchiveName(entries, format = "tar.gz") {
    const list = Array.isArray(entries) ? entries : [];
    const extension = format === "zip" ? "zip" : format === "tar" ? "tar" : "tar.gz";
    const stem = list.length === 1
      ? safeArchiveStem(list[0], 0)
      : safeArchiveStem(list[0], list.length);
    return `${stem}.${extension}`;
  }

  function replaceArchiveExtension(name, format) {
    const extension = format === "zip" ? "zip" : format === "tar" ? "tar" : "tar.gz";
    const leaf = String(name || "archive").replace(/[\\/\u0000-\u001f\u007f]+/g, "-");
    const stem = leaf.replace(/\.(?:zip|tar|tar\.gz|tgz)$/i, "") || "archive";
    return `${stem}.${extension}`;
  }

  function formatModified(value) {
    const raw = String(value || "").trim();
    if (!raw) return "—";
    const parsed = new Date(raw.includes("T") || raw.includes("-") ? raw : `${raw} UTC`);
    if (Number.isNaN(parsed.getTime())) return raw;
    try {
      return new Intl.DateTimeFormat(
        document.documentElement?.lang?.toLowerCase().startsWith("en") ? "en-US" : "zh-CN",
        {
          month: "2-digit",
          day: "2-digit",
          hour: "2-digit",
          minute: "2-digit"
        }
      ).format(parsed);
    } catch {
      return raw;
    }
  }

  function isImageFile(entry) {
    const name = String(entry?.name || entry?.path || "").toLowerCase();
    return IMAGE_EXTENSIONS.some((extension) => name.endsWith(extension));
  }

  function isPdfFile(entry) {
    return String(entry?.name || entry?.path || "").toLowerCase().endsWith(".pdf");
  }

  function isDocxFile(entry) {
    return String(entry?.name || entry?.path || "").toLowerCase().endsWith(".docx");
  }

  function isSpreadsheetFile(entry) {
    const name = String(entry?.name || entry?.path || "").toLowerCase();
    return SPREADSHEET_EXTENSIONS.some((extension) => name.endsWith(extension));
  }

  function isPresentationFile(entry) {
    const name = String(entry?.name || entry?.path || "").toLowerCase();
    return PRESENTATION_EXTENSIONS.some((extension) => name.endsWith(extension));
  }

  function isOfficeFile(entry) {
    return isSpreadsheetFile(entry) || isPresentationFile(entry);
  }

  function canOpenExternal(entry) {
    const bridge = api();
    const size = Number(entry?.size);
    return Boolean(
      entry &&
      !entryIsDirectory(entry) &&
      (!Number.isFinite(size) || size <= EXTERNAL_EDIT_LIMIT) &&
      typeof bridge?.prepareExternalCache === "function" &&
      typeof bridge?.openExternalFile === "function"
    );
  }

  function isAudioFile(entry) {
    const name = String(entry?.name || entry?.path || "").toLowerCase();
    return AUDIO_EXTENSIONS.some((extension) => name.endsWith(extension));
  }

  function isVideoFile(entry) {
    const name = String(entry?.name || entry?.path || "").toLowerCase();
    return VIDEO_EXTENSIONS.some((extension) => name.endsWith(extension));
  }

  function previewMediaMime(entry) {
    const name = String(entry?.name || entry?.path || "").toLowerCase();
    const extension = name.includes(".") ? name.split(".").pop() : "";
    const mimeMap = {
      mp3: "audio/mpeg",
      wav: "audio/wav",
      ogg: "audio/ogg",
      oga: "audio/ogg",
      m4a: "audio/mp4",
      aac: "audio/aac",
      flac: "audio/flac",
      opus: "audio/ogg",
      mp4: "video/mp4",
      webm: "video/webm",
      mov: "video/quicktime",
      m4v: "video/mp4",
      ogv: "video/ogg",
      mkv: "video/x-matroska"
    };
    return mimeMap[extension] || "";
  }

  function decodeBase64Bytes(value, maxBytes = HEX_PREVIEW_BYTES) {
    const source = String(value || "").replace(/\s+/g, "");
    const limit = Math.max(0, Number(maxBytes) || 0);
    if (!source || !limit) return new Uint8Array(0);
    const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const lookup = new Int16Array(128).fill(-1);
    for (let index = 0; index < alphabet.length; index += 1) {
      lookup[alphabet.charCodeAt(index)] = index;
    }
    const bytes = [];
    let buffer = 0;
    let bits = 0;
    for (let index = 0; index < source.length && bytes.length < limit; index += 1) {
      const code = source.charCodeAt(index);
      if (code === 61) break;
      const valueIndex = code < 128 ? lookup[code] : -1;
      if (valueIndex < 0) continue;
      buffer = ((buffer << 6) | valueIndex) & 0xffffff;
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        bytes.push((buffer >> bits) & 0xff);
        buffer &= bits > 0 ? (1 << bits) - 1 : 0;
      }
    }
    return Uint8Array.from(bytes.slice(0, limit));
  }

  function createPdfPreviewState() {
    return {
      active: false,
      path: "",
      requestId: 0,
      generation: 0,
      machineId: "",
      view: "pages",
      phase: "idle",
      error: "",
      errorKind: "",
      detail: "",
      textError: "",
      pageNumber: 1,
      pageCount: 0,
      zoom: 1,
      fitWidth: true,
      rendering: false,
      pageWidth: 0,
      pageHeight: 0,
      canvasWidth: 0,
      canvasHeight: 0,
      pixelRatio: 1,
      loadingTask: null,
      document: null,
      pdfWorker: null,
      worker: null,
      workerErrorHandler: null,
      renderTask: null,
      renderSequence: 0,
      renderTimer: null,
      renderFrameType: "",
      resizeObserver: null,
      resizeHandler: null,
      dprMediaQuery: null,
      dprMediaHandler: null,
      resizeFrame: null,
      resizeFrameType: "",
      stageWidth: 0,
      stageHeight: 0,
      stagePixelRatio: 1,
      storageKey: "",
      legacyStorageKey: "",
      fileHash: "",
      annotations: [],
      bookmarks: [],
      activeAnnotationId: "",
      sidebar: "annotations",
      sidebarVisible: true,
      noteDraft: "",
      noteStatus: "",
      selectionPreview: null,
      searchQuery: "",
      searchLoading: false,
      searchScanned: false,
      searchError: "",
      searchMatches: [],
      searchIndex: -1,
      searchTimer: null,
      searchSequence: 0,
      textZone: null,
      pagePlan: null,
      stagePointer: null
    };
  }

  function clampPdfZoom(value) {
    const numeric = Number(value);
    if (!Number.isFinite(numeric)) return 1;
    return Math.min(PDF_MAX_ZOOM, Math.max(PDF_MIN_ZOOM, numeric));
  }

  function normalizePdfPageNumber(value, pageCount) {
    const count = Math.max(0, Math.floor(Number(pageCount) || 0));
    if (!count) return 1;
    const numeric = Math.floor(Number(value) || 1);
    return Math.min(count, Math.max(1, numeric));
  }

  function nextPdfZoom(current, direction) {
    const value = clampPdfZoom(current);
    if (direction === "out" || Number(direction) < 0) {
      for (let index = PDF_ZOOM_LEVELS.length - 1; index >= 0; index -= 1) {
        if (PDF_ZOOM_LEVELS[index] < value - 0.001) {
          return PDF_ZOOM_LEVELS[index];
        }
      }
      return PDF_MIN_ZOOM;
    }
    for (const level of PDF_ZOOM_LEVELS) {
      if (level > value + 0.001) return level;
    }
    return PDF_MAX_ZOOM;
  }

  function pdfRenderPlan(options = {}) {
    const pageWidth = Math.max(1, Number(options.pageWidth) || 612);
    const pageHeight = Math.max(1, Number(options.pageHeight) || 792);
    const requestedZoom = clampPdfZoom(options.zoom);
    const fitWidth = options.fitWidth !== false;
    const availableWidth = Math.max(
      80,
      Number(options.availableWidth) || pageWidth * PDF_CSS_UNITS
    );
    const scale = fitWidth
      ? Math.min(availableWidth / pageWidth, PDF_MAX_ZOOM * PDF_CSS_UNITS)
      : requestedZoom * PDF_CSS_UNITS;
    const cssWidth = Math.max(1, pageWidth * scale);
    const cssHeight = Math.max(1, pageHeight * scale);
    const pixelRatio = Math.min(
      3,
      Math.max(1, Number(options.devicePixelRatio) || 1)
    );
    const areaScale = Math.sqrt(
      PDF_MAX_CANVAS_PIXELS / Math.max(1, cssWidth * cssHeight)
    );
    const widthScale = PDF_MAX_CANVAS_SIDE / cssWidth;
    const heightScale = PDF_MAX_CANVAS_SIDE / cssHeight;
    const outputScale = Math.min(
      pixelRatio,
      Number.isFinite(areaScale) ? areaScale : pixelRatio,
      widthScale,
      heightScale
    );
    const pixelWidth = Math.max(
      1,
      Math.min(
        PDF_MAX_CANVAS_SIDE,
        Math.floor(cssWidth * outputScale)
      )
    );
    const pixelHeight = Math.max(
      1,
      Math.min(
        PDF_MAX_CANVAS_SIDE,
        Math.floor(cssHeight * outputScale)
      )
    );
    return {
      scale,
      cssWidth,
      cssHeight,
      outputScale,
      pixelWidth,
      pixelHeight,
      zoom: scale / PDF_CSS_UNITS,
      fitWidth,
      pageWidth,
      pageHeight,
      pixelRatio
    };
  }

  function pdfErrorKind(error, fallbackText = "") {
    const name = String(error?.name || "");
    const code = Number(error?.code);
    const message = [
      error?.message,
      typeof error === "string" ? error : "",
      fallbackText
    ].filter(Boolean).join(" ");
    if (name === "RenderingCancelledException" ||
        /\bcancel(?:led|ed)?\b|已取消/i.test(message)) {
      return "cancelled";
    }
    if (name === "PasswordException" ||
        (name && code === 1) ||
        (name && code === 2) ||
        /password|encrypted|加密|密码/i.test(message)) {
      return "encrypted";
    }
    if (name === "InvalidPDFException" ||
        name === "FormatError" ||
        name === "MissingPDFException" ||
        /invalid pdf|malformed|corrupt|damaged|not a pdf|损坏|不是有效|格式无效|文件为空/i.test(message)) {
      return "damaged";
    }
    return "error";
  }

  function decodePdfReadBytes(result) {
    if (!result || result.ok === false) {
      throw new Error(result?.error || "无法读取 PDF 原始数据");
    }
    const declaredBytes = Number(result.bytes);
    if (Number.isFinite(declaredBytes) && declaredBytes > MAX_PREVIEW_BYTES) {
      const error = new Error("PDF 文件超过 2 MB 预览上限");
      error.code = "PDF_TOO_LARGE";
      throw error;
    }
    const content = result.content;
    let bytes;
    if (content instanceof Uint8Array) {
      bytes = content.slice(0, MAX_PREVIEW_BYTES + 1);
    } else if (content instanceof ArrayBuffer) {
      bytes = new Uint8Array(content, 0, Math.min(content.byteLength, MAX_PREVIEW_BYTES + 1));
    } else if (result.binary || String(result.encoding || "").toLowerCase() === "base64") {
      bytes = decodeBase64Bytes(content, MAX_PREVIEW_BYTES + 1);
    } else if (typeof content === "string") {
      const Encoder = window.TextEncoder ||
        (typeof TextEncoder === "function" ? TextEncoder : null);
      if (typeof Encoder !== "function") {
        throw new Error("当前环境无法解码 PDF 数据");
      }
      bytes = new Encoder().encode(content).slice(0, MAX_PREVIEW_BYTES + 1);
    } else {
      bytes = new Uint8Array(0);
    }
    if (bytes.length > MAX_PREVIEW_BYTES) {
      const error = new Error("PDF 文件超过 2 MB 预览上限");
      error.code = "PDF_TOO_LARGE";
      throw error;
    }
    if (!bytes.length) {
      const error = new Error("PDF 文件为空");
      error.code = "PDF_EMPTY";
      throw error;
    }
    return bytes;
  }

  function pdfLayoutSummary(stage, session) {
    const stageWidth = Number(stage?.clientWidth) ||
      Number(stage?.getBoundingClientRect?.().width) ||
      0;
    const stageHeight = Number(stage?.clientHeight) ||
      Number(stage?.getBoundingClientRect?.().height) ||
      0;
    return {
      stageWidth,
      stageHeight,
      storedWidth: Number(session?.stageWidth) || 0,
      storedHeight: Number(session?.stageHeight) || 0,
      pixelRatio: Number(window.devicePixelRatio) || 1,
      annotationCount: Array.isArray(session?.annotations) ? session.annotations.length : 0,
      bookmarkCount: Array.isArray(session?.bookmarks) ? session.bookmarks.length : 0
    };
  }

  function pdfHashHex(value) {
    const source = String(value || "");
    let hash = 2166136261;
    for (let index = 0; index < source.length; index += 1) {
      hash ^= source.charCodeAt(index);
      hash = Math.imul(hash, 16777619);
    }
    return (hash >>> 0).toString(16).padStart(8, "0");
  }

  function pdfBytesFingerprint(bytes) {
    const source = bytes instanceof Uint8Array
      ? bytes
      : new Uint8Array(bytes || []);
    if (!source.length) return "empty";
    let hash = 2166136261;
    const step = source.length > 65_536 ? Math.ceil(source.length / 65_536) : 1;
    for (let index = 0; index < source.length; index += step) {
      hash ^= source[index];
      hash = Math.imul(hash, 16777619);
    }
    hash ^= source.length;
    hash = Math.imul(hash, 16777619);
    let tail = 2166136261;
    for (let index = Math.max(0, source.length - 256); index < source.length; index += 1) {
      tail ^= source[index];
      tail = Math.imul(tail, 16777619);
    }
    return `${source.length.toString(36)}-${(hash >>> 0).toString(16).padStart(8, "0")}-${(tail >>> 0).toString(16).padStart(8, "0")}`;
  }

  function pdfAnnotationStorageKeys(machineId, path, hash = "") {
    const machineScope = pdfHashHex(String(machineId || ""));
    const fileScope = hash
      ? `hash-${pdfHashHex(hash)}`
      : `path-${pdfHashHex(normalizeRemotePath(path || ""))}`;
    const suffix = `${machineScope}:${fileScope}`;
    const pathSuffix = `${machineScope}:path-${pdfHashHex(normalizeRemotePath(path || ""))}`;
    return {
      current: `${PDF_ANNOTATION_PREFIX}${suffix}`,
      legacy: `${PDF_ANNOTATION_LEGACY_PREFIX}${suffix}`,
      pathCurrent: `${PDF_ANNOTATION_PREFIX}${pathSuffix}`,
      pathLegacy: `${PDF_ANNOTATION_LEGACY_PREFIX}${pathSuffix}`
    };
  }

  function clampPdfCoordinate(value, fallback = 0) {
    const numeric = Number(value);
    if (!Number.isFinite(numeric)) return fallback;
    return Math.min(1, Math.max(0, Math.round(numeric * 10_000) / 10_000));
  }

  function normalizePdfRect(input) {
    let values;
    if (Array.isArray(input)) {
      values = input.slice(0, 4).map(Number);
    } else if (input && typeof input === "object") {
      values = [input.x, input.y, input.width, input.height];
      if (values.every(Number.isFinite) &&
          (Number(input.width) > 0 || Number(input.height) > 0)) {
        const x = clampPdfCoordinate(input.x);
        const y = clampPdfCoordinate(input.y);
        const width = clampPdfCoordinate(input.width);
        const height = clampPdfCoordinate(input.height);
        return {
          x,
          y,
          width: Math.max(0.002, Math.min(1 - x, width)),
          height: Math.max(0.002, Math.min(1 - y, height))
        };
      }
    }
    if (!Array.isArray(values) || values.length < 4 || !values.every(Number.isFinite)) {
      return { x: 0.13, y: 0.15, width: 0.32, height: 0.055 };
    }
    const x1 = clampPdfCoordinate(Math.min(values[0], values[2]));
    const y1 = clampPdfCoordinate(Math.min(values[1], values[3]));
    const x2 = clampPdfCoordinate(Math.max(values[0], values[2]));
    const y2 = clampPdfCoordinate(Math.max(values[1], values[3]));
    return {
      x: x1,
      y: y1,
      width: Math.max(0.002, x2 - x1),
      height: Math.max(0.002, y2 - y1)
    };
  }

  function normalizePdfAnnotation(input = {}, index = 0, pageCount = 0) {
    if (!input || typeof input !== "object") return null;
    const source = input;
    const id = String(source.id || "").trim().slice(0, 120) ||
      `pdf-ann-${Date.now().toString(36)}-${index}`;
    const type = ["highlight", "note"].includes(source.type)
      ? source.type
      : source.kind === "note" ? "note" : "highlight";
    const maxPage = Math.max(0, Math.floor(Number(pageCount) || 0));
    const rawPage = Math.floor(Number(source.pageNumber ?? source.page ?? 1) || 1);
    const pageNumber = maxPage ? normalizePdfPageNumber(rawPage, maxPage) : Math.max(1, rawPage);
    const rect = normalizePdfRect(source.rect || source.rects?.[0]);
    const createdAt = Number.isFinite(Number(source.createdAt))
      ? Number(source.createdAt)
      : Date.now();
    const updatedAt = Number.isFinite(Number(source.updatedAt))
      ? Number(source.updatedAt)
      : createdAt;
    return {
      id,
      type,
      pageNumber,
      rect,
      quote: String(source.quote || source.selectedText || "")
        .replace(/\s+/g, " ")
        .trim()
        .slice(0, PDF_QUOTE_LIMIT),
      note: String(source.note || source.comment || "")
        .trim()
        .slice(0, PDF_NOTE_LIMIT),
      createdAt,
      updatedAt
    };
  }

  function normalizePdfBookmark(input = {}, index = 0, pageCount = 0) {
    if (!input || typeof input !== "object") return null;
    const maxPage = Math.max(0, Math.floor(Number(pageCount) || 0));
    const rawPage = Math.floor(Number(input.pageNumber ?? input.page ?? 1) || 1);
    const pageNumber = maxPage ? normalizePdfPageNumber(rawPage, maxPage) : Math.max(1, rawPage);
    const createdAt = Number.isFinite(Number(input.createdAt))
      ? Number(input.createdAt)
      : Date.now();
    return {
      id: String(input.id || "").trim().slice(0, 120) ||
        `pdf-bookmark-${Date.now().toString(36)}-${index}`,
      pageNumber,
      label: String(input.label || input.title || "").trim().slice(0, 120),
      createdAt,
      updatedAt: Number.isFinite(Number(input.updatedAt))
        ? Number(input.updatedAt)
        : createdAt
    };
  }

  function normalizePdfStore(input, pageCount = 0) {
    const source = input && typeof input === "object"
      ? input
      : {};
    const annotationValues = Array.isArray(source.annotations)
      ? source.annotations
      : Array.isArray(source.items) ? source.items : [];
    const bookmarkValues = Array.isArray(source.bookmarks)
      ? source.bookmarks
      : [];
    const seenAnnotations = new Set();
    const annotations = [];
    for (let index = 0; index < annotationValues.length; index += 1) {
      const item = normalizePdfAnnotation(annotationValues[index], index, pageCount);
      if (!item || seenAnnotations.has(item.id)) continue;
      seenAnnotations.add(item.id);
      annotations.push(item);
      if (annotations.length >= PDF_ANNOTATION_LIMIT) break;
    }
    const seenBookmarks = new Set();
    const bookmarks = [];
    for (let index = 0; index < bookmarkValues.length; index += 1) {
      const item = normalizePdfBookmark(bookmarkValues[index], index, pageCount);
      if (!item || seenBookmarks.has(item.id)) continue;
      seenBookmarks.add(item.id);
      bookmarks.push(item);
      if (bookmarks.length >= PDF_ANNOTATION_LIMIT) break;
    }
    return {
      version: 2,
      annotations,
      bookmarks,
      pageCount: Math.max(0, Math.floor(Number(pageCount) || 0))
    };
  }

  function loadPdfAnnotationStore(machineId, path, hash, pageCount = 0) {
    const keys = pdfAnnotationStorageKeys(machineId, path, hash);
    const read = (key) => {
      try {
        const raw = window.localStorage?.getItem(key);
        if (!raw) return null;
        return { key, value: JSON.parse(raw) };
      } catch {
        return null;
      }
    };
    const candidates = [
      { key: keys.current, currentVersion: true },
      { key: keys.legacy, currentVersion: false },
      { key: keys.pathCurrent, currentVersion: true, pathFallback: true },
      { key: keys.pathLegacy, currentVersion: false, pathFallback: true }
    ];
    const seenKeys = new Set();
    let selected = null;
    for (const candidate of candidates) {
      if (!candidate.key || seenKeys.has(candidate.key)) continue;
      seenKeys.add(candidate.key);
      const entry = read(candidate.key);
      if (!entry?.value || typeof entry.value !== "object") continue;
      const storedHash = String(entry.value.fileHash || "");
      if (candidate.pathFallback && hash &&
          storedHash && storedHash !== String(hash)) {
        continue;
      }
      selected = { ...candidate, ...entry };
      break;
    }
    const storedPageCount = Math.max(
      0,
      Math.floor(Number(selected?.value?.pageCount || selected?.value?.pages) || 0)
    );
    const normalized = normalizePdfStore(
      selected?.value,
      storedPageCount || pageCount
    );
    const persisted = {
      ...normalized,
      machineId: String(machineId || ""),
      path: normalizeRemotePath(path || ""),
      fileHash: String(hash || "")
    };
    const shouldMigrate = Boolean(selected && selected.key !== keys.current);
    if (shouldMigrate) {
      try {
        window.localStorage?.setItem(keys.current, JSON.stringify(persisted));
        const removable = new Set([keys.legacy, keys.pathCurrent, keys.pathLegacy]);
        for (const oldKey of removable) {
          if (oldKey && oldKey !== keys.current) {
            window.localStorage?.removeItem(oldKey);
          }
        }
      } catch {}
    }
    return {
      ...normalized,
      storageKey: keys.current,
      legacyStorageKey: keys.legacy,
      storedPageCount,
      migrated: shouldMigrate
    };
  }

  function persistPdfAnnotationStore(session) {
    if (!session || !session.storageKey) return false;
    const normalized = normalizePdfStore({
      annotations: session.annotations,
      bookmarks: session.bookmarks
    }, session.pageCount);
    session.annotations = normalized.annotations;
    session.bookmarks = normalized.bookmarks;
    const payload = {
      version: 2,
      machineId: String(session.machineId || ""),
      path: String(session.path || ""),
      fileHash: String(session.fileHash || ""),
      annotations: normalized.annotations,
      bookmarks: normalized.bookmarks,
      pageCount: normalized.pageCount,
      updatedAt: Date.now()
    };
    try {
      window.localStorage?.setItem(session.storageKey, JSON.stringify(payload));
      return true;
    } catch {
      session.noteStatus = t("本地存储不可用或已满，当前更改将仅保留在本次会话。", "Local storage is unavailable or full; changes remain in this session only.");
      return false;
    }
  }

  function pdfAnnotationDisplayRect(annotation, plan) {
    const rect = normalizePdfRect(annotation?.rect);
    const width = Number(plan?.cssWidth) || 0;
    const height = Number(plan?.cssHeight) || 0;
    if (width <= 0 || height <= 0) {
      return {
        left: rect.x,
        top: rect.y,
        width: rect.width,
        height: rect.height
      };
    }
    return {
      left: rect.x * width,
      top: rect.y * height,
      width: Math.max(2, rect.width * width),
      height: Math.max(2, rect.height * height)
    };
  }

  function pdfStagePointToPageFraction(stage, plan, clientX, clientY) {
    if (!stage || !plan) return null;
    const rect = stage.getBoundingClientRect?.();
    const width = Number(rect?.width) || Number(stage.clientWidth) || 0;
    const height = Number(rect?.height) || Number(stage.clientHeight) || 0;
    if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) {
      return null;
    }
    const stageClientX = Number(rect?.left) || 0;
    const stageClientY = Number(rect?.top) || 0;
    const canvasLeft = stageClientX + Math.max(0, (width - Number(plan.cssWidth)) / 2);
    const canvasTop = stageClientY + 12;
    return {
      x: clampPdfCoordinate(
        (Number(clientX) - canvasLeft) / Math.max(1, Number(plan.cssWidth))
      ),
      y: clampPdfCoordinate(
        (Number(clientY) - canvasTop) / Math.max(1, Number(plan.cssHeight))
      )
    };
  }

  function pdfSearchTokens(query) {
    return String(query || "")
      .trim()
      .split(/\s+/)
      .filter(Boolean)
      .map((token) => token.toLocaleLowerCase());
  }

  function findPdfSearchMatches(text, query, pageNumber = 1) {
    const normalizedText = String(text || "");
    const tokens = pdfSearchTokens(query);
    if (!normalizedText || !tokens.length) return [];
    const haystack = normalizedText.toLocaleLowerCase();
    const firstToken = tokens[0];
    const matches = [];
    let cursor = 0;
    while (cursor < haystack.length) {
      const found = haystack.indexOf(firstToken, cursor);
      if (found < 0) break;
      let matched = true;
      let lastIndex = found + firstToken.length - 1;
      for (let index = 1; index < tokens.length; index += 1) {
        const token = tokens[index];
        let searchFrom = lastIndex + 1;
        let tokenIndex = -1;
        while (searchFrom < haystack.length) {
          const candidate = haystack.indexOf(token, searchFrom);
          if (candidate < 0) break;
          if (candidate > lastIndex + 18) break;
          tokenIndex = candidate;
          break;
        }
        if (tokenIndex < 0) {
          matched = false;
          break;
        }
        lastIndex = tokenIndex + token.length - 1;
      }
      if (!matched) {
        cursor = found + Math.max(1, firstToken.length);
        continue;
      }
      const end = lastIndex + 1;
      matches.push({
        pageNumber: normalizePdfPageNumber(pageNumber, Math.max(1, Number(pageNumber) || 1)),
        start: found,
        end,
        text: normalizedText.slice(found, end)
      });
      cursor = Math.max(found + Math.max(1, firstToken.length), end);
      if (matches.length >= 5000) break;
    }
    return matches;
  }

  function rectsIntersectPdf(a, b) {
    return Boolean(
      a &&
      b &&
      a.left < b.right &&
      a.right > b.left &&
      a.top < b.bottom &&
      a.bottom > b.top
    );
  }

  function pdfSelectionToPageRect(selection, stage, plan) {
    if (!selection || !stage || !plan) return null;
    const clientRects = typeof selection.getRangeAt === "function"
      ? Array.from(
          selection.rangeCount
            ? selection.getRangeAt(0).getClientRects?.() || []
            : []
        )
      : Array.isArray(selection.clientRects) ? selection.clientRects : [];
    const rects = clientRects.map((item) => ({
      left: Number(item.left),
      top: Number(item.top),
      right: Number(item.right ?? Number(item.left) + Number(item.width || 0)),
      bottom: Number(item.bottom ?? Number(item.top) + Number(item.height || 0))
    }));
    const stageRect = stage.getBoundingClientRect?.();
    const stageWidth = Number(stageRect?.width) || Number(stage.clientWidth) || 0;
    const stageHeight = Number(stageRect?.height) || Number(stage.clientHeight) || 0;
    const stageLeft = Number(stageRect?.left) || 0;
    const stageTop = Number(stageRect?.top) || 0;
    const canvasLeft = stageWidth > 0
      ? stageLeft + Math.max(0, (stageWidth - Number(plan.cssWidth)) / 2)
      : 0;
    const canvasTop = stageHeight > 0 ? stageTop + 12 : 0;
    const canvasBounds = stageWidth > 0 && stageHeight > 0
      ? {
          left: canvasLeft,
          top: canvasTop,
          right: canvasLeft + Number(plan.cssWidth),
          bottom: canvasTop + Number(plan.cssHeight)
        }
      : { left: 0, top: 0, right: Number(plan.cssWidth), bottom: Number(plan.cssHeight) };
    const visible = rects.filter((rect) =>
      Number.isFinite(rect.left) &&
      Number.isFinite(rect.top) &&
      rect.right > rect.left &&
      rect.bottom > rect.top &&
      rectsIntersectPdf(rect, canvasBounds)
    );
    if (!visible.length) return null;
    const union = {
      left: Math.min(...visible.map((rect) => rect.left)),
      top: Math.min(...visible.map((rect) => rect.top)),
      right: Math.max(...visible.map((rect) => rect.right)),
      bottom: Math.max(...visible.map((rect) => rect.bottom))
    };
    return {
      x: clampPdfCoordinate((union.left - canvasBounds.left) / Math.max(1, Number(plan.cssWidth))),
      y: clampPdfCoordinate((union.top - canvasBounds.top) / Math.max(1, Number(plan.cssHeight))),
      width: clampPdfCoordinate((union.right - union.left) / Math.max(1, Number(plan.cssWidth))),
      height: clampPdfCoordinate((union.bottom - union.top) / Math.max(1, Number(plan.cssHeight)))
    };
  }

  function pdfSelectionText(selection) {
    return String(selection?.toString?.() || selection?.text || "")
      .replace(/\s+/g, " ")
      .trim()
      .slice(0, PDF_QUOTE_LIMIT);
  }

  function normalizePdfTextZone(zone, pageCount = 0) {
    if (!zone || typeof zone !== "object") return [];
    const rawPages = Array.isArray(zone.pages)
      ? zone.pages
      : Array.isArray(zone)
        ? zone
        : [];
    const pages = rawPages.map((item, index) => ({
      pageNumber: Math.max(1, Math.floor(Number(item?.pageNumber ?? item?.page ?? index + 1) || index + 1)),
      text: String(item?.text ?? item?.content ?? item ?? "").slice(0, MAX_PREVIEW_CHARS)
    }));
    if (pageCount > 0) {
      const normalized = [];
      for (let pageNumber = 1; pageNumber <= pageCount; pageNumber += 1) {
        const found = pages.find((item) => item.pageNumber === pageNumber);
        normalized.push({
          pageNumber,
          text: found?.text || ""
        });
      }
      return normalized;
    }
    return pages;
  }

  function splitPdfTextIntoPages(text, pageCount = 0) {
    const source = String(text || "");
    const declaredCount = Math.max(0, Math.floor(Number(pageCount) || 0));
    if (!source) {
      return Array.from({ length: declaredCount }, (_, index) => ({
        pageNumber: index + 1,
        text: ""
      }));
    }
    const explicit = source.split("\f");
    if (explicit.length > 1) {
      return explicit.map((value, index) => ({
        pageNumber: index + 1,
        text: value
      }));
    }
    if (declaredCount > 1) {
      const paragraphs = source.split(/\n{2,}/).filter(Boolean);
      if (paragraphs.length === declaredCount) {
        return paragraphs.map((value, index) => ({
          pageNumber: index + 1,
          text: value
        }));
      }
    }
    const chunks = [];
    const pageSize = Math.max(1, Math.ceil(source.length / Math.max(1, declaredCount || 1)));
    if (declaredCount <= 1 || source.length < 80) {
      chunks.push(source);
    } else {
      for (let index = 0; index < declaredCount && index * pageSize < source.length; index += 1) {
        chunks.push(source.slice(index * pageSize, (index + 1) * pageSize));
      }
    }
    return chunks.map((value, index) => ({
      pageNumber: index + 1,
      text: value
    }));
  }

  async function extractPdfTextPages(session, sequence = 0) {
    const stillCurrent = () =>
      currentPdfSession(session) &&
      (!sequence || session.searchSequence === sequence);
    const documentProxy = session?.document;
    if (!stillCurrent() ||
        session.phase !== "ready" ||
        !documentProxy ||
        typeof documentProxy.getPage !== "function" ||
        typeof session.document?.getPage !== "function") {
      session.textZone = {
        loading: false,
        error: "",
        pages: []
      };
      return;
    }
    const pages = [];
    let error = "";
    for (let pageNumber = 1; pageNumber <= session.pageCount; pageNumber += 1) {
      if (!stillCurrent()) return;
      try {
        const page = await documentProxy.getPage(pageNumber);
        if (!stillCurrent()) return;
        let text = "";
        if (typeof page.getTextContent === "function") {
          const content = await page.getTextContent({
            normalizeWhitespace: true,
            disableCombineTextItems: false
          });
          text = Array.isArray(content?.items)
            ? content.items.map((item) =>
                typeof item === "string"
                  ? item
                  : String(item?.str ?? item?.text ?? "")
              ).join(" ")
            : "";
        } else if (typeof page.getText === "function") {
          text = String(await page.getText() || "");
        } else {
          error = error || t("PDF.js 未提供文本内容接口", "PDF.js does not expose a text content API");
        }
        pages.push({ pageNumber, text: text.replace(/\s+/g, " ").trim() });
        try {
          page.cleanup?.();
        } catch {}
      } catch (caught) {
        if (!stillCurrent()) return;
        error = caught?.message || String(caught) || t("无法提取页面文本", "Unable to extract page text");
      }
    }
    if (!stillCurrent()) return;
    session.textZone = {
      loading: false,
      error,
      pages
    };
  }

  function pdfSearchMatchesForSession(session, query) {
    const tokens = pdfSearchTokens(query);
    const pages = normalizePdfTextZone(session?.textZone, session?.pageCount || 0);
    if (!tokens.length || !pages.length) return [];
    const localMatches = [];
    const globalMatches = [];
    pages.forEach((page) => {
      const pageText = String(page.text || "").slice(0, 200_000);
      const found = findPdfSearchMatches(pageText, query, page.pageNumber);
      found.forEach((match) => {
        localMatches.push({
          ...match,
          pageNumber: page.pageNumber
        });
      });
    });
    for (const match of localMatches) {
      const pageMatches = localMatches
        .filter((item) => item.pageNumber === match.pageNumber);
      const pageOrder = pageMatches.indexOf(match);
      globalMatches.push({
        ...match,
        index: globalMatches.length,
        localIndex: Math.max(1, pageOrder + 1),
        total: pageMatches.length
      });
    }
    return globalMatches;
  }

  function updatePdfSearchState(session, query, options = {}) {
    if (!currentPdfSession(session)) return false;
    const normalizedQuery = String(query ?? "").trim().slice(0, 200);
    const targetIndex = options.targetIndex ?? (options.preserveSelection
      ? session.searchIndex
      : 0);
    session.searchSequence += 1;
    const sequence = session.searchSequence;
    if (session.searchTimer !== null) {
      clearTimeout(session.searchTimer);
      session.searchTimer = null;
    }
    session.searchQuery = normalizedQuery;
    session.searchError = "";
    session.searchMatches = [];
    session.searchIndex = -1;
    session.searchScanned = false;
    session.searchLoading = false;
    if (!normalizedQuery) {
      session.searchMatches = [];
      session.searchIndex = -1;
      session.searchLoading = false;
      session.searchScanned = false;
      render();
      return true;
    }
    if (session.phase !== "ready" || !session.document) {
      session.searchMatches = [];
      session.searchIndex = -1;
      session.searchLoading = false;
      session.searchScanned = false;
      session.searchError = session.phase === "loading"
        ? ""
        : pdfErrorPresentation(session).message;
      render();
      return true;
    }
    const run = async () => {
      session.searchTimer = null;
      if (!currentPdfSession(session) ||
          sequence !== session.searchSequence ||
          session.searchQuery !== normalizedQuery) {
        return;
      }
      session.searchLoading = true;
      render();
      try {
        if ((!session.textZone || session.textZone.loading) &&
            session.phase === "ready") {
          session.textZone = { loading: true, error: "", pages: [] };
          await extractPdfTextPages(session, sequence);
        }
        if (!currentPdfSession(session) ||
            sequence !== session.searchSequence ||
            session.searchQuery !== normalizedQuery) {
          return;
        }
        if (!session.textZone &&
            state.preview?.textLoading &&
            String(state.preview.text || "").trim()) {
          session.textZone = {
            loading: false,
            error: state.preview.textError || "",
            pages: splitPdfTextIntoPages(state.preview.text, session.pageCount)
          };
        }
        if (!session.textZone) {
          session.textZone = { loading: false, error: "", pages: [] };
        }
        session.searchMatches = pdfSearchMatchesForSession(session, normalizedQuery);
        const matchCount = session.searchMatches.length;
        session.searchIndex = matchCount
          ? Math.min(matchCount - 1, Math.max(0, Number(targetIndex) || 0))
          : -1;
        session.searchScanned = true;
        session.searchLoading = false;
        if (!session.searchMatches.length && session.textZone?.error) {
          session.searchError = session.textZone.error;
        }
        if (session.searchIndex >= 0) {
          const match = session.searchMatches[session.searchIndex];
        if (session.pageNumber !== match.pageNumber) {
          session.selectionPreview = null;
        }
          session.pageNumber = normalizePdfPageNumber(
            match.pageNumber,
            session.pageCount
          );
          session.view = "pages";
        }
        render();
      } catch (error) {
        if (!currentPdfSession(session) ||
            sequence !== session.searchSequence) {
          return;
        }
        session.searchLoading = false;
        session.searchScanned = true;
        session.searchMatches = [];
        session.searchIndex = -1;
        session.searchError = error?.message || String(error) ||
          t("PDF 搜索失败", "PDF search failed");
        render();
      }
    };
    if (options.immediate === true) {
      void run();
      return true;
    }
    session.searchTimer = setTimeout(run, PDF_SEARCH_DEBOUNCE_MS);
    render();
    return true;
  }

  function stepPdfSearch(delta) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session) ||
        !session.searchMatches.length) {
      return false;
    }
    const count = session.searchMatches.length;
    const next = ((session.searchIndex + (Number(delta) || 0)) % count + count) % count;
    session.searchIndex = next;
    const match = session.searchMatches[next];
    if (session.pageNumber !== match.pageNumber) {
      session.selectionPreview = null;
    }
    session.pageNumber = normalizePdfPageNumber(match.pageNumber, session.pageCount);
    session.view = "pages";
    render();
    return true;
  }

  function pdfSearchNavigationState(session) {
    const count = session.searchMatches.length;
    return {
      count,
      current: count && session.searchIndex >= 0 ? session.searchIndex + 1 : 0,
      canPrevious: count > 0,
      canNext: count > 0
    };
  }

  function capturePdfSelection() {
    const session = state.pdfPreview;
    if (!currentPdfSession(session) ||
        session.phase !== "ready" ||
        session.view !== "pages" ||
        !session.pagePlan) {
      return null;
    }
    const selection = window.getSelection?.() || document.getSelection?.();
    const stage = state.root?.querySelector?.('[data-tf-region="pdf-stage"]');
    if (!selection || !stage) return null;
    const text = pdfSelectionText(selection);
    const rect = pdfSelectionToPageRect(selection, stage, session.pagePlan);
    if (!text && !rect) return null;
    const normalized = normalizePdfAnnotation({
      type: "highlight",
      pageNumber: session.pageNumber,
      rect: rect || normalizePdfRect([
        0.13,
        0.15,
        0.45,
        0.21
      ]),
      quote: text
    });
    session.selectionPreview = normalized && {
      ...normalized,
      rect: rect || normalized.rect
    };
    session.activeAnnotationId = "";
    session.sidebar = "annotations";
    session.noteDraft = "";
    session.noteStatus = t(
      `已捕获第 ${session.pageNumber} 页选区`,
      `Captured selection on page ${session.pageNumber}`
    );
    render();
    return session.selectionPreview;
  }

  function addPdfAnnotation(input = {}) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session) || session.phase !== "ready" || !session.pageCount) {
      return null;
    }
    const source = input && typeof input === "object" ? input : {};
    const rect = source.rect || session.selectionPreview?.rect
      ? normalizePdfRect(source.rect || session.selectionPreview?.rect)
      : normalizePdfRect([
          0.22,
          0.22,
          0.42,
          0.28
        ]);
    const annotation = normalizePdfAnnotation({
      id: source.id || `pdf-ann-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`,
      type: source.type || "highlight",
      pageNumber: source.pageNumber ?? session.pageNumber,
      rect,
      quote: source.quote ?? session.selectionPreview?.quote ?? "",
      note: source.note ?? session.noteDraft ?? "",
      createdAt: Date.now(),
      updatedAt: Date.now()
    }, session.annotations.length, session.pageCount);
    if (!annotation) return null;
    if (session.annotations.length >= PDF_ANNOTATION_LIMIT) {
      session.noteStatus = t(
        `最多保存 ${PDF_ANNOTATION_LIMIT} 条批注；请先删除旧批注。`,
        `Up to ${PDF_ANNOTATION_LIMIT} annotations are supported; delete old ones first.`
      );
      render();
      return null;
    }
    session.annotations = [...session.annotations, annotation];
    session.activeAnnotationId = annotation.id;
    session.selectionPreview = null;
    session.noteDraft = annotation.note || "";
    session.noteStatus = t("批注已保存到本地。", "Annotation saved locally.");
    session.sidebar = "annotations";
    session.sidebarVisible = true;
    persistPdfAnnotationStore(session);
    render();
    return annotation;
  }

  function updatePdfAnnotationNote(annotationId, note) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session)) return false;
    const id = String(annotationId || "");
    const index = session.annotations.findIndex((item) => item.id === id);
    if (index < 0) return false;
    const nextNote = String(note ?? "").trim().slice(0, PDF_NOTE_LIMIT);
    if (session.annotations[index].note === nextNote) return false;
    const annotations = session.annotations.slice();
    annotations[index] = {
      ...annotations[index],
      note: nextNote,
      updatedAt: Date.now()
    };
    session.annotations = annotations;
    session.noteDraft = nextNote;
    session.activeAnnotationId = id;
    session.noteStatus = t("备注已更新并保存。", "Note updated and saved.");
    persistPdfAnnotationStore(session);
    render();
    return true;
  }

  function removePdfAnnotation(annotationId) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session)) return false;
    const id = String(annotationId || "");
    const next = session.annotations.filter((item) => item.id !== id);
    if (next.length === session.annotations.length) return false;
    session.annotations = next;
    if (session.activeAnnotationId === id) {
      session.activeAnnotationId = "";
      session.noteDraft = "";
    }
    session.noteStatus = t("批注已删除。", "Annotation deleted.");
    persistPdfAnnotationStore(session);
    render();
    return true;
  }

  function clearPdfAnnotations() {
    const session = state.pdfPreview;
    if (!currentPdfSession(session) || !session.annotations.length) return false;
    session.annotations = [];
    session.activeAnnotationId = "";
    session.noteDraft = "";
    session.noteStatus = t("已清空当前 PDF 的全部批注。", "All annotations for this PDF were cleared.");
    persistPdfAnnotationStore(session);
    render();
    return true;
  }

  function togglePdfBookmark(pageNumber = state.pdfPreview.pageNumber) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session) || session.phase !== "ready" || !session.pageCount) {
      return false;
    }
    const page = normalizePdfPageNumber(pageNumber, session.pageCount);
    const existing = session.bookmarks.find((item) => item.pageNumber === page);
    if (existing) {
      session.bookmarks = session.bookmarks.filter((item) => item.id !== existing.id);
    } else {
      const bookmark = normalizePdfBookmark({
        id: `pdf-bookmark-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`,
        pageNumber: page,
        createdAt: Date.now(),
        updatedAt: Date.now()
      }, session.bookmarks.length, session.pageCount);
      session.bookmarks = [...session.bookmarks, bookmark];
    }
    session.sidebar = "bookmarks";
    session.noteStatus = existing
      ? t("已移除书签。", "Bookmark removed.")
      : t("已添加书签。", "Bookmark added.");
    persistPdfAnnotationStore(session);
    render();
    return !existing;
  }

  function removePdfBookmark(bookmarkId) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session)) return false;
    const next = session.bookmarks.filter((item) => item.id !== bookmarkId);
    if (next.length === session.bookmarks.length) return false;
    session.bookmarks = next;
    session.noteStatus = t("书签已移除。", "Bookmark removed.");
    persistPdfAnnotationStore(session);
    render();
    return true;
  }

  function jumpToPdfBookmark(bookmarkId) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session)) return false;
    const bookmark = session.bookmarks.find((item) => item.id === bookmarkId);
    if (!bookmark) return false;
    return setPdfPage(bookmark.pageNumber);
  }

  function pdfAnnotationJson(session = state.pdfPreview) {
    return JSON.stringify({
      version: 2,
      kind: "orbitdesk-pdf-annotations",
      exportedAt: new Date().toISOString(),
      machineId: String(session?.machineId || ""),
      path: String(session?.path || ""),
      fileHash: String(session?.fileHash || ""),
      annotations: Array.isArray(session?.annotations) ? session.annotations : [],
      bookmarks: Array.isArray(session?.bookmarks) ? session.bookmarks : []
    }, null, 2);
  }

  function sessionNoteDraft() {
    const session = state.pdfPreview;
    if (!currentPdfSession(session)) return "";
    const field = state.root?.querySelector?.('[data-tf-input="pdf-note"]');
    return field && typeof field.value === "string"
      ? field.value
      : String(session.noteDraft || "");
  }

  function jumpToPdfAnnotation(annotationId) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session)) return false;
    const annotation = session.annotations.find((item) => item.id === annotationId);
    if (!annotation) return false;
    session.activeAnnotationId = annotation.id;
    session.noteDraft = annotation.note || "";
    session.sidebar = "annotations";
    session.sidebarVisible = true;
    if (session.pageNumber !== annotation.pageNumber || session.view !== "pages") {
      session.pageNumber = normalizePdfPageNumber(annotation.pageNumber, session.pageCount);
      session.view = "pages";
      render();
    } else {
      render();
    }
    return true;
  }

  async function copyPdfAnnotationJson() {
    const session = state.pdfPreview;
    if (!currentPdfSession(session)) return false;
    const payload = pdfAnnotationJson(session);
    try {
      if (!navigator.clipboard?.writeText) throw new Error("clipboard unavailable");
      await navigator.clipboard.writeText(payload);
      notify(t("批注 JSON 已复制到剪贴板。", "Annotation JSON copied to clipboard."), "success");
      return true;
    } catch {
      try {
        const area = document.createElement("textarea");
        area.value = payload;
        if (area.style) {
          area.style.position = "fixed";
          area.style.opacity = "0";
        }
        document.body.appendChild(area);
        area.select?.();
        const copied = document.execCommand?.("copy");
        area.remove?.();
        if (copied) {
          notify(t("批注 JSON 已复制到剪贴板。", "Annotation JSON copied to clipboard."), "success");
          return true;
        }
      } catch {}
      notify(t("复制批注 JSON 失败。", "Unable to copy annotation JSON."), "error");
      return false;
    }
  }

  function formatHexDump(bytesInput, maxBytes = HEX_PREVIEW_BYTES) {
    const bytes = bytesInput instanceof Uint8Array
      ? bytesInput
      : new Uint8Array(bytesInput || []);
    const limit = Math.max(0, Number(maxBytes) || HEX_PREVIEW_BYTES);
    const visible = bytes.slice(0, limit);
    const lines = [];
    for (let offset = 0; offset < visible.length; offset += 16) {
      const chunk = visible.slice(offset, offset + 16);
      const hex = Array.from(chunk, (byte) => byte.toString(16).padStart(2, "0"))
        .join(" ")
        .padEnd(47, " ");
      const ascii = Array.from(chunk, (byte) =>
        byte >= 32 && byte <= 126 ? String.fromCharCode(byte) : "."
      ).join("");
      lines.push(`${offset.toString(16).padStart(8, "0")}  ${hex}  |${ascii}|`);
    }
    return lines.join("\n");
  }

  function splitFileName(name, isDirectory = false) {
    const value = String(name || "");
    if (isDirectory) return { stem: value, extension: "" };
    const dot = value.lastIndexOf(".");
    if (dot <= 0) return { stem: value, extension: "" };
    return {
      stem: value.slice(0, dot),
      extension: value.slice(dot)
    };
  }

  function validateRenameLeaf(value) {
    const leaf = String(value ?? "").trim();
    if (!leaf ||
        leaf === "." ||
        leaf === ".." ||
        leaf.includes("/") ||
        leaf.includes("\\") ||
        /[\u0000-\u001f\u007f]/.test(leaf)) {
      return {
        valid: false,
        error: t("名称不能为空，且不能包含斜杠或控制字符。", "Name cannot be empty or contain slashes or control characters.")
      };
    }
    if (leaf.length > 255) {
      return {
        valid: false,
        error: t("名称不能超过 255 个字符。", "Name cannot exceed 255 characters.")
      };
    }
    return { valid: true, value: leaf };
  }

  function escapeRegExp(value) {
    if (typeof Utils.escapeRegExp === "function") return Utils.escapeRegExp(value);
    return String(value || "").replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  }

  function expandBatchRenameTemplate(template, context) {
    return String(template || "").replace(
      /\{\{(name|ext|index)\}\}|\{(name|ext|index)\}/g,
      (_match, escapedToken, token) => {
        const key = escapedToken || token;
        if (escapedToken) return `{${escapedToken}}`;
        if (key === "name") return context.name;
        if (key === "ext") return context.ext;
        return String(context.index);
      }
    );
  }

  function buildBatchRenamePlan(dialog) {
    const entries = Array.isArray(dialog?.entries) ? dialog.entries : [];
    const mode = BATCH_RENAME_MODES.includes(dialog?.mode)
      ? dialog.mode
      : "replace";
    const selectedPaths = new Set(entries.map((entry) => normalizeRemotePath(entry.path)));
    const selectedNames = new Set(
      entries.map((entry) => String(entry.name || baseNameRemotePath(entry.path)))
    );
    const occupied = new Set(
      state.entries
        .filter((entry) => !selectedPaths.has(normalizeRemotePath(entry.path)))
        .map((entry) => String(entry.name || baseNameRemotePath(entry.path)))
    );
    const seen = new Set();
    const find = String(dialog?.find ?? "");
    const replace = String(dialog?.replace ?? "");
    const prefix = String(dialog?.prefix ?? "");
    const suffix = String(dialog?.suffix ?? "");
    const start = Number.isInteger(Number(dialog?.start)) ? Math.max(0, Number(dialog.start)) : 1;
    const padding = Math.min(6, Math.max(1, Number(dialog?.padding) || 2));
    const caseSensitive = Boolean(dialog?.caseSensitive);
    if (mode === "regex" && find) {
      try {
        new RegExp(find, caseSensitive ? "g" : "gi");
      } catch (error) {
        const message = t(
          `正则表达式无效：${error?.message || "语法错误"}`,
          `Invalid regular expression: ${error?.message || "syntax error"}`
        );
        const items = entries.map((entry) => {
          const oldName = String(entry.name || baseNameRemotePath(entry.path));
          return {
            ...entry,
            oldName,
            newName: oldName,
            status: "unchanged",
            error: message
          };
        });
        return {
          items,
          changedCount: 0,
          unchangedCount: items.length,
          invalidCount: 0,
          conflictCount: 0,
          error: message
        };
      }
    }
    const items = entries.map((entry, index) => {
      const oldName = String(entry.name || baseNameRemotePath(entry.path));
      const directory = entryIsDirectory(entry);
      const parts = splitFileName(oldName, directory);
      let newName = oldName;
      if (mode === "replace") {
        if (find) {
          const replacement = BATCH_RENAME_TEMPLATE_TOKEN.test(replace)
            ? expandBatchRenameTemplate(replace, {
                name: parts.stem,
                ext: parts.extension,
                index: index + 1
              })
            : replace;
          if (caseSensitive) {
            newName = oldName.split(find).join(replacement);
          } else {
            newName = oldName.replace(
              new RegExp(escapeRegExp(find), "gi"),
              () => replacement
            );
          }
        }
      } else if (mode === "regex") {
        if (find) {
          const expression = new RegExp(
            find,
            caseSensitive ? "g" : "gi"
          );
          const replacement = replace.replace(/\$0/g, () => "$&");
          newName = oldName.replace(expression, replacement);
        }
      } else if (mode === "prefix") {
        newName = `${prefix}${oldName}`;
      } else if (mode === "suffix") {
        newName = `${parts.stem}${suffix}${parts.extension}`;
      } else if (mode === "sequence") {
        const base = prefix.trim() || "item";
        newName = `${base}-${String(start + index).padStart(padding, "0")}${parts.extension}`;
      }
      const checked = validateRenameLeaf(newName);
      let status = "ok";
      let error = "";
      if (!checked.valid) {
        status = "invalid";
        error = checked.error;
      } else if (checked.value === oldName) {
        status = "unchanged";
        newName = oldName;
      } else if (occupied.has(checked.value)) {
        status = "conflict";
        error = t("当前目录已存在同名项目。", "An item with this name already exists.");
      } else if (selectedNames.has(checked.value)) {
        status = "conflict";
        error = t("目标名称与另一个待重命名项目冲突。", "The target name conflicts with another selected item.");
      } else if (seen.has(checked.value)) {
        status = "conflict";
        error = t("批量重命名结果存在重复名称。", "The batch result contains duplicate names.");
      } else {
        newName = checked.value;
        seen.add(newName);
      }
      return {
        ...entry,
        oldName,
        newName,
        status,
        error
      };
    });
    return {
      items,
      changedCount: items.filter((item) => item.status === "ok").length,
      unchangedCount: items.filter((item) => item.status === "unchanged").length,
      invalidCount: items.filter((item) => item.status === "invalid").length,
      conflictCount: items.filter((item) => item.status === "conflict").length,
      error: ""
    };
  }

  function entryFileIcon(entry) {
    if (entryIsDirectory(entry)) return "folder";
    const name = String(entry?.name || "").toLowerCase();
    if (isImageFile(entry)) return "eye";
    if (/\.(?:zip|tar|gz|bz2|xz|7z|rar)$/.test(name)) return "package";
    if (/\.(?:sh|bash|zsh|py|js|mjs|cjs|ts|php|rb|go|rs|java|c|cpp|h|json|ya?ml|toml|ini|conf|env)$/.test(name)) {
      return "code";
    }
    if (/\.(?:txt|md|markdown|log)$/.test(name)) return "file";
    return "file";
  }

  function entryKindLabel(entry) {
    if (entryIsDirectory(entry)) return t("目录", "Folder");
    if (entry.type === "symlink") return t("链接", "Link");
    const extension = String(entry.name || "").includes(".")
      ? String(entry.name).split(".").pop().toUpperCase()
      : "";
    return extension ? `${extension} ${t("文件", "file")}` : t("文件", "File");
  }

  function compareEntryNames(left, right) {
    return String(left?.name || "").localeCompare(
      String(right?.name || ""),
      undefined,
      { numeric: true, sensitivity: "base" }
    );
  }

  function modifiedSortValue(value) {
    const raw = String(value || "").trim();
    if (!raw) return Number.NEGATIVE_INFINITY;
    const parsed = new Date(raw.includes("T") || raw.includes("-") ? raw : `${raw} UTC`);
    return Number.isNaN(parsed.getTime()) ? Number.NEGATIVE_INFINITY : parsed.getTime();
  }

  function sortedEntries(entries, sortKey = state.sortKey, sortDir = state.sortDir) {
    const key = SORT_KEYS.includes(sortKey) ? sortKey : "name";
    const multiplier = sortDir === "desc" ? -1 : 1;
    return [...entries].sort((left, right) => {
      const directoryDelta = Number(entryIsDirectory(right)) - Number(entryIsDirectory(left));
      if (directoryDelta !== 0) return directoryDelta;
      let delta = 0;
      if (key === "size") {
        const leftSize = entryIsDirectory(left) ? -1 : Number(left.size) || 0;
        const rightSize = entryIsDirectory(right) ? -1 : Number(right.size) || 0;
        delta = leftSize - rightSize;
        if (delta === 0) delta = compareEntryNames(left, right);
      } else if (key === "modified") {
        delta = modifiedSortValue(left.modified) - modifiedSortValue(right.modified);
        if (delta === 0) delta = compareEntryNames(left, right);
      } else {
        delta = compareEntryNames(left, right);
      }
      return delta * multiplier;
    });
  }

  function setSort(key, direction) {
    if (!SORT_KEYS.includes(key)) return false;
    if (direction === "asc" || direction === "desc") {
      state.sortKey = key;
      state.sortDir = direction;
    } else if (state.sortKey === key) {
      state.sortDir = state.sortDir === "asc" ? "desc" : "asc";
    } else {
      state.sortKey = key;
      state.sortDir = key === "name" ? "asc" : "desc";
    }
    render();
    return true;
  }

  function sortArrow(key) {
    if (state.sortKey !== key) return "↕";
    return state.sortDir === "desc" ? "↓" : "↑";
  }

  function filteredEntries() {
    const query = state.filter.trim().toLowerCase();
    const entries = sortedEntries(state.entries);
    if (!query) return entries;
    return entries.filter((entry) =>
      [entry.name, entry.path, entry.modified, entry.permissions, entryKindLabel(entry)]
        .some((value) => String(value || "").toLowerCase().includes(query))
    );
  }

  function normalizeSearchEntry(entry) {
    if (!entry || typeof entry !== "object") return null;
    const type = String(entry.type || "").toLowerCase();
    if (!["file", "directory", "symlink"].includes(type)) return null;
    const rawPath = String(entry.path || "").trim();
    if (!rawPath.startsWith("/")) return null;
    const pathValue = normalizeRemotePath(rawPath);
    if (!pathValue.startsWith("/")) return null;
    return normalizeEntry({ ...entry, type }, parentRemotePath(pathValue));
  }

  function normalizeSearchType(value) {
    const type = String(value ?? "all").trim().toLowerCase();
    return ["all", "file", "directory", "symlink"].includes(type)
      ? type
      : "all";
  }

  function parseSearchSizeKb(value) {
    const raw = String(value ?? "").trim();
    if (!raw) return null;
    if (!/^\d+$/.test(raw)) return Number.NaN;
    const numeric = Number(raw);
    if (!Number.isInteger(numeric) ||
        numeric < 0 ||
        numeric > SEARCH_FILTER_MAX_KB) {
      return Number.NaN;
    }
    return numeric;
  }

  function resetSearchFilters() {
    state.searchType = "all";
    state.searchMinSizeKb = "";
    state.searchMaxSizeKb = "";
    state.searchModifiedWithinDays = 0;
  }

  function searchFiltersPayload() {
    const payload = {};
    const type = normalizeSearchType(state.searchType);
    if (type !== "all") payload.type = type;
    const minKb = parseSearchSizeKb(state.searchMinSizeKb);
    const maxKb = parseSearchSizeKb(state.searchMaxSizeKb);
    if (Number.isInteger(minKb)) payload.minSizeBytes = minKb * 1024;
    if (Number.isInteger(maxKb)) payload.maxSizeBytes = maxKb * 1024;
    const modifiedDays = Number(state.searchModifiedWithinDays);
    if (Number.isInteger(modifiedDays) &&
        SEARCH_MODIFIED_OPTIONS.some((option) => option.value === modifiedDays) &&
        modifiedDays > 0) {
      payload.modifiedWithinDays = modifiedDays;
    }
    return payload;
  }

  function searchExportFilters() {
    const payload = searchFiltersPayload();
    return {
      type: payload.type || "all",
      minSizeBytes: payload.minSizeBytes ?? null,
      maxSizeBytes: payload.maxSizeBytes ?? null,
      modifiedWithinDays: payload.modifiedWithinDays || 0
    };
  }

  function searchFilterKey() {
    return JSON.stringify(searchFiltersPayload());
  }

  function hasActiveSearchFilters() {
    return Object.keys(searchFiltersPayload()).length > 0;
  }

  function searchFilterSummary() {
    const payload = searchFiltersPayload();
    const parts = [];
    if (payload.type) {
      const typeLabels = {
        file: t("文件", "Files"),
        directory: t("目录", "Folders"),
        symlink: t("符号链接", "Symlinks")
      };
      parts.push(t(`类型：${typeLabels[payload.type]}`, `Type: ${typeLabels[payload.type]}`));
    }
    if (payload.minSizeBytes !== undefined) {
      parts.push(t(`最小 ${payload.minSizeBytes / 1024} KB`, `Min ${payload.minSizeBytes / 1024} KB`));
    }
    if (payload.maxSizeBytes !== undefined) {
      parts.push(t(`最大 ${payload.maxSizeBytes / 1024} KB`, `Max ${payload.maxSizeBytes / 1024} KB`));
    }
    if (payload.modifiedWithinDays) {
      const option = SEARCH_MODIFIED_OPTIONS.find((item) =>
        item.value === payload.modifiedWithinDays
      );
      parts.push(t(
        `修改时间：最近 ${option?.zh || `${payload.modifiedWithinDays} 天`}`,
        `Modified: ${option?.en || `last ${payload.modifiedWithinDays} days`}`
      ));
    }
    return parts.join(" · ");
  }

  function clearRecursiveSearchState() {
    state.searchQuery = "";
    state.searchResults = [];
    state.searchLoading = false;
    state.searchError = "";
    state.searchWarning = "";
    state.searchCancelled = false;
    state.searchLimited = false;
    resetSearchFilters();
  }

  function searchIsCurrent(captured) {
    return captured.requestId === state.searchRequest &&
      captured.generation === state.generation &&
      captured.machineId === state.machineId &&
      captured.path === normalizeRemotePath(state.currentPath) &&
      state.searchRecursive &&
      String(state.filter || "").trim() === captured.query &&
      searchFilterKey() === captured.filterKey;
  }

  function searchCountText() {
    const query = String(state.filter || "").trim();
    if (!query) return t("递归搜索", "Recursive search");
    if (state.searchLoading) return t("搜索中…", "Searching…");
    if (state.searchError) return t("搜索失败", "Search failed");
    if (state.searchCancelled) return t("搜索已取消", "Search cancelled");
    return `${state.searchResults.length}${state.searchLimited ? "+" : ""} ${t("项", "items")}`;
  }

  function renderSearchResult(entry) {
    const directory = entryIsDirectory(entry);
    return `<button type="button" class="tfiles-transfer-item tfiles-search-result ${directory ? "is-directory" : ""}" style="width:100%;border-top:0;border-left:0;border-right:0;background:transparent;color:inherit;text-align:left;cursor:pointer" data-tf-action="open-search-result" data-path="${attr(entry.path)}" data-type="${attr(entry.type)}" data-name="${attr(entry.name)}" title="${attr(entry.path)}" role="listitem">
      <span class="tfiles-transfer-icon">${icon(entryFileIcon(entry), 15)}</span>
      <span class="tfiles-transfer-copy">
        <span class="tfiles-transfer-top">
          <strong>${escapeHtml(entry.name)}</strong>
          <span class="tfiles-transfer-status">${escapeHtml(entryKindLabel(entry))}</span>
        </span>
        <small>${escapeHtml(entry.path)}</small>
      </span>
      <span class="tfiles-search-result-size" style="flex:0 0 auto;color:#708ba0;font-size:9px">${directory ? "—" : escapeHtml(formatBytes(entry.size))}</span>
    </button>`;
  }

  function renderSearchFilterControls() {
    const filters = searchFiltersPayload();
    const summary = searchFilterSummary();
    const exportsDisabled = !state.searchResults.length || state.searchLoading;
    return `<div class="tfiles-search-filters" role="group" aria-label="${attr(t("递归搜索筛选", "Recursive search filters"))}">
      <label class="tfiles-search-filter">
        <span>${t("类型", "Type")}</span>
        <select data-tf-search-filter="type" aria-label="${attr(t("按类型筛选", "Filter by type"))}">
          <option value="all" ${filters.type ? "" : "selected"}>${t("全部", "All")}</option>
          <option value="file" ${filters.type === "file" ? "selected" : ""}>${t("文件", "Files")}</option>
          <option value="directory" ${filters.type === "directory" ? "selected" : ""}>${t("目录", "Folders")}</option>
          <option value="symlink" ${filters.type === "symlink" ? "selected" : ""}>${t("符号链接", "Symlinks")}</option>
        </select>
      </label>
      <label class="tfiles-search-filter">
        <span>${t("最小 KB", "Min KB")}</span>
        <input type="number" min="0" max="${SEARCH_FILTER_MAX_KB}" step="1" inputmode="numeric" data-tf-search-filter="minSizeKb" value="${attr(state.searchMinSizeKb)}" placeholder="0" aria-label="${attr(t("最小大小（KB）", "Minimum size (KB)"))}">
      </label>
      <label class="tfiles-search-filter">
        <span>${t("最大 KB", "Max KB")}</span>
        <input type="number" min="0" max="${SEARCH_FILTER_MAX_KB}" step="1" inputmode="numeric" data-tf-search-filter="maxSizeKb" value="${attr(state.searchMaxSizeKb)}" placeholder="${t("不限", "Any")}" aria-label="${attr(t("最大大小（KB）", "Maximum size (KB)"))}">
      </label>
      <label class="tfiles-search-filter">
        <span>${t("修改时间", "Modified")}</span>
        <select data-tf-search-filter="modifiedWithinDays" aria-label="${attr(t("按修改时间筛选", "Filter by modified time"))}">
          ${SEARCH_MODIFIED_OPTIONS.map((option) => `<option value="${option.value}" ${Number(state.searchModifiedWithinDays) === option.value ? "selected" : ""}>${escapeHtml(t(option.zh, option.en))}</option>`).join("")}
        </select>
      </label>
      <button class="tfiles-mini-btn" type="button" data-tf-action="clear-search-filters" ${hasActiveSearchFilters() ? "" : "disabled"}>${t("清除筛选", "Clear filters")}</button>
      <span class="tfiles-search-export-actions">
        <button class="tfiles-mini-btn" type="button" data-tf-action="export-search-json" ${exportsDisabled ? "disabled" : ""}>${t("导出 JSON", "Export JSON")}</button>
        <button class="tfiles-mini-btn" type="button" data-tf-action="export-search-csv" ${exportsDisabled ? "disabled" : ""}>${t("导出 CSV", "Export CSV")}</button>
      </span>
      ${summary ? `<span class="tfiles-search-filter-summary" role="status">${escapeHtml(t(`筛选：${summary}`, `Filters: ${summary}`))}</span>` : ""}
    </div>`;
  }

  function searchExportRows() {
    return state.searchResults.map((entry) => {
      const modifiedAt = Number(entry.modifiedAt ?? entry.mtimeMs);
      let modified = "";
      if (Number.isFinite(modifiedAt) && modifiedAt > 0) {
        try {
          modified = new Date(modifiedAt).toISOString();
        } catch {}
      }
      if (!modified) {
        modified = String(entry.modified || "").slice(0, 64);
      }
      const row = {
        name: String(entry.name || "").slice(0, 1024),
        path: String(entry.path || "").slice(0, 4096),
        type: ["file", "directory", "symlink"].includes(entry.type)
          ? entry.type
          : "file",
        size: Math.max(0, Number(entry.size) || 0),
        modified
      };
      const symlinkTarget = String(
        entry.symlinkTarget ?? entry.linkTarget ?? ""
      ).slice(0, 4096);
      if (symlinkTarget) row.symlinkTarget = symlinkTarget;
      return row;
    });
  }

  function searchExportTimestamp(date) {
    const compact = date.toISOString()
      .replace(/[-:]/g, "")
      .replace(/\.\d{3}Z$/, "");
    return `${compact.slice(0, 8)}-${compact.slice(9, 15)}`;
  }

  function searchCsvCell(value) {
    let text = String(value ?? "");
    if (/^[=+\-@\t\r]/.test(text)) text = `'${text}`;
    if (/[",\r\n]/.test(text)) {
      return `"${text.replace(/"/g, '""')}"`;
    }
    return text;
  }

  function buildSearchExportContent(format, now = new Date()) {
    const entries = searchExportRows();
    if (format === "csv") {
      const columns = [
        "name",
        "type",
        "size",
        "modified",
        "path",
        "symlinkTarget"
      ];
      const lines = [columns.join(",")];
      for (const entry of entries) {
        lines.push([
          entry.name,
          entry.type,
          entry.size,
          entry.modified,
          entry.path,
          entry.symlinkTarget || ""
        ].map(searchCsvCell).join(","));
      }
      return `\uFEFF${lines.join("\r\n")}\r\n`;
    }
    return JSON.stringify({
      app: "OrbitDesk",
      exportedAt: now.toISOString(),
      query: state.searchQuery || String(state.filter || "").trim(),
      filters: searchExportFilters(),
      count: entries.length,
      entries
    }, null, 2);
  }

  function exportRecursiveSearch(formatInput) {
    const format = String(formatInput || "").toLowerCase();
    if (!["json", "csv"].includes(format) || !state.searchResults.length) {
      return false;
    }
    const now = new Date();
    const fileName = `orbitdesk-search-${searchExportTimestamp(now)}.${format}`;
    const mimeType = format === "csv"
      ? "text/csv;charset=utf-8"
      : "application/json;charset=utf-8";
    const content = buildSearchExportContent(format, now);
    try {
      const BlobCtor = typeof Blob === "function" ? Blob : window.Blob;
      const urlApi = window.URL?.createObjectURL ? window.URL : URL;
      if (typeof BlobCtor !== "function" ||
          !urlApi ||
          typeof urlApi.createObjectURL !== "function") {
        throw new Error(t("当前环境不支持文件导出。", "File export is unavailable in this environment."));
      }
      const blob = new BlobCtor([content], { type: mimeType });
      const url = urlApi.createObjectURL(blob);
      const anchor = document.createElement("a");
      anchor.href = url;
      anchor.download = fileName;
      if (anchor.style) anchor.style.display = "none";
      document.body.appendChild(anchor);
      anchor.click();
      anchor.remove?.();
      urlApi.revokeObjectURL?.(url);
      notify(
        t(`已导出 ${state.searchResults.length} 项：${fileName}`, `Exported ${state.searchResults.length} item(s): ${fileName}`),
        "success"
      );
      return true;
    } catch (error) {
      notify(
        t(
          `导出搜索失败：${error?.message || "未知错误"}`,
          `Search export failed: ${error?.message || "unknown error"}`
        ),
        "error"
      );
      return false;
    }
  }

  function renderSearchPanel() {
    if (!state.searchRecursive) return "";
    const query = String(state.filter || "").trim();
    const controls = renderSearchFilterControls();
    if (!query) {
      return `${controls}<div class="tfiles-empty tfiles-search-empty">
        ${icon("search", 24)}
        <strong>${t("搜索当前目录及子目录", "Search this folder and subfolders")}</strong>
        <span>${t("输入文件名或路径关键词，结果可快速打开文件或进入目录。", "Enter a file name or path keyword to open files or enter folders.")}</span>
      </div>`;
    }
    if (state.searchLoading) {
      return `${controls}<div class="tfiles-search-status" role="status" aria-live="polite" style="display:flex;align-items:center;justify-content:space-between;gap:8px;padding:7px 10px;color:#8aa4b6;font-size:9.5px">
        <span class="tfiles-search-status-label"><span class="tfiles-spinner is-small"></span>${t("正在递归搜索…", "Searching subfolders…")}</span>
        <button class="tfiles-mini-btn" type="button" data-tf-action="cancel-recursive-search">${t("取消搜索", "Cancel search")}</button>
      </div>`;
    }
    if (state.searchError) {
      return `${controls}<div class="tfiles-empty is-error tfiles-search-empty" role="alert">
        ${icon("warning", 24)}
        <strong>${t("递归搜索失败", "Recursive search failed")}</strong>
        <span>${escapeHtml(state.searchError)}</span>
        <button class="btn btn-secondary btn-sm" type="button" data-tf-action="retry-recursive-search">${icon("refresh", 13)} ${t("重试搜索", "Retry search")}</button>
      </div>`;
    }
    if (state.searchCancelled) {
      return `${controls}<div class="tfiles-empty tfiles-search-empty" role="status">
        ${icon("x", 24)}
        <strong>${t("搜索已取消", "Search cancelled")}</strong>
        <span>${t("旧结果不会继续加载，可重新搜索。", "Late results were discarded. You can search again.")}</span>
        <button class="btn btn-secondary btn-sm" type="button" data-tf-action="retry-recursive-search">${icon("refresh", 13)} ${t("重新搜索", "Search again")}</button>
      </div>`;
    }
    if (!state.searchResults.length) {
      const filteredEmpty = hasActiveSearchFilters();
      return `${controls}<div class="tfiles-empty tfiles-search-empty">
        ${icon("search", 24)}
        <strong>${filteredEmpty ? t("没有符合筛选条件的条目", "No items match these filters") : t("没有找到匹配项", "No matching items")}</strong>
        <span>${filteredEmpty
          ? escapeHtml(t("当前关键词没有符合类型、大小或修改时间筛选的结果，请尝试放宽筛选条件。", "No items for this query match the type, size or modified-time filters. Try loosening the filters."))
          : escapeHtml(t(`未在当前目录及子目录中匹配“${query}”。`, `No matches for “${query}” in this folder or its subfolders.`))}</span>
      </div>`;
    }
    return `${controls}<div class="tfiles-search-summary" role="status" aria-live="polite" style="display:flex;align-items:center;justify-content:space-between;gap:8px;padding:6px 10px;color:#8aa4b6;font-size:9.5px">
        <span class="tfiles-search-summary-title">${icon("search", 13)} ${escapeHtml(t(`“${state.searchQuery || query}” 的递归结果`, `Recursive results for “${state.searchQuery || query}”`))}</span>
        <span class="tfiles-search-summary-count">${state.searchResults.length}${state.searchLimited ? "+" : ""} ${t("项", "items")}</span>
      </div>
      ${state.searchWarning ? `<div class="tfiles-search-warning" style="padding:5px 10px;color:#fbbf24;font-size:9px">${icon("warning", 12)} ${escapeHtml(state.searchWarning)}</div>` : ""}
      ${state.searchLimited ? `<div class="tfiles-search-note" style="padding:5px 10px;color:#8aa4b6;font-size:9px">${escapeHtml(t(`仅显示前 ${SEARCH_RESULT_LIMIT} 项，请缩小关键词或目录范围。`, `Showing the first ${SEARCH_RESULT_LIMIT} items. Narrow the keyword or folder range.`))}</div>` : ""}
      <div class="tfiles-transfer-list tfiles-search-list" role="list" style="max-height:none;flex:1;min-height:0">${state.searchResults.map(renderSearchResult).join("")}</div>`;
  }

  function renderSearchUpdate() {
    if (!state.root) return;
    const region = state.root.querySelector?.('[data-tf-region="search"]');
    if (region && "innerHTML" in region) {
      region.innerHTML = renderSearchPanel();
    }
    const count = state.root.querySelector?.('[data-tf-region="count"]');
    if (count) {
      count.textContent = state.searchRecursive
        ? searchCountText()
        : state.loadingPath
          ? t("读取中…", "Loading…")
          : t(`${filteredEntries().length} 项`, `${filteredEntries().length} items`);
    }
  }

  async function searchRecursive() {
    if (!state.machine || !api()?.multiPost) return false;
    if (state.searchAbortController) {
      try {
        state.searchAbortController.abort();
      } catch {}
      state.searchAbortController = null;
    }
    const query = String(state.filter || "").trim();
    const filters = searchFiltersPayload();
    const controller = typeof AbortController === "function"
      ? new AbortController()
      : null;
    state.searchAbortController = controller;
    const captured = {
      requestId: ++state.searchRequest,
      generation: state.generation,
      machineId: state.machineId,
      path: normalizeRemotePath(state.currentPath || "/"),
      query,
      filterKey: JSON.stringify(filters),
      filters
    };
    state.searchQuery = query;
    state.searchResults = [];
    state.searchLoading = false;
    state.searchError = "";
    state.searchWarning = "";
    state.searchCancelled = false;
    state.searchLimited = false;
    if (!state.searchRecursive || !query) {
      renderSearchUpdate();
      return false;
    }
    state.searchLoading = true;
    renderSearchUpdate();
    try {
      const result = await api().multiPost("/node/files/search", {
        id: captured.machineId,
        path: captured.path,
        query,
        maxResults: SEARCH_RESULT_LIMIT,
        ...captured.filters
      }, controller ? { signal: controller.signal } : {});
      if (!searchIsCurrent(captured)) return false;
      if (result?.ok === false) {
        throw new Error(result.error || t("递归搜索失败", "Recursive search failed"));
      }
      const rawEntries = Array.isArray(result?.entries) ? result.entries : [];
      const entries = rawEntries
        .map(normalizeSearchEntry)
        .filter(Boolean)
        .slice(0, SEARCH_RESULT_LIMIT);
      if (!searchIsCurrent(captured)) return false;
      state.searchResults = entries;
      state.searchWarning = String(result?.warning || "").trim();
      state.searchLimited = Boolean(
        result?.limited ||
        result?.truncated ||
        rawEntries.length > SEARCH_RESULT_LIMIT
      );
      state.searchLoading = false;
      renderSearchUpdate();
      return true;
    } catch (error) {
      if (!searchIsCurrent(captured)) return false;
      state.searchLoading = false;
      if (error?.name === "AbortError" || error?.code === "ABORT_ERR" ||
          error?.code === "REQUEST_CANCELLED") {
        state.searchError = "";
        state.searchCancelled = true;
      } else {
        state.searchError = error?.message || String(error) || t("递归搜索失败", "Recursive search failed");
      }
      renderSearchUpdate();
      return false;
    }
  }

  function toggleRecursiveSearch(force) {
    const next = typeof force === "boolean" ? force : !state.searchRecursive;
    clearSearchDebounce();
    if (state.searchAbortController) {
      try {
        state.searchAbortController.abort();
      } catch {}
      state.searchAbortController = null;
    }
    state.searchRequest += 1;
    state.searchRecursive = next;
    if (next) {
      state.selectedPath = "";
      state.selectedPaths = new Set();
    }
    clearRecursiveSearchState();
    if (next && String(state.filter || "").trim()) {
      const pending = searchRecursive();
      render();
      void pending;
      return true;
    }
    render();
    return next;
  }

  function cancelRecursiveSearch() {
    if (!state.searchRecursive) return false;
    clearSearchDebounce();
    if (state.searchAbortController) {
      try {
        state.searchAbortController.abort();
      } catch {}
      state.searchAbortController = null;
    }
    state.searchRequest += 1;
    state.searchLoading = false;
    state.searchResults = [];
    state.searchError = "";
    state.searchWarning = "";
    state.searchCancelled = true;
    state.searchLimited = false;
    renderSearchUpdate();
    return true;
  }

  function retryRecursiveSearch() {
    if (!state.searchRecursive) return false;
    return searchRecursive();
  }

  function clearSearchDebounce() {
    if (state.searchDebounceTimer) {
      clearTimeout(state.searchDebounceTimer);
      state.searchDebounceTimer = null;
    }
  }

  function scheduleRecursiveSearch(delayMs = 280) {
    if (typeof window.requestAnimationFrame !== "function") {
      void searchRecursive();
      return;
    }
    clearSearchDebounce();
    state.searchDebounceTimer = setTimeout(() => {
      state.searchDebounceTimer = null;
      void searchRecursive();
    }, Math.max(0, Number(delayMs) || 0));
  }

  function scheduleFilterRender(delayMs = 100) {
    if (typeof window.requestAnimationFrame !== "function") {
      renderFilterUpdate();
      return;
    }
    if (state.filterDebounceTimer) clearTimeout(state.filterDebounceTimer);
    state.filterDebounceTimer = setTimeout(() => {
      state.filterDebounceTimer = null;
      renderFilterUpdate();
    }, Math.max(0, Number(delayMs) || 0));
  }

  function changeRecursiveSearchFilter(fieldInput, value) {
    const field = String(fieldInput || "");
    let nextValue;
    if (field === "type") {
      nextValue = normalizeSearchType(value);
    } else if (field === "minSizeKb" || field === "maxSizeKb") {
      const raw = String(value ?? "").trim();
      if (!raw) {
        nextValue = "";
      } else {
        const parsed = parseSearchSizeKb(raw);
        if (!Number.isInteger(parsed)) return false;
        nextValue = String(parsed);
      }
    } else if (field === "modifiedWithinDays") {
      const numeric = Number(value);
      nextValue = SEARCH_MODIFIED_OPTIONS.some((option) =>
        option.value === numeric
      )
        ? numeric
        : 0;
    } else {
      return false;
    }
    const stateKey = field === "minSizeKb"
      ? "searchMinSizeKb"
      : field === "maxSizeKb"
        ? "searchMaxSizeKb"
        : field === "modifiedWithinDays"
          ? "searchModifiedWithinDays"
          : "searchType";
    if (state[stateKey] === nextValue) return false;
    state[stateKey] = nextValue;
    if (state.searchRecursive) {
      scheduleRecursiveSearch(0);
    } else {
      render();
    }
    return true;
  }

  function clearRecursiveSearchFilters() {
    const hadFilters = hasActiveSearchFilters();
    resetSearchFilters();
    if (state.searchRecursive) {
      void searchRecursive();
    } else {
      render();
    }
    return hadFilters;
  }

  function openSearchResult(input) {
    const requestedPath = String(input?.path || "").trim();
    if (!requestedPath.startsWith("/")) return false;
    const normalized = normalizeRemotePath(requestedPath);
    const entry = state.searchResults.find((item) => item.path === normalized) ||
      normalizeSearchEntry(input);
    if (!entry) return false;
    if (entryIsDirectory(entry)) {
      state.searchRequest += 1;
      state.searchRecursive = false;
      clearRecursiveSearchState();
      state.filter = "";
      render();
      void listRemote(entry.path);
      return true;
    }
    if (typeof state.hooks.openEditor === "function") {
      state.hooks.openEditor({
        machine: state.machine,
        path: entry.path,
        name: entry.name
      });
    } else {
      void openPreview(entry);
    }
    return true;
  }

  function ancestorsFor(path) {
    const normalized = normalizeRemotePath(path);
    const parts = normalized.split("/").filter(Boolean);
    const ancestors = ["/"];
    let current = "";
    for (const part of parts) {
      current += `/${part}`;
      ancestors.push(current);
    }
    return ancestors;
  }

  function isBusyOperation() {
    return Boolean(state.busy || state.dialogLoading);
  }

  async function fetchDirectory(inputPath) {
    const target = normalizeRemotePath(inputPath || "/");
    const generation = state.generation;
    const result = await api().multiPost("/node/files/list", {
      id: state.machine?.id || state.machineId,
      path: target
    });
    if (generation !== state.generation) return null;
    if (result?.ok === false) {
      throw new Error(result.error || t("无法读取目录", "Unable to read folder"));
    }
    const actualPath = normalizeRemotePath(result?.path || target);
    const rawEntries = Array.isArray(result?.entries) ? result.entries : [];
    const entries = sortedEntries(
      rawEntries
        .filter((entry) => entry?.name !== "." && entry?.name !== "..")
        .map((entry) => normalizeEntry(entry, actualPath))
    );
    state.cache.set(actualPath, entries);
    state.treeErrors.delete(actualPath);
    return { path: actualPath, entries };
  }

  function renderSkeletonRows() {
    return Array.from({ length: 6 }).map(() => `
      <tr class="tfiles-row is-skeleton">
        <td><div class="tfiles-skeleton" style="width:14px"></div></td>
        <td><div class="tfiles-skeleton" style="width:${34 + Math.round(Math.random() * 38)}%"></div></td>
        <td><div class="tfiles-skeleton" style="width:46px"></div></td>
        <td><div class="tfiles-skeleton" style="width:78px"></div></td>
        <td><div class="tfiles-skeleton" style="width:72px;margin-left:auto"></div></td>
      </tr>
    `).join("");
  }

  function renderTreeBranch(path, depth) {
    const normalized = normalizeRemotePath(path);
    const expanded = state.expanded.has(normalized);
    const loading = state.treeLoading.has(normalized);
    const error = state.treeErrors.get(normalized) || "";
    const cached = state.cache.get(normalized);
    const isRoot = normalized === "/";
    const active = state.currentPath === normalized;
    const label = isRoot ? t("根目录", "Root") : baseNameRemotePath(normalized);
    const childDirectories = Array.isArray(cached)
      ? cached.filter((entry) => entryIsDirectory(entry))
      : [];
    const children = expanded
      ? loading && !cached
        ? `<div class="tfiles-tree-loading" style="--depth:${depth + 1}">
             <span class="tfiles-spinner"></span>${t("正在读取目录…", "Loading folder…")}
           </div>`
        : error
          ? `<div class="tfiles-tree-error" style="--depth:${depth + 1}">
               ${icon("warning", 12)}
               <span>${escapeHtml(error)}</span>
               <button type="button" data-tf-action="tree-retry" data-path="${attr(normalized)}">${t("重试", "Retry")}</button>
             </div>`
          : childDirectories.length
            ? childDirectories.map((entry) => renderTreeBranch(entry.path, depth + 1)).join("")
            : cached
              ? `<div class="tfiles-tree-empty" style="--depth:${depth + 1}">${t("无子目录", "No subfolders")}</div>`
              : ""
      : "";
    return `<div class="tfiles-tree-node ${active ? "is-active" : ""}">
      <div class="tfiles-tree-row" style="--depth:${depth}">
        <button class="tfiles-tree-toggle" type="button" data-tf-action="tree-toggle" data-path="${attr(normalized)}" aria-label="${escapeHtml(expanded ? t("折叠目录", "Collapse folder") : t("展开目录", "Expand folder"))}" aria-expanded="${expanded}">
          ${loading && !cached
            ? `<span class="tfiles-spinner is-small"></span>`
            : icon(expanded ? "chevronDown" : "chevronRight", 12)}
        </button>
        <button class="tfiles-tree-label" type="button" data-tf-action="tree-open" data-path="${attr(normalized)}" title="${attr(normalized)}">
          <span class="tfiles-tree-folder">${icon(isRoot ? "globe" : "folder", 13)}</span>
          <span>${escapeHtml(label)}</span>
          ${error ? `<span class="tfiles-tree-warning" title="${attr(error)}">${icon("warning", 12)}</span>` : ""}
        </button>
      </div>
      ${children}
    </div>`;
  }

  function renderTree() {
    return renderTreeBranch("/", 0);
  }

  function renderQuickPathRow(path, kind) {
    const normalized = normalizeRemotePath(path);
    const active = normalized === normalizeRemotePath(state.currentPath);
    const label = normalized === "/" ? t("根目录", "Root") : baseNameRemotePath(normalized);
    return `<div class="tfiles-quick-row ${active ? "is-active" : ""}">
      <button type="button" class="tfiles-quick-open" data-tf-action="${kind}-open" data-path="${attr(normalized)}" title="${attr(normalized)}">
        <span class="tfiles-quick-icon">${icon(kind === "favorite" ? "pin" : "clock", 12)}</span>
        <span class="tfiles-quick-label">${escapeHtml(label)}</span>
      </button>
      ${kind === "favorite" ? `<button type="button" class="tfiles-quick-remove" data-tf-action="favorite-remove" data-path="${attr(normalized)}" title="${attr(t("移除收藏", "Remove favorite"))}" aria-label="${attr(t("移除收藏", "Remove favorite"))}">${icon("x", 11)}</button>` : ""}
    </div>`;
  }

  function renderQuickSection(kind, title, paths, emptyText, clearAction = "") {
    return `<section class="tfiles-quick-section" data-quick="${kind}">
      <div class="tfiles-quick-head">
        <span>${icon(kind === "favorite" ? "pin" : "clock", 11)} ${escapeHtml(title)}</span>
        <span class="tfiles-quick-head-actions">
          <span class="tfiles-quick-count">${paths.length}</span>
          ${clearAction && paths.length ? `<button type="button" class="tfiles-mini-action" data-tf-action="${clearAction}">${t("清空", "Clear")}</button>` : ""}
        </span>
      </div>
      ${paths.length
        ? `<div class="tfiles-quick-list">${paths.map((path) => renderQuickPathRow(path, kind)).join("")}</div>`
        : `<div class="tfiles-quick-empty">${escapeHtml(emptyText)}</div>`}
    </section>`;
  }

  function renderQuickGroups() {
    return `<div class="tfiles-quick-groups" aria-label="${attr(t("收藏与最近访问", "Favorites and recent paths"))}">
      ${renderQuickSection(
        "favorite",
        t("收藏", "Favorites"),
        [...state.favorites],
        t("收藏常用目录后会显示在这里", "Star frequent folders to pin them here"),
        ""
      )}
      ${renderQuickSection(
        "recent",
        t("最近访问", "Recent"),
        state.recent,
        t("浏览过的目录会显示在这里", "Folders you visit appear here"),
        "recent-clear"
      )}
    </div>`;
  }

  function breadcrumbSegments(path) {
    const normalized = normalizeRemotePath(path);
    if (normalized === "/") return [{ label: "/", path: "/" }];
    const parts = normalized.split("/").filter(Boolean);
    const segments = [{ label: "/", path: "/" }];
    let current = "";
    for (const part of parts) {
      current += `/${part}`;
      segments.push({ label: part, path: current });
    }
    return segments;
  }

  function renderBreadcrumbs() {
    return breadcrumbSegments(state.currentPath).map((segment, index, list) => `
      ${index > 1 ? `<span class="tfiles-crumb-sep">/</span>` : ""}
      <button type="button" class="tfiles-crumb ${index === list.length - 1 ? "is-current" : ""}" data-tf-action="crumb" data-path="${attr(segment.path)}" ${index === list.length - 1 ? 'aria-current="location"' : ""}>${escapeHtml(segment.label)}</button>
    `).join("");
  }

  function renderEntryRow(entry) {
    const directory = entryIsDirectory(entry);
    const selected = state.selectedPath === entry.path;
    const checked = state.selectedPaths.has(entry.path);
    const clipboard = currentClipboard();
    const cut = clipboard?.mode === "cut" &&
      clipboard.entries.some((item) => normalizeRemotePath(item.path) === entry.path);
    return `<tr class="tfiles-row ${directory ? "is-directory" : "is-file"} ${selected ? "is-selected" : ""} ${checked ? "is-multi-selected" : ""} ${cut ? "is-cut" : ""}" data-tf-row="${attr(entry.path)}" data-entry-path="${attr(entry.path)}">
      <td class="tfiles-col-select">
        <input class="tfiles-row-check" type="checkbox" data-tf-input="select-row" data-path="${attr(entry.path)}" aria-label="${attr(t(`选择 ${entry.name}`, `Select ${entry.name}`))}" ${checked ? "checked" : ""}>
      </td>
      <td>
        <button type="button" class="tfiles-entry-name" data-tf-action="open-entry" data-path="${attr(entry.path)}" data-type="${attr(entry.type)}" data-name="${attr(entry.name)}">
          <span class="tfiles-entry-icon ${directory ? "is-directory" : ""}">${icon(entryFileIcon(entry), 15)}</span>
          <span class="tfiles-entry-label">
            <strong title="${attr(entry.name)}">${escapeHtml(entry.name)}</strong>
            <small>${escapeHtml(entryKindLabel(entry))}</small>
          </span>
        </button>
      </td>
      <td class="tfiles-col-size">${directory ? "—" : escapeHtml(formatBytes(entry.size))}</td>
      <td class="tfiles-col-modified" title="${attr(entry.modified)}">${escapeHtml(formatModified(entry.modified))}</td>
      <td>
        <div class="tfiles-row-actions">
          ${!directory
            ? `<button class="tfiles-icon-btn" type="button" data-tf-action="download-entry" data-path="${attr(entry.path)}" title="${attr(t("下载", "Download"))}" aria-label="${attr(t("下载", "Download"))}">${icon("download", 14)}</button>`
            : `<button class="tfiles-icon-btn" type="button" data-tf-action="download-entry-archive" data-path="${attr(entry.path)}" title="${attr(t("打包下载目录", "Download folder as archive"))}" aria-label="${attr(t("打包下载目录", "Download folder as archive"))}">${icon("download", 14)}</button>`}
          ${!directory && canOpenExternal(entry) ? `<button class="tfiles-icon-btn" type="button" data-tf-action="external-open" data-path="${attr(entry.path)}" title="${attr(t("用本机应用打开", "Open with a local app"))}" aria-label="${attr(t("用本机应用打开", "Open with a local app"))}">${icon("externalLink", 14)}</button>` : ""}
          <button class="tfiles-icon-btn" type="button" data-tf-action="rename-entry" data-path="${attr(entry.path)}" title="${attr(t("重命名", "Rename"))}" aria-label="${attr(t("重命名", "Rename"))}">${icon("edit", 14)}</button>
          ${state.hooks.trashEnabled
            ? `<button class="tfiles-icon-btn" type="button" data-tf-action="trash-entry" data-path="${attr(entry.path)}" data-type="${attr(entry.type)}" data-name="${attr(entry.name)}" title="${attr(t("移入回收站", "Move to recycle bin"))}" aria-label="${attr(t("移入回收站", "Move to recycle bin"))}">${icon("trash", 14)}</button>`
            : `<button class="tfiles-icon-btn is-danger" type="button" data-tf-action="delete-entry" data-path="${attr(entry.path)}" data-type="${attr(entry.type)}" data-name="${attr(entry.name)}" title="${attr(t("删除", "Delete"))}" aria-label="${attr(t("删除", "Delete"))}">${icon("trash", 14)}</button>`}
          <button class="tfiles-icon-btn" type="button" data-tf-action="row-more" data-path="${attr(entry.path)}" data-type="${attr(entry.type)}" data-name="${attr(entry.name)}" data-permissions="${attr(entry.permissions || entry.mode || "")}" title="${attr(t("更多操作", "More actions"))}" aria-label="${attr(t("更多操作", "More actions"))}" aria-haspopup="menu" aria-expanded="false">${icon("more", 14)}</button>
        </div>
      </td>
    </tr>`;
  }

  function renderEntryRows() {
    if (state.loadingPath) return renderSkeletonRows();
    if (state.listError) {
      return `<tr><td colspan="5" class="tfiles-table-message">
        <div class="tfiles-empty is-error">
          ${icon("wifiOff", 26)}
          <strong>${t("目录读取失败", "Unable to load folder")}</strong>
          <span>${escapeHtml(state.listError)}</span>
          <button type="button" class="btn btn-secondary btn-sm" data-tf-action="refresh">${icon("refresh", 13)} ${t("重试", "Retry")}</button>
        </div>
      </td></tr>`;
    }
    const entries = filteredEntries();
    if (!state.entries.length) {
      return `<tr><td colspan="5" class="tfiles-table-message">
        <div class="tfiles-empty">
          ${icon("folder", 28)}
          <strong>${t("目录为空", "This folder is empty")}</strong>
          <span>${t("可上传文件或新建目录。", "Upload a file or create a folder here.")}</span>
        </div>
      </td></tr>`;
    }
    if (!entries.length) {
      return `<tr><td colspan="5" class="tfiles-table-message">
        <div class="tfiles-empty">
          ${icon("search", 26)}
          <strong>${t("没有匹配的文件", "No matching files")}</strong>
          <span>${t("调整筛选关键词后重试。", "Try a different filter keyword.")}</span>
        </div>
      </td></tr>`;
    }
    return entries.map(renderEntryRow).join("");
  }

  function previewImageSource(current) {
    if (!current?.binary || current?.encoding !== "base64" || !isImageFile(current)) {
      return "";
    }
    const extension = String(current.name || current.path || "").toLowerCase().split(".").pop();
    const mimeMap = {
      png: "image/png",
      jpg: "image/jpeg",
      jpeg: "image/jpeg",
      gif: "image/gif",
      webp: "image/webp",
      svg: "image/svg+xml",
      bmp: "image/bmp"
    };
    const mime = mimeMap[extension];
    return mime ? `data:${mime};base64,${String(current.content || "")}` : "";
  }

  function previewMediaSource(current) {
    if (!current?.binary || current?.encoding !== "base64") return "";
    if (!isAudioFile(current) && !isVideoFile(current)) return "";
    const mime = previewMediaMime(current);
    return mime ? `data:${mime};base64,${String(current.content || "")}` : "";
  }

  function previewHexDump(current) {
    if (!current?.binary || current?.encoding !== "base64") return "";
    if (isImageFile(current) ||
        isAudioFile(current) ||
        isVideoFile(current) ||
        isPdfFile(current) ||
        isDocxFile(current) ||
        isOfficeFile(current) ||
        isArchiveName(current.name || current.path)) {
      return "";
    }
    return formatHexDump(decodeBase64Bytes(current.content, HEX_PREVIEW_BYTES), HEX_PREVIEW_BYTES);
  }

  function archiveEntryPreviewable(value) {
    const entry = String(value || "");
    if (!entry ||
        entry.length > 1024 ||
        /[\u0000-\u001f\u007f]/.test(entry) ||
        entry.startsWith("/") ||
        /^[A-Za-z]:/.test(entry) ||
        entry.startsWith("-") ||
        entry.includes("\\") ||
        entry.includes("*") ||
        entry.includes("?") ||
        entry.includes("[") ||
        entry.endsWith("/")) {
      return false;
    }
    return !entry.split("/").includes("..");
  }

  function archiveMemberImageSource(member) {
    const allowed = new Set([
      "image/png",
      "image/jpeg",
      "image/gif",
      "image/webp",
      "image/bmp"
    ]);
    if (member?.kind !== "image" ||
        !allowed.has(String(member.mime || "")) ||
        !member.content) {
      return "";
    }
    return `data:${member.mime};base64,${String(member.content)}`;
  }

  function pdfJsLibrary() {
    const library = window.pdfjsLib;
    return library && typeof library.getDocument === "function"
      ? library
      : null;
  }

  function pdfAssetUrl(relativePath) {
    const base = document.baseURI || window.location?.href || "";
    const UrlConstructor = window.URL || (typeof URL === "function" ? URL : null);
    if (!base || !UrlConstructor) return relativePath;
    try {
      return new UrlConstructor(relativePath, base).href;
    } catch {
      return relativePath;
    }
  }

  function disposePdfObject(value, method) {
    try {
      const result = value?.[method]?.();
      if (result && typeof result.catch === "function") {
        result.catch(() => {});
        return result;
      }
    } catch {}
    return null;
  }

  function cancelPdfRenderWork(session) {
    if (!session) return 0;
    session.renderSequence += 1;
    if (session.renderTimer !== null) {
      if (session.renderFrameType === "raf" &&
          typeof window.cancelAnimationFrame === "function") {
        window.cancelAnimationFrame(session.renderTimer);
      } else {
        clearTimeout(session.renderTimer);
      }
      session.renderTimer = null;
      session.renderFrameType = "";
    }
    if (session.renderTask) {
      try {
        session.renderTask.cancel();
      } catch {}
      session.renderTask = null;
    }
    session.rendering = false;
    return session.renderSequence;
  }

  function disconnectPdfStageObserver(session) {
    if (!session) return;
    if (session.resizeFrame !== null) {
      if (session.resizeFrameType === "raf" &&
          typeof window.cancelAnimationFrame === "function") {
        window.cancelAnimationFrame(session.resizeFrame);
      } else {
        clearTimeout(session.resizeFrame);
      }
      session.resizeFrame = null;
      session.resizeFrameType = "";
    }
    try {
      session.resizeObserver?.disconnect?.();
    } catch {}
    session.resizeObserver = null;
    if (session.resizeHandler &&
        typeof window.removeEventListener === "function") {
      window.removeEventListener("resize", session.resizeHandler);
    }
    session.resizeHandler = null;
    if (session.dprMediaQuery && session.dprMediaHandler) {
      try {
        if (typeof session.dprMediaQuery.removeEventListener === "function") {
          session.dprMediaQuery.removeEventListener(
            "change",
            session.dprMediaHandler
          );
        } else if (typeof session.dprMediaQuery.removeListener === "function") {
          session.dprMediaQuery.removeListener(session.dprMediaHandler);
        }
      } catch {}
    }
    session.dprMediaQuery = null;
    session.dprMediaHandler = null;
  }

  function releasePdfSessionResources(session) {
    if (!session) return;
    cancelPdfRenderWork(session);
    if (session.searchTimer !== null) {
      clearTimeout(session.searchTimer);
      session.searchTimer = null;
    }
    session.searchSequence += 1;
    session.searchLoading = false;
    session.renderSequence += 1;
    session.textZone = null;
    session.pagePlan = null;
    disconnectPdfStageObserver(session);
    const worker = session.worker;
    if (worker && session.workerErrorHandler) {
      try {
        worker.removeEventListener?.("error", session.workerErrorHandler);
      } catch {}
    }
    const documentProxy = session.document;
    const loadingTask = session.loadingTask;
    const pdfWorker = session.pdfWorker;
    session.document = null;
    session.loadingTask = null;
    session.pdfWorker = null;
    session.worker = null;
    session.workerErrorHandler = null;
    const pendingDestroy = documentProxy
      ? disposePdfObject(documentProxy, "destroy")
      : loadingTask
        ? disposePdfObject(loadingTask, "destroy")
        : null;
    const finish = () => {
      if (pdfWorker) disposePdfObject(pdfWorker, "destroy");
      if (worker) {
        try {
          worker.terminate();
        } catch {}
      }
    };
    if (pendingDestroy && typeof pendingDestroy.then === "function") {
      let finished = false;
      let timeout = null;
      const complete = () => {
        if (finished) return;
        finished = true;
        if (timeout !== null) clearTimeout(timeout);
        finish();
      };
      timeout = setTimeout(complete, 1500);
      pendingDestroy.then(complete, complete);
    } else {
      finish();
    }
  }

  function releasePdfPreview() {
    const session = state.pdfPreview;
    if (session) {
      session.active = false;
      releasePdfSessionResources(session);
    }
    state.pdfPreview = createPdfPreviewState();
    return session;
  }

  function currentPdfSession(session) {
    return Boolean(
      session &&
      session.active &&
      state.pdfPreview === session &&
      session.requestId === state.previewRequest &&
      session.generation === state.generation &&
      session.machineId === state.machineId &&
      state.preview?.kind === "pdf" &&
      state.preview?.path === session.path
    );
  }

  function requestPdfBytes(machineId, path) {
    try {
      return Promise.resolve(api().multiPost("/node/files/read", {
        id: machineId,
        path,
        maxBytes: MAX_PREVIEW_BYTES,
        forceBase64: true
      }));
    } catch (error) {
      return Promise.reject(error);
    }
  }

  function pdfErrorPresentation(session) {
    const kind = session?.errorKind || pdfErrorKind(session?.detail || session?.error || "");
    if (kind === "encrypted") {
      return {
        title: t("PDF 已加密", "PDF is encrypted"),
        message: t(
          "该 PDF 受密码保护，无法在未提供密码的情况下渲染页面。已保留文本视图；可下载后使用支持密码的阅读器打开。",
          "This PDF is password-protected and cannot be rendered without a password. The text view remains available; download it to open with a password-capable reader."
        )
      };
    }
    if (kind === "damaged") {
      return {
        title: t("PDF 文件已损坏", "PDF file is damaged"),
        message: t(
          "PDF 格式无效或文件已损坏，页面预览不可用。已保留文本视图；可下载后检查或修复文件。",
          "The PDF is invalid or damaged, so page rendering is unavailable. The text view remains available; download it to inspect or repair the file."
        )
      };
    }
    return {
      title: t("PDF 页面渲染失败", "PDF page rendering failed"),
      message: t(
        "页面预览未能完成或当前环境不支持该 PDF。已保留文本视图，可重试或下载后查看。",
        "Page rendering could not complete or is unsupported in this environment. The text view remains available; retry or download the file."
      )
    };
  }

  function failPdfPreview(session, error) {
    if (!currentPdfSession(session)) return;
    const kind = pdfErrorKind(error, session.textError);
    if (kind === "cancelled") return;
    const detail = String(
      error?.message ||
      (typeof error === "string" ? error : "") ||
      session.textError ||
      t("未知错误", "Unknown error")
    ).slice(0, 500);
    releasePdfSessionResources(session);
    session.phase = kind;
    session.errorKind = kind;
    session.detail = detail;
    session.error = pdfErrorPresentation(session).message;
    session.view = "text";
    session.rendering = false;
    state.preview.pageCount = Math.max(
      Number(state.preview.pageCount) || 0,
      Number(session.pageCount) || 0
    );
    render();
  }

  function hidePdfRenderingIndicator(session) {
    if (state.pdfPreview !== session || !state.root) return;
    const indicator = state.root.querySelector('[data-tf-region="pdf-rendering"]');
    if (!indicator) return;
    indicator.hidden = true;
    indicator.setAttribute?.("hidden", "");
  }

  function pdfAvailableStageWidth(stage) {
    const rectWidth = Number(stage?.getBoundingClientRect?.().width) || 0;
    const width = Number(stage?.clientWidth) || rectWidth;
    return width > 0 ? Math.max(80, width - 24) : 280;
  }

  function pdfPageAnnotationRect(annotation, plan) {
    const rect = pdfAnnotationDisplayRect(annotation, plan);
    return {
      left: `${rect.left.toFixed(2)}px`,
      top: `${rect.top.toFixed(2)}px`,
      width: `${rect.width.toFixed(2)}px`,
      height: `${rect.height.toFixed(2)}px`
    };
  }

  function renderPdfAnnotationSidebar(session, pageNumber) {
    const annotations = session.annotations.slice().sort((left, right) =>
      left.pageNumber - right.pageNumber || left.createdAt - right.createdAt
    );
    const bookmarks = session.bookmarks.slice().sort((left, right) =>
      left.pageNumber - right.pageNumber || left.createdAt - right.createdAt
    );
    const active = session.activeAnnotationId
      ? annotations.find((item) => item.id === session.activeAnnotationId)
      : null;
    const activeDraft = active
      ? String(active.note || "")
      : String(session.noteDraft || "");
    const statusId = "tfiles-pdf-sidebar-status";
    const markup = [];
    markup.push(`<div class="tfiles-pdf-sidebar-head">`);
    markup.push(`<div class="tfiles-pdf-sidebar-tabs" role="tablist" aria-label="${attr(t("PDF 辅助面板", "PDF side panel"))}">`);
    markup.push(`<button type="button" role="tab" class="${session.sidebar === "annotations" ? "is-active" : ""}" data-tf-action="preview-pdf-sidebar" data-sidebar="annotations" aria-selected="${session.sidebar === "annotations" ? "true" : "false"}">${icon("edit", 11)} ${t("批注", "Annotations")}<span class="tfiles-pdf-count">${annotations.length}</span></button>`);
    markup.push(`<button type="button" role="tab" class="${session.sidebar === "bookmarks" ? "is-active" : ""}" data-tf-action="preview-pdf-sidebar" data-sidebar="bookmarks" aria-selected="${session.sidebar === "bookmarks" ? "true" : "false"}">${icon("pin", 11)} ${t("书签", "Bookmarks")}<span class="tfiles-pdf-count">${bookmarks.length}</span></button>`);
    markup.push(`</div>`);
    markup.push(`<div class="tfiles-pdf-sidebar-tools">`);
    markup.push(`<button type="button" class="tfiles-icon-btn" data-tf-action="preview-pdf-export-json" title="${attr(t("复制批注 JSON", "Copy annotation JSON"))}" aria-label="${attr(t("复制批注 JSON", "Copy annotation JSON"))}" ${annotations.length || bookmarks.length ? "" : "disabled"}>${icon("copy", 12)}</button>`);
    markup.push(`<button type="button" class="tfiles-icon-btn is-danger" data-tf-action="preview-pdf-clear" title="${attr(t("清空批注", "Clear annotations"))}" aria-label="${attr(t("清空批注", "Clear annotations"))}" ${annotations.length ? "" : "disabled"}>${icon("trash", 12)}</button>`);
    markup.push(`</div></div>`);
    if (statusId) {
      markup.push(`<div class="tfiles-pdf-sidebar-status" id="${statusId}" role="status" aria-live="polite">${escapeHtml(session.noteStatus || "")}</div>`);
    }
    if (session.selectionPreview && session.sidebar === "annotations") {
      const preview = session.selectionPreview;
      markup.push(`<div class="tfiles-pdf-selection-card">`);
      markup.push(`<strong>${t(`第 ${preview.pageNumber} 页选区`, `Page ${preview.pageNumber} selection`)}</strong>`);
      markup.push(`<p>${escapeHtml(preview.quote || t("页面坐标选区", "Page-coordinate selection"))}</p>`);
      markup.push(`<div class="tfiles-pdf-card-actions">`);
      markup.push(`<button type="button" class="tfiles-pdf-small-btn is-primary" data-tf-action="preview-pdf-add-highlight">${icon("plus", 11)} ${t("保存高亮", "Save highlight")}</button>`);
      markup.push(`<button type="button" class="tfiles-pdf-small-btn" data-tf-action="preview-pdf-add-note">${icon("edit", 11)} ${t("保存便签", "Save note")}</button>`);
      markup.push(`<button type="button" class="tfiles-pdf-small-btn" data-tf-action="preview-pdf-discard-selection">${t("取消", "Discard")}</button>`);
      markup.push(`</div></div>`);
    }
    if (session.sidebar === "annotations") {
      markup.push(`<div class="tfiles-pdf-note-editor">`);
      markup.push(`<label for="tfiles-pdf-note">${active ? t(`编辑第 ${active.pageNumber} 页备注`, `Edit page ${active.pageNumber} note`) : t("批注备注", "Annotation note")}</label>`);
      markup.push(`<textarea id="tfiles-pdf-note" data-tf-input="pdf-note" rows="2" maxlength="${PDF_NOTE_LIMIT}" placeholder="${attr(t("添加备注（可留空）", "Add a note (optional)"))}" ${active ? "" : "disabled"}>${escapeHtml(activeDraft)}</textarea>`);
      markup.push(`<div class="tfiles-pdf-note-actions">`);
      markup.push(`<button type="button" class="tfiles-pdf-small-btn is-primary" data-tf-action="preview-pdf-save-note" ${active ? "" : "disabled"}>${t("保存备注", "Save note")}</button>`);
      markup.push(`<span class="tfiles-pdf-note-hint">${t("仅保存在本机", "Stored locally only")}</span>`);
      markup.push(`</div></div>`);
      if (!annotations.length) {
        markup.push(`<div class="tfiles-empty tfiles-pdf-sidebar-empty">${icon("edit", 22)}<strong>${t("还没有批注", "No annotations yet")}</strong><span>${t("在页面中单击可添加坐标高亮，或选择文本后点击“捕获选区”。", "Click the page to add a coordinate highlight, or select text and choose “Capture selection”.")}</span></div>`);
      } else {
        markup.push(`<div class="tfiles-pdf-sidebar-list" role="list">${annotations.map((annotation) => {
          const selected = annotation.id === session.activeAnnotationId;
          const typeLabel = annotation.type === "note"
            ? t("便签", "Note")
            : t("高亮", "Highlight");
          return `<div class="tfiles-pdf-annotation ${selected ? "is-active" : ""}" role="listitem" data-annotation-id="${attr(annotation.id)}">
            <button type="button" class="tfiles-pdf-annotation-main" data-tf-action="preview-pdf-annotation-jump" data-annotation-id="${attr(annotation.id)}">
              <span class="tfiles-pdf-annotation-meta"><strong>${t(`${typeLabel} · 第 ${annotation.pageNumber} 页`, `${typeLabel} · Page ${annotation.pageNumber}`)}</strong><time>${escapeHtml(new Date(annotation.updatedAt).toLocaleDateString())}</time></span>
              <span class="tfiles-pdf-annotation-quote">${escapeHtml(annotation.quote || annotation.rect && t("页面坐标标记", "Page-coordinate mark"))}</span>
              ${annotation.note ? `<span class="tfiles-pdf-annotation-note">${escapeHtml(annotation.note)}</span>` : ""}
            </button>
            <div class="tfiles-pdf-annotation-actions">
              ${annotation.type === "note" ? `<button type="button" class="tfiles-icon-btn" data-tf-action="preview-pdf-annotation-jump" data-annotation-id="${attr(annotation.id)}" title="${attr(t("跳转到批注", "Jump to annotation"))}" aria-label="${attr(t("跳转到批注", "Jump to annotation"))}">${icon("eye", 11)}</button>` : ""}
              <button type="button" class="tfiles-icon-btn is-danger" data-tf-action="preview-pdf-annotation-delete" data-annotation-id="${attr(annotation.id)}" title="${attr(t("删除批注", "Delete annotation"))}" aria-label="${attr(t("删除批注", "Delete annotation"))}">${icon("trash", 11)}</button>
            </div>
          </div>`;
        }).join("")}</div>`);
      }
    } else {
      const currentBookmarked = bookmarks.some((item) => item.pageNumber === pageNumber);
      markup.push(`<div class="tfiles-pdf-bookmark-current">`);
      markup.push(`<button type="button" class="tfiles-pdf-small-btn ${currentBookmarked ? "is-active" : ""}" data-tf-action="preview-pdf-toggle-bookmark" data-page="${pageNumber}" aria-pressed="${currentBookmarked ? "true" : "false"}">${icon("pin", 11)} ${currentBookmarked ? t("移除当前页书签", "Remove page bookmark") : t("为当前页添加书签", "Bookmark this page")}</button>`);
      markup.push(`</div>`);
      if (!bookmarks.length) {
        markup.push(`<div class="tfiles-empty tfiles-pdf-sidebar-empty">${icon("pin", 22)}<strong>${t("还没有书签", "No bookmarks yet")}</strong><span>${t("为当前页添加书签后，可从这里快速跳转。", "Bookmark the current page to jump here quickly later.")}</span></div>`);
      } else {
        markup.push(`<div class="tfiles-pdf-sidebar-list" role="list">${bookmarks.map((bookmark) => `<div class="tfiles-pdf-bookmark" role="listitem">
          <button type="button" class="tfiles-pdf-bookmark-main" data-tf-action="preview-pdf-bookmark-jump" data-bookmark-id="${attr(bookmark.id)}">
            <span>${icon("pin", 11)} ${escapeHtml(bookmark.label || t(`第 ${bookmark.pageNumber} 页`, `Page ${bookmark.pageNumber}`))}</span>
            ${bookmark.label ? `<small>${t(`第 ${bookmark.pageNumber} 页`, `Page ${bookmark.pageNumber}`)}</small>` : ""}
          </button>
          <button type="button" class="tfiles-icon-btn is-danger" data-tf-action="preview-pdf-bookmark-delete" data-bookmark-id="${attr(bookmark.id)}" title="${attr(t("删除书签", "Delete bookmark"))}" aria-label="${attr(t("删除书签", "Delete bookmark"))}">${icon("x", 11)}</button>
        </div>`).join("")}</div>`);
      }
    }
    return markup.join("");
  }

  function renderPdfSearchBar(session, ready) {
    const navigation = pdfSearchNavigationState(session);
    const countText = session.searchLoading
      ? t("搜索中…", "Searching…")
      : !session.searchQuery
        ? t("搜索 PDF 文本", "Search PDF text")
        : navigation.count
          ? t(`${navigation.current} / ${navigation.count} 项`, `${navigation.current} / ${navigation.count} match(es)`)
          : session.searchScanned
            ? t("没有匹配项", "No matches")
            : t("输入后搜索", "Type to search");
    const disabledState = !ready || !session.searchQuery
      ? "disabled"
      : "";
    return `<div class="tfiles-pdf-search" role="search">
      <form class="tfiles-pdf-search-form" data-tf-form="pdf-search">
        <span class="tfiles-pdf-search-icon">${icon("search", 12)}</span>
        <input type="search" name="pdf-search" data-tf-input="pdf-search" value="${attr(session.searchQuery)}" placeholder="${attr(t("搜索 PDF 文本…", "Search PDF text…"))}" aria-label="${attr(t("搜索 PDF 文本", "Search PDF text"))}" autocomplete="off" spellcheck="false" ${ready ? "" : "disabled"}>
        <span class="tfiles-pdf-search-count" role="status" aria-live="polite">${escapeHtml(countText)}</span>
        <button type="button" class="tfiles-pdf-tool" data-tf-action="preview-pdf-search-prev" title="${attr(t("上一个匹配项", "Previous match"))}" aria-label="${attr(t("上一个匹配项", "Previous match"))}" ${disabledState}>${icon("arrowLeft", 12)}</button>
        <button type="button" class="tfiles-pdf-tool" data-tf-action="preview-pdf-search-next" title="${attr(t("下一个匹配项", "Next match"))}" aria-label="${attr(t("下一个匹配项", "Next match"))}" ${disabledState}>${icon("chevronRight", 12)}</button>
        <button type="submit" class="tfiles-pdf-go" ${ready ? "" : "disabled"}>${t("查找", "Find")}</button>
      </form>
      ${session.searchQuery && !session.searchLoading && session.searchScanned && !navigation.count && !session.searchError
        ? `<div class="tfiles-pdf-search-note" role="status">${icon("search", 11)} ${t("没有匹配的文本", "No matching text")}</div>`
        : session.searchError
          ? `<div class="tfiles-pdf-search-note is-error" role="alert">${icon("warning", 11)} ${escapeHtml(session.searchError)}</div>`
          : !ready && session.phase !== "loading"
            ? `<div class="tfiles-pdf-search-note" role="status">${t("页面不可用，搜索仅在页面渲染成功后可用。", "Search is available after pages render successfully.")}</div>`
            : ""}
    </div>`;
  }

  function pdfAnnotationSummary(session) {
    return {
      annotations: session.annotations.length,
      bookmarks: session.bookmarks.length,
      notes: session.annotations.filter((item) => item.note).length
    };
  }

  function syncPdfOverlayGeometry(session = state.pdfPreview) {
    const root = state.root;
    if (!root ||
        !currentPdfSession(session) ||
        session.phase !== "ready" ||
        session.view !== "pages" ||
        !session.pagePlan) {
      return false;
    }
    const layer = root.querySelector?.('[data-tf-region="pdf-overlay"]');
    if (!layer) return false;
    const pageAnnotations = session.annotations.filter(
      (item) => item.pageNumber === session.pageNumber
    );
    const preview = session.selectionPreview &&
      session.selectionPreview.pageNumber === session.pageNumber
      ? session.selectionPreview
      : null;
    const searchMatch = session.searchMatches[session.searchIndex];
    const activeSearch = searchMatch &&
      searchMatch.pageNumber === session.pageNumber
      ? searchMatch
      : null;
    const rects = [
      ...pageAnnotations.map((annotation) => ({
        id: annotation.id,
        type: annotation.type,
        active: annotation.id === session.activeAnnotationId,
        rect: annotation.rect
      })),
      ...(preview ? [{
        id: preview.id,
        type: "selection",
        active: true,
        rect: preview.rect
      }] : [])
    ];
    layer.innerHTML = rects.map((item) => {
      const position = pdfPageAnnotationRect({ rect: item.rect }, session.pagePlan);
      const style = `left:${position.left};top:${position.top};width:${position.width};height:${position.height};`;
      return `<div class="tfiles-pdf-mark is-${attr(item.type)} ${item.active ? "is-active" : ""}" `
        + `data-pdf-mark="${attr(item.id)}" style="${attr(style)}" `
        + `aria-hidden="true"></div>`;
    }).join("");
    const searchLayer = root.querySelector?.('[data-tf-region="pdf-search-highlight"]');
    if (searchLayer) {
      const textZone = normalizePdfTextZone(session.textZone, session.pageCount);
      const pageText = textZone[session.pageNumber - 1]?.text || "";
      if (!activeSearch || !pageText) {
        searchLayer.innerHTML = "";
        searchLayer.hidden = true;
      } else {
        const start = Math.max(0, Number(activeSearch.start) || 0);
        const end = Math.min(pageText.length, Number(activeSearch.end) || start);
        const snippet = pageText.slice(Math.max(0, start - 42), Math.min(pageText.length, end + 42));
        const localStart = Math.max(0, start - Math.max(0, start - 42));
        const localEnd = Math.max(localStart, localStart + Math.max(1, end - start));
        searchLayer.hidden = false;
        searchLayer.innerHTML = `<span>${escapeHtml(snippet.slice(0, localStart))}</span><mark>${escapeHtml(snippet.slice(localStart, localEnd) || activeSearch.text)}</mark><span>${escapeHtml(snippet.slice(localEnd))}</span>`;
      }
    }
    return true;
  }

  async function renderPdfPage(session, sequence) {
    if (!currentPdfSession(session) ||
        session.phase !== "ready" ||
        session.view !== "pages" ||
        !session.document ||
        sequence !== session.renderSequence) {
      return;
    }
    const root = state.root;
    const stage = root?.querySelector?.('[data-tf-region="pdf-stage"]');
    const canvas = root?.querySelector?.('[data-tf-region="pdf-canvas"]');
    if (!stage || !canvas) return;
    const indicator = root.querySelector('[data-tf-region="pdf-rendering"]');
    if (indicator) {
      indicator.hidden = false;
      indicator.removeAttribute?.("hidden");
    }
    session.rendering = true;
    let page = null;
    let renderTask = null;
    try {
      page = await session.document.getPage(
        normalizePdfPageNumber(session.pageNumber, session.pageCount)
      );
      if (!currentPdfSession(session) ||
          session.phase !== "ready" ||
          session.view !== "pages" ||
          sequence !== session.renderSequence) {
        return;
      }
      const baseViewport = page.getViewport({ scale: 1 });
      const plan = pdfRenderPlan({
        pageWidth: baseViewport.width,
        pageHeight: baseViewport.height,
        availableWidth: pdfAvailableStageWidth(stage),
        zoom: session.zoom,
        fitWidth: session.fitWidth,
        devicePixelRatio: window.devicePixelRatio || 1
      });
      const viewport = page.getViewport({ scale: plan.scale });
      session.pagePlan = {
        cssWidth: plan.cssWidth,
        cssHeight: plan.cssHeight,
        pageWidth: plan.pageWidth,
        pageHeight: plan.pageHeight,
        zoom: plan.zoom,
        fitWidth: plan.fitWidth
      };
      syncPdfOverlayGeometry(session);
      canvas.width = plan.pixelWidth;
      canvas.height = plan.pixelHeight;
      if (canvas.style) {
        canvas.style.width = `${plan.cssWidth.toFixed(2)}px`;
        canvas.style.height = `${plan.cssHeight.toFixed(2)}px`;
      }
      const context = canvas.getContext("2d", { alpha: false });
      if (!context) throw new Error(t("无法创建 PDF 画布", "Unable to create PDF canvas"));
      session.pageWidth = plan.pageWidth;
      session.pageHeight = plan.pageHeight;
      session.canvasWidth = plan.pixelWidth;
      session.canvasHeight = plan.pixelHeight;
      session.pixelRatio = plan.pixelRatio;
      session.zoom = plan.zoom;
      const zoomLabel = root.querySelector('[data-tf-region="pdf-zoom-label"]');
      if (zoomLabel) {
        zoomLabel.textContent = `${Math.max(1, Math.round(plan.zoom * 100))}%`;
      }
      syncPdfOverlayGeometry(session);
      renderTask = page.render({
        canvasContext: context,
        viewport,
        transform: [plan.outputScale, 0, 0, plan.outputScale, 0, 0],
        background: "#ffffff"
      });
      session.renderTask = renderTask;
      await renderTask.promise;
      if (!currentPdfSession(session) ||
          session.phase !== "ready" ||
          session.view !== "pages" ||
          sequence !== session.renderSequence) {
        return;
      }
      session.renderTask = null;
      session.rendering = false;
      hidePdfRenderingIndicator(session);
    } catch (error) {
      if (session.renderTask === renderTask) session.renderTask = null;
      session.rendering = false;
      if (!currentPdfSession(session) ||
          session.phase !== "ready" ||
          sequence !== session.renderSequence) {
        return;
      }
      if (pdfErrorKind(error) === "cancelled") return;
      hidePdfRenderingIndicator(session);
      failPdfPreview(session, error);
    } finally {
      try {
        page?.cleanup?.();
      } catch {}
    }
  }

  function schedulePdfPageRender() {
    const session = state.pdfPreview;
    if (!currentPdfSession(session) ||
        session.phase !== "ready" ||
        session.view !== "pages" ||
        !session.document) {
      return false;
    }
    const sequence = cancelPdfRenderWork(session);
    const run = () => {
      session.renderTimer = null;
      session.renderFrameType = "";
      void renderPdfPage(session, sequence);
    };
    if (typeof window.requestAnimationFrame === "function") {
      session.renderFrameType = "raf";
      session.renderTimer = window.requestAnimationFrame(run);
    } else {
      session.renderFrameType = "timeout";
      session.renderTimer = setTimeout(run, 0);
    }
    return true;
  }

  function queuePdfResizeRender(session) {
    if (!currentPdfSession(session) ||
        session.phase !== "ready" ||
        session.view !== "pages" ||
        session.resizeFrame !== null) {
      return;
    }
    const run = () => {
      session.resizeFrame = null;
      session.resizeFrameType = "";
      schedulePdfPageRender();
    };
    if (typeof window.requestAnimationFrame === "function") {
      session.resizeFrameType = "raf";
      session.resizeFrame = window.requestAnimationFrame(run);
    } else {
      session.resizeFrameType = "timeout";
      session.resizeFrame = setTimeout(run, 50);
    }
  }

  function installPdfStageObserver(session) {
    disconnectPdfStageObserver(session);
    const stage = state.root?.querySelector?.('[data-tf-region="pdf-stage"]');
    if (!stage) return;
    const measure = () => {
      const rect = stage.getBoundingClientRect?.() || {};
      return {
        width: Number(stage.clientWidth) || Number(rect.width) || 0,
        height: Number(stage.clientHeight) || Number(rect.height) || 0,
        pixelRatio: Number(window.devicePixelRatio) || 1
      };
    };
    const initial = measure();
    const layoutSummary = pdfLayoutSummary(stage, session);
    session.stageWidth = initial.width || layoutSummary.stageWidth;
    session.stageHeight = initial.height || layoutSummary.stageHeight;
    session.stagePixelRatio = initial.pixelRatio;
    const changed = () => {
      const next = measure();
      const dimensionsChanged = next.width !== session.stageWidth ||
        next.height !== session.stageHeight;
      const pixelRatioChanged = next.pixelRatio !== session.stagePixelRatio;
      if (!dimensionsChanged && !pixelRatioChanged) return false;
      session.stageWidth = next.width;
      session.stageHeight = next.height;
      session.stagePixelRatio = next.pixelRatio;
      queuePdfResizeRender(session);
      return true;
    };
    const ResizeObserverCtor = window.ResizeObserver ||
      (typeof ResizeObserver === "function" ? ResizeObserver : null);
    if (typeof ResizeObserverCtor === "function") {
      session.resizeObserver = new ResizeObserverCtor(changed);
      try {
        session.resizeObserver.observe(stage);
      } catch {}
    }
    if (typeof window.addEventListener === "function") {
      session.resizeHandler = changed;
      window.addEventListener("resize", session.resizeHandler, { passive: true });
    }
    if (typeof window.matchMedia === "function") {
      try {
        const pixelRatio = Number(window.devicePixelRatio) || 1;
        const mediaQuery = window.matchMedia(
          `(resolution: ${pixelRatio}dppx)`
        );
        const onDprChange = () => {
          if (!currentPdfSession(session)) return;
          disconnectPdfStageObserver(session);
          installPdfStageObserver(session);
          schedulePdfPageRender();
        };
        if (typeof mediaQuery?.addEventListener === "function") {
          mediaQuery.addEventListener("change", onDprChange);
        } else if (typeof mediaQuery?.addListener === "function") {
          mediaQuery.addListener(onDprChange);
        }
        session.dprMediaQuery = mediaQuery;
        session.dprMediaHandler = onDprChange;
      } catch {}
    }
  }

  function syncPdfPreviewDom() {
    const session = state.pdfPreview;
    disconnectPdfStageObserver(session);
    if (!currentPdfSession(session) ||
        session.phase !== "ready" ||
        session.view !== "pages" ||
        !session.document) {
      if (session?.renderTask ||
          session?.renderTimer !== null ||
          session?.rendering) {
        cancelPdfRenderWork(session);
      }
      return;
    }
    installPdfStageObserver(session);
    schedulePdfPageRender();
  }

  function setPdfPreviewView(view) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session)) return false;
    const nextView = view === "text" ? "text" : "pages";
    if (session.view === nextView) return false;
    session.view = nextView;
    if (nextView === "text") {
      cancelPdfRenderWork(session);
      disconnectPdfStageObserver(session);
    }
    render();
    return true;
  }

  function setPdfPage(pageNumber) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session) ||
        session.phase !== "ready" ||
        !session.document ||
        !session.pageCount) {
      return false;
    }
    const nextPage = normalizePdfPageNumber(pageNumber, session.pageCount);
    if (nextPage === session.pageNumber) return false;
    session.selectionPreview = null;
    session.activeAnnotationId = "";
    session.pagePlan = null;
    session.pageNumber = nextPage;
    session.view = "pages";
    render();
    return true;
  }

  function stepPdfPage(delta) {
    const session = state.pdfPreview;
    return setPdfPage(
      normalizePdfPageNumber(session.pageNumber, session.pageCount) +
      (Number(delta) || 0)
    );
  }

  function setPdfZoom(value) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session) ||
        session.phase !== "ready" ||
        !session.document) {
      return false;
    }
    const nextZoom = clampPdfZoom(value);
    if (nextZoom === session.zoom && !session.fitWidth) return false;
    session.fitWidth = false;
    session.zoom = nextZoom;
    render();
    return true;
  }

  function stepPdfZoom(direction) {
    return setPdfZoom(nextPdfZoom(state.pdfPreview.zoom, direction));
  }

  function fitPdfWidth() {
    const session = state.pdfPreview;
    if (!currentPdfSession(session) ||
        session.phase !== "ready" ||
        !session.document ||
        session.fitWidth) {
      return false;
    }
    session.fitWidth = true;
    render();
    return true;
  }

  function renderPdfPreviewBody(current) {
    const session = state.pdfPreview;
    const view = session.view === "text" ? "text" : "pages";
    const errorPhase = ["encrypted", "damaged", "error"].includes(session.phase);
    const ready = session.phase === "ready" && Boolean(session.document);
    const pageCount = Math.max(
      Number(session.pageCount) || 0,
      Number(current.pageCount) || 0
    );
    const displayedPageCount = Math.max(pageCount, ready ? 1 : 0);
    const pageNumber = normalizePdfPageNumber(session.pageNumber, displayedPageCount);
    const zoomPercent = Math.max(1, Math.round((Number(session.zoom) || 1) * 100));
    const canNavigate = ready && displayedPageCount > 0;
    const canZoomOut = canNavigate && (
      session.fitWidth
        ? session.zoom > PDF_MIN_ZOOM + 0.001
        : session.zoom > PDF_MIN_ZOOM
    );
    const canZoomIn = canNavigate && (
      session.fitWidth
        ? session.zoom < PDF_MAX_ZOOM - 0.001
        : session.zoom < PDF_MAX_ZOOM
    );
    const text = String(current.text || current.content || "");
    const clipped = text.length > MAX_PREVIEW_CHARS;
    const textLoading = current.textLoading === true;
    const emptyText = t("（PDF 未提取到文本）", "(No text extracted from PDF)");
    const errorPresentation = pdfErrorPresentation(session);
    const detail = String(session.detail || "").trim();
    const textNote = textLoading
      ? `<div class="tfiles-preview-note">${icon("file", 12)} ${t("正在提取 PDF 文本…", "Extracting PDF text…")}</div>`
      : `<div class="tfiles-preview-note">${icon("file", 12)} ${escapeHtml(t(`PDF 文本预览 · ${pageCount} 页`, `PDF text preview · ${pageCount} page(s)`))}${current.truncated || clipped ? t(" · 内容已截断", " · truncated") : ""}</div>`;
    let pagesPanel = "";
    if (ready) {
      const pagePlan = session.pagePlan;
      const annotationsForPage = session.annotations.filter(
        (item) => item.pageNumber === pageNumber
      );
      const selectionForPage = session.selectionPreview &&
        session.selectionPreview.pageNumber === pageNumber
        ? session.selectionPreview
        : null;
      const searchMatch = session.searchMatches[session.searchIndex];
      const activeSearchForPage = searchMatch &&
        searchMatch.pageNumber === pageNumber
        ? searchMatch
        : null;
      const marks = [
        ...annotationsForPage.map((annotation) => ({
          id: annotation.id,
          type: annotation.type,
          active: annotation.id === session.activeAnnotationId,
          rect: annotation.rect
        })),
        ...(selectionForPage ? [{
          id: selectionForPage.id,
          type: "selection",
          active: true,
          rect: selectionForPage.rect
        }] : [])
      ];
      const overlayMarkup = marks.map((item) => {
        const position = pdfPageAnnotationRect(item, pagePlan);
        const style = `left:${position.left};top:${position.top};width:${position.width};height:${position.height};`;
        return `<div class="tfiles-pdf-mark is-${attr(item.type)} ${item.active ? "is-active" : ""}" data-pdf-mark="${attr(item.id)}" style="${attr(style)}" aria-hidden="true"></div>`;
      }).join("");
      const searchText = activeSearchForPage
        ? normalizePdfTextZone(session.textZone, session.pageCount)[pageNumber - 1]?.text || ""
        : "";
      const searchStart = activeSearchForPage
        ? Math.max(0, Number(activeSearchForPage.start) || 0)
        : 0;
      const searchEnd = activeSearchForPage
        ? Math.min(searchText.length, Number(activeSearchForPage.end) || searchStart)
        : 0;
      const searchBefore = searchText.slice(Math.max(0, searchStart - 36), searchStart);
      const searchAfter = searchText.slice(searchEnd, searchEnd + 36);
      const searchHighlightMarkup = activeSearchForPage
        ? `<span>${escapeHtml(searchBefore)}</span><mark>${escapeHtml(searchText.slice(searchStart, searchEnd) || activeSearchForPage.text)}</mark><span>${escapeHtml(searchAfter)}</span>`
        : "";
      pagesPanel = `<div class="tfiles-pdf-stage" data-tf-region="pdf-stage" tabindex="0" aria-label="${attr(t(`PDF 第 ${pageNumber} 页`, `PDF page ${pageNumber}`))}">
          <div class="tfiles-pdf-page-frame">
            <canvas class="tfiles-pdf-canvas" data-tf-region="pdf-canvas" aria-label="${attr(t(`PDF 第 ${pageNumber} 页`, `PDF page ${pageNumber}`))}"></canvas>
            <div class="tfiles-pdf-overlay" data-tf-region="pdf-overlay">${overlayMarkup}</div>
          </div>
          <div class="tfiles-pdf-search-highlight ${activeSearchForPage ? "" : "is-empty"}" data-tf-region="pdf-search-highlight" role="status" aria-live="polite" ${activeSearchForPage ? "" : "hidden"}>${searchHighlightMarkup}</div>
          <div class="tfiles-pdf-rendering" data-tf-region="pdf-rendering" role="status" hidden>
            <span class="tfiles-spinner"></span>
            <span>${t("正在渲染页面…", "Rendering page…")}</span>
          </div>
        </div>`;
    } else if (errorPhase) {
      pagesPanel = `<div class="tfiles-empty is-error tfiles-pdf-error">
        ${icon(session.errorKind === "encrypted" ? "lock" : "warning", 26)}
        <strong>${escapeHtml(errorPresentation.title)}</strong>
        <span>${escapeHtml(errorPresentation.message)}</span>
        ${detail ? `<code class="tfiles-pdf-error-detail">${escapeHtml(detail)}</code>` : ""}
        <div class="tfiles-preview-error-actions">
          <button type="button" class="btn btn-secondary btn-sm" data-tf-action="preview-retry">${icon("refresh", 13)} ${t("重试", "Retry")}</button>
          <button type="button" class="btn btn-secondary btn-sm" data-tf-action="preview-pdf-view" data-view="text">${icon("file", 13)} ${t("查看文本", "View text")}</button>
          <button type="button" class="btn btn-primary btn-sm" data-tf-action="preview-download">${icon("download", 13)} ${t("下载文件", "Download")}</button>
        </div>
      </div>`;
    } else {
      pagesPanel = `<div class="tfiles-empty">
        <span class="tfiles-spinner"></span>
        <span>${t("正在加载 PDF 页面…", "Loading PDF pages…")}</span>
      </div>`;
    }
    const fallbackBanner = errorPhase
      ? `<div class="tfiles-pdf-fallback" role="alert">
          ${icon(session.errorKind === "encrypted" ? "lock" : "warning", 15)}
          <div>
            <strong>${escapeHtml(errorPresentation.title)} · ${t("已显示文本视图", "text view shown")}</strong>
            <span>${escapeHtml(errorPresentation.message)}</span>
            ${detail ? `<code>${escapeHtml(detail)}</code>` : ""}
          </div>
        </div>`
      : "";
    const textErrorNote = current.textError
      ? `<div class="tfiles-preview-note is-error">${icon("warning", 12)} ${escapeHtml(
          ready
            ? t(`文本提取不可用，页面视图仍可渲染：${current.textError}`, `Text extraction is unavailable; page view still works: ${current.textError}`)
            : current.textError
        )}</div>`
      : "";
    const bookmarkedCurrentPage = session.bookmarks.some(
      (item) => item.pageNumber === pageNumber
    );
    const annotationSummary = pdfAnnotationSummary(session);
    const sidebarOpen = session.sidebarVisible !== false;
    return `<div class="tfiles-pdf-shell" data-pdf-view="${view}">
      <div class="tfiles-pdf-toolbar">
        <div class="tfiles-pdf-tabs" role="tablist" aria-label="${attr(t("PDF 预览方式", "PDF preview mode"))}">
          <button type="button" role="tab" class="tfiles-pdf-tab ${view === "pages" ? "is-active" : ""}" data-tf-action="preview-pdf-view" data-view="pages" aria-selected="${view === "pages" ? "true" : "false"}" aria-controls="tfiles-pdf-pages">${icon("file", 12)} ${t("页面视图", "Pages")}</button>
          <button type="button" role="tab" class="tfiles-pdf-tab ${view === "text" ? "is-active" : ""}" data-tf-action="preview-pdf-view" data-view="text" aria-selected="${view === "text" ? "true" : "false"}" aria-controls="tfiles-pdf-text">${icon("list", 12)} ${t("文本视图", "Text")}</button>
        </div>
        <div class="tfiles-pdf-top-actions">
          <button type="button" class="tfiles-pdf-bookmark-toggle ${bookmarkedCurrentPage ? "is-active" : ""}" data-tf-action="preview-pdf-toggle-bookmark" data-page="${pageNumber}" aria-pressed="${bookmarkedCurrentPage ? "true" : "false"}" title="${attr(bookmarkedCurrentPage ? t("移除当前页书签", "Remove page bookmark") : t("为当前页添加书签", "Bookmark page"))}" ${canNavigate ? "" : "disabled"}>${icon("pin", 12)} ${bookmarkedCurrentPage ? t("已加书签", "Bookmarked") : t("书签", "Bookmark")}</button>
          <button type="button" class="tfiles-pdf-capture ${session.selectionPreview ? "is-active" : ""}" data-tf-action="preview-pdf-capture-selection" title="${attr(t("捕获当前文本选区（也可单击页面添加坐标高亮）", "Capture the current text selection (or click the page to add a coordinate highlight)"))}" ${canNavigate ? "" : "disabled"}>${icon("edit", 12)} ${t("捕获选区", "Capture selection")}</button>
          <button type="button" class="tfiles-pdf-sidebar-toggle ${sidebarOpen ? "is-active" : ""}" data-tf-action="preview-pdf-toggle-sidebar" aria-expanded="${sidebarOpen ? "true" : "false"}" title="${attr(t("显示或隐藏批注/书签侧栏", "Show or hide the annotations/bookmarks panel"))}">${icon("list", 12)} ${t("批注", "Annotations")}<span class="tfiles-pdf-count">${annotationSummary.annotations}</span></button>
        </div>
        ${view === "pages" ? `<div class="tfiles-pdf-controls">
          <div class="tfiles-pdf-nav">
            <button type="button" class="tfiles-pdf-tool" data-tf-action="preview-pdf-prev" title="${attr(t("上一页", "Previous page"))}" aria-label="${attr(t("上一页", "Previous page"))}" ${!canNavigate || pageNumber <= 1 ? "disabled" : ""}>${icon("arrowLeft", 12)}</button>
            <form class="tfiles-pdf-page-form" data-tf-form="pdf-page">
              <input type="number" name="page" data-tf-input="pdf-page" inputmode="numeric" min="1" max="${Math.max(1, displayedPageCount)}" value="${pageNumber}" aria-label="${attr(t("PDF 页码", "PDF page number"))}" ${canNavigate ? "" : "disabled"}>
              <span>/ ${displayedPageCount || "—"}</span>
              <button type="submit" class="tfiles-pdf-go" ${canNavigate ? "" : "disabled"}>${t("跳转", "Go")}</button>
            </form>
            <button type="button" class="tfiles-pdf-tool" data-tf-action="preview-pdf-next" title="${attr(t("下一页", "Next page"))}" aria-label="${attr(t("下一页", "Next page"))}" ${!canNavigate || pageNumber >= displayedPageCount ? "disabled" : ""}>${icon("chevronRight", 12)}</button>
          </div>
          <div class="tfiles-pdf-zoom">
            <button type="button" class="tfiles-pdf-tool" data-tf-action="preview-pdf-zoom-out" title="${attr(t("缩小", "Zoom out"))}" aria-label="${attr(t("缩小", "Zoom out"))}" ${canZoomOut ? "" : "disabled"}>−</button>
            <button type="button" class="tfiles-pdf-zoom-label" data-tf-action="preview-pdf-zoom-reset" data-tf-region="pdf-zoom-label" title="${attr(t("恢复 100%", "Reset to 100%"))}" ${canNavigate ? "" : "disabled"}>${zoomPercent}%</button>
            <button type="button" class="tfiles-pdf-tool" data-tf-action="preview-pdf-zoom-in" title="${attr(t("放大", "Zoom in"))}" aria-label="${attr(t("放大", "Zoom in"))}" ${canZoomIn ? "" : "disabled"}>+</button>
            <button type="button" class="tfiles-pdf-fit ${session.fitWidth ? "is-active" : ""}" data-tf-action="preview-pdf-fit" aria-pressed="${session.fitWidth ? "true" : "false"}" ${canNavigate ? "" : "disabled"}>${t("适应宽度", "Fit width")}</button>
          </div>
        </div>` : ""}
        ${renderPdfSearchBar(session, ready)}
      </div>
      <div class="tfiles-pdf-panels">
        <div class="tfiles-pdf-content">
          <section class="tfiles-pdf-pages" id="tfiles-pdf-pages" role="tabpanel" ${view === "text" ? "hidden" : ""}>${pagesPanel}</section>
          <section class="tfiles-pdf-text-pane" id="tfiles-pdf-text" role="tabpanel" ${view === "pages" ? "hidden" : ""}>
            ${fallbackBanner}
            ${textErrorNote}
            ${textNote}
            ${textLoading
              ? `<div class="tfiles-empty"><span class="tfiles-spinner"></span><span>${t("正在提取 PDF 文本…", "Extracting PDF text…")}</span></div>`
              : `<pre class="tfiles-preview-text tfiles-pdf-text" tabindex="0">${escapeHtml(clipped ? text.slice(0, MAX_PREVIEW_CHARS) : text || emptyText)}</pre>`}
          </section>
        </div>
        <aside class="tfiles-pdf-sidebar" data-tf-region="pdf-sidebar" aria-label="${attr(t("PDF 批注与书签", "PDF annotations and bookmarks"))}" ${sidebarOpen ? "" : "hidden"}>
          ${sidebarOpen ? renderPdfAnnotationSidebar(session, pageNumber) : ""}
        </aside>
      </div>
    </div>`;
  }

  function createPdfWorkerPort(session, library) {
    const WorkerConstructor = window.Worker ||
      (typeof Worker === "function" ? Worker : null);
    if (typeof WorkerConstructor !== "function") {
      throw new Error(t("当前环境不支持 Web Worker，无法加载 PDF 渲染器", "Web Worker is unavailable for PDF rendering"));
    }
    if (typeof library.PDFWorker !== "function") {
      throw new Error(t("PDF 渲染组件缺少 Worker 支持", "The PDF renderer does not support workers"));
    }
    const workerUrl = pdfAssetUrl(PDF_WORKER_PATH);
    if (library.GlobalWorkerOptions) {
      library.GlobalWorkerOptions.workerSrc = workerUrl;
    }
    const worker = new WorkerConstructor(workerUrl);
    session.worker = worker;
    const onWorkerError = (event) => {
      if (!currentPdfSession(session)) return;
      const message = event?.error?.message || event?.message ||
        t("PDF Worker 加载失败", "PDF worker failed to load");
      failPdfPreview(session, new Error(message));
    };
    session.workerErrorHandler = onWorkerError;
    worker.addEventListener?.("error", onWorkerError);
    const pdfWorker = new library.PDFWorker({ port: worker });
    session.pdfWorker = pdfWorker;
    return pdfWorker;
  }

  async function loadPdfDocument(session, readPromise) {
    try {
      const result = await readPromise;
      if (!currentPdfSession(session)) return;
      const bytes = decodePdfReadBytes(result);
      if (!currentPdfSession(session)) return;
      const fileHash = pdfBytesFingerprint(bytes);
      const store = loadPdfAnnotationStore(
        session.machineId,
        session.path,
        fileHash,
        session.pageCount
      );
      session.fileHash = fileHash;
      session.storageKey = store.storageKey;
      session.legacyStorageKey = store.legacyStorageKey;
      session.annotations = store.annotations;
      session.bookmarks = store.bookmarks;
      session.storedPageCount = Number(store.storedPageCount) || 0;
      if (store.migrated) {
        session.noteStatus = t(
          "已迁移旧版 PDF 批注存储。",
          "Older PDF annotation storage was migrated."
        );
      }
      const library = pdfJsLibrary();
      if (!library) {
        throw new Error(t("PDF 渲染组件未加载", "PDF rendering component is unavailable"));
      }
      const pdfWorker = createPdfWorkerPort(session, library);
      const loadingTask = library.getDocument({
        data: bytes,
        worker: pdfWorker,
        isEvalSupported: false,
        enableXfa: false,
        useWorkerFetch: false,
        useSystemFonts: false,
        disableAutoFetch: true,
        disableStream: true,
        cMapUrl: pdfAssetUrl(PDF_CMAP_PATH),
        cMapPacked: true,
        standardFontDataUrl: pdfAssetUrl(PDF_STANDARD_FONTS_PATH),
        maxImageSize: PDF_MAX_CANVAS_PIXELS,
        canvasMaxAreaInBytes: PDF_MAX_CANVAS_PIXELS * 4,
        stopAtErrors: false,
        verbosity: library.VerbosityLevel?.ERRORS ?? 0
      });
      session.loadingTask = loadingTask;
      const documentProxy = await loadingTask.promise;
      if (!currentPdfSession(session)) {
        disposePdfObject(documentProxy, "destroy");
        releasePdfSessionResources(session);
        return;
      }
      session.loadingTask = null;
      session.document = documentProxy;
      const pageCount = Math.max(0, Math.floor(Number(documentProxy.numPages) || 0));
      if (!pageCount) {
        const error = new Error(t("PDF 文档没有可渲染页面", "The PDF has no renderable pages"));
        error.name = "InvalidPDFException";
        throw error;
      }
      session.pageCount = pageCount;
      session.pageNumber = normalizePdfPageNumber(session.pageNumber, pageCount);
      if (session.annotations.length || session.bookmarks.length) {
        const normalizedStore = normalizePdfStore({
          annotations: session.annotations,
          bookmarks: session.bookmarks
        }, pageCount);
        session.annotations = normalizedStore.annotations;
        session.bookmarks = normalizedStore.bookmarks;
      }
      session.phase = "ready";
      session.error = "";
      session.errorKind = "";
      session.detail = "";
      state.preview.pageCount = pageCount;
      if (!Number(state.preview.bytes) && bytes.length) {
        state.preview.bytes = bytes.length;
      }
      render();
    } catch (error) {
      if (!currentPdfSession(session) || session.phase !== "loading") return;
      if (pdfErrorKind(error) === "cancelled") return;
      failPdfPreview(session, error);
    }
  }

  function renderArchiveMemberPreview(member, archive) {
    if (!member) return "";
    const name = member.name || baseNameRemotePath(String(member.entry || "").replace(/\\/g, "/"));
    const head = `<div class="tfiles-archive-member-head">
      <button type="button" class="tfiles-mini-btn tfiles-archive-back" data-tf-action="preview-archive-back" title="${attr(t("返回压缩包列表 (Esc)", "Back to archive list (Esc)"))}">${icon("arrowLeft", 12)} ${t("返回列表", "Back to list")}</button>
      <div class="tfiles-archive-member-title">
        <strong title="${attr(member.entry || name)}">${escapeHtml(name)}</strong>
        <code title="${attr(member.entry || "")}">${escapeHtml(member.entry || "")}</code>
      </div>
      <span class="tfiles-archive-badge">${escapeHtml(String(archive?.format || "archive").toUpperCase())}</span>
    </div>`;
    if (member.loading) {
      return `<div class="tfiles-archive-preview is-member">${head}
        <div class="tfiles-empty" role="status"><span class="tfiles-spinner"></span><span>${t("正在读取压缩包内文件…", "Reading archive entry…")}</span></div>
      </div>`;
    }
    if (member.error) {
      return `<div class="tfiles-archive-preview is-member">${head}
        <div class="tfiles-empty is-error" role="alert">
          ${icon("warning", 26)}
          <strong>${t("无法预览压缩包内文件", "Unable to preview archive entry")}</strong>
          <span>${escapeHtml(member.error)}</span>
          <div class="tfiles-preview-error-actions">
            <button type="button" class="btn btn-secondary btn-sm" data-tf-action="preview-archive-entry-retry">${icon("refresh", 13)} ${t("重试", "Retry")}</button>
            <button type="button" class="btn btn-secondary btn-sm" data-tf-action="preview-archive-back">${icon("arrowLeft", 13)} ${t("返回列表", "Back to list")}</button>
          </div>
        </div>
      </div>`;
    }
    const imageSource = archiveMemberImageSource(member);
    const textKinds = new Map([
      ["pdf", t("PDF 文本预览（压缩包内）", "PDF text preview (archive entry)")],
      ["docx", t("Word 文本预览（压缩包内）", "Word text preview (archive entry)")],
      ["xlsx", t("Excel 文本预览（压缩包内）", "Excel text preview (archive entry)")],
      ["pptx", t("PowerPoint 文本预览（压缩包内）", "PowerPoint text preview (archive entry)")]
    ]);
    let body = "";
    if (imageSource) {
      body = `<div class="tfiles-archive-member-image">
        <img src="${attr(imageSource)}" alt="${attr(name)}">
        <small>${t("图片来自压缩包条目，仅在内存中预览。", "Image previewed from the archive entry in memory.")}</small>
      </div>`;
    } else if (textKinds.has(member.kind)) {
      const rawText = String(member.text || member.content || "");
      const clipped = rawText.length > MAX_PREVIEW_CHARS;
      const suffix = member.truncated || clipped
        ? t(" · 内容已截断", " · truncated")
        : "";
      const pageLabel = member.kind === "pdf" && Number(member.pageCount) > 0
        ? ` · ${escapeHtml(String(Number(member.pageCount)))} ${t("页", "page(s)")}`
        : "";
      body = `<div class="tfiles-preview-note">${icon("file", 12)} ${escapeHtml(textKinds.get(member.kind))}${pageLabel}${suffix}</div>
        <pre class="tfiles-preview-text" tabindex="0">${escapeHtml(clipped ? rawText.slice(0, MAX_PREVIEW_CHARS) : rawText || t("（文件内容为空）", "(Empty file)"))}</pre>`;
    } else if (member.binary || member.encoding === "base64") {
      if (!Number(member.bytes)) {
        body = `<div class="tfiles-empty">${icon("file", 28)}<strong>${t("空文件", "Empty file")}</strong><span>${t("该条目没有可预览的字节。", "This entry contains no bytes to preview.")}</span></div>`;
      } else {
        const bytes = Number(member.bytes);
        const shown = Math.min(bytes, HEX_PREVIEW_BYTES);
        const dump = formatHexDump(
          decodeBase64Bytes(member.content, HEX_PREVIEW_BYTES),
          HEX_PREVIEW_BYTES
        );
        body = `<div class="tfiles-preview-note">${icon("file", 12)} ${escapeHtml(t(
          `二进制预览 · 显示前 ${shown} 字节（共 ${formatBytes(bytes)}）`,
          `Binary preview · first ${shown} bytes of ${formatBytes(bytes)}`
        ))}</div>
          <pre class="tfiles-preview-hex" tabindex="0">${escapeHtml(dump)}</pre>`;
      }
    } else {
      const content = String(member.content || "");
      if (!content) {
        body = `<div class="tfiles-empty">${icon("file", 28)}<strong>${t("空文件", "Empty file")}</strong><span>${t("该条目没有可显示的文本。", "This entry has no text to display.")}</span></div>`;
      } else {
        const clipped = content.length > MAX_PREVIEW_CHARS;
        body = `${clipped ? `<div class="tfiles-preview-note">${icon("file", 12)} ${t("仅显示前 200,000 字符，完整内容请下载压缩包查看。", "Showing the first 200,000 characters; download the archive for the full entry.")}</div>` : ""}
          <pre class="tfiles-preview-text" tabindex="0">${escapeHtml(clipped ? content.slice(0, MAX_PREVIEW_CHARS) : content)}</pre>`;
      }
    }
    return `<div class="tfiles-archive-preview is-member">${head}
      <div class="tfiles-archive-member-body">${body}</div>
    </div>`;
  }

  function renderArchivePreview(archive) {
    if (!archive) return "";
    if (archive.loading) {
      return `<div class="tfiles-empty"><span class="tfiles-spinner"></span><span>${t("正在读取压缩包目录…", "Reading archive contents…")}</span></div>`;
    }
    if (archive.error) {
      return `<div class="tfiles-empty is-error">
        ${icon("warning", 26)}
        <strong>${t("无法读取压缩包目录", "Unable to read archive contents")}</strong>
        <span>${escapeHtml(archive.error)}</span>
        <button type="button" class="btn btn-secondary btn-sm" data-tf-action="preview-archive-list">${icon("refresh", 13)} ${t("重试", "Retry")}</button>
      </div>`;
    }
    if (archive.member) return renderArchiveMemberPreview(archive.member, archive);
    const entries = Array.isArray(archive.entries) ? archive.entries : [];
    if (!entries.length) {
      return `<div class="tfiles-empty">${icon("package", 28)}<strong>${t("压缩包为空", "Archive is empty")}</strong><span>${t("未读取到压缩包条目。", "No archive entries were found.")}</span></div>`;
    }
    return `<div class="tfiles-archive-preview">
      <div class="tfiles-preview-note">${icon("package", 12)} ${escapeHtml(String(archive.format || "archive").toUpperCase())} · ${escapeHtml(t(`${Number(archive.count) || entries.length} 项`, `${Number(archive.count) || entries.length} item(s)`))}${archive.truncated ? ` · ${t("仅显示前 500 项", "showing first 500")}` : ""} · ${t("点击文件可预览", "select a file to preview")}</div>
      <div class="tfiles-archive-list" role="list">${entries.map((name) => {
        const value = String(name || "");
        const directory = value.endsWith("/");
        const previewable = !directory && archiveEntryPreviewable(value);
        if (previewable) {
          return `<div class="tfiles-archive-row is-previewable" role="listitem">
            <button type="button" class="tfiles-archive-entry" data-tf-action="preview-archive-entry" data-tf-entry="${attr(value)}" title="${attr(t(`预览 ${value}`, `Preview ${value}`))}">
              <span class="tfiles-archive-icon">${icon("file", 13)}</span>
              <code>${escapeHtml(value)}</code>
              <span class="tfiles-archive-open">${t("预览", "Preview")}</span>
            </button>
          </div>`;
        }
        return `<div class="tfiles-archive-row" role="listitem">
          <span class="tfiles-archive-icon">${icon(directory ? "folder" : "file", 13)}</span>
          <code title="${attr(value)}">${escapeHtml(value)}</code>
          ${!directory ? `<span class="tfiles-archive-disabled">${t("不可预览", "Unavailable")}</span>` : ""}
        </div>`;
      }).join("")}</div>
    </div>`;
  }

  function officeKindText(kind) {
    if (kind === "xlsx") return "Excel";
    if (kind === "pptx") return "PowerPoint";
    return "Word";
  }

  function officeLayoutSections(layout) {
    return Array.isArray(layout?.sections)
      ? layout.sections.filter((section) =>
          section &&
          (typeof section.html === "string" ||
            (Array.isArray(section.pages) && section.pages.length))
        )
      : [];
  }

  function officeSectionPages(section) {
    if (Array.isArray(section?.pages) && section.pages.length) {
      const pages = section.pages.filter((page) =>
        page && typeof page.html === "string"
      );
      if (pages.length) return pages;
    }
    return typeof section?.html === "string"
      ? [{ number: 1, html: section.html }]
      : [];
  }

  function clampOfficePage(value, pageCount) {
    const maximum = Math.max(0, pageCount - 1);
    const numeric = Number(value);
    if (!Number.isFinite(numeric)) return 0;
    return Math.min(maximum, Math.max(0, Math.trunc(numeric)));
  }

  function activeOfficeSection(current) {
    const sections = officeLayoutSections(current?.officeLayout);
    if (!sections.length) return null;
    const index = Math.min(
      Math.max(0, Number(current?.officeSection) || 0),
      sections.length - 1
    );
    return { sections, active: sections[index], index };
  }

  function renderOfficeTextBody(current) {
    const text = String(current.text || current.content || "");
    const clipped = text.length > MAX_PREVIEW_CHARS;
    const label = current.kind === "docx"
      ? t("Word 文本预览", "Word text preview")
      : current.kind === "xlsx"
        ? t("Excel 文本预览", "Excel text preview")
        : t("PowerPoint 文本预览", "PowerPoint text preview");
    const emptyLabel = current.kind === "docx"
      ? t("（DOCX 未提取到文本）", "(No text extracted from DOCX)")
      : current.kind === "xlsx"
        ? t("（XLSX 未提取到文本）", "(No text extracted from XLSX)")
        : t("（PPTX 未提取到文本）", "(No text extracted from PPTX)");
    const layoutError = current.officeLayout?.ok === false
      ? String(current.officeLayout.error || "").trim()
      : "";
    return `<div class="tfiles-preview-note">${icon("file", 12)} ${escapeHtml(label)}${current.truncated || clipped ? t(" · 内容已截断", " · truncated") : ""}</div>
      ${layoutError ? `<div class="tfiles-preview-note is-warning">${icon("warning", 12)} ${escapeHtml(t(`版式预览不可用：${layoutError}`, `Layout preview unavailable: ${layoutError}`))}</div>` : ""}
      <pre class="tfiles-preview-text" tabindex="0">${escapeHtml(clipped ? text.slice(0, MAX_PREVIEW_CHARS) : text || emptyLabel)}</pre>`;
  }

  function renderOfficeLayoutBody(current, layout) {
    const sections = officeLayoutSections(layout);
    if (!sections.length) {
      return `<div class="tfiles-empty">
        ${icon("file", 26)}
        <strong>${t("没有可显示的版式内容", "No layout content available")}</strong>
        <span>${t("可切换到文本视图或下载文件查看。", "Switch to the text view or download the file.")}</span>
      </div>`;
    }
    const activeIndex = Math.min(
      Math.max(0, Number(current.officeSection) || 0),
      sections.length - 1
    );
    const active = sections[activeIndex];
    const pages = officeSectionPages(active);
    const pageCount = pages.length;
    const pageIndex = clampOfficePage(current.officePage, pageCount);
    const continuous = current.officeContinuous === true;
    const sectionTabs = sections.length > 1
      ? `<nav class="tfiles-office-section-tabs" role="tablist" aria-label="${attr(t("Office 分区", "Office sections"))}">
          ${sections.map((section, index) => `<button type="button" class="${index === activeIndex ? "is-active" : ""}" data-tf-action="preview-office-section" data-office-section-tab data-index="${index}" role="tab" aria-selected="${index === activeIndex ? "true" : "false"}" tabindex="${index === activeIndex ? "0" : "-1"}" title="${attr(section.title || "")}">${escapeHtml(section.title || t(`分区 ${index + 1}`, `Section ${index + 1}`))}</button>`).join("")}
        </nav>`
      : "";
    const sectionTitle = sections.length > 1 || active.type !== "document"
      ? `<div class="tfiles-office-section-title">${icon(active.type === "sheet" ? "grid" : active.type === "slide" ? "layers" : "file", 12)} <strong>${escapeHtml(active.title || t("未命名分区", "Untitled section"))}</strong></div>`
      : "";
    const warnings = Array.isArray(layout.warnings)
      ? layout.warnings.map(String).filter(Boolean).slice(0, 4)
      : [];
    const notices = [
      layout.truncated ? t("内容超过安全预览上限，已截断显示。", "Content exceeded preview limits and was truncated.") : "",
      ...warnings
    ].filter(Boolean);
    const pager = pageCount > 1
      ? `<div class="tfiles-office-pager" data-office-pager tabindex="0" role="group" aria-label="${attr(t("Office 分页控制", "Office page controls"))}">
          <div class="tfiles-office-pager-nav">
            <button type="button" class="tfiles-office-pager-btn" data-tf-action="preview-office-page" data-office-page-direction="prev" aria-label="${attr(t("上一页", "Previous page"))}" title="${attr(t("上一页", "Previous page"))}" ${continuous || pageIndex <= 0 ? "disabled" : ""}>${icon("arrowLeft", 12)}</button>
            <span class="tfiles-office-page-status" data-office-page-status aria-live="polite">${escapeHtml(continuous ? t(`全部 ${pageCount} 页`, `All ${pageCount} pages`) : t(`第 ${pageIndex + 1} / ${pageCount} 页`, `Page ${pageIndex + 1} of ${pageCount}`))}</span>
            <button type="button" class="tfiles-office-pager-btn" data-tf-action="preview-office-page" data-office-page-direction="next" aria-label="${attr(t("下一页", "Next page"))}" title="${attr(t("下一页", "Next page"))}" ${continuous || pageIndex >= pageCount - 1 ? "disabled" : ""}>${icon("chevronRight", 12)}</button>
          </div>
          <label class="tfiles-office-page-jump">
            <span>${t("跳转到", "Go to")}</span>
            <select data-office-page-select aria-label="${attr(t("选择 Office 页码", "Choose Office page"))}" ${continuous ? "disabled" : ""}>
              ${pages.map((_, index) => `<option value="${index}" ${index === pageIndex ? "selected" : ""}>${escapeHtml(t(`第 ${index + 1} 页`, `Page ${index + 1}`))}</option>`).join("")}
            </select>
          </label>
          <label class="tfiles-office-continuous-toggle">
            <input type="checkbox" data-office-continuous-toggle ${continuous ? "checked" : ""}>
            <span>${t("连续视图", "Continuous view")}</span>
          </label>
        </div>`
      : "";
    const pagesHtml = pageCount <= 1
      ? (pages[0]?.html || "")
      : continuous
        ? `<div class="tfiles-office-pages is-continuous" data-office-pages>
            ${pages.map((page, index) => `${index > 0 ? `<div class="tfiles-office-page-break" aria-hidden="true"><span>${escapeHtml(t(`第 ${index + 1} 页`, `Page ${index + 1}`))}</span></div>` : ""}<div class="tfiles-office-page" data-office-page-index="${index}">${page.html || ""}</div>`).join("")}
          </div>`
        : `<div class="tfiles-office-pages" data-office-pages>
            <div class="tfiles-office-page" data-office-page-index="${pageIndex}">${pages[pageIndex]?.html || ""}</div>
          </div>`;
    return `<div class="tfiles-office-layout" data-office-kind="${attr(layout.kind || current.kind)}">
      ${sectionTabs}
      ${sectionTitle}
      ${pager}
      <article class="tfiles-office-section is-${attr(active.type || "document")}" data-office-section-type="${attr(active.type || "document")}">${pagesHtml}</article>
      ${notices.length ? `<div class="tfiles-office-warnings">${notices.map((notice) => `<span>${icon("warning", 11)} ${escapeHtml(notice)}</span>`).join("")}</div>` : ""}
    </div>`;
  }

  function renderOfficePreviewBody(current) {
    const layout = current.officeLayout &&
      current.officeLayout.ok !== false &&
      Array.isArray(current.officeLayout.sections)
      ? current.officeLayout
      : null;
    const view = layout && current.officeView !== "text" ? "layout" : "text";
    if (!layout) {
      return `<div class="tfiles-office-preview">${renderOfficeTextBody(current)}</div>`;
    }
    const sections = layout.sections;
    const count = sections.length;
    const countText = layout.kind === "xlsx"
      ? t(`${count} 个工作表`, `${count} sheet${count === 1 ? "" : "s"}`)
      : layout.kind === "pptx"
        ? t(`${count} 张幻灯片`, `${count} slide${count === 1 ? "" : "s"}`)
        : t("文档版式", "Document layout");
    return `<div class="tfiles-office-preview">
      <div class="tfiles-office-toolbar">
        <div class="tfiles-office-view-tabs" role="tablist" aria-label="${attr(t("Office 预览方式", "Office preview mode"))}">
          <button type="button" class="${view === "layout" ? "is-active" : ""}" data-tf-action="preview-office-view" data-office-view-tab data-view="layout" role="tab" aria-selected="${view === "layout" ? "true" : "false"}" tabindex="${view === "layout" ? "0" : "-1"}">${icon("layers", 12)} ${t("版式视图", "Layout")}</button>
          <button type="button" class="${view === "text" ? "is-active" : ""}" data-tf-action="preview-office-view" data-office-view-tab data-view="text" role="tab" aria-selected="${view === "text" ? "true" : "false"}" tabindex="${view === "text" ? "0" : "-1"}">${icon("file", 12)} ${t("文本视图", "Text")}</button>
        </div>
        <span class="tfiles-office-meta">${escapeHtml(officeKindText(layout.kind || current.kind))} · ${escapeHtml(countText)}</span>
      </div>
      <div class="tfiles-office-pane" role="tabpanel">${view === "layout" ? renderOfficeLayoutBody(current, layout) : renderOfficeTextBody(current)}</div>
    </div>`;
  }

  function resetOfficePaneScroll() {
    const pane = state.root?.querySelector?.(".tfiles-office-pane");
    if (pane) pane.scrollTop = 0;
  }

  function applyOfficePage(current, value, focusSelector = "") {
    const details = activeOfficeSection(current);
    if (!details) return false;
    const pages = officeSectionPages(details.active);
    current.officePage = clampOfficePage(value, pages.length);
    current.officeView = "layout";
    render();
    resetOfficePaneScroll();
    if (focusSelector) {
      focusAfterFrame(() => {
        state.root?.querySelector?.(focusSelector)?.focus?.();
      });
    }
    return true;
  }

  function stepOfficePage(current, delta, focusSelector = "") {
    const details = activeOfficeSection(current);
    if (!details) return false;
    const pages = officeSectionPages(details.active);
    if (pages.length <= 1) return false;
    const currentPage = clampOfficePage(current.officePage, pages.length);
    return applyOfficePage(
      current,
      Math.max(0, Math.min(pages.length - 1, currentPage + delta)),
      focusSelector
    );
  }

  function applyOfficeContinuous(current, enabled, focusSelector = "") {
    const details = activeOfficeSection(current);
    if (!details) return false;
    const pages = officeSectionPages(details.active);
    current.officePage = clampOfficePage(current.officePage, pages.length);
    current.officeContinuous = Boolean(enabled);
    current.officeView = "layout";
    render();
    resetOfficePaneScroll();
    if (focusSelector) {
      focusAfterFrame(() => {
        state.root?.querySelector?.(focusSelector)?.focus?.();
      });
    }
    return true;
  }

  function renderPreview() {
    const current = state.preview;
    if (!current) return "";
    const imageSource = previewImageSource(current);
    const mediaSource = previewMediaSource(current);
    const hexDump = previewHexDump(current);
    const archive = current.archive || null;
    const binary = Boolean(current.binary || current.encoding === "base64");
    let body = "";
    if (current.loading) {
      body = `<div class="tfiles-empty"><span class="tfiles-spinner"></span><span>${t("正在读取文件…", "Reading file…")}</span></div>`;
    } else if (current.tooLarge) {
      body = `<div class="tfiles-empty">
        ${icon("file", 30)}
        <strong>${t("文件过大，无法在线预览", "File is too large to preview")}</strong>
        <span>${t("该文件超过 2 MB 安全预览上限。请下载到本地后查看。", "This file exceeds the 2 MB preview limit. Download it to view locally.")}</span>
        <button type="button" class="btn btn-secondary btn-sm" data-tf-action="preview-download">${icon("download", 13)} ${t("下载文件", "Download")}</button>
      </div>`;
    } else if (current.error) {
      body = `<div class="tfiles-empty is-error">
        ${icon("warning", 26)}
        <strong>${t("无法预览", "Preview unavailable")}</strong>
        <span>${escapeHtml(current.error)}</span>
        <div class="tfiles-preview-error-actions">
          <button type="button" class="btn btn-secondary btn-sm" data-tf-action="preview-retry">${icon("refresh", 13)} ${t("重试", "Retry")}</button>
          <button type="button" class="btn btn-primary btn-sm" data-tf-action="preview-download">${icon("download", 13)} ${t("下载文件", "Download")}</button>
        </div>
      </div>`;
    } else if (imageSource) {
      body = `<div class="tfiles-preview-image"><img src="${attr(imageSource)}" alt="${attr(current.name || "")}"></div>`;
    } else if (current.kind === "pdf") {
      body = renderPdfPreviewBody(current);
    } else if (["docx", "xlsx", "pptx"].includes(current.kind)) {
      body = renderOfficePreviewBody(current);
    } else if (archive) {
      body = renderArchivePreview(archive);
    } else if (mediaSource) {
      body = `<div class="tfiles-preview-media">
        ${isVideoFile(current)
          ? `<video controls preload="metadata" src="${attr(mediaSource)}"></video>`
          : `<audio controls preload="metadata" src="${attr(mediaSource)}"></audio>`}
        <small>${t("媒体内容来自远程文件，仅在本地预览。", "Media is previewed locally from the remote file.")}</small>
      </div>`;
    } else if (hexDump) {
      const truncated = Number(current.bytes) > HEX_PREVIEW_BYTES;
      body = `${truncated ? `<div class="tfiles-preview-note">${t(`仅显示前 ${HEX_PREVIEW_BYTES} 字节（共 ${formatBytes(current.bytes)}），完整内容请下载查看。`, `Showing the first ${HEX_PREVIEW_BYTES} bytes (${formatBytes(current.bytes)} total). Download for the full file.`)}</div>` : ""}
        <pre class="tfiles-preview-hex" tabindex="0">${escapeHtml(hexDump)}</pre>`;
    } else if (isArchiveName(current.name || current.path)) {
      body = `<div class="tfiles-empty">
        ${icon("package", 30)}
        <strong>${t("压缩包", "Archive")}</strong>
        <span>${t("可查看压缩包目录，或解压到新目录。", "View the archive contents or extract it to a new folder.")}</span>
        <div class="tfiles-preview-error-actions">
          <button type="button" class="btn btn-secondary btn-sm" data-tf-action="preview-archive-list">${icon("list", 13)} ${t("查看内容", "View contents")}</button>
          <button type="button" class="btn btn-secondary btn-sm" data-tf-action="preview-extract">${icon("package", 13)} ${t("解压", "Extract")}</button>
        </div>
      </div>`;
    } else if (binary) {
      body = `<div class="tfiles-empty">
        ${icon("file", 30)}
        <strong>${t("二进制文件", "Binary file")}</strong>
        <span>${t("该文件不能以文本方式预览，请下载后打开。", "This file cannot be previewed as text. Download it to open locally.")}</span>
        <button type="button" class="btn btn-secondary btn-sm" data-tf-action="preview-download">${icon("download", 13)} ${t("下载文件", "Download")}</button>
      </div>`;
    } else {
      const text = String(current.content || "");
      const clipped = text.length > MAX_PREVIEW_CHARS;
      body = `${clipped ? `<div class="tfiles-preview-note">${t("仅显示前 200,000 字符（最多读取 2 MB），完整内容请下载查看。", "Showing the first 200,000 characters (up to 2 MB). Download for the full file.")}</div>` : ""}
        <pre class="tfiles-preview-text" tabindex="0">${escapeHtml(clipped ? text.slice(0, MAX_PREVIEW_CHARS) : text || t("（空文件）", "(Empty file)"))}</pre>`;
    }
    const pdfPageCount = current.kind === "pdf"
      ? Math.max(
          Number(current.pageCount) || 0,
          Number(state.pdfPreview.pageCount) || 0
        )
      : 0;
    return `<aside class="tfiles-preview" aria-label="${attr(t("文件预览", "File preview"))}">
      <div class="tfiles-preview-head">
        <div class="tfiles-preview-title">
          <span>${icon(entryFileIcon(current), 14)}</span>
          <div>
            <strong title="${attr(current.path || current.name)}">${escapeHtml(current.name || baseNameRemotePath(current.path))}</strong>
            <small>${current.loading ? t("读取中", "Loading") : escapeHtml(formatBytes(current.bytes))}${current.kind === "pdf" ? ` · PDF${pdfPageCount ? ` · ${escapeHtml(pdfPageCount)} ${t("页", "pages")}` : ""}` : current.kind === "docx" ? " · DOCX" : current.kind === "xlsx" ? " · Excel" : current.kind === "pptx" ? " · PowerPoint" : current.encoding ? ` · ${escapeHtml(current.encoding)}` : ""}</small>
          </div>
        </div>
        <div class="tfiles-preview-actions">
          ${!current.loading && canOpenExternal(current) ? `<button class="tfiles-icon-btn" type="button" data-tf-action="external-open" data-path="${attr(current.path)}" title="${attr(t("用本机 WPS、Office 或浏览器打开", "Open with a local app (WPS, Office, browser)"))}" aria-label="${attr(t("用本机 WPS、Office 或浏览器打开", "Open with a local app (WPS, Office, browser)"))}">${icon("externalLink", 14)}</button>` : ""}
          ${!current.loading && !current.error && !current.tooLarge && !binary && !isOfficeFile(current) && current.kind !== "pdf" && current.kind !== "docx" && typeof state.hooks.openEditor === "function" ? `<button class="tfiles-icon-btn" type="button" data-tf-action="preview-edit" title="${attr(t("在编辑器中打开", "Open in editor"))}" aria-label="${attr(t("在编辑器中打开", "Open in editor"))}">${icon("edit", 14)}</button>` : ""}
          ${!current.loading && !current.error && !current.tooLarge && isArchiveName(current.name || current.path) ? `<button class="tfiles-icon-btn" type="button" data-tf-action="preview-archive-list" title="${attr(t("查看压缩包内容", "View archive contents"))}" aria-label="${attr(t("查看压缩包内容", "View archive contents"))}">${icon("list", 14)}</button>` : ""}
          ${!current.loading && !current.error && isArchiveName(current.name || current.path) ? `<button class="tfiles-icon-btn" type="button" data-tf-action="preview-extract" title="${attr(t("解压到新目录", "Extract to a new folder"))}" aria-label="${attr(t("解压到新目录", "Extract to a new folder"))}">${icon("package", 14)}</button>` : ""}
          ${!current.loading ? `<button class="tfiles-icon-btn" type="button" data-tf-action="preview-properties" title="${attr(t("查看属性", "View properties"))}" aria-label="${attr(t("查看属性", "View properties"))}">${icon("info", 14)}</button>` : ""}
          ${!current.loading ? `<button class="tfiles-icon-btn" type="button" data-tf-action="preview-download" title="${attr(t("下载文件", "Download file"))}" aria-label="${attr(t("下载文件", "Download file"))}">${icon("download", 14)}</button>` : ""}
          ${!current.loading && !current.error && !current.tooLarge && (!binary || hexDump || current.kind === "pdf" || current.kind === "docx" || current.kind === "xlsx" || current.kind === "pptx") ? `<button class="tfiles-icon-btn" type="button" data-tf-action="preview-copy" title="${attr(t("复制全文", "Copy text"))}" aria-label="${attr(t("复制全文", "Copy text"))}">${icon("copy", 14)}</button>` : ""}
          <button class="tfiles-icon-btn" type="button" data-tf-action="preview-close" title="${attr(t("关闭预览", "Close preview"))}" aria-label="${attr(t("关闭预览", "Close preview"))}">${icon("x", 14)}</button>
        </div>
      </div>
      <div class="tfiles-preview-body">${body}</div>
    </aside>`;
  }

  function selectedEntries() {
    return state.entries.filter((entry) => state.selectedPaths.has(entry.path));
  }

  function selectedFileEntries() {
    return selectedEntries().filter((entry) => !entryIsDirectory(entry));
  }

  function renderSelectionBar() {
    const entries = selectedEntries();
    const count = entries.length;
    if (!count) return "";
    const fileCount = entries.filter((entry) => !entryIsDirectory(entry)).length;
    const externalEntries = entries.filter(canOpenExternal);
    const single = count === 1 ? entries[0] : null;
    const extractable = Boolean(single && isArchiveName(single.name || single.path));
    const busy = isBusyOperation();
    const downloadTitle = fileCount
      ? ""
      : ` title="${attr(t("仅可下载普通文件，目录请使用打包下载", "Only regular files download directly; archive folders instead"))}"`;
    return `<div class="tfiles-selection-info">
        ${icon("check", 13)}
        <span>${t(`已选 ${count} 项`, `${count} selected`)}${count !== fileCount ? t(` · ${fileCount} 个文件`, ` · ${fileCount} file(s)`) : ""}</span>
      </div>
      <div class="tfiles-selection-actions">
        ${fileCount ? "" : `<span class="tfiles-selection-note">${t("目录请使用打包下载", "Archive folders to download them")}</span>`}
        <button class="btn btn-primary btn-sm" type="button" data-tf-action="download-selected" ${!fileCount || busy ? `disabled${downloadTitle}` : ""}>${icon("download", 13)} ${t("下载文件", "Download files")}</button>
        <button class="btn btn-secondary btn-sm" type="button" data-tf-action="download-archive" ${busy ? "disabled" : ""}>${icon("package", 13)} ${t("打包下载", "Download archive")}</button>
        <button class="btn btn-secondary btn-sm" type="button" data-tf-action="archive-selected" ${busy ? "disabled" : ""}>${icon("package", 13)} ${t("压缩为…", "Compress…")}</button>
        ${count > 1 ? `<button class="btn btn-secondary btn-sm" type="button" data-tf-action="batch-rename" ${busy ? "disabled" : ""}>${icon("edit", 13)} ${t("批量重命名", "Batch rename")}</button>` : ""}
        ${extractable ? `<button class="btn btn-secondary btn-sm" type="button" data-tf-action="extract-selected" data-path="${attr(single.path)}" ${busy ? "disabled" : ""}>${icon("folder", 13)} ${t("解压为…", "Extract…")}</button>` : ""}
        ${single ? `<button class="btn btn-secondary btn-sm" type="button" data-tf-action="selected-properties" data-path="${attr(single.path)}" ${busy ? "disabled" : ""}>${icon("info", 13)} ${t("属性", "Properties")}</button>` : ""}
        ${externalEntries.length ? `<button class="btn btn-secondary btn-sm" type="button" data-tf-action="external-open" data-scope="selection">${icon("externalLink", 13)} ${externalEntries.length > 1 ? t(`本机应用打开 (${externalEntries.length})`, `Open locally (${externalEntries.length})`) : t("本机应用打开", "Open locally")}</button>` : ""}
        ${typeof state.hooks.sendToAi === "function" ? `<button class="btn btn-secondary btn-sm" type="button" data-tf-action="send-ai" ${busy ? "disabled" : ""}>${icon("sparkles", 13)} ${t("发送到 AI", "Send to AI")}</button>` : ""}
        <button class="btn btn-secondary btn-sm" type="button" data-tf-action="copy-selected" ${busy ? "disabled" : ""}>${icon("copy", 13)} ${t("复制", "Copy")}</button>
        <button class="btn btn-secondary btn-sm" type="button" data-tf-action="cut-selected" ${busy ? "disabled" : ""}>${icon("arrowUpRight", 13)} ${t("剪切", "Cut")}</button>
        ${state.hooks.trashEnabled ? `<button class="btn btn-secondary btn-sm" type="button" data-tf-action="trash-selected" ${busy ? "disabled" : ""}>${icon("trash", 13)} ${t("移入回收站", "Move to bin")}</button>` : ""}
        <button class="btn btn-ghost btn-sm" type="button" data-tf-action="clear-selection">${t("取消选择", "Clear")}</button>
      </div>`;
  }

  function renderClipboardBar() {
    const clipboard = currentClipboard();
    if (!clipboard?.entries?.length) return "";
    const count = clipboard.entries.length;
    const names = clipboard.entries
      .map((entry) => entry.name || baseNameRemotePath(entry.path))
      .filter(Boolean);
    const preview = names.length > 2
      ? `${names.slice(0, 2).join("、")} ${t(`等 ${count} 项`, `+${count - 2} more`)}`
      : names.join("、");
    return `<div class="tfiles-clipboard-info">
        ${icon(clipboard.mode === "cut" ? "arrowUpRight" : "copy", 13)}
        <span>${clipboard.mode === "cut" ? t(`已剪切 ${count} 项`, `${count} cut`) : t(`已复制 ${count} 项`, `${count} copied`)}</span>
        ${preview ? `<strong title="${attr(names.join("、"))}">${escapeHtml(preview)}</strong>` : ""}
      </div>
      <div class="tfiles-clipboard-actions">
        <button class="btn btn-primary btn-sm" type="button" data-tf-action="paste-clipboard" ${isBusyOperation() ? "disabled" : ""}>${icon("folder", 13)} ${t("粘贴到当前目录", "Paste here")}</button>
        <button class="btn btn-ghost btn-sm" type="button" data-tf-action="clear-clipboard">${t("清空剪贴板", "Clear clipboard")}</button>
      </div>`;
  }

  function renderTransferItem(item) {
    const running = item.status === "running";
    const priority = normalizeTransferPriority(item.priority);
    const priorityEditable = item.status === "queued" || item.status === "failed";
    const directionIcon = item.direction === "download" ? "download" : "upload";
    const directionLabel = item.direction === "download" ? t("下载", "Download") : t("上传", "Upload");
    const destination = item.direction === "download"
      ? item.localPath
      : item.remotePath;
    const totalSize = Math.max(0, Number(item.size) || 0);
    const transferred = Math.max(0, Number(item.transferredBytes) || 0);
    const resumableLabel = item.status === "failed" && item.resumable &&
      transferred > 0
      ? ` · ${formatBytes(transferred)}${totalSize > 0 ? ` / ${formatBytes(totalSize)}` : ""} · ${t("可续传", "resumable")}`
      : "";
    const resumedLabel = item.status === "completed" &&
      Number(item.resumedFrom) > 0
      ? ` · ${t("已续传", "resumed")}`
      : "";
    const size = totalSize > 0
      ? item.status === "completed"
        ? ` · ${formatBytes(transferred || totalSize)}${resumedLabel}`
        : ` · ${formatBytes(totalSize)}${resumableLabel}`
      : resumableLabel;
    return `<div class="tfiles-transfer-item is-${attr(item.status)}" data-transfer-id="${attr(item.id)}">
      <span class="tfiles-transfer-icon">${running ? `<span class="tfiles-spinner is-small"></span>` : icon(directionIcon, 14)}</span>
      <div class="tfiles-transfer-copy">
        <div class="tfiles-transfer-top">
          <strong title="${attr(item.name)}">${escapeHtml(item.name)}</strong>
          <span class="tfiles-transfer-status">${escapeHtml(transferStatusLabel(item.status))}</span>
        </div>
        <small title="${attr(destination)}">${escapeHtml(directionLabel)} · ${escapeHtml(destination)}${size}</small>
        ${item.error ? `<em title="${attr(item.error)}">${escapeHtml(item.error)}</em>` : ""}
      </div>
      <div class="tfiles-transfer-actions">
        <select class="tfiles-priority-select is-${attr(priority)}" data-tf-input="transfer-priority" data-transfer-id="${attr(item.id)}" aria-label="${attr(t("传输优先级", "Transfer priority"))}" title="${attr(t("传输优先级", "Transfer priority"))}" ${priorityEditable ? "" : "disabled"}>
          ${TRANSFER_PRIORITIES.map((value) => `<option value="${value}" ${priority === value ? "selected" : ""}>${escapeHtml(transferPriorityLabel(value))}</option>`).join("")}
        </select>
        ${item.status === "queued" ? `<button class="tfiles-icon-btn" type="button" data-tf-action="cancel-transfer" data-transfer-id="${attr(item.id)}" title="${attr(t("取消排队", "Cancel queued"))}" aria-label="${attr(t("取消排队", "Cancel queued"))}">${icon("x", 13)}</button>` : ""}
        ${item.status === "failed" ? `<button class="tfiles-icon-btn" type="button" data-tf-action="retry-transfer" data-transfer-id="${attr(item.id)}" title="${attr(t("重试", "Retry"))}" aria-label="${attr(t("重试", "Retry"))}">${icon("refresh", 13)}</button>` : ""}
        ${!running && item.status !== "queued" ? `<button class="tfiles-icon-btn" type="button" data-tf-action="remove-transfer" data-transfer-id="${attr(item.id)}" title="${attr(t("移除", "Remove"))}" aria-label="${attr(t("移除", "Remove"))}">${icon("x", 13)}</button>` : ""}
      </div>
    </div>`;
  }

  function renderTransferPanel() {
    const queue = currentTransferQueue();
    const queueItems = queue?.items || [];
    const partialCount = state.transferPartials.length;
    const expiredPartials = state.transferPartials.filter((item) => item.expired).length;
    if (!queueItems.length && !partialCount) return "";
    const active = queue ? transferActiveCount(queue) : 0;
    const finished = queue ? transferFinishedCount(queue) : 0;
    const totalBytes = queueItems.reduce(
      (sum, item) => sum + Math.max(0, Number(item.size) || 0),
      0
    );
    const completedBytes = queueItems.reduce(
      (sum, item) => sum + (item.status === "completed"
        ? Math.max(0, Number(item.transferredBytes ?? item.bytes) || 0)
        : 0),
      0
    );
    const byteProgress = totalBytes > 0
      ? `<span class="tfiles-transfer-bytes" title="${attr(t("已完成文件的字节合计 / 队列总大小", "Completed file bytes / total queued size"))}">${escapeHtml(formatBytes(completedBytes))} / ${escapeHtml(formatBytes(totalBytes))}</span>`
      : "";
    const partialLabel = partialCount
      ? t(
          `${partialCount} 个失败分片${expiredPartials ? ` · ${expiredPartials} 个已过期` : ""}`,
          `${partialCount} failed partial(s)${expiredPartials ? ` · ${expiredPartials} expired` : ""}`
        )
      : "";
    const collapsed = Boolean(queue?.collapsed);
    return `<section class="tfiles-transfer-panel ${collapsed ? "is-collapsed" : ""}" aria-label="${attr(t("传输队列", "Transfer queue"))}">
      <div class="tfiles-transfer-head">
        <button class="tfiles-transfer-toggle" type="button" data-tf-action="toggle-transfer-panel" aria-expanded="${!collapsed}">
          ${icon(collapsed ? "chevronRight" : "chevronDown", 12)}
          <span>${t("传输队列", "Transfer queue")}</span>
          <span class="tfiles-transfer-badge ${active ? "is-active" : ""}">${active || queueItems.length}</span>
          ${byteProgress}
          ${partialLabel ? `<span class="tfiles-transfer-partials ${expiredPartials ? "is-expired" : ""}" data-tf-region="transfer-partials">${escapeHtml(partialLabel)}</span>` : ""}
        </button>
        <div class="tfiles-transfer-head-actions">
          ${finished ? `<button class="tfiles-mini-action" type="button" data-tf-action="clear-finished-transfers">${t("清理已完成", "Clear finished")}</button>` : ""}
          <button class="tfiles-mini-action" type="button" data-tf-action="cleanup-transfer-partials" ${state.transferPartialsLoading || !partialCount ? "disabled" : ""}>${state.transferPartialsLoading ? t("清理中…", "Cleaning…") : t("清理过期分片", "Clean expired partials")}</button>
        </div>
      </div>
      ${queue?.collapsed ? "" : `<div class="tfiles-transfer-list">${queueItems.map(renderTransferItem).join("")}</div>`}
    </section>`;
  }

  function renderBatchRenamePreview(dialog) {
    const plan = buildBatchRenamePlan(dialog);
    const rows = plan.items.map((item) => {
      const statusLabel = item.status === "ok"
        ? t("将重命名", "Rename")
        : item.status === "unchanged"
          ? t("未变化", "Unchanged")
          : item.status === "conflict"
            ? t("冲突", "Conflict")
            : t("无效", "Invalid");
      return `<div class="tfiles-batch-row is-${attr(item.status)}" title="${attr(item.error || "")}">
        <span class="tfiles-batch-old">${escapeHtml(item.oldName)}</span>
        <span class="tfiles-batch-arrow">→</span>
        <span class="tfiles-batch-new">${escapeHtml(item.newName || "—")}</span>
        <span class="tfiles-batch-status">${escapeHtml(statusLabel)}</span>
      </div>`;
    }).join("");
    const errorNotice = plan.error
      ? `<div class="tfiles-dialog-error" role="alert">${escapeHtml(plan.error)}</div>`
      : "";
    return `${errorNotice}<div class="tfiles-batch-summary">
        <span>${t(`将重命名 ${plan.changedCount} 项`, `${plan.changedCount} to rename`)}</span>
        ${plan.unchangedCount ? `<span>${t(`未变化 ${plan.unchangedCount}`, `${plan.unchangedCount} unchanged`)}</span>` : ""}
        ${plan.conflictCount ? `<span class="is-danger">${t(`冲突 ${plan.conflictCount}`, `${plan.conflictCount} conflict(s)`)}</span>` : ""}
        ${plan.invalidCount ? `<span class="is-danger">${t(`无效 ${plan.invalidCount}`, `${plan.invalidCount} invalid`)}</span>` : ""}
      </div>
      <div class="tfiles-batch-list">${rows || `<div class="tfiles-empty">${t("没有可重命名的项目", "No items to rename")}</div>`}</div>`;
  }

  function updateBatchRenamePreview() {
    const dialog = state.dialog;
    if (!dialog || dialog.type !== "batch-rename" || !state.root) return;
    const preview = state.root.querySelector("[data-tf-batch-preview]");
    if (preview) preview.innerHTML = renderBatchRenamePreview(dialog);
    const plan = buildBatchRenamePlan(dialog);
    const submit = state.root.querySelector("[data-tf-batch-submit]");
    if (submit) {
      const blocked = Boolean(plan.error) ||
        plan.changedCount === 0 ||
        plan.conflictCount > 0 ||
        plan.invalidCount > 0;
      submit.disabled = Boolean(state.dialogLoading || blocked);
      submit.textContent = state.dialogLoading
        ? t("处理中…", "Working…")
        : t(`重命名 ${plan.changedCount} 项`, `Rename ${plan.changedCount}`);
    }
  }

  function openBatchRenameDialog() {
    const entries = selectedEntries();
    if (entries.length < 2) {
      notify(t("请至少选择两个项目进行批量重命名。", "Select at least two items for batch rename."), "info");
      return;
    }
    openDialog({
      type: "batch-rename",
      entries: entries.map((entry) => ({
        path: normalizeRemotePath(entry.path),
        name: entry.name || baseNameRemotePath(entry.path),
        type: entry.type || (entryIsDirectory(entry) ? "directory" : "file")
      })),
      mode: "replace",
      find: "",
      replace: "",
      caseSensitive: false,
      prefix: "",
      suffix: "",
      start: 1,
      padding: 2,
      path: state.currentPath
    });
  }

  function renderDialog() {
    if (!state.dialog) return "";
    const dialog = state.dialog;
    if (dialog.type === "properties") {
      const data = dialog.data || null;
      const body = dialog.loading
        ? `<div class="tfiles-empty"><span class="tfiles-spinner"></span><span>${t("正在读取文件属性…", "Loading file properties…")}</span></div>`
        : dialog.error
          ? `<div class="tfiles-empty is-error">${icon("warning", 24)}<strong>${t("无法读取属性", "Unable to load properties")}</strong><span>${escapeHtml(dialog.error)}</span><button class="btn btn-secondary btn-sm" type="button" data-tf-action="properties-retry">${icon("refresh", 13)} ${t("重试", "Retry")}</button></div>`
          : `<div class="tfiles-properties-grid">
              <span>${t("路径", "Path")}</span><code title="${attr(data?.path || dialog.path)}">${escapeHtml(data?.path || dialog.path)}</code>
              <span>${t("类型", "Type")}</span><strong>${escapeHtml(propertyTypeLabel(data?.type))}</strong>
              <span>${t("大小", "Size")}</span><strong>${data?.type === "directory" ? "—" : escapeHtml(formatBytes(data?.size))}${Number(data?.size) > 0 && data?.type !== "directory" ? ` · ${escapeHtml(String(data.size))} B` : ""}</strong>
              <span>${t("权限", "Mode")}</span><strong><code>${escapeHtml(data?.mode || "—")}</code>${data?.permissions ? ` · <code>${escapeHtml(data.permissions)}</code>` : ""}</strong>
              <span>${t("所有者", "Owner")}</span><strong>${escapeHtml(data?.owner || "—")}${data?.uid !== null && data?.uid !== undefined ? ` (${escapeHtml(data.uid)})` : ""}</strong>
              <span>${t("所属组", "Group")}</span><strong>${escapeHtml(data?.group || "—")}${data?.gid !== null && data?.gid !== undefined ? ` (${escapeHtml(data.gid)})` : ""}</strong>
              <span>${t("修改时间", "Modified")}</span><strong>${escapeHtml(formatPropertyTime(data?.modifiedAt))}</strong>
              <span>${t("链接计数 / Inode", "Links / Inode")}</span><strong>${escapeHtml(data?.nlink ?? "—")} / ${escapeHtml(data?.inode ?? "—")}</strong>
              ${data?.linkTarget ? `<span>${t("链接目标", "Link target")}</span><code>${escapeHtml(data.linkTarget)}</code>` : ""}
            </div>
            <div class="tfiles-dialog-actions tfiles-properties-actions">
              <button class="btn btn-secondary btn-sm" type="button" data-tf-action="properties-copy">${icon("copy", 13)} ${t("复制路径", "Copy path")}</button>
            </div>`;
      return `<div class="tfiles-dialog-layer" data-tf-action="dialog-backdrop">
        <form class="tfiles-dialog tfiles-properties-dialog" data-tf-form="dialog" role="dialog" aria-modal="true" aria-label="${attr(t("文件属性", "File properties"))}">
          <div class="tfiles-dialog-head">
            <div>
              <strong>${t("文件属性", "File properties")}</strong>
              <small title="${attr(dialog.path)}">${escapeHtml(dialog.name || baseNameRemotePath(dialog.path))}</small>
            </div>
            <button class="tfiles-icon-btn" type="button" data-tf-action="dialog-close" aria-label="${attr(t("关闭", "Close"))}">${icon("x", 14)}</button>
          </div>
          <div class="tfiles-dialog-body">${body}</div>
          <div class="tfiles-dialog-actions">
            <button class="btn btn-primary btn-sm" type="button" data-tf-action="dialog-close">${t("关闭", "Close")}</button>
          </div>
        </form>
      </div>`;
    }
    if (dialog.type === "batch-rename") {
      const mode = BATCH_RENAME_MODES.includes(dialog.mode)
        ? dialog.mode
        : "replace";
      const plan = buildBatchRenamePlan(dialog);
      const blocked = Boolean(plan.error) ||
        plan.changedCount === 0 ||
        plan.conflictCount > 0 ||
        plan.invalidCount > 0;
      const fields = mode === "replace"
        ? `<div class="tfiles-batch-fields">
            <label class="tfiles-dialog-label" for="tfiles-batch-find">${t("查找", "Find")}</label>
            <input id="tfiles-batch-find" class="field" data-tf-batch-field="find" value="${attr(dialog.find || "")}" placeholder="${t("要替换的文本", "Text to replace")}" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
            <label class="tfiles-dialog-label" for="tfiles-batch-replace">${t("替换为", "Replace with")}</label>
            <input id="tfiles-batch-replace" class="field" data-tf-batch-field="replace" value="${attr(dialog.replace || "")}" placeholder="${t("留空表示删除", "Leave empty to remove")}" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
            <label class="check-label tfiles-batch-check"><input type="checkbox" data-tf-batch-field="caseSensitive" ${dialog.caseSensitive ? "checked" : ""} ${state.dialogLoading ? "disabled" : ""}> ${t("区分大小写", "Case sensitive")}</label>
          </div>`
        : mode === "regex"
          ? `<div class="tfiles-batch-fields">
              <label class="tfiles-dialog-label" for="tfiles-batch-find">${t("匹配正则", "Pattern")}</label>
              <input id="tfiles-batch-find" class="field mono" data-tf-batch-field="find" value="${attr(dialog.find || "")}" placeholder="^IMG_(\\d+)\\.JPG$" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
              <label class="tfiles-dialog-label" for="tfiles-batch-replace">${t("替换模板", "Replacement")}</label>
              <input id="tfiles-batch-replace" class="field mono" data-tf-batch-field="replace" value="${attr(dialog.replace || "")}" placeholder="photo-$1.jpg" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
              <label class="check-label tfiles-batch-check"><input type="checkbox" data-tf-batch-field="caseSensitive" ${dialog.caseSensitive ? "checked" : ""} ${state.dialogLoading ? "disabled" : ""}> ${t("区分大小写", "Case sensitive")}</label>
            </div>`
        : mode === "prefix"
          ? `<div class="tfiles-batch-fields">
              <label class="tfiles-dialog-label" for="tfiles-batch-prefix">${t("添加前缀", "Prefix")}</label>
              <input id="tfiles-batch-prefix" class="field" data-tf-batch-field="prefix" value="${attr(dialog.prefix || "")}" placeholder="${t("例如 backup-", "e.g. backup-")}" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
            </div>`
          : mode === "suffix"
            ? `<div class="tfiles-batch-fields">
                <label class="tfiles-dialog-label" for="tfiles-batch-suffix">${t("添加后缀（文件保留扩展名）", "Suffix (files keep extension)")}</label>
                <input id="tfiles-batch-suffix" class="field" data-tf-batch-field="suffix" value="${attr(dialog.suffix || "")}" placeholder="${t("例如 -final", "e.g. -final")}" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
              </div>`
            : `<div class="tfiles-batch-fields">
                <label class="tfiles-dialog-label" for="tfiles-batch-seq-prefix">${t("序号名称前缀", "Sequence prefix")}</label>
                <input id="tfiles-batch-seq-prefix" class="field" data-tf-batch-field="prefix" value="${attr(dialog.prefix || "")}" placeholder="item" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
                <div class="tfiles-batch-number-row">
                  <div>
                    <label class="tfiles-dialog-label" for="tfiles-batch-start">${t("起始序号", "Start")}</label>
                    <input id="tfiles-batch-start" class="field" type="number" min="0" max="999999" data-tf-batch-field="start" value="${attr(dialog.start ?? 1)}" ${state.dialogLoading ? "disabled" : ""}>
                  </div>
                  <div>
                    <label class="tfiles-dialog-label" for="tfiles-batch-padding">${t("补零位数", "Padding")}</label>
                    <input id="tfiles-batch-padding" class="field" type="number" min="1" max="6" data-tf-batch-field="padding" value="${attr(dialog.padding ?? 2)}" ${state.dialogLoading ? "disabled" : ""}>
                  </div>
                </div>
              </div>`;
      const modeHint = mode === "regex"
        ? `<p class="tfiles-dialog-hint tfiles-batch-mode-hint">${t("按 JavaScript 正则全局匹配文件名（不含目录）。支持 $0 / $& 表示完整匹配（$0 会归一为 $&），以及 $1–$9 捕获组；匹配模式留空时视为未变化。非法正则、空结果、冲突或无效名称都会阻止提交。", "Matches filenames (not directories) globally with a JavaScript regular expression. Use $0 / $& for the full match ($0 is normalized to $&) and $1–$9 for capture groups; an empty pattern leaves names unchanged. Invalid expressions, empty results, conflicts or invalid names block submission.")}</p>`
        : mode === "replace"
          ? `<p class="tfiles-dialog-hint tfiles-batch-mode-hint">${t("替换模板支持 {name}（原文件名去扩展名）、{ext}（含点的扩展名，无扩展名为空）、{index}（原列表序号，从 1 开始，未变化项也计入）；双花括号如 {{name}} 会输出字面 {name}。不包含这些变量时按普通文本替换。", "The replacement supports {name} (stem without extension), {ext} (extension including the dot, or empty), and {index} (1-based position in the original list, including unchanged items); doubled braces such as {{name}} output the literal {name}. Without these variables, replacement stays plain text.")}</p>`
          : "";
      return `<div class="tfiles-dialog-layer" data-tf-action="dialog-backdrop">
        <form class="tfiles-dialog tfiles-batch-dialog" data-tf-form="dialog" role="dialog" aria-modal="true" aria-label="${attr(t("批量重命名", "Batch rename"))}">
          <div class="tfiles-dialog-head">
            <div>
              <strong>${t("批量重命名", "Batch rename")}</strong>
              <small>${escapeHtml(t(`${dialog.entries.length} 项 · ${dialog.path || state.currentPath}`, `${dialog.entries.length} items · ${dialog.path || state.currentPath}`))}</small>
            </div>
            <button class="tfiles-icon-btn" type="button" data-tf-action="dialog-close" aria-label="${attr(t("关闭", "Close"))}" ${state.dialogLoading ? "disabled" : ""}>${icon("x", 14)}</button>
          </div>
          <div class="tfiles-dialog-body">
            <label class="tfiles-dialog-label" for="tfiles-batch-mode">${t("重命名规则", "Rename rule")}</label>
            <select id="tfiles-batch-mode" class="field" data-tf-batch-field="mode" ${state.dialogLoading ? "disabled" : ""}>
              <option value="replace" ${mode === "replace" ? "selected" : ""}>${t("查找并替换", "Find and replace")}</option>
              <option value="regex" ${mode === "regex" ? "selected" : ""}>${t("正则表达式", "Regular expression")}</option>
              <option value="prefix" ${mode === "prefix" ? "selected" : ""}>${t("添加前缀", "Add prefix")}</option>
              <option value="suffix" ${mode === "suffix" ? "selected" : ""}>${t("添加后缀", "Add suffix")}</option>
              <option value="sequence" ${mode === "sequence" ? "selected" : ""}>${t("序号重命名", "Numbered sequence")}</option>
            </select>
            ${fields}
            ${modeHint}
            <div class="tfiles-batch-preview" data-tf-batch-preview>${renderBatchRenamePreview(dialog)}</div>
            <p class="tfiles-dialog-hint">${t("将按列表顺序逐项重命名；存在冲突或无效名称时不会执行。", "Items are renamed in order; conflicts or invalid names block execution.")}</p>
          </div>
          ${state.dialogError ? `<div class="tfiles-dialog-error">${escapeHtml(state.dialogError)}</div>` : ""}
          <div class="tfiles-dialog-actions">
            <button class="btn btn-secondary btn-sm" type="button" data-tf-action="dialog-close" ${state.dialogLoading ? "disabled" : ""}>${t("取消", "Cancel")}</button>
            <button class="btn btn-primary btn-sm" type="submit" data-tf-batch-submit ${state.dialogLoading || blocked ? "disabled" : ""}>${state.dialogLoading ? t("处理中…", "Working…") : t(`重命名 ${plan.changedCount} 项`, `Rename ${plan.changedCount}`)}</button>
          </div>
        </form>
      </div>`;
    }
    const overwrite = dialog.type === "overwrite";
    const title = overwrite
      ? t("确认覆盖远端文件", "Overwrite remote file?")
      : dialog.type === "mkdir"
        ? t("新建目录", "New folder")
        : dialog.type === "newfile"
          ? t("新建文件", "New file")
        : dialog.type === "chmod"
          ? t("修改权限", "Change permissions")
        : dialog.type === "rename"
          ? t("重命名", "Rename")
          : dialog.type === "archive"
            ? t("创建远程压缩包", "Create remote archive")
            : dialog.type === "extract"
              ? t("解压到新目录", "Extract to new folder")
              : dialog.type === "url"
                ? t("从 URL 下载到当前目录", "Download from URL to this folder")
          : t("确认删除", "Confirm deletion");
    const content = overwrite
      ? `<p class="tfiles-dialog-copy">${t("当前目录已存在同名文件，继续上传将覆盖远端内容：", "A file with the same name already exists. Continue to overwrite the remote file:")}</p>
         <code class="tfiles-dialog-path">${escapeHtml(dialog.remotePath)}</code>
         <p class="tfiles-dialog-hint">${t("覆盖后无法从界面撤销，请确认目标文件无需保留。", "This overwrite cannot be undone from the interface. Make sure the remote file is safe to replace.")}</p>`
      : dialog.type === "delete"
      ? `<p class="tfiles-dialog-copy">${t("将从远程服务器删除：", "Delete from the remote server:")}</p>
         <code class="tfiles-dialog-path">${escapeHtml(dialog.path)}</code>
         <p class="tfiles-dialog-hint">${dialog.entryType === "directory"
           ? t("将递归删除该目录及其中的所有内容。操作不可撤销。", "This recursively deletes the folder and everything inside it. This cannot be undone.")
           : t("此操作不可撤销。", "This cannot be undone.")}</p>`
      : dialog.type === "chmod"
        ? `<p class="tfiles-dialog-copy">${t("设置远程项目权限：", "Set permissions for:")}</p>
           <code class="tfiles-dialog-path">${escapeHtml(dialog.path)}</code>
           <label class="tfiles-dialog-label" for="tfiles-dialog-input">${t("八进制权限", "Octal mode")}</label>
           <input id="tfiles-dialog-input" class="field mono" name="value" value="${attr(dialog.value || "644")}" inputmode="numeric" maxlength="4" pattern="[0-7]{3,4}" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
           <p class="tfiles-dialog-hint">${t("例如：644 普通文件，755 可执行文件或目录，600 仅所有者可读写。", "Examples: 644 for files, 755 for executables or folders, 600 for owner-only access.")}${dialog.permissions ? ` · ${escapeHtml(dialog.permissions)}` : ""}</p>`
      : dialog.type === "archive"
        ? `<p class="tfiles-dialog-copy">${t("将以下项目压缩为一个压缩包：", "Compress the selected items into one archive:")}</p>
           <code class="tfiles-dialog-path">${escapeHtml((dialog.paths || []).map((path) => baseNameRemotePath(path)).join("、"))}</code>
           <label class="tfiles-dialog-label" for="tfiles-dialog-input">${t("压缩包名称", "Archive name")}</label>
           <input id="tfiles-dialog-input" class="field" name="value" value="${attr(dialog.value || "")}" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
           <label class="tfiles-dialog-label" for="tfiles-dialog-format">${t("压缩格式", "Format")}</label>
           <select id="tfiles-dialog-format" class="field" name="format" ${state.dialogLoading ? "disabled" : ""}>
             <option value="tar.gz" ${dialog.format === "tar.gz" ? "selected" : ""}>tar.gz</option>
             <option value="zip" ${dialog.format === "zip" ? "selected" : ""}>zip</option>
             <option value="tar" ${dialog.format === "tar" ? "selected" : ""}>tar</option>
           </select>
           <p class="tfiles-dialog-hint">${t(`保存到当前目录 ${escapeHtml(state.currentPath)}，不会覆盖已有文件。`, `Saved in ${escapeHtml(state.currentPath)}; existing files are never overwritten.`)}</p>`
        : dialog.type === "extract"
          ? `<p class="tfiles-dialog-copy">${t("解压远程压缩包：", "Extract remote archive:")}</p>
             <code class="tfiles-dialog-path">${escapeHtml(dialog.path)}</code>
             <label class="tfiles-dialog-label" for="tfiles-dialog-input">${t("目标目录名称", "Destination folder name")}</label>
             <input id="tfiles-dialog-input" class="field" name="value" value="${attr(dialog.value || "")}" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
             <p class="tfiles-dialog-hint">${t("将在当前目录创建新的目标目录，拒绝越界路径、符号链接与特殊文件，不覆盖已有目录。", "Creates a new folder in the current directory; traversal, symlinks and special files are rejected and existing folders are never overwritten.")}</p>`
          : dialog.type === "url"
            ? `<label class="tfiles-dialog-label" for="tfiles-dialog-input">${t("下载地址", "Download URL")}</label>
               <input id="tfiles-dialog-input" class="field" name="url" value="${attr(dialog.url || "")}" placeholder="https://example.com/file.tar.gz" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
               <label class="tfiles-dialog-label" for="tfiles-dialog-filename">${t("保存文件名（可选）", "File name (optional)")}</label>
               <input id="tfiles-dialog-filename" class="field" name="value" value="${attr(dialog.value || "")}" placeholder="${attr(t("留空则从 URL 提取", "Leave empty to derive from URL"))}" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
               <label class="tfiles-dialog-label" for="tfiles-url-proxy">${t("代理 URL（可选）", "Proxy URL (optional)")}</label>
               <input id="tfiles-url-proxy" class="field" name="proxy" data-tf-url-proxy value="${attr(dialog.proxy || "")}" placeholder="socks5h://127.0.0.1:1080" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
               <p class="tfiles-dialog-hint">${t(`在远程节点使用 curl 下载到 ${escapeHtml(state.currentPath)}，仅允许 http/https，禁止覆盖同名文件；大小上限 512 MB。代理支持 http/https/socks5/socks5h。SFTP 传输沿用节点 SSH/ProxyJump 配置，此处用于远端 curl 下载。`, `Downloads on the remote node with curl into ${escapeHtml(state.currentPath)}; only http/https is allowed, existing files are never overwritten, and the limit is 512 MB. Proxy supports http/https/socks5/socks5h. SFTP transfers continue to use the node's SSH/ProxyJump configuration; this proxy applies only to the remote curl download.`)}</p>`
            : `<label class="tfiles-dialog-label" for="tfiles-dialog-input">${dialog.type === "mkdir"
          ? t("目录名称", "Folder name")
          : dialog.type === "newfile"
            ? t("文件名称", "File name")
          : t("新名称", "New name")}</label>
         <input id="tfiles-dialog-input" class="field" name="value" value="${attr(dialog.value || "")}" autocomplete="off" spellcheck="false" ${state.dialogLoading ? "disabled" : ""}>
         <p class="tfiles-dialog-hint">${escapeHtml(dialog.path || state.currentPath)}</p>`;
    return `<div class="tfiles-dialog-layer" data-tf-action="dialog-backdrop">
      <form class="tfiles-dialog" data-tf-form="dialog" role="dialog" aria-modal="true" aria-label="${attr(title)}">
        <div class="tfiles-dialog-head">
          <div>
            <strong>${title}</strong>
            <small>${overwrite
              ? escapeHtml(dialog.name || baseNameRemotePath(dialog.remotePath))
              : dialog.type === "delete"
                ? escapeHtml(dialog.name || baseNameRemotePath(dialog.path))
                : dialog.type === "url"
                  ? escapeHtml(state.currentPath)
                : escapeHtml(dialog.path || state.currentPath)}</small>
          </div>
          <button class="tfiles-icon-btn" type="button" data-tf-action="dialog-close" aria-label="${attr(t("关闭", "Close"))}" ${state.dialogLoading ? "disabled" : ""}>${icon("x", 14)}</button>
        </div>
        <div class="tfiles-dialog-body">${content}</div>
        ${state.dialogError ? `<div class="tfiles-dialog-error">${escapeHtml(state.dialogError)}</div>` : ""}
        <div class="tfiles-dialog-actions">
          <button class="btn btn-secondary btn-sm" type="button" data-tf-action="dialog-close" ${state.dialogLoading ? "disabled" : ""}>${t("取消", "Cancel")}</button>
          ${overwrite ? `<button class="btn btn-secondary btn-sm" type="button" data-tf-action="dialog-skip" ${state.dialogLoading ? "disabled" : ""}>${t("跳过", "Skip")}</button>` : ""}
          <button class="btn ${dialog.type === "delete" || overwrite ? "btn-danger" : "btn-primary"} btn-sm" type="submit" ${state.dialogLoading ? "disabled" : ""}>
            ${state.dialogLoading
              ? t("处理中…", "Working…")
              : overwrite
                ? t("覆盖上传", "Overwrite & upload")
                : dialog.type === "delete"
                  ? t("删除", "Delete")
                  : dialog.type === "newfile"
                    ? t("创建文件", "Create file")
                  : dialog.type === "chmod"
                    ? t("应用权限", "Apply")
                  : dialog.type === "rename"
                    ? t("重命名", "Rename")
                    : dialog.type === "archive"
                      ? t("创建压缩包", "Create archive")
                      : dialog.type === "extract"
                        ? t("开始解压", "Extract")
                        : dialog.type === "url"
                          ? t("开始下载", "Download")
                    : t("创建", "Create")}
          </button>
        </div>
      </form>
    </div>`;
  }

  function render() {
    if (!state.root) return;
    if (!state.machine) {
      state.root.innerHTML = `<div class="tfiles-empty is-idle">
        ${icon("folder", 26)}
        <span>${t("打开节点后在这里浏览远程文件。", "Open a node to browse remote files here.")}</span>
      </div>`;
      return;
    }
    const focusSnapshot = captureRenderFocus();
    const currentPath = normalizeRemotePath(state.currentPath);
    const busyText = state.busyLabel || t("处理中…", "Working…");
    const visibleEntries = filteredEntries();
    const selectable = visibleEntries;
    const selectedVisible = selectable.filter((entry) =>
      state.selectedPaths.has(entry.path)
    ).length;
    const allSelected = selectable.length > 0 && selectedVisible === selectable.length;
    const favoriteCurrent = state.favorites.has(currentPath);
    const clipboard = currentClipboard();
    const filterPlaceholder = state.searchRecursive
      ? t("递归搜索当前目录及子目录", "Search this folder and subfolders")
      : t("筛选当前目录", "Filter current folder");
    const filterLabel = state.searchRecursive
      ? t("递归搜索关键词", "Recursive search keyword")
      : t("筛选当前目录", "Filter current folder");
    const countText = state.searchRecursive
      ? searchCountText()
      : state.loadingPath
        ? t("读取中…", "Loading…")
        : t(`${visibleEntries.length} 项`, `${visibleEntries.length} items`);
    state.root.innerHTML = `<div class="tfiles ${state.preview ? "has-preview" : ""}">
      <aside class="tfiles-tree" aria-label="${attr(t("远程目录树", "Remote directory tree"))}">
        <div class="tfiles-pane-head">
          <div>
            <span class="tfiles-pane-eyebrow">SFTP</span>
            <strong>${t("目录树", "Directory tree")}</strong>
          </div>
          <button class="tfiles-icon-btn" type="button" data-tf-action="refresh" title="${attr(t("刷新", "Refresh"))}" aria-label="${attr(t("刷新", "Refresh"))}" ${state.loadingPath ? "disabled" : ""}>${icon("refresh", 14)}</button>
        </div>
        ${renderQuickGroups()}
        <div class="tfiles-tree-scroll" role="tree">${renderTree()}</div>
      </aside>
      <section class="tfiles-main" aria-label="${attr(t("文件列表", "Files"))}">
        <div class="tfiles-toolbar">
          <div class="tfiles-toolbar-nav">
            <button class="tfiles-icon-btn" type="button" data-tf-action="nav-up" title="${attr(t("上级目录", "Parent folder"))}" aria-label="${attr(t("上级目录", "Parent folder"))}" ${currentPath === "/" ? "disabled" : ""}>${icon("arrowLeft", 14)}</button>
            <button class="tfiles-icon-btn" type="button" data-tf-action="refresh" title="${attr(t("刷新当前目录", "Refresh folder"))}" aria-label="${attr(t("刷新当前目录", "Refresh folder"))}" ${state.loadingPath ? "disabled" : ""}>${icon("refresh", 14)}</button>
            <button class="tfiles-icon-btn ${favoriteCurrent ? "is-active" : ""}" type="button" data-tf-action="toggle-favorite" title="${attr(favoriteCurrent ? t("取消收藏当前目录", "Remove current folder from favorites") : t("收藏当前目录", "Add current folder to favorites"))}" aria-label="${attr(favoriteCurrent ? t("取消收藏当前目录", "Remove current folder from favorites") : t("收藏当前目录", "Add current folder to favorites"))}" aria-pressed="${favoriteCurrent ? "true" : "false"}">${icon("pin", 14)}</button>
            ${typeof state.hooks.openTerminal === "function" ? `<button class="tfiles-icon-btn" type="button" data-tf-action="open-terminal" title="${attr(t("在当前目录打开终端", "Open terminal in this folder"))}" aria-label="${attr(t("在当前目录打开终端", "Open terminal in this folder"))}">${icon("terminal", 14)}</button>` : ""}
            ${typeof state.hooks.createShortcut === "function" ? `<button class="tfiles-icon-btn" type="button" data-tf-action="create-shortcut" title="${attr(t("为当前目录创建桌面快捷方式", "Create desktop shortcut for this folder"))}" aria-label="${attr(t("为当前目录创建桌面快捷方式", "Create desktop shortcut for this folder"))}">${icon("orbit", 14)}</button>` : ""}
          </div>
          <div class="tfiles-breadcrumbs-wrap">
            ${state.editingPath
              ? `<form class="tfiles-path-form" data-tf-form="path">
                  <span class="tfiles-path-prefix" aria-hidden="true">cd</span>
                  <input class="tfiles-path-input" name="path" value="${attr(currentPath)}" aria-label="${attr(t("远程路径", "Remote path"))}" placeholder="/" autocomplete="off" spellcheck="false" autofocus>
                  <button type="submit" class="tfiles-mini-btn">${t("前往", "Go")}</button>
                </form>`
              : `<nav class="tfiles-breadcrumbs" aria-label="${attr(t("当前路径", "Current path"))}">${renderBreadcrumbs()}</nav>`}
            <button class="tfiles-icon-btn tfiles-path-edit" type="button" data-tf-action="${state.editingPath ? "cancel-path-edit" : "edit-path"}" title="${attr(state.editingPath ? t("取消编辑路径", "Cancel path editing") : t("编辑路径", "Edit path"))}" aria-label="${attr(state.editingPath ? t("取消编辑路径", "Cancel path editing") : t("编辑路径", "Edit path"))}">${icon(state.editingPath ? "x" : "edit", 12)}</button>
          </div>
          <div class="tfiles-toolbar-actions">
            <button class="tfiles-icon-btn" type="button" data-tf-action="url-download" title="${attr(t("从 URL 下载到当前目录", "Download from URL to this folder"))}" aria-label="${attr(t("从 URL 下载到当前目录", "Download from URL to this folder"))}" ${isBusyOperation() || state.loadingPath ? "disabled" : ""}>${icon("downloadCloud", 14)}</button>
            ${typeof api()?.pickUploadFolder === "function" ? `<button class="tfiles-icon-btn" type="button" data-tf-action="upload-folder" title="${attr(t("上传本地文件夹", "Upload local folder"))}" aria-label="${attr(t("上传本地文件夹", "Upload local folder"))}" ${isBusyOperation() || state.loadingPath ? "disabled" : ""}>${icon("folder", 14)}</button>` : ""}
            <button class="btn btn-secondary btn-sm" type="button" data-tf-action="upload" ${isBusyOperation() ? "disabled" : ""}>${icon("upload", 13)} ${state.busy === "upload" ? t("上传中…", "Uploading…") : t("上传", "Upload")}</button>
            <button class="btn btn-secondary btn-sm" type="button" data-tf-action="newfile" ${isBusyOperation() ? "disabled" : ""}>${icon("plus", 13)} ${t("新建文件", "New file")}</button>
            <button class="btn btn-primary btn-sm" type="button" data-tf-action="mkdir" ${isBusyOperation() ? "disabled" : ""}>${icon("plus", 13)} ${t("新建目录", "New folder")}</button>
          </div>
        </div>
        <div class="tfiles-subbar">
          <label class="tfiles-filter">
            ${icon("search", 13)}
            <input class="tfiles-filter-input" data-tf-input="filter" value="${attr(state.filter)}" placeholder="${attr(filterPlaceholder)}" aria-label="${attr(filterLabel)}" autocomplete="off">
          </label>
          <button class="tfiles-mini-btn ${state.searchRecursive ? "is-active" : ""}" type="button" data-tf-action="toggle-recursive-search" aria-pressed="${state.searchRecursive ? "true" : "false"}" title="${attr(state.searchRecursive ? t("关闭递归搜索，仅筛选当前目录", "Turn off recursive search and filter this folder only") : t("搜索当前目录及所有子目录", "Search this folder and all subfolders"))}">
            ${icon("folder", 12)} ${t("包含子目录", "Include subfolders")}
          </button>
          <label class="tfiles-policy">
            <span>${t("冲突", "Conflict")}</span>
            <select class="tfiles-policy-select" data-tf-input="transfer-policy" aria-label="${attr(t("传输冲突策略", "Transfer conflict policy"))}">
              ${TRANSFER_POLICIES.map((policy) => `<option value="${policy}" ${state.transferPolicy === policy ? "selected" : ""}>${escapeHtml(transferPolicyLabel(policy))}</option>`).join("")}
            </select>
          </label>
          <label class="tfiles-policy">
            <span>${t("限速", "Limit")}</span>
            <select class="tfiles-policy-select" data-tf-input="transfer-rate-limit" aria-label="${attr(t("传输带宽限速", "Transfer bandwidth limit"))}" title="${attr(t("SFTP 传输限速（Kbit/s），超限排队继续生效", "SFTP transfer bandwidth limit (Kbit/s), applied to queued transfers"))}">
              ${TRANSFER_RATE_OPTIONS.map((option) => `<option value="${option.value}" ${Number(state.transferRateLimitKbps) === option.value ? "selected" : ""}>${escapeHtml(t(option.zh, option.en))}</option>`).join("")}
            </select>
          </label>
          <span class="tfiles-count" data-tf-region="count">${escapeHtml(countText)}</span>
        </div>
        <div class="tfiles-clipboard-bar ${clipboard ? "is-visible" : ""}" data-tf-region="clipboard">${renderClipboardBar()}</div>
        ${isBusyOperation() && state.busy ? `<div class="tfiles-operation-bar"><span class="tfiles-spinner is-small"></span><span>${escapeHtml(busyText)}</span></div>` : ""}
        ${renderExternalQueue()}
        <div class="tfiles-selection-bar ${selectedEntries().length ? "is-visible" : ""}" data-tf-region="selection">${renderSelectionBar()}</div>
        <div class="tfiles-search-panel" data-tf-region="search" aria-live="polite" ${state.searchRecursive ? 'style="display:flex;flex-direction:column;flex:1;min-height:0"' : ""}>${state.searchRecursive ? renderSearchPanel() : ""}</div>
        <div class="tfiles-table-scroll" ${state.searchRecursive ? 'hidden style="display:none"' : ""}>
          <table class="tfiles-table">
            <thead>
              <tr>
                <th class="tfiles-col-select">
                  <input class="tfiles-row-check" type="checkbox" data-tf-input="select-all" ${allSelected ? "checked" : ""} ${selectable.length ? "" : "disabled"} aria-label="${attr(t("全选项目", "Select all items"))}" aria-checked="${selectedVisible ? (allSelected ? "true" : "mixed") : "false"}">
                </th>
                <th><button type="button" class="tfiles-sort-btn ${state.sortKey === "name" ? "is-active" : ""}" data-tf-action="sort" data-sort-key="name">${t("名称", "Name")}<span class="tfiles-sort-arrow" aria-hidden="true">${sortArrow("name")}</span></button></th>
                <th class="tfiles-col-size"><button type="button" class="tfiles-sort-btn ${state.sortKey === "size" ? "is-active" : ""}" data-tf-action="sort" data-sort-key="size">${t("大小", "Size")}<span class="tfiles-sort-arrow" aria-hidden="true">${sortArrow("size")}</span></button></th>
                <th class="tfiles-col-modified"><button type="button" class="tfiles-sort-btn ${state.sortKey === "modified" ? "is-active" : ""}" data-tf-action="sort" data-sort-key="modified">${t("修改时间", "Modified")}<span class="tfiles-sort-arrow" aria-hidden="true">${sortArrow("modified")}</span></button></th>
                <th class="tfiles-col-actions">${t("操作", "Actions")}</th>
              </tr>
            </thead>
            <tbody data-tf-region="rows">${renderEntryRows()}</tbody>
          </table>
        </div>
        <div class="tfiles-transfer-slot" data-tf-region="transfers">${renderTransferPanel()}</div>
      </section>
      ${renderPreview()}
      ${renderDialog()}
      ${renderExternalDialog()}
    </div>`;
    syncSelectionControls();
    syncPdfPreviewDom();
    restoreRenderFocus(focusSnapshot);
  }

  function captureRenderFocus() {
    const active = document.activeElement;
    if (!active || !state.root?.contains?.(active)) return null;
    const inputName = active.getAttribute?.("data-tf-input") || "";
    const action = active.getAttribute?.("data-tf-action") || "";
    const formName = active.getAttribute?.("data-tf-form") || "";
    const annotationId = active.getAttribute?.("data-annotation-id") || "";
    const bookmarkId = active.getAttribute?.("data-bookmark-id") || "";
    if (!inputName && !action && !formName && !annotationId && !bookmarkId) {
      return null;
    }
    return {
      inputName,
      action,
      formName,
      annotationId,
      bookmarkId,
      selectionStart: Number.isInteger(active.selectionStart)
        ? active.selectionStart
        : null,
      selectionEnd: Number.isInteger(active.selectionEnd)
        ? active.selectionEnd
        : null
    };
  }

  function restoreRenderFocus(snapshot) {
    if (!snapshot || !state.root) return;
    let selector = "";
    if (snapshot.inputName) {
      selector = `[data-tf-input="${snapshot.inputName}"]`;
    } else if (snapshot.annotationId) {
      selector = `[data-annotation-id="${snapshot.annotationId}"]`;
    } else if (snapshot.bookmarkId) {
      selector = `[data-bookmark-id="${snapshot.bookmarkId}"]`;
    } else if (snapshot.action) {
      selector = `[data-tf-action="${snapshot.action}"]`;
    } else if (snapshot.formName) {
      selector = `[data-tf-form="${snapshot.formName}"] button, [data-tf-form="${snapshot.formName}"] input`;
    }
    if (!selector) return;
    const next = state.root.querySelector?.(selector);
    if (!next || next.disabled) return;
    next.focus?.();
    if (snapshot.selectionStart !== null &&
        snapshot.selectionEnd !== null &&
        typeof next.setSelectionRange === "function") {
      try {
        next.setSelectionRange(snapshot.selectionStart, snapshot.selectionEnd);
      } catch {}
    }
  }

  function setPdfCurrentPage(current) {
    const pageCount = Math.max(
      Number(state.pdfPreview.pageCount) || 0,
      Number(current?.pageCount) || 0
    );
    if (pageCount) {
      state.pdfPreview.pageNumber = normalizePdfPageNumber(
        state.pdfPreview.pageNumber,
        pageCount
      );
    }
    if (state.pdfPreview.bookmarks.length || state.pdfPreview.annotations.length) {
      const normalized = normalizePdfStore({
        annotations: state.pdfPreview.annotations,
        bookmarks: state.pdfPreview.bookmarks
      }, pageCount);
      state.pdfPreview.annotations = normalized.annotations;
      state.pdfPreview.bookmarks = normalized.bookmarks;
    }
  }

  function focusDialogInput() {
    if (!state.root || !state.dialog) return;
    const input = state.root.querySelector("#tfiles-dialog-input");
    if (input) {
      input.focus();
      input.select?.();
      return;
    }
    const batchInput = state.root.querySelector(
      ".tfiles-batch-dialog input:not([disabled]), .tfiles-batch-dialog select:not([disabled])"
    );
    if (batchInput) {
      batchInput.focus();
      batchInput.select?.();
      return;
    }
    const fallback = state.root.querySelector(
      ".tfiles-dialog button[type='submit'], .tfiles-dialog [data-tf-action='dialog-close']"
    );
    fallback?.focus();
  }

  function focusAfterFrame(callback) {
    const frame = window.requestAnimationFrame || ((fn) => setTimeout(fn, 0));
    frame(callback);
  }

  function cancelQueuedTransfer(machineId, itemId) {
    const queue = transferQueues.get(String(machineId || ""));
    const item = queue?.items.find((entry) => entry.id === itemId);
    if (!item || item.status !== "queued") return false;
    item.status = "cancelled";
    item.error = t("已取消", "Cancelled");
    item.finishedAt = Date.now();
    recordTransferEvent(queue, item);
    renderQueueUpdate(queue.machineId);
    emitTransferCenterChange();
    return true;
  }

  function retryTransfer(machineId, itemId) {
    const queue = transferQueues.get(String(machineId || ""));
    const item = queue?.items.find((entry) => entry.id === itemId);
    if (!item || item.status !== "failed") return false;
    item.priority = normalizeTransferPriority(item.priority);
    item.status = "queued";
    item.error = "";
    item.startedAt = null;
    item.completedAt = null;
    item.finishedAt = null;
    if (!item.resumable) item.transferredBytes = 0;
    item.resumable = false;
    renderQueueUpdate(queue.machineId);
    emitTransferCenterChange();
    kickTransferQueue();
    return true;
  }

  function setTransferPriority(itemId, priority) {
    const found = findTransferItemById(itemId);
    if (!found ||
        !["queued", "failed"].includes(found.item.status)) {
      return false;
    }
    found.item.priority = normalizeTransferPriority(priority);
    renderQueueUpdate(found.queue.machineId);
    emitTransferCenterChange();
    if (found.item.status === "queued") kickTransferQueue();
    return true;
  }

  function removeTransfer(machineId, itemId) {
    const queue = transferQueues.get(String(machineId || ""));
    const item = queue?.items.find((entry) => entry.id === itemId);
    if (!item || ["queued", "running"].includes(item.status)) return false;
    queue.items = queue.items.filter((entry) => entry.id !== itemId);
    renderQueueUpdate(queue.machineId);
    emitTransferCenterChange();
    return true;
  }

  function clearFinishedTransfers(machineId) {
    const queue = transferQueues.get(String(machineId || ""));
    if (!queue) return 0;
    const before = queue.items.length;
    queue.items = queue.items.filter((item) =>
      item.status === "queued" || item.status === "running"
    );
    if (queue.items.length !== before) {
      renderQueueUpdate(queue.machineId);
      emitTransferCenterChange();
    }
    return before - queue.items.length;
  }

  function openDialog(dialog) {
    state.dialog = dialog;
    state.dialogError = "";
    state.dialogLoading = false;
    render();
    focusAfterFrame(focusDialogInput);
  }

  function closeDialog() {
    if (state.externalDialog) {
      return closeExternalDialog();
    }
    if (state.dialogLoading) return;
    if (state.dialog?.type === "properties") {
      state.propertiesRequest += 1;
    }
    const pending = state.dialog?.type === "overwrite" ? state.dialog.resolve : null;
    state.dialog = null;
    state.dialogError = "";
    render();
    if (typeof pending === "function") pending("cancel");
    presentNextOverwriteRequest();
  }

  async function openProperties(entry) {
    if (!state.machine || !entry?.path || isBusyOperation()) return;
    const path = normalizeRemotePath(entry.path);
    const generation = state.generation;
    const machineId = state.machineId;
    const requestId = ++state.propertiesRequest;
    openDialog({
      type: "properties",
      path,
      name: entry.name || baseNameRemotePath(path),
      loading: true,
      data: null,
      error: ""
    });
    let result;
    let errorMessage = "";
    try {
      result = await api().multiPost("/node/files/properties", {
        id: machineId,
        path
      });
      if (result?.ok === false) {
        throw new Error(result.error || t("无法读取文件属性", "Unable to load file properties"));
      }
    } catch (error) {
      errorMessage = error?.message || String(error) || t("无法读取文件属性", "Unable to load file properties");
    }
    if (requestId !== state.propertiesRequest ||
        generation !== state.generation ||
        machineId !== state.machineId ||
        state.dialog?.type !== "properties" ||
        state.dialog.path !== path) {
      return;
    }
    state.dialog = {
      ...state.dialog,
      loading: false,
      data: errorMessage ? null : result,
      error: errorMessage
    };
    render();
    focusAfterFrame(focusDialogInput);
  }

  async function downloadArchiveEntries(entriesInput) {
    if (!state.machine || isBusyOperation()) return null;
    const entries = (Array.isArray(entriesInput) ? entriesInput : [])
      .filter((entry) => entry?.path);
    if (!entries.length) return null;
    const generation = state.generation;
    const machineId = state.machineId;
    let picked;
    try {
      picked = await api().chooseSavePath({
        title: t("保存远程打包文件", "Save remote archive"),
        defaultName: defaultArchiveName(entries, "tar.gz")
      });
    } catch (error) {
      notify(error?.message || t("无法选择保存位置", "Unable to choose save location"), "error");
      return null;
    }
    if (!picked || picked.canceled || !picked.filePath) return null;
    if (generation !== state.generation || machineId !== state.machineId) return null;
    const operationToken = ++state.operationToken;
    state.busy = "downloadArchive";
    state.busyLabel = t("正在远程打包并下载…", "Packing and downloading remote archive…");
    render();
    try {
      const result = await api().multiPost("/node/files/downloadArchive", {
        id: machineId,
        paths: entries.map((entry) => normalizeRemotePath(entry.path)),
        localPath: picked.filePath
      });
      if (operationToken !== state.operationToken ||
          generation !== state.generation ||
          machineId !== state.machineId) {
        return null;
      }
      if (result?.ok === false) {
        throw new Error(result.error || t("远程打包下载失败", "Remote archive download failed"));
      }
      notify(
        t(`已下载 ${entries.length} 项到 ${picked.filePath}`, `Downloaded ${entries.length} item(s) to ${picked.filePath}`),
        "success"
      );
      return result;
    } catch (error) {
      if (operationToken === state.operationToken &&
          generation === state.generation &&
          machineId === state.machineId) {
        notify(error?.message || t("远程打包下载失败", "Remote archive download failed"), "error");
      }
      return null;
    } finally {
      if (operationToken === state.operationToken &&
          generation === state.generation &&
          machineId === state.machineId) {
        state.busy = "";
        state.busyLabel = "";
        render();
      }
    }
  }

  function downloadSelectedArchive() {
    return downloadArchiveEntries(selectedEntries());
  }

  function downloadEntryArchive(entry) {
    return downloadArchiveEntries([entry]);
  }

  function openArchiveDialog() {
    const entries = selectedEntries();
    if (!entries.length) {
      notify(t("请先选择要压缩的文件或目录。", "Select files or folders to compress first."), "info");
      return;
    }
    openDialog({
      type: "archive",
      paths: entries.map((entry) => entry.path),
      names: entries.map((entry) => entry.name || baseNameRemotePath(entry.path)),
      format: "tar.gz",
      value: defaultArchiveName(entries, "tar.gz"),
      path: state.currentPath
    });
  }

  function openExtractDialog(entry) {
    const path = normalizeRemotePath(entry?.path || "");
    if (!path || !isArchiveName(path)) {
      notify(t("仅支持解压 zip、tar 或 tar.gz 压缩包。", "Only zip, tar and tar.gz archives can be extracted."), "info");
      return;
    }
    const base = baseNameRemotePath(path).replace(/\.(?:tar\.gz|tgz|zip|tar)$/i, "") || "extracted";
    openDialog({
      type: "extract",
      path,
      value: base,
      format: path.toLowerCase().endsWith(".zip")
        ? "zip"
        : /\.(?:tar\.gz|tgz)$/i.test(path)
          ? "tar.gz"
          : "tar"
    });
  }

  function openUrlDownloadDialog() {
    openDialog({
      type: "url",
      url: "",
      proxy: "",
      value: ""
    });
  }

  async function uploadFolderToCurrent() {
    if (!state.machine || isBusyOperation()) return null;
    if (state.loadingPath || state.listError) {
      notify(t("当前目录状态不可用，请先刷新后再上传。", "Refresh the folder before uploading."), "warning");
      return null;
    }
    if (typeof api().pickUploadFolder !== "function") {
      notify(t("当前环境不支持上传文件夹。", "Folder upload is unavailable in this environment."), "warning");
      return null;
    }
    const generation = state.generation;
    const machineId = state.machineId;
    let picked;
    try {
      picked = await api().pickUploadFolder({
        title: t("选择要上传的本地目录", "Choose a local folder to upload")
      });
    } catch (error) {
      notify(error?.message || t("无法选择目录", "Unable to choose folder"), "error");
      return null;
    }
    if (!picked || picked.canceled) return null;
    if (picked.error) {
      notify(picked.error, "error");
      return null;
    }
    if (generation !== state.generation || machineId !== state.machineId) return null;
    const rootName = String(picked.rootName || "").trim();
    if (!rootName ||
        rootName === "." ||
        rootName === ".." ||
        rootName.includes("/") ||
        rootName.includes("\\") ||
        /[\u0000-\u001f\u007f]/.test(rootName)) {
      notify(t("上传目录名称无效。", "The upload folder name is invalid."), "error");
      return null;
    }
    if (state.entries.some((entry) => entry.name === rootName)) {
      notify(
        t(`当前目录已存在「${rootName}」，已取消目录上传以避免覆盖。`, `“${rootName}” already exists here; folder upload was cancelled to avoid overwriting it.`),
        "warning"
      );
      return null;
    }
    const files = Array.isArray(picked.files) ? picked.files : [];
    const directories = Array.isArray(picked.directories) ? picked.directories : [];
    if (!files.length) {
      notify(t("所选目录中没有可上传的普通文件。", "The selected folder has no regular files to upload."), "warning");
      return null;
    }
    const targetRoot = joinRemotePath(state.currentPath, rootName);
    const validateRelativePath = (value, label) => {
      const relative = String(value || "").replace(/\\/g, "/");
      if (!relative ||
          relative.startsWith("/") ||
          relative.split("/").includes("..") ||
          /[\u0000-\u001f\u007f]/.test(relative)) {
        throw new Error(t(`${label}相对路径无效`, `Invalid relative ${label} path`));
      }
      return relative;
    };
    let plannedDirectories;
    let plannedFiles;
    try {
      plannedDirectories = [...new Set(
        directories.map((directory) => validateRelativePath(directory, t("目录", "folder")))
      )];
      plannedFiles = files.map((file) => {
        const relative = validateRelativePath(file.relativePath || file.name, t("文件", "file"));
        return {
          ...file,
          relativePath: relative,
          remotePath: joinRemotePath(targetRoot, relative),
          size: Math.max(0, Number(file.size) || 0)
        };
      });
    } catch (error) {
      notify(error?.message || t("文件夹内容包含无效路径", "The folder contains an invalid path"), "error");
      return null;
    }
    const skipped = Number(picked.skippedSymlinks || 0) + Number(picked.skippedSpecial || 0);
    const operationToken = ++state.operationToken;
    state.busy = "uploadFolder";
    state.busyLabel = t(`正在准备目录 ${rootName}…`, `Preparing folder ${rootName}…`);
    render();
    try {
      const mkdirTargets = [
        targetRoot,
        ...plannedDirectories.map((directory) => joinRemotePath(targetRoot, directory))
      ];
      for (const directory of mkdirTargets) {
        const result = await api().multiPost("/node/files/mkdir", {
          id: machineId,
          path: directory
        });
        if (operationToken !== state.operationToken ||
            generation !== state.generation ||
            machineId !== state.machineId) {
          return null;
        }
        if (result?.ok === false) {
          throw new Error(result.error || t("创建远程目录失败", "Unable to create remote folder"));
        }
      }
      if (operationToken !== state.operationToken ||
          generation !== state.generation ||
          machineId !== state.machineId) return null;
      const queue = queueForMachine(machineId);
      if (!queue) return null;
      const items = plannedFiles.map((file) => createTransferItem(queue, {
        direction: "upload",
        name: baseNameRemotePath(file.remotePath),
        folderName: rootName,
        localPath: file.filePath,
        remotePath: file.remotePath,
        size: file.size,
        transferredBytes: 0
      }, { notify: false }));
      emitTransferCenterChange();
      kickTransferQueue();
      state.busy = "";
      state.busyLabel = "";
      render();
      notify(
        t(
          `已将目录 ${rootName} 的 ${items.length} 个文件加入传输队列${skipped ? `（跳过 ${skipped} 个符号链接或特殊文件）` : ""}`,
          `Queued ${items.length} file(s) from folder ${rootName}${skipped ? ` (${skipped} symlink/special item(s) skipped)` : ""}`
        ),
        "info"
      );
      return {
        queued: items.length,
        uploaded: 0,
        failed: 0,
        skipped,
        transferItems: items.map((item) => item.id)
      };
    } catch (error) {
      if (operationToken === state.operationToken &&
          generation === state.generation &&
          machineId === state.machineId) {
        notify(error?.message || t("目录上传失败", "Folder upload failed"), "error");
      }
      return null;
    } finally {
      if (operationToken === state.operationToken &&
          generation === state.generation &&
          machineId === state.machineId) {
        state.busy = "";
        state.busyLabel = "";
        if (state.root) render();
      }
    }
  }

  function presentNextOverwriteRequest() {
    if (state.dialog || !overwriteWaiters.length) return;
    const next = overwriteWaiters.shift();
    if (!state.machineId || next.machineId !== state.machineId) {
      next.resolve("cancel");
      presentNextOverwriteRequest();
      return;
    }
    openDialog({
      type: "overwrite",
      name: next.item.name,
      remotePath: next.item.remotePath,
      localPath: next.item.localPath,
      machineId: next.machineId,
      resolve(decision) {
        next.resolve(decision);
        presentNextOverwriteRequest();
      }
    });
  }

  function askOverwrite(item) {
    return new Promise((resolve) => {
      overwriteWaiters.push({
        item: {
          name: item.name,
          remotePath: item.remotePath,
          localPath: item.localPath
        },
        machineId: item.machineId || state.machineId,
        resolve
      });
      presentNextOverwriteRequest();
    });
  }

  function cancelOverwriteRequests() {
    const waiters = overwriteWaiters.splice(0);
    for (const waiter of waiters) {
      waiter.resolve("cancel");
    }
    if (state.dialog?.type === "overwrite") {
      const current = state.dialog;
      state.dialog = null;
      state.dialogError = "";
      state.dialogLoading = false;
      if (typeof current.resolve === "function") {
        current.resolve("cancel");
      }
    }
  }

  function settleOverwrite(decision) {
    if (state.dialog?.type !== "overwrite") return;
    const resolve = state.dialog.resolve;
    state.dialog = null;
    state.dialogError = "";
    state.dialogLoading = false;
    render();
    if (typeof resolve === "function") resolve(decision);
    presentNextOverwriteRequest();
  }

  function kickTreeLoads(paths) {
    for (const path of paths) {
      if (state.cache.has(path) || state.treeLoading.has(path)) continue;
      loadTreeDirectory(path);
    }
  }

  async function loadTreeDirectory(path, options = {}) {
    const target = normalizeRemotePath(path);
    if (!state.machine || state.treeLoading.has(target)) return null;
    const generation = state.generation;
    const machineId = state.machineId;
    if (state.cache.has(target) && !options.force) {
      state.expanded.add(target);
      render();
      return state.cache.get(target);
    }
    state.expanded.add(target);
    state.treeLoading.add(target);
    state.treeErrors.delete(target);
    render();
    try {
      const result = await fetchDirectory(target);
      if (!result || generation !== state.generation || machineId !== state.machineId) {
        return null;
      }
      return result.entries;
    } catch (error) {
      if (generation !== state.generation || machineId !== state.machineId) {
        return null;
      }
      state.treeErrors.set(target, error?.message || String(error) || t("目录读取失败", "Unable to load folder"));
      return null;
    } finally {
      if (generation === state.generation && machineId === state.machineId) {
        state.treeLoading.delete(target);
        if (state.root) render();
      }
    }
  }

  function expandAncestors(path) {
    const ancestors = ancestorsFor(path);
    const toLoad = [];
    for (const ancestor of ancestors.slice(0, -1)) {
      state.expanded.add(ancestor);
      if (!state.cache.has(ancestor)) toLoad.push(ancestor);
    }
    if (state.cache.has("/")) state.expanded.add("/");
    kickTreeLoads(toLoad);
  }

  async function listRemote(inputPath, options = {}) {
    const target = normalizeRemotePath(inputPath || state.currentPath || "/");
    if (!state.machine || !api()?.multiPost) return false;
    const generation = state.generation;
    const machineId = state.machineId;
    const requestId = ++state.listRequest;
    state.searchRequest += 1;
    state.searchLoading = false;
    state.searchResults = [];
    state.searchError = "";
    state.searchWarning = "";
    state.searchCancelled = false;
    state.searchLimited = false;
    state.searchQuery = "";
    state.currentPath = target;
    state.entries = [];
    state.selectedPath = "";
    state.selectedPaths = new Set();
    state.filter = options.keepFilter ? state.filter : "";
    state.listError = "";
    state.loadingPath = target;
    releasePdfPreview();
    state.preview = null;
    state.previewRequest += 1;
    state.archivePreviewRequest += 1;
    state.archiveEntryRequest += 1;
    render();
    try {
      const result = await fetchDirectory(target);
      if (!result ||
          generation !== state.generation ||
          machineId !== state.machineId ||
          requestId !== state.listRequest) {
        return false;
      }
      state.currentPath = result.path;
      state.entries = result.entries;
      state.loadingPath = "";
      expandAncestors(result.path);
      recordRecentPath(result.path);
      render();
      if (state.searchRecursive && String(state.filter || "").trim()) {
        void searchRecursive();
      }
      return true;
    } catch (error) {
      if (generation !== state.generation ||
          machineId !== state.machineId ||
          requestId !== state.listRequest) {
        return false;
      }
      if (options.fallbackRoot === true && target !== "/") {
        return listRemote("/", { keepFilter: options.keepFilter });
      }
      state.loadingPath = "";
      state.listError = error?.message || String(error) || t("目录读取失败", "Unable to load folder");
      render();
      return false;
    }
  }

  function invalidatePrefix(prefix) {
    const normalized = normalizeRemotePath(prefix);
    for (const key of [...state.cache.keys()]) {
      if (key === normalized || key.startsWith(`${normalized.replace(/\/$/, "")}/`)) {
        state.cache.delete(key);
        state.treeErrors.delete(key);
      }
    }
    for (const key of [...state.expanded]) {
      if (key === normalized || key.startsWith(`${normalized.replace(/\/$/, "")}/`)) {
        state.expanded.delete(key);
      }
    }
  }

  async function refreshAfterMutation(previousPath = "") {
    if (previousPath) invalidatePrefix(previousPath);
    state.cache.delete(normalizeRemotePath(state.currentPath));
    await listRemote(state.currentPath, { keepFilter: true });
  }

  function setSelected(path) {
    if (state.selectedPath === path) return;
    state.selectedPath = path;
    if (!state.root) return;
    for (const row of state.root.querySelectorAll("[data-tf-row]")) {
      row.classList.toggle("is-selected", row.getAttribute("data-tf-row") === path);
    }
  }

  function resetExternalDialog() {
    state.externalDialog = null;
    state.externalDialogError = "";
    state.externalDialogLoading = false;
  }

  function externalApiCall(method, ...args) {
    const bridge = api();
    if (!bridge || typeof bridge[method] !== "function") {
      return Promise.resolve({
        ok: false,
        code: "UNSUPPORTED",
        error: t("当前桌面桥接不支持外部编辑", "External editing is unavailable in this build")
      });
    }
    return Promise.resolve().then(() => bridge[method](...args));
  }

  function handleExternalQueueChange(event = {}) {
    const machineId = String(event?.session?.machineId || event?.machineId || "");
    if (machineId && state.machineId && machineId !== state.machineId) return;
    if (event?.type === "changed" && event?.freshChange && machineId === state.machineId) {
      notify(
        t(`检测到 ${event.session.name} 的本机修改，可回写远程。`, `Local changes detected in ${event.session.name}; ready to write back.`),
        "success"
      );
    }
    if (event?.silent) {
      if (event.type === "changed" && !event.freshChange) return;
      if (["checking", "checked", "check-error"].includes(event.type)) return;
    }
    if (state.root && (!machineId || machineId === state.machineId)) render();
  }

  function ensureExternalQueue() {
    if (externalQueueController) return externalQueueController;
    const factory = window.OrbitExternalEditQueue?.createExternalEditQueue;
    if (typeof factory !== "function") return null;
    const bridge = api();
    const queueApi = {
      prepareExternalCache: (payload) => externalApiCall("prepareExternalCache", payload),
      discardExternalCache: (payload) => externalApiCall("discardExternalCache", payload),
      inspectExternalCache: (payload) => externalApiCall("inspectExternalCache", payload),
      openExternalFile: (payload) => externalApiCall("openExternalFile", payload),
      readExternalFileForUpload: (payload) => externalApiCall("readExternalFileForUpload", payload),
      commitExternalFile: (payload) => externalApiCall("commitExternalFile", payload),
      multiPost: (route, payload) => {
        if (typeof bridge?.multiPost !== "function") {
          return Promise.reject(new Error(t("本地服务不可用", "Local service unavailable")));
        }
        return bridge.multiPost(route, payload);
      }
    };
    if (typeof bridge?.beginExternalUpload === "function" &&
        typeof bridge?.appendExternalUploadChunk === "function" &&
        typeof bridge?.finishExternalUpload === "function") {
      queueApi.beginExternalUpload = (payload) => externalApiCall("beginExternalUpload", payload);
      queueApi.appendExternalUploadChunk = (payload) => externalApiCall("appendExternalUploadChunk", payload);
      queueApi.inspectExternalUpload = (payload) => externalApiCall("inspectExternalUpload", payload);
      queueApi.finishExternalUpload = (payload) => externalApiCall("finishExternalUpload", payload);
      queueApi.cancelExternalUpload = (payload) => externalApiCall("cancelExternalUpload", payload);
    }
    externalQueueController = factory({
      api: queueApi,
      translate: (zh, en) => t(zh, en),
      onChange: handleExternalQueueChange
    });
    return externalQueueController;
  }

  async function loadExternalApps(force = false) {
    if (state.externalAppsLoaded && !force) return state.externalApps;
    if (typeof api()?.listExternalApps !== "function") {
      state.externalApps = [];
      state.externalAppsLoaded = true;
      return state.externalApps;
    }
    try {
      const result = await api().listExternalApps();
      state.externalApps = Array.isArray(result?.apps)
        ? result.apps.filter((app) => app && app.name && app.executable)
        : [];
    } catch {
      state.externalApps = [];
    }
    state.externalAppsLoaded = true;
    return state.externalApps;
  }

  function renderExternalQueue() {
    const controller = ensureExternalQueue();
    const view = window.OrbitExternalQueueView;
    if (!controller || !view?.renderQueuePanel) return "";
    const sessions = controller.sessions(state.machineId);
    if (!sessions.length) return "";
    return view.renderQueuePanel({
      sessions,
      collapsed: state.externalQueueCollapsed,
      t,
      icon
    });
  }

  function renderExternalDialog() {
    const dialog = state.externalDialog;
    const view = window.OrbitExternalQueueView;
    if (!dialog || !view) return "";
    if (dialog.confirm) {
      return view.renderWriteBackConfirm({
        sessions: dialog.sessions || [],
        loading: state.externalDialogLoading,
        error: state.externalDialogError,
        t,
        icon
      });
    }
    return view.renderAppDialog({
      entries: dialog.entries || [],
      apps: state.externalApps,
      selected: dialog.selected || "default",
      selectedIndex: dialog.selectedIndex,
      loading: state.externalDialogLoading,
      error: state.externalDialogError,
      t,
      icon
    });
  }

  async function checkExternalChanges(sessionId, options = {}) {
    const controller = ensureExternalQueue();
    if (!controller) return null;
    const result = await controller.check(sessionId, options);
    if (!options.silent) {
      if (!result.ok) {
        notify(result.error || t("无法检查本机修改", "Unable to check local changes"), "error");
      } else {
        notify(
          result.changed
            ? t("检测到本机修改，可以回写远程。", "Local changes detected; ready to write back.")
            : t("本机文件尚未修改。", "The local file has not changed."),
          result.changed ? "success" : "info"
        );
      }
    }
    return result;
  }

  async function checkAllExternalChanges() {
    const controller = ensureExternalQueue();
    if (!controller) return null;
    const result = await controller.checkAll(state.machineId);
    if (!result.checked) {
      notify(t("队列中没有可检查的文件。", "There are no checked files in the queue."), "info");
      return result;
    }
    notify(
      t(
        `已检查 ${result.checked} 项：${result.changed} 项有修改${result.failed ? `，${result.failed} 项检查失败` : ""}`,
        `Checked ${result.checked}: ${result.changed} modified${result.failed ? `, ${result.failed} failed` : ""}`
      ),
      result.failed ? "warning" : result.changed ? "success" : "info"
    );
    return result;
  }

  function externalSessionById(sessionId) {
    const controller = ensureExternalQueue();
    return controller?.getSession(sessionId) || null;
  }

  function notifyExternalWriteResult(result, targetSessions) {
    const sessions = Array.isArray(targetSessions) ? targetSessions : [];
    if (result.total <= 1) {
      const row = result.results[0] || {};
      if (row.ok) {
        const session = sessions[0];
        notify(
          t(`已回写 ${session?.name || "文件"} 到远程。`, `Wrote ${session?.name || "the file"} back to the remote host.`),
          "success"
        );
      } else if (row.unchanged) {
        notify(row.error || t("本地文件尚未修改，无需回写。", "The local file is unchanged."), "info");
      } else {
        notify(row.error || t("回写远程文件失败。", "Remote write-back failed."), "error");
      }
      return;
    }
    notify(
      t(
        `批量回写完成：成功 ${result.completed} 项，失败 ${result.failed} 项${result.unchanged ? `，未修改 ${result.unchanged} 项` : ""}`,
        `Batch write-back finished: ${result.completed} succeeded, ${result.failed} failed${result.unchanged ? `, ${result.unchanged} unchanged` : ""}`
      ),
      result.failed ? "warning" : "success"
    );
  }

  async function refreshExternalSavedPaths(paths, generation, machineId) {
    if (!paths.size ||
        generation !== state.generation ||
        machineId !== state.machineId) return;
    const currentDirectory = normalizeRemotePath(state.currentPath);
    const needsDirectoryRefresh = [...paths].some((remotePath) =>
      parentRemotePath(remotePath) === currentDirectory
    );
    const previewSnapshot = state.preview
      ? {
          path: state.preview.path,
          name: state.preview.name,
          type: state.preview.type || "file",
          size: Number(state.preview.size) || 0
        }
      : null;
    if (needsDirectoryRefresh) {
      if (previewSnapshot) {
        try {
          const directory = await fetchDirectory(currentDirectory);
          if (directory &&
              generation === state.generation &&
              machineId === state.machineId &&
              normalizeRemotePath(state.currentPath) === currentDirectory) {
            state.entries = directory.entries;
          }
        } catch {}
      } else {
        await listRemote(currentDirectory, { keepFilter: true });
      }
    }
    if (generation !== state.generation || machineId !== state.machineId) return;
    if (previewSnapshot && paths.has(normalizeRemotePath(previewSnapshot.path))) {
      await openPreview(previewSnapshot);
    } else if (needsDirectoryRefresh) {
      render();
    }
  }

  async function writeBackExternalEntry(inputIds, execute = false) {
    const controller = ensureExternalQueue();
    if (!controller) return false;
    const ids = (Array.isArray(inputIds) ? inputIds : [inputIds])
      .map(String)
      .filter((id, index, list) => id && list.indexOf(id) === index);
    const targetSessions = ids
      .map((id) => controller.getSession(id))
      .filter((session) =>
        session &&
        session.machineId === state.machineId &&
        Boolean(session.sessionId)
      );
    if (!targetSessions.length) {
      notify(t("请选择已经打开且可回写的文件。", "Select an opened file that can be written back."), "warning");
      return false;
    }
    if (!execute) {
      state.externalDialog = {
        confirm: true,
        sessions: targetSessions
      };
      state.externalDialogError = "";
      state.externalDialogLoading = false;
      render();
      focusExternalDialog();
      return true;
    }
    const machineId = state.machineId;
    const generation = state.generation;
    state.externalDialog = null;
    state.externalDialogError = "";
    state.externalDialogLoading = false;
    render();
    const result = await controller.writeBackMany(targetSessions.map((session) => session.id));
    if (machineId === state.machineId && generation === state.generation) {
      const savedPaths = new Set(
        result.results
          .filter((item) => item.ok && item.session?.remotePath)
          .map((item) => normalizeRemotePath(item.session.remotePath))
      );
      await refreshExternalSavedPaths(savedPaths, generation, machineId);
    }
    notifyExternalWriteResult(result, targetSessions);
    return result;
  }

  async function writeBackChangedExternal() {
    const controller = ensureExternalQueue();
    if (!controller) return false;
    const busyStatuses = new Set([
      "queued",
      "preparing",
      "downloading",
      "opening",
      "checking",
      "saving",
      "uploading",
      "committing"
    ]);
    const ids = controller.sessions(state.machineId)
      .filter((session) =>
        session.sessionId &&
        Boolean(session.changed || session.status === "changed") &&
        !busyStatuses.has(session.status)
      )
      .map((session) => session.id);
    if (!ids.length) {
      notify(t("没有检测到需要回写的本机修改。", "No local changes need to be written back."), "info");
      return false;
    }
    return writeBackExternalEntry(ids, false);
  }

  async function revealExternalSession(sessionId) {
    const session = externalSessionById(sessionId);
    const localPath = session?.localPath;
    if (!localPath || typeof api().showItemInFolder !== "function") return false;
    try {
      const result = await api().showItemInFolder(localPath);
      if (result?.ok === false) {
        notify(result.error || t("无法定位缓存文件", "Unable to reveal cache file"), "error");
      }
      return result?.ok !== false;
    } catch (error) {
      notify(error?.message || t("无法定位缓存文件", "Unable to reveal cache file"), "error");
      return false;
    }
  }

  async function retryExternalOpen(sessionId) {
    const controller = ensureExternalQueue();
    if (!controller) return false;
    const result = await controller.retryOpen(sessionId);
    if (!result.ok) {
      notify(result.error || t("重新打开本机文件失败。", "Unable to reopen the local file."), "error");
      return false;
    }
    return true;
  }

  async function dismissExternalSession(sessionId) {
    const controller = ensureExternalQueue();
    if (!controller) return false;
    const result = await controller.dismiss(sessionId);
    if (!result.ok) {
      notify(result.error || t("无法从队列移除文件。", "Unable to remove the file from the queue."), "error");
      return false;
    }
    return true;
  }

  async function openExternalDialog(input, preferredApp = "") {
    if (!state.machine || state.externalDialog || state.externalDialogLoading) return null;
    const rawEntries = Array.isArray(input) ? input : [input];
    const seen = new Set();
    const entries = [];
    for (const entry of rawEntries) {
      if (!canOpenExternal(entry)) continue;
      const normalizedPath = normalizeRemotePath(entry.path);
      if (seen.has(normalizedPath)) continue;
      seen.add(normalizedPath);
      entries.push({
        ...entry,
        path: normalizedPath,
        name: entry.name || baseNameRemotePath(normalizedPath),
        type: entry.type || "file"
      });
    }
    if (!entries.length) {
      notify(t("请选择 64 MB 以内、可编辑的普通文件。", "Select editable regular files under 64 MB."), "warning");
      return null;
    }
    if (entries.length < rawEntries.length) {
      notify(
        t(`已跳过 ${rawEntries.length - entries.length} 个不支持本机编辑或重复的文件。`, `Skipped ${rawEntries.length - entries.length} unsupported or duplicate file(s).`),
        "info"
      );
    }
    if (!ensureExternalQueue()) {
      notify(t("当前环境不支持多文件本机编辑队列。", "The local multi-file edit queue is unavailable."), "warning");
      return null;
    }
    const generation = state.generation;
    const machineId = state.machineId;
    state.externalDialogLoading = true;
    render();
    await loadExternalApps();
    if (generation !== state.generation || machineId !== state.machineId) return null;
    const choices = externalAppChoiceList();
    const requested = String(preferredApp || "default");
    const selected = choices.some((app) =>
      app.id === requested || app.executable === requested
    ) ? requested : "default";
    const selectedIndex = Math.max(
      0,
      choices.findIndex((app) =>
        app.id === selected || app.executable === selected
      )
    );
    state.externalDialogLoading = false;
    state.externalDialog = {
      entries,
      selected,
      selectedIndex
    };
    state.externalDialogError = "";
    render();
    focusExternalDialog();
    return state.externalDialog;
  }

  function focusExternalDialog() {
    focusAfterFrame(() => {
      const dialog = state.root?.querySelector?.(".tfiles-external-dialog, .tfiles-external-confirm");
      const preferred = dialog?.querySelector?.('[data-tf-external-app].is-selected') ||
        dialog?.querySelector?.("[data-tf-external-app]") ||
        dialog?.querySelector?.("button");
      preferred?.focus?.();
    });
  }

  function externalAppChoiceList() {
    const apps = state.externalApps.map((app) => ({
      id: app.id || app.executable,
      name: app.name || localPathLeaf(app.executable),
      executable: app.executable,
      default: false
    }));
    return [
      {
        id: "default",
        name: t("系统默认应用", "System default app"),
        executable: "",
        default: true
      },
      ...apps
    ];
  }

  function externalSkipLabel(reason) {
    if (reason === "too-large") return t("超过 64 MB", "over 64 MB");
    if (reason === "already-open") return t("已在队列", "already open");
    if (reason === "duplicate") return t("重复项", "duplicate");
    if (reason === "limit") return t("队列已满", "queue full");
    return t("文件无效", "invalid");
  }

  async function confirmExternalDialog() {
    const dialog = state.externalDialog;
    if (!dialog || dialog.confirm || state.externalDialogLoading) return;
    const controller = ensureExternalQueue();
    if (!controller) return;
    const choice = externalAppChoiceList().find((app) =>
      app.id === dialog.selected || app.executable === dialog.selected
    ) || externalAppChoiceList()[0];
    const machineId = state.machineId;
    state.externalDialog = null;
    state.externalDialogLoading = false;
    state.externalDialogError = "";
    const job = controller.openFiles(
      machineId,
      dialog.entries,
      {
        executable: choice?.executable || "",
        name: choice?.name || t("系统默认应用", "System default app")
      }
    );
    render();
    let result;
    try {
      result = await job;
    } catch (error) {
      notify(error?.message || t("无法启动本机应用打开队列", "Unable to start the local app queue"), "error");
      return;
    }
    const opened = result?.opened?.length || 0;
    const skipped = result?.skipped?.length || 0;
    const currentSessions = controller.sessions(machineId);
    const failed = currentSessions.filter((session) => session.status === "error").length;
    if (!opened && !failed && !skipped) return;
    const parts = [];
    if (opened) parts.push(t(`已在本机打开 ${opened} 个文件`, `Opened ${opened} file(s) locally`));
    if (failed) parts.push(t(`失败 ${failed} 个`, `${failed} failed`));
    if (skipped) {
      const counts = new Map();
      for (const item of result.skipped) {
        counts.set(item.reason, (counts.get(item.reason) || 0) + 1);
      }
      const detail = [...counts.entries()]
        .map(([reason, count]) => `${externalSkipLabel(reason)} ${count}`)
        .join("、");
      parts.push(t(`跳过 ${skipped} 个（${detail}）`, `Skipped ${skipped} (${detail})`));
    }
    notify(
      parts.join("；"),
      failed ? "warning" : opened ? "success" : "info"
    );
  }

  async function openPreview(entry) {
    if (!entry?.path || entryIsDirectory(entry)) return;
    const normalized = normalizeRemotePath(entry.path);
    const generation = state.generation;
    const machineId = state.machineId;
    const pdf = isPdfFile(entry);
    releasePdfPreview();
    const requestId = ++state.previewRequest;
    state.archivePreviewRequest += 1;
    state.archiveEntryRequest += 1;
    state.selectedPath = normalized;
    const declaredSize = Number(entry.size);
    if (Number.isFinite(declaredSize) && declaredSize > MAX_PREVIEW_BYTES) {
      state.preview = {
        path: normalized,
        name: entry.name || baseNameRemotePath(normalized),
        type: entry.type || "file",
        size: declaredSize,
        bytes: declaredSize,
        loading: false,
        error: "",
        tooLarge: true
      };
      render();
      return;
    }
    const basePreview = {
      path: normalized,
      name: entry.name || baseNameRemotePath(normalized),
      type: entry.type || "file",
      size: Number.isFinite(declaredSize) ? declaredSize : 0,
      bytes: Number.isFinite(declaredSize) ? declaredSize : 0,
      loading: true,
      error: ""
    };
    state.preview = pdf
      ? {
          ...basePreview,
          kind: "pdf",
          loading: false,
          error: "",
          tooLarge: false,
          text: "",
          pageCount: 0,
          textLoading: true,
          textError: ""
        }
      : basePreview;
    let pdfSession = null;
    let pdfReadPromise = null;
    if (pdf) {
      pdfSession = state.pdfPreview;
      Object.assign(pdfSession, {
        active: true,
        path: normalized,
        requestId,
        generation,
        machineId,
        view: "pages",
        phase: "loading",
        annotations: [],
        bookmarks: [],
        activeAnnotationId: "",
        selectionPreview: null,
        noteDraft: "",
        noteStatus: "",
        searchQuery: "",
        searchLoading: false,
        searchScanned: false,
        searchError: "",
        searchMatches: [],
        searchIndex: -1,
        searchTimer: null,
        searchSequence: 0,
        textZone: null,
        pagePlan: null
      });
    }
    render();
    if (pdf) {
      pdfReadPromise = requestPdfBytes(machineId, normalized);
      pdfReadPromise.catch(() => {});
      void loadPdfDocument(pdfSession, pdfReadPromise);
      let metadataError = "";
      let metadataResult = null;
      try {
        const readResult = await pdfReadPromise;
        if (requestId !== state.previewRequest ||
            generation !== state.generation ||
            machineId !== state.machineId ||
            state.pdfPreview !== pdfSession) {
          return;
        }
        const rawReadable = readResult &&
          readResult.ok !== false &&
          String(readResult.encoding || "").toLowerCase() === "base64" &&
          typeof readResult.content === "string" &&
          Boolean(readResult.content);
        if (rawReadable) {
          metadataResult = await api().multiPost("/node/files/pdfText", {
            id: machineId,
            path: normalized,
            contentBase64: readResult.content
          });
        } else {
          metadataResult = await api().multiPost("/node/files/preview", {
            id: machineId,
            path: normalized
          });
          if (!metadataResult ||
              (metadataResult.ok === false && !metadataResult.error)) {
            metadataResult = {
              ...(metadataResult && typeof metadataResult === "object"
                ? metadataResult
                : {}),
              ok: false,
              error: readResult?.error ||
                t("无法读取 PDF 原始数据", "Unable to read raw PDF bytes")
            };
          }
        }
        if (requestId !== state.previewRequest ||
            generation !== state.generation ||
            machineId !== state.machineId ||
            state.pdfPreview !== pdfSession) {
          return;
        }
        if (metadataResult?.ok === false) {
          metadataError = metadataResult.error ||
            t("无法提取 PDF 文本", "Unable to extract PDF text");
        }
      } catch (error) {
        if (requestId !== state.previewRequest ||
            generation !== state.generation ||
            machineId !== state.machineId ||
            state.pdfPreview !== pdfSession) {
          return;
        }
        metadataError = error?.message || String(error) ||
          t("无法提取 PDF 文本", "Unable to extract PDF text");
      }
      pdfSession.textError = metadataError;
      const safeMetadata = metadataResult && typeof metadataResult === "object"
        ? metadataResult
        : {};
      state.preview = {
        ...state.preview,
        ...safeMetadata,
        path: normalized,
        name: entry.name || baseNameRemotePath(normalized),
        type: entry.type || "file",
        loading: false,
        error: "",
        tooLarge: false,
        kind: "pdf",
        text: metadataError ? "" : String(safeMetadata.text || ""),
        textError: metadataError,
        textLoading: false,
        pageCount: Math.max(
          Number(safeMetadata.pageCount) || 0,
          Number(pdfSession.pageCount) || 0
        ),
        bytes: Number(safeMetadata.bytes) ||
          Number(state.preview.bytes) ||
          Number(basePreview.bytes) ||
          0
      };
      setPdfCurrentPage(state.preview);
      render();
      return;
    }
    try {
      const docx = isDocxFile(entry);
      const spreadsheet = isSpreadsheetFile(entry);
      const presentation = isPresentationFile(entry);
      const office = spreadsheet || presentation;
      const structured = docx || office;
      const result = await api().multiPost(
        structured ? "/node/files/preview" : "/node/files/read",
        {
          id: machineId,
          path: normalized
        }
      );
      if (requestId !== state.previewRequest ||
          generation !== state.generation ||
          machineId !== state.machineId) {
        return;
      }
      if (result?.ok === false) {
        throw new Error(
          result.error ||
          (docx
            ? t("无法提取 DOCX 文本", "Unable to extract DOCX text")
            : office
              ? t("无法提取 Office 文本", "Unable to extract Office text")
            : t("无法读取文件", "Unable to read file"))
        );
      }
      const officeLayout = structured && result?.layout &&
        typeof result.layout === "object"
        ? result.layout
        : null;
      const officeLayoutReady = Boolean(
        officeLayout &&
        officeLayout.ok !== false &&
        Array.isArray(officeLayout.sections) &&
        officeLayout.sections.length > 0
      );
      state.preview = {
        path: normalized,
        name: entry.name || baseNameRemotePath(normalized),
        type: entry.type || "file",
        loading: false,
        error: "",
        tooLarge: false,
        ...(docx
          ? { kind: "docx" }
          : spreadsheet
            ? { kind: "xlsx" }
            : presentation
              ? { kind: "pptx" }
              : {}),
        ...result,
        ...(structured
          ? {
              officeLayout,
              officeView: officeLayoutReady ? "layout" : "text",
              officeSection: 0,
              officePage: 0,
              officeContinuous: false
            }
          : {})
      };
    } catch (error) {
      if (requestId !== state.previewRequest ||
          generation !== state.generation ||
          machineId !== state.machineId) {
        return;
      }
      state.preview = {
        path: normalized,
        name: entry.name || baseNameRemotePath(normalized),
        type: entry.type || "file",
        size: Number.isFinite(declaredSize) ? declaredSize : 0,
        bytes: Number.isFinite(declaredSize) ? declaredSize : 0,
        loading: false,
        error: error?.message || String(error) || t("无法读取文件", "Unable to read file")
      };
    }
    if (generation !== state.generation || machineId !== state.machineId) return;
    render();
  }

  function closePreview() {
    state.previewRequest += 1;
    state.archivePreviewRequest += 1;
    state.archiveEntryRequest += 1;
    releasePdfPreview();
    state.preview = null;
    render();
  }

  function closeExternalDialog() {
    if (state.externalDialogLoading) return false;
    resetExternalDialog();
    render();
    return true;
  }

  async function loadArchivePreview() {
    const current = state.preview;
    if (!current || current.loading || current.error || current.tooLarge) return;
    if (!isArchiveName(current.name || current.path)) return;
    const generation = state.generation;
    const machineId = state.machineId;
    const requestId = ++state.archivePreviewRequest;
    state.archiveEntryRequest += 1;
    current.archive = {
      loading: true,
      error: "",
      entries: [],
      count: 0,
      truncated: false,
      format: "",
      member: null
    };
    render();
    try {
      const result = await api().multiPost("/node/files/archiveList", {
        id: machineId,
        path: current.path
      });
      if (requestId !== state.archivePreviewRequest ||
          generation !== state.generation ||
          machineId !== state.machineId ||
          state.preview !== current) {
        return;
      }
      if (result?.ok === false) {
        throw new Error(result.error || t("无法读取压缩包目录", "Unable to read archive contents"));
      }
      const entries = Array.isArray(result?.entries) ? result.entries.map(String) : [];
      current.archive = {
        loading: false,
        error: "",
        entries,
        count: Number.isFinite(Number(result?.count)) ? Number(result.count) : entries.length,
        truncated: Boolean(result?.truncated),
        format: String(result?.format || ""),
        member: null
      };
    } catch (error) {
      if (requestId !== state.archivePreviewRequest ||
          generation !== state.generation ||
          machineId !== state.machineId ||
          state.preview !== current) {
        return;
      }
      current.archive = {
        loading: false,
        error: error?.message || String(error) || t("无法读取压缩包目录", "Unable to read archive contents"),
        entries: [],
        count: 0,
        truncated: false,
        format: "",
        member: null
      };
    }
    if (generation !== state.generation || machineId !== state.machineId) return;
    render();
  }

  async function loadArchiveEntry(entryInput) {
    const current = state.preview;
    const archive = current?.archive;
    if (!current || !archive || archive.loading || archive.error) return false;
    const entry = String(entryInput || "");
    if (!archiveEntryPreviewable(entry)) {
      notify(t("该压缩包条目名称不支持在线预览。", "This archive entry name cannot be previewed."), "warning");
      return false;
    }
    const generation = state.generation;
    const machineId = state.machineId;
    const requestId = ++state.archiveEntryRequest;
    archive.member = {
      entry,
      name: entry.split("/").pop() || entry,
      loading: true,
      error: ""
    };
    render();
    focusAfterFrame(() => {
      if (state.preview?.archive?.member?.entry !== entry) return;
      state.root?.querySelector?.('[data-tf-action="preview-archive-back"]')?.focus?.();
    });
    try {
      const result = await api().multiPost("/node/files/archiveEntry", {
        id: machineId,
        path: current.path,
        entry
      });
      if (requestId !== state.archiveEntryRequest ||
          generation !== state.generation ||
          machineId !== state.machineId ||
          state.preview !== current ||
          state.preview.archive !== archive) {
        return false;
      }
      if (result?.ok === false) {
        throw new Error(result.error || t("无法预览压缩包内文件", "Unable to preview archive entry"));
      }
      archive.member = {
        ...result,
        entry,
        name: result?.name || entry.split("/").pop() || entry,
        loading: false,
        error: ""
      };
    } catch (error) {
      if (requestId !== state.archiveEntryRequest ||
          generation !== state.generation ||
          machineId !== state.machineId ||
          state.preview !== current ||
          state.preview.archive !== archive) {
        return false;
      }
      archive.member = {
        entry,
        name: entry.split("/").pop() || entry,
        loading: false,
        error: error?.message || String(error) || t("无法预览压缩包内文件", "Unable to preview archive entry")
      };
    }
    if (generation !== state.generation || machineId !== state.machineId) return false;
    render();
    return !archive.member?.error;
  }

  function closeArchiveEntry() {
    const archive = state.preview?.archive;
    if (!archive?.member) return false;
    const entry = archive.member.entry;
    state.archiveEntryRequest += 1;
    archive.member = null;
    render();
    focusAfterFrame(() => {
      if (!entry || state.preview?.archive?.member) return;
      const entries = state.root?.querySelectorAll?.(
        '[data-tf-action="preview-archive-entry"]'
      ) || [];
      const target = Array.from(entries).find((button) =>
        button?.dataset?.tfEntry === entry
      );
      target?.focus?.();
    });
    return true;
  }

  async function copyPreviewText() {
    const current = state.preview;
    if (!current || current.loading || current.error) return;
    const hexDump = previewHexDump(current);
    const officeText = ["pdf", "docx", "xlsx", "pptx"].includes(current.kind);
    if (current.binary && !hexDump && !officeText) return;
    const text = officeText
      ? String(current.text || current.content || "")
      : hexDump || String(current.content || "");
    try {
      await navigator.clipboard.writeText(text);
      notify(
        hexDump
          ? t("十六进制预览已复制", "Hex preview copied")
          : t("文件文本已复制", "File text copied"),
        "success"
      );
    } catch {
      const area = document.createElement("textarea");
      area.value = text;
      area.style.position = "fixed";
      area.style.opacity = "0";
      document.body.appendChild(area);
      area.select();
      document.execCommand("copy");
      area.remove();
      notify(t("文件文本已复制", "File text copied"), "success");
    }
  }

  function findEntry(path) {
    const normalized = normalizeRemotePath(path);
    const entry = state.entries.find((item) => item.path === normalized);
    if (entry) return entry;
    if (state.preview?.path === normalized) {
      return {
        path: normalized,
        name: state.preview.name || baseNameRemotePath(normalized),
        type: state.preview.type || "file"
      };
    }
    return null;
  }

  async function downloadEntry(entry) {
    if (!state.machine || isBusyOperation()) return;
    const target = normalizeRemotePath(entry?.path || "");
    if (!target) return;
    const generation = state.generation;
    const machineId = state.machineId;
    const picked = await api().chooseSavePath({
      title: t("保存远程文件", "Save remote file"),
      defaultName: entry?.name || baseNameRemotePath(target)
    });
    if (!picked || picked.canceled || !picked.filePath) return;
    if (generation !== state.generation || machineId !== state.machineId) return;
    const queue = queueForMachine(machineId);
    if (!queue) return;
    createTransferItem(queue, {
      direction: "download",
      name: entry?.name || baseNameLocalPath(picked.filePath),
      remotePath: target,
      localPath: picked.filePath,
      size: entry?.size || 0
    });
    renderQueueUpdate(machineId);
    kickTransferQueue();
  }

  async function downloadSelected() {
    if (!state.machine || isBusyOperation()) return;
    const selected = selectedEntries();
    const entries = selectedFileEntries();
    if (!entries.length) {
      if (selected.length) {
        notify(t("目录不能直接下载，请选择文件。", "Folders cannot be downloaded directly; select files instead."), "warning");
      }
      return 0;
    }
    const generation = state.generation;
    const machineId = state.machineId;
    const policy = TRANSFER_POLICIES.includes(state.transferPolicy)
      ? state.transferPolicy
      : "ask";
    const queue = queueForMachine(machineId);
    if (!queue) return;
    const planned = [];
    const finishPlan = () => {
      if (generation !== state.generation || machineId !== state.machineId) return 0;
      if (!planned.length) return 0;
      for (const item of planned) createTransferItem(queue, item, { notify: false });
      emitTransferCenterChange();
      renderQueueUpdate(machineId);
      const queuedCount = planned.filter((item) => (item.status || "queued") === "queued").length;
      const skippedCount = planned.filter((item) => item.status === "skipped").length;
      if (queuedCount) kickTransferQueue();
      if (planned.length > 1) {
        notify(t(
          `已加入 ${queuedCount} 个下载任务${skippedCount ? `，跳过 ${skippedCount} 个` : ""}`,
          `Queued ${queuedCount} download(s)${skippedCount ? `, skipped ${skippedCount}` : ""}`
        ), "info");
      } else if (skippedCount) {
        notify(t("本地已存在同名文件，已跳过", "Skipped: same-name file exists locally"), "info");
      }
      return planned.length;
    };
    let directoryFallback = policy !== "ask" &&
      typeof api().chooseDirectory !== "function";
    if (policy !== "ask" && typeof api().chooseDirectory === "function") {
      let picked;
      try {
        picked = await api().chooseDirectory({
          title: t("选择下载保存目录", "Choose download folder")
        });
      } catch (error) {
        notify(error?.message || t("无法选择目录", "Unable to choose folder"), "error");
        return;
      }
      if (!picked || picked.canceled || !picked.filePath) return;
      if (generation !== state.generation || machineId !== state.machineId) return;
      let prepared = null;
      if (typeof api().prepareDownloadTargets === "function") {
        try {
          prepared = await api().prepareDownloadTargets({
            directory: picked.filePath,
            policy,
            files: entries.map((entry, index) => ({ index, name: entry.name }))
          });
        } catch (error) {
          notify(error?.message || t("无法检查本地同名文件", "Unable to inspect local file conflicts"), "error");
          return;
        }
        if (generation !== state.generation || machineId !== state.machineId) return;
      }
      if (prepared && prepared.ok === false) {
        notify(prepared.error || t("无法准备下载目录", "Unable to prepare download folder"), "error");
        return;
      }
      if (prepared && Array.isArray(prepared.targets)) {
        const byIndex = new Map(prepared.targets.map((target) => [Number(target.index), target]));
        for (let index = 0; index < entries.length; index += 1) {
          const entry = entries[index];
          const target = byIndex.get(index);
          if (!target) continue;
          planned.push({
            direction: "download",
            name: target.skip
              ? (entry.name || target.name)
              : (target.name || entry.name),
            remotePath: entry.path,
            localPath: target.localPath || joinLocalPath(picked.filePath, entry.name),
            size: entry.size || 0,
            status: target.skip ? "skipped" : "queued",
            error: target.skip
              ? (target.error || t("本地已存在同名文件，已跳过", "Skipped: same-name file exists locally"))
              : ""
          });
        }
        return finishPlan();
      }
      if (policy === "overwrite") {
        for (const entry of entries) {
          planned.push({
            direction: "download",
            name: entry.name,
            remotePath: entry.path,
            localPath: joinLocalPath(picked.filePath, entry.name),
            size: entry.size || 0
          });
        }
        return finishPlan();
      }
      directoryFallback = true;
    }
    if (directoryFallback) {
      notify(t(
        "当前环境无法检查本地同名文件，已改用逐文件另存确认。",
        "Local file existence cannot be checked here; using per-file save prompts instead."
      ), "info");
    }
    if (policy === "ask" || directoryFallback) {
      for (const entry of entries) {
        if (generation !== state.generation || machineId !== state.machineId) return;
        const picked = await api().chooseSavePath({
          title: t(`保存 ${entry.name}`, `Save ${entry.name}`),
          defaultName: entry.name
        }).catch(() => null);
        if (!picked || picked.canceled || !picked.filePath) continue;
        planned.push({
          direction: "download",
          name: entry.name,
          remotePath: entry.path,
          localPath: picked.filePath,
          size: entry.size || 0
        });
      }
    }
    return finishPlan();
  }

  async function performUpload(upload, fromDialog = false) {
    if (!upload?.localPath || !upload?.remotePath) return false;
    if (upload.generation !== state.generation ||
        upload.machineId !== state.machineId) {
      return false;
    }
    const operationToken = ++state.operationToken;
    if (fromDialog) {
      state.dialogLoading = true;
      state.dialogError = "";
    } else {
      state.busy = "upload";
      state.busyLabel = t(`正在上传 ${upload.name || ""}`, `Uploading ${upload.name || ""}`);
    }
    render();
    try {
      const result = await api().multiPost("/node/files/upload", {
        id: upload.machineId,
        localPath: upload.localPath,
        remotePath: upload.remotePath,
        resume: true,
        ...(normalizeTransferRateLimit(state.transferRateLimitKbps) > 0
          ? { rateLimitKbps: normalizeTransferRateLimit(state.transferRateLimitKbps) }
          : {})
      });
      if (operationToken !== state.operationToken ||
          upload.generation !== state.generation ||
          upload.machineId !== state.machineId) {
        return false;
      }
      if (result?.ok === false) throw new Error(result.error || t("上传失败", "Upload failed"));
      notify(
        t(`已上传 ${upload.name || baseNameRemotePath(upload.remotePath)}`, `Uploaded ${upload.name || baseNameRemotePath(upload.remotePath)}`),
        "success"
      );
      if (fromDialog) {
        state.dialog = null;
        state.dialogLoading = false;
        state.dialogError = "";
      }
      state.busy = "";
      state.busyLabel = "";
      await refreshAfterMutation();
      return true;
    } catch (error) {
      if (operationToken !== state.operationToken ||
          upload.generation !== state.generation ||
          upload.machineId !== state.machineId) {
        return false;
      }
      const message = error?.message || String(error) || t("上传失败", "Upload failed");
      if (fromDialog) {
        state.dialogLoading = false;
        state.dialogError = message;
      } else {
        state.busy = "";
        state.busyLabel = "";
        notify(message, "error");
      }
      render();
      if (fromDialog) focusAfterFrame(focusDialogInput);
      return false;
    }
  }

  function renderQueueUpdate(machineId) {
    if (state.machineId !== machineId || !state.root) return;
    const region = state.root.querySelector?.('[data-tf-region="transfers"]');
    if (region && "innerHTML" in region) {
      region.innerHTML = renderTransferPanel();
      return;
    }
    const table = state.root.querySelector?.(".tfiles-table-scroll");
    const scrollTop = table?.scrollTop || 0;
    const active = document.activeElement;
    const focusKey = active?.getAttribute?.("data-tf-input") || "";
    const selectionStart = Number.isInteger(active?.selectionStart)
      ? active.selectionStart
      : null;
    render();
    if (!state.root) return;
    const nextTable = state.root.querySelector?.(".tfiles-table-scroll");
    if (nextTable) nextTable.scrollTop = scrollTop;
    if (focusKey) {
      const target = state.root.querySelector?.(`[data-tf-input="${focusKey}"]`);
      if (target?.focus) {
        target.focus({ preventScroll: true });
        if (selectionStart !== null && typeof target.setSelectionRange === "function") {
          try {
            target.setSelectionRange(selectionStart, selectionStart);
          } catch {}
        }
      }
    }
  }

  function createTransferItem(queue, payload, options = {}) {
    const status = payload.status || "queued";
    const createdAt = Date.now();
    const terminal = terminalTransferStatus(status);
    const item = {
      id: `transfer_${queue.machineId}_${++queue.sequence}`,
      direction: payload.direction === "download" ? "download" : "upload",
      name: String(payload.name || baseNameRemotePath(payload.remotePath) || baseNameLocalPath(payload.localPath)),
      folderName: String(payload.folderName || ""),
      localPath: String(payload.localPath || ""),
      remotePath: String(payload.remotePath || ""),
      priority: normalizeTransferPriority(payload.priority),
      size: Number(payload.size || 0),
      bytes: Number.isFinite(Number(payload.bytes))
        ? Math.max(0, Number(payload.bytes))
        : Number(payload.size || 0),
      transferredBytes: Math.max(0, Number(payload.transferredBytes) || 0),
      resumable: payload.resumable === true,
      resumedFrom: Math.max(0, Number(payload.resumedFrom) || 0),
      status,
      error: String(payload.error || ""),
      createdAt,
      startedAt: null,
      completedAt: status === "completed" ? createdAt : null,
      finishedAt: terminal ? createdAt : null
    };
    queue.items.push(item);
    if (terminal) recordTransferEvent(queue, item);
    if (options.notify !== false) emitTransferCenterChange();
    return item;
  }

  function nextQueuedTransfer(excludedMachines = null) {
    for (const priority of TRANSFER_PRIORITIES) {
      for (const queue of transferQueues.values()) {
        if (excludedMachines?.has(queue.machineId)) continue;
        const item = queue.items.find((entry) =>
          entry.status === "queued" &&
          normalizeTransferPriority(entry.priority) === priority
        );
        if (item) return { queue, item };
      }
    }
    return null;
  }

  function kickTransferQueue() {
    if (processingTransfers) return;
    Promise.resolve().then(() => processTransferQueues());
  }

  function startDownloadProgressPolling(queue, item) {
    if (item.direction !== "download" || item.status !== "running") {
      return () => {};
    }
    const generation = state.generation;
    const machineId = queue.machineId;
    const itemId = item.id;
    const localPath = String(item.localPath || "");
    const partPath = String(item.partPath || "");
    const interval = downloadProgressPollInterval();
    let stopped = false;
    let timer = null;
    let pollCount = 0;
    const stillActive = () => !stopped &&
      generation === state.generation &&
      transferQueues.get(machineId) === queue &&
      item.id === itemId &&
      item.status === "running";
    const stop = () => {
      stopped = true;
      if (timer) {
        clearTimeout(timer);
        timer = null;
      }
    };
    const schedule = () => {
      if (!stillActive()) return;
      timer = setTimeout(() => {
        timer = null;
        void poll();
      }, interval);
    };
    const poll = async () => {
      if (!stillActive()) return;
      let result;
      try {
        result = await api().multiPost("/node/files/transferProgress", {
          id: machineId,
          localPath,
          ...(partPath ? { partPath } : {})
        });
      } catch {
        stop();
        return;
      }
      if (!stillActive()) return;
      if (result?.code === 404 ||
          result?.code === 501 ||
          result?.code === 409) {
        stop();
        return;
      }
      const payload = result?.data &&
        typeof result.data === "object" &&
        result.code !== undefined
        ? result.data
        : result;
      if (!payload ||
          payload.ok === false ||
          !Array.isArray(payload.active)) {
        stop();
        return;
      }
      pollCount += 1;
      const progress = payload.active.find((entry) =>
        entry &&
        ((partPath && entry.partPath === partPath) ||
          entry.localPath === localPath)
      );
      let changed = false;
      if (progress) {
        const bytes = Number(progress.bytes);
        const currentBytes = Math.max(0, Number(item.transferredBytes) || 0);
        if (Number.isFinite(bytes) && bytes > currentBytes) {
          item.transferredBytes = bytes;
          changed = true;
        }
        const totalBytes = Number(progress.totalBytes ?? progress.size);
        if (Number.isFinite(totalBytes) &&
            totalBytes > 0 &&
            totalBytes > Number(item.size || 0)) {
          item.size = totalBytes;
          item.bytes = totalBytes;
          changed = true;
        }
      }
      if (changed || pollCount % 2 === 0) {
        renderQueueUpdate(machineId);
        emitTransferCenterChange();
      }
      schedule();
    };
    schedule();
    return stop;
  }

  async function executeTransfer(queue, item) {
    if (!transferQueues.has(queue.machineId)) return;
    item.status = "running";
    item.error = "";
    item.startedAt = Date.now();
    item.completedAt = null;
    item.finishedAt = null;
    item.resumable = false;
    renderQueueUpdate(queue.machineId);
    emitTransferCenterChange();
    const stopProgressPolling = item.direction === "download"
      ? startDownloadProgressPolling(queue, item)
      : null;
    try {
      const rateLimitKbps = normalizeTransferRateLimit(state.transferRateLimitKbps);
      const transferOptions = {
        resume: true,
        ...(rateLimitKbps > 0 ? { rateLimitKbps } : {})
      };
      const route = item.direction === "download"
        ? "/node/files/download"
        : "/node/files/upload";
      const payload = item.direction === "download"
        ? {
            id: queue.machineId,
            remotePath: item.remotePath,
            localPath: item.localPath,
            ...transferOptions
          }
        : {
            id: queue.machineId,
            localPath: item.localPath,
            remotePath: item.remotePath,
            ...transferOptions
          };
      const result = await api().multiPost(route, payload);
      if (transferQueues.get(queue.machineId) !== queue) return;
      if (result?.ok === false) {
        const partial = Number(result.partialBytes);
        const total = Number(result.totalBytes);
        if (Number.isFinite(partial) && partial >= 0) {
          item.transferredBytes = partial;
        }
        if (Number.isFinite(total) && total > 0) {
          item.bytes = total;
          item.size = total;
        }
        item.resumable = result.resumable === true;
        throw new Error(result.error || (
          item.direction === "download"
            ? t("下载失败", "Download failed")
            : t("上传失败", "Upload failed")
        ));
      }
      item.status = "completed";
      item.resumable = false;
      item.completedAt = Date.now();
      item.finishedAt = item.completedAt;
      item.error = "";
      const resumedFrom = Number(result?.resumedFrom);
      item.resumedFrom = Number.isFinite(resumedFrom) && resumedFrom > 0
        ? resumedFrom
        : 0;
      const actualBytes = Number(result?.bytes);
      if (Number.isFinite(actualBytes) && actualBytes >= 0) {
        item.bytes = actualBytes;
        item.transferredBytes = actualBytes;
      } else if (Number(item.size) > 0) {
        item.bytes = Number(item.size);
        item.transferredBytes = Number(item.size);
      }
      if (item.direction === "upload") {
        if (!queue.needsRefreshDirs) queue.needsRefreshDirs = new Set();
        queue.needsRefreshDirs.add(parentRemotePath(item.remotePath));
        if (queue.machineId === state.machineId) {
          state.cache.delete(parentRemotePath(item.remotePath));
        }
      }
      if (queue.items.length === 1) {
        notify(
          item.direction === "download"
            ? t(`已下载 ${item.name}`, `Downloaded ${item.name}`)
            : t(`已上传 ${item.name}`, `Uploaded ${item.name}`),
          "success"
        );
      }
      recordTransferEvent(queue, item);
    } catch (error) {
      if (transferQueues.get(queue.machineId) !== queue) return;
      item.status = "failed";
      item.error = error?.message || String(error) || t("传输失败", "Transfer failed");
      item.finishedAt = Date.now();
      recordTransferEvent(queue, item);
      notify(item.error, "error");
    } finally {
      stopProgressPolling?.();
    }
    renderQueueUpdate(queue.machineId);
    emitTransferCenterChange();
    if (queue.machineId === state.machineId) {
      void refreshTransferPartials(queue.machineId);
    }
  }

  async function processTransferQueues() {
    if (processingTransfers) return;
    processingTransfers = true;
    try {
      const workers = new Set();
      for (;;) {
        while (workers.size < MAX_CONCURRENT_TRANSFERS) {
          const next = nextQueuedTransfer(activeTransferMachines);
          if (!next) break;
          const machineId = next.queue.machineId;
          next.item.status = "running";
          next.item.startedAt = next.item.startedAt || Date.now();
          activeTransferMachines.add(machineId);
          let worker;
          worker = executeTransfer(next.queue, next.item)
            .catch(() => {})
            .finally(() => {
              activeTransferMachines.delete(machineId);
              workers.delete(worker);
            });
          workers.add(worker);
        }
        if (!workers.size) break;
        await Promise.race(workers);
      }
    } finally {
      processingTransfers = false;
    }
    const refreshPaths = [];
    for (const queue of transferQueues.values()) {
      const dirs = queue.needsRefreshDirs;
      queue.needsRefreshDirs = null;
      if (queue.machineId !== state.machineId || !dirs) continue;
      const current = normalizeRemotePath(state.currentPath);
      if (dirs.has(current) || dirs.has("/")) refreshPaths.push(current);
    }
    if (refreshPaths.length && state.machine) {
      await listRemote(refreshPaths[0], { keepFilter: true });
    }
    if (nextQueuedTransfer()) kickTransferQueue();
  }

  async function enqueueUploads(files, context = {}) {
    if (!state.machine || !Array.isArray(files) || !files.length) return 0;
    if (context.generation !== undefined && context.generation !== state.generation) {
      return 0;
    }
    if (context.machineId && context.machineId !== state.machineId) return 0;
    const generation = state.generation;
    const machineId = state.machineId;
    const queue = queueForMachine(machineId);
    if (!queue) return 0;
    const planned = [];
    const existingNames = new Set(state.entries.map((entry) => entry.name));
    const existingDirectories = new Map(
      state.entries.map((entry) => [entry.name, entryIsDirectory(entry)])
    );
    const occupied = new Set(existingNames);
    let cancelledByNavigation = false;
    for (const file of files) {
      if (generation !== state.generation || machineId !== state.machineId) {
        cancelledByNavigation = true;
        break;
      }
      const name = String(file.name || baseNameLocalPath(file.filePath));
      const remotePath = joinRemotePath(state.currentPath, name);
      if (existingDirectories.get(name) === true) {
        planned.push({
          direction: "upload",
          name,
          localPath: file.filePath,
          remotePath,
          size: Number(file.size || 0),
          status: "failed",
          error: t("当前目录已存在同名文件夹", "A folder with the same name already exists")
        });
        continue;
      }
      let targetName = name;
      let decision = "overwrite";
      if (occupied.has(name)) {
        const policy = TRANSFER_POLICIES.includes(state.transferPolicy)
          ? state.transferPolicy
          : "ask";
        if (policy === "ask") {
          decision = await askOverwrite({
            name,
            localPath: file.filePath,
            remotePath,
            machineId
          });
          if (generation !== state.generation || machineId !== state.machineId) {
            cancelledByNavigation = true;
            break;
          }
        } else {
          decision = policy;
        }
        if (decision === "skip") {
          planned.push({
            direction: "upload",
            name,
            localPath: file.filePath,
            remotePath,
            size: Number(file.size || 0),
            status: "skipped",
            error: t("同名文件，已跳过", "Skipped: same-name file")
          });
          continue;
        }
        if (decision === "cancel") {
          planned.push({
            direction: "upload",
            name,
            localPath: file.filePath,
            remotePath,
            size: Number(file.size || 0),
            status: "cancelled",
            error: t("已取消", "Cancelled")
          });
          continue;
        }
        if (decision === "rename") {
          targetName = renamedFileName(name, occupied);
        }
      }
      const targetPath = joinRemotePath(state.currentPath, targetName);
      occupied.add(targetName);
      planned.push({
        direction: "upload",
        name: targetName,
        localPath: file.filePath,
        remotePath: targetPath,
        size: Number(file.size || 0),
        status: "queued"
      });
    }
    if (cancelledByNavigation) return 0;
    if (!planned.length) return 0;
    for (const item of planned) createTransferItem(queue, item, { notify: false });
    emitTransferCenterChange();
    const queuedCount = planned.filter((item) => item.status === "queued").length;
    renderQueueUpdate(machineId);
    if (queuedCount) {
      kickTransferQueue();
      if (planned.length > 1) {
        notify(t(`已加入 ${queuedCount} 个传输任务`, `Queued ${queuedCount} transfer(s)`), "info");
      }
    }
    return queuedCount;
  }

  async function uploadToCurrent() {
    if (!state.machine || isBusyOperation()) return;
    if (state.loadingPath) {
      notify(t("目录正在读取，请稍后再上传。", "The folder is still loading. Try uploading again shortly."), "info");
      return;
    }
    if (state.listError) {
      notify(t("当前目录状态不可用，请先刷新后再上传。", "Refresh the folder before uploading to avoid overwriting an unknown file."), "error");
      return;
    }
    const generation = state.generation;
    const machineId = state.machineId;
    let files = [];
    try {
      if (typeof api().pickFiles === "function") {
        const picked = await api().pickFiles({
          title: t("选择要上传到当前目录的文件", "Choose files to upload"),
          multiple: true
        });
        if (!picked || picked.canceled) return;
        files = Array.isArray(picked.files)
          ? picked.files.filter((file) => file?.filePath)
          : picked.filePath
            ? [{ filePath: picked.filePath, name: picked.name }]
            : [];
      } else {
        const picked = await api().pickFile({
          title: t("选择要上传到当前目录的文件", "Choose a file to upload")
        });
        if (!picked || picked.canceled || !picked.filePath) return;
        files = [{ filePath: picked.filePath, name: picked.name }];
      }
    } catch (error) {
      notify(error?.message || t("无法选择文件", "Unable to choose a file"), "error");
      return;
    }
    if (!files.length) return;
    if (generation !== state.generation || machineId !== state.machineId) return;
    await enqueueUploads(files, { generation, machineId });
  }


  function validateLeafName(value) {
    const leaf = String(value || "").trim();
    if (!leaf || leaf.includes("/") || leaf.includes("\\") || leaf === "." || leaf === "..") {
      return { valid: false, error: t("请输入不包含斜杠的有效名称。", "Enter a valid name without slashes.") };
    }
    return { valid: true, value: leaf };
  }

  async function submitDialog(form) {
    const dialog = state.dialog;
    if (!dialog || !state.machine || state.dialogLoading) return;
    if (dialog.type === "properties") return;
    if (dialog.type === "batch-rename") {
      const plan = buildBatchRenamePlan(dialog);
      if (plan.error) {
        state.dialogError = plan.error;
        render();
        focusAfterFrame(focusDialogInput);
        return;
      }
      if (plan.changedCount === 0) {
        state.dialogError = t("当前规则没有产生可执行的重命名。", "The current rule does not rename any item.");
        render();
        return;
      }
      if (plan.conflictCount > 0 || plan.invalidCount > 0) {
        state.dialogError = t("请先解决冲突或无效名称。", "Resolve conflicts or invalid names first.");
        render();
        return;
      }
      const operationGeneration = state.generation;
      const operationMachineId = state.machineId;
      state.dialogError = "";
      state.dialogLoading = true;
      render();
      const results = [];
      for (const item of plan.items.filter((entry) => entry.status === "ok")) {
        if (operationGeneration !== state.generation ||
            operationMachineId !== state.machineId) {
          return;
        }
        const target = joinRemotePath(parentRemotePath(item.path), item.newName);
        try {
          const result = await api().multiPost("/node/files/rename", {
            id: operationMachineId,
            from: normalizeRemotePath(item.path),
            to: target
          });
          if (operationGeneration !== state.generation ||
              operationMachineId !== state.machineId) {
            return;
          }
          if (result?.ok === false) {
            throw new Error(result.error || t("重命名失败", "Unable to rename"));
          }
          results.push({ ...item, ok: true, target });
        } catch (error) {
          results.push({
            ...item,
            ok: false,
            target,
            error: error?.message || String(error) || t("重命名失败", "Unable to rename")
          });
        }
      }
      const succeeded = results.filter((item) => item.ok);
      const failed = results.filter((item) => !item.ok);
      const nextSelected = new Set(
        succeeded.map((item) => normalizeRemotePath(item.target))
      );
      for (const item of succeeded) {
        if (state.preview?.path === normalizeRemotePath(item.path)) {
          const oldPreviewPath = state.preview.path;
          state.preview = {
            ...state.preview,
            path: normalizeRemotePath(item.target),
            name: item.newName
          };
          if (state.pdfPreview.active && state.pdfPreview.path === oldPreviewPath) {
            state.pdfPreview.path = normalizeRemotePath(item.target);
          }
        }
      }
      if (!failed.length) {
        state.dialog = null;
        state.dialogLoading = false;
        state.dialogError = "";
        notify(
          t(`已批量重命名 ${succeeded.length} 项`, `Renamed ${succeeded.length} item(s)`),
          "success"
        );
        await refreshAfterMutation(succeeded[0]?.path || "");
        state.selectedPaths = nextSelected;
        render();
        return;
      }
      const summary = t(
        `批量重命名部分完成：成功 ${succeeded.length} 项，失败 ${failed.length} 项。${failed.slice(0, 2).map((item) => `${item.oldName}: ${item.error}`).join("；")}`,
        `Batch rename partially completed: ${succeeded.length} succeeded, ${failed.length} failed. ${failed.slice(0, 2).map((item) => `${item.oldName}: ${item.error}`).join("; ")}`
      );
      await refreshAfterMutation(succeeded[0]?.path || failed[0]?.path || "");
      if (operationGeneration !== state.generation ||
          operationMachineId !== state.machineId) {
        return;
      }
      state.dialog = {
        ...dialog,
        entries: failed.map((item) => ({
          path: item.path,
          name: item.oldName,
          type: item.type
        }))
      };
      state.dialogLoading = false;
      state.dialogError = summary;
      state.selectedPaths = nextSelected;
      render();
      focusAfterFrame(focusDialogInput);
      return;
    }
    if (dialog.type === "overwrite") {
      settleOverwrite("overwrite");
      return;
    }
    const operationGeneration = state.generation;
    const operationMachineId = state.machineId;
    if (dialog.type === "chmod") {
      const input = form?.elements?.value;
      dialog.value = String(input?.value || "").trim();
      if (!/^[0-7]{3,4}$/.test(dialog.value)) {
        state.dialogError = t("权限必须是 3 或 4 位八进制数字。", "Permissions must be a 3 or 4 digit octal mode.");
        render();
        focusAfterFrame(focusDialogInput);
        return;
      }
    } else if (dialog.type === "archive") {
      const formatValue = String(form?.elements?.format?.value || dialog.format || "tar.gz");
      const format = ["tar.gz", "zip", "tar"].includes(formatValue) ? formatValue : "tar.gz";
      dialog.format = format;
      dialog.value = String(form?.elements?.value?.value || "").trim();
      const checked = validateLeafName(dialog.value);
      if (!checked.valid) {
        state.dialogError = checked.error;
        render();
        focusAfterFrame(focusDialogInput);
        return;
      }
      dialog.value = checked.value;
      const lowerName = dialog.value.toLowerCase();
      const matchesFormat = format === "zip"
        ? lowerName.endsWith(".zip")
        : format === "tar"
          ? lowerName.endsWith(".tar")
          : lowerName.endsWith(".tar.gz") || lowerName.endsWith(".tgz");
      if (!matchesFormat) {
        dialog.value = replaceArchiveExtension(dialog.value, format);
      }
    } else if (dialog.type === "url") {
      dialog.url = String(form?.elements?.url?.value || "").trim();
      dialog.proxy = String(
        form?.elements?.proxy?.value ??
        form?.querySelector?.('[data-tf-url-proxy]')?.value ??
        dialog.proxy ??
        ""
      ).trim();
      dialog.value = String(form?.elements?.value?.value || "").trim();
      let parsedUrl = null;
      try {
        parsedUrl = new URL(dialog.url);
      } catch {}
      if (!parsedUrl || !["http:", "https:"].includes(parsedUrl.protocol)) {
        state.dialogError = t("请输入有效的 http:// 或 https:// 下载地址。", "Enter a valid http:// or https:// download URL.");
        render();
        focusAfterFrame(focusDialogInput);
        return;
      }
      if (dialog.value) {
        const checked = validateLeafName(dialog.value);
        if (!checked.valid) {
          state.dialogError = checked.error;
          render();
          focusAfterFrame(focusDialogInput);
          return;
        }
        dialog.value = checked.value;
      }
    } else if (dialog.type !== "delete") {
      const input = form?.elements?.value;
      dialog.value = String(input?.value || "").trim();
      const checked = validateLeafName(dialog.value);
      if (!checked.valid) {
        state.dialogError = checked.error;
        render();
        focusAfterFrame(focusDialogInput);
        return;
      }
      dialog.value = checked.value;
    }
    state.dialogError = "";
    state.dialogLoading = true;
    render();
    try {
      const targetMachineId = operationMachineId;
      let mutationPath = "";
      if (dialog.type === "mkdir") {
        const target = joinRemotePath(state.currentPath, dialog.value);
        const result = await api().multiPost("/node/files/mkdir", {
          id: targetMachineId,
          path: target
        });
        if (operationGeneration !== state.generation ||
            operationMachineId !== state.machineId) {
          return;
        }
        if (result?.ok === false) throw new Error(result.error || t("新建目录失败", "Unable to create folder"));
        notify(t(`已创建目录 ${dialog.value}`, `Created folder ${dialog.value}`), "success");
      } else if (dialog.type === "newfile") {
        const target = joinRemotePath(state.currentPath, dialog.value);
        if (state.entries.some((entry) => normalizeRemotePath(entry.path) === target)) {
          throw new Error(t("当前目录已存在同名项目。", "An item with the same name already exists."));
        }
        const result = await api().multiPost("/node/files/write", {
          id: targetMachineId,
          path: target,
          content: "",
          createOnly: true
        });
        if (operationGeneration !== state.generation ||
            operationMachineId !== state.machineId) {
          return;
        }
        if (result?.ok === false) throw new Error(result.error || t("新建文件失败", "Unable to create file"));
        mutationPath = target;
        notify(t(`已创建文件 ${dialog.value}`, `Created file ${dialog.value}`), "success");
      } else if (dialog.type === "chmod") {
        const result = await api().multiPost("/node/files/chmod", {
          id: targetMachineId,
          path: normalizeRemotePath(dialog.path),
          mode: dialog.value
        });
        if (operationGeneration !== state.generation ||
            operationMachineId !== state.machineId) {
          return;
        }
        if (result?.ok === false) throw new Error(result.error || t("修改权限失败", "Unable to change permissions"));
        mutationPath = dialog.path;
        notify(t(`权限已更新为 ${dialog.value}`, `Permissions updated to ${dialog.value}`), "success");
      } else if (dialog.type === "rename") {
        const target = joinRemotePath(parentRemotePath(dialog.path), dialog.value);
        if (target === normalizeRemotePath(dialog.path)) {
          throw new Error(t("新名称不能与原名称相同。", "The new name must differ from the old name."));
        }
        const result = await api().multiPost("/node/files/rename", {
          id: targetMachineId,
          from: normalizeRemotePath(dialog.path),
          to: target
        });
        if (operationGeneration !== state.generation ||
            operationMachineId !== state.machineId) {
          return;
        }
        if (result?.ok === false) throw new Error(result.error || t("重命名失败", "Unable to rename"));
        mutationPath = dialog.path;
        if (state.preview?.path === normalizeRemotePath(dialog.path)) {
          const oldPreviewPath = state.preview.path;
          state.preview = { ...state.preview, path: target, name: baseNameRemotePath(target) };
          if (state.pdfPreview.active && state.pdfPreview.path === oldPreviewPath) {
            state.pdfPreview.path = target;
          }
        }
        notify(t(`已重命名为 ${dialog.value}`, `Renamed to ${dialog.value}`), "success");
      } else if (dialog.type === "delete") {
        const result = await api().multiPost("/node/files/delete", {
          id: targetMachineId,
          path: normalizeRemotePath(dialog.path),
          recursive: dialog.entryType === "directory"
        });
        if (operationGeneration !== state.generation ||
            operationMachineId !== state.machineId) {
          return;
        }
        if (result?.ok === false) throw new Error(result.error || t("删除失败", "Unable to delete"));
        mutationPath = dialog.path;
        if (state.preview?.path === normalizeRemotePath(dialog.path)) {
          releasePdfPreview();
          state.preview = null;
          state.previewRequest += 1;
        }
        notify(t("已从远程服务器删除", "Deleted from the remote server"), "success");
      } else if (dialog.type === "archive") {
        const destination = joinRemotePath(state.currentPath, dialog.value);
        if (state.entries.some((entry) => normalizeRemotePath(entry.path) === destination)) {
          throw new Error(t("当前目录已存在同名项目，请更换压缩包名称。", "An item with this name already exists; choose another archive name."));
        }
        const result = await api().multiPost("/node/files/archive", {
          id: targetMachineId,
          paths: dialog.paths,
          destination,
          format: dialog.format
        });
        if (operationGeneration !== state.generation ||
            operationMachineId !== state.machineId) {
          return;
        }
        if (result?.ok === false) {
          throw new Error(result.error || t("创建压缩包失败", "Unable to create archive"));
        }
        mutationPath = destination;
        notify(t(`已创建压缩包 ${dialog.value}`, `Created archive ${dialog.value}`), "success");
      } else if (dialog.type === "extract") {
        const destination = joinRemotePath(state.currentPath, dialog.value);
        if (state.entries.some((entry) => normalizeRemotePath(entry.path) === destination)) {
          throw new Error(t("当前目录已存在同名项目，请更换解压目录名称。", "An item with this name already exists; choose another destination name."));
        }
        const result = await api().multiPost("/node/files/extract", {
          id: targetMachineId,
          path: normalizeRemotePath(dialog.path),
          destination,
          format: dialog.format
        });
        if (operationGeneration !== state.generation ||
            operationMachineId !== state.machineId) {
          return;
        }
        if (result?.ok === false) {
          throw new Error(result.error || t("解压失败", "Extraction failed"));
        }
        mutationPath = destination;
        notify(t(`已解压到 ${dialog.value}`, `Extracted to ${dialog.value}`), "success");
      } else if (dialog.type === "url") {
        const result = await api().multiPost("/node/files/downloadUrl", {
          id: targetMachineId,
          url: dialog.url,
          directory: state.currentPath,
          fileName: dialog.value,
          ...(dialog.proxy ? { proxy: dialog.proxy } : {})
        });
        if (operationGeneration !== state.generation ||
            operationMachineId !== state.machineId) {
          return;
        }
        if (result?.ok === false) {
          throw new Error(result.error || t("URL 下载失败", "URL download failed"));
        }
        const fileName = String(result?.fileName || dialog.value || baseNameLocalPath(dialog.url));
        mutationPath = joinRemotePath(state.currentPath, fileName);
        notify(t(`已下载到 ${mutationPath}`, `Downloaded to ${mutationPath}`), "success");
      }
      state.dialog = null;
      state.dialogLoading = false;
      state.dialogError = "";
      state.busy = "";
      state.busyLabel = "";
      presentNextOverwriteRequest();
      await refreshAfterMutation(mutationPath);
    } catch (error) {
      if (operationGeneration !== state.generation ||
          operationMachineId !== state.machineId) {
        return;
      }
      state.dialogLoading = false;
      state.dialogError = error?.message || String(error) || t("操作失败", "Operation failed");
      render();
      focusAfterFrame(focusDialogInput);
    }
  }

  async function moveEntriesToTrash(entries) {
    const targets = (Array.isArray(entries) ? entries : []).filter((entry) => entry?.path);
    if (!targets.length || isBusyOperation() || !state.hooks.trashEnabled) return;
    const operationGeneration = state.generation;
    const operationMachineId = state.machineId;
    state.busy = "trash";
    state.busyLabel = t("正在移入回收站…", "Moving to recycle bin…");
    render();
    let moved = 0;
    try {
      for (const entry of targets) {
        const result = await api().multiPost("/node/files/trash", {
          id: operationMachineId,
          path: normalizeRemotePath(entry.path),
          type: entry.type || "file",
          size: Number(entry.size) || 0
        });
        if (operationGeneration !== state.generation ||
            operationMachineId !== state.machineId) {
          return;
        }
        if (result?.ok === false) {
          throw new Error(result.error || t("移入回收站失败", "Unable to move to recycle bin"));
        }
        moved += 1;
        if (state.preview?.path === normalizeRemotePath(entry.path)) {
          state.preview = null;
          state.previewRequest += 1;
          releasePdfPreview();
        }
      }
      state.busy = "";
      state.busyLabel = "";
      notify(t(`已将 ${moved} 项移入回收站`, `Moved ${moved} item(s) to the recycle bin`), "success");
      state.cache.delete(normalizeRemotePath(state.currentPath));
      await listRemote(state.currentPath, { keepFilter: true });
    } catch (error) {
      if (operationGeneration !== state.generation ||
          operationMachineId !== state.machineId) {
        return;
      }
      state.busy = "";
      state.busyLabel = "";
      render();
      notify(error?.message || t("移入回收站失败", "Unable to move to recycle bin"), "error");
      if (moved > 0) {
        state.cache.delete(normalizeRemotePath(state.currentPath));
        await listRemote(state.currentPath, { keepFilter: true });
      }
    }
  }

  function clearSelection() {
    if (!state.selectedPaths.size) return false;
    state.selectedPaths = new Set();
    updateSelectionUi();
    return true;
  }

  function selectAllVisible() {
    const entries = filteredEntries();
    if (!entries.length) return 0;
    state.selectedPaths = new Set(entries.map((entry) => entry.path));
    updateSelectionUi();
    return entries.length;
  }

  function setSelectionClipboard(mode) {
    if (!state.machine || isBusyOperation()) return false;
    const entries = selectedEntries();
    if (!entries.length) {
      notify(t("请先选择要操作的项目。", "Select items first."), "info");
      return false;
    }
    const clipboard = buildClipboard(mode, entries);
    if (!clipboard) return false;
    setMachineClipboard(clipboard);
    render();
    notify(
      clipboard.mode === "cut"
        ? t(`已剪切 ${clipboard.entries.length} 项`, `Cut ${clipboard.entries.length} item(s)`)
        : t(`已复制 ${clipboard.entries.length} 项`, `Copied ${clipboard.entries.length} item(s)`),
      "info"
    );
    return true;
  }

  function copySelected() {
    return setSelectionClipboard("copy");
  }

  function cutSelected() {
    return setSelectionClipboard("cut");
  }

  function clearClipboard() {
    if (!currentClipboard()) return false;
    setMachineClipboard(null);
    render();
    return true;
  }

  async function pasteClipboard() {
    if (!state.machine || isBusyOperation()) return 0;
    const clipboard = currentClipboard();
    if (!clipboard?.entries?.length) return 0;
    if (state.loadingPath || state.listError) {
      notify(t("当前目录状态不可用，请刷新后再粘贴。", "Refresh the folder before pasting."), "error");
      return 0;
    }
    const generation = state.generation;
    const machineId = state.machineId;
    const destinationDir = normalizeRemotePath(state.currentPath);
    const existingNames = new Set(state.entries.map((entry) => entry.name));
    const operations = [];
    let alreadyHere = 0;
    for (const item of clipboard.entries) {
      const source = normalizeRemotePath(item.path);
      if (clipboard.mode === "cut" && parentRemotePath(source) === destinationDir) {
        alreadyHere += 1;
        continue;
      }
      const name = String(item.name || baseNameRemotePath(source));
      if (!name || name === "/" || name.includes("/")) {
        notify(t("剪贴板中存在无效路径，已取消粘贴。", "The clipboard contains an invalid path; paste cancelled."), "error");
        return 0;
      }
      if (existingNames.has(name)) {
        notify(
          t(`当前目录已存在同名项目：${name}，已取消粘贴。`, `An item named ${name} already exists here; paste cancelled.`),
          "error"
        );
        return 0;
      }
      operations.push({
        source,
        name,
        target: joinRemotePath(destinationDir, name)
      });
    }
    if (!operations.length) {
      notify(t("所选项目已在当前目录中。", "Selected items are already in this folder."), "info");
      return 0;
    }
    state.busy = "clipboard";
    state.busyLabel = clipboard.mode === "cut"
      ? t("正在移动所选项目…", "Moving selected items…")
      : t("正在复制所选项目…", "Copying selected items…");
    render();
    const completed = [];
    let failure = null;
    try {
      for (const operation of operations) {
        const result = await api().multiPost(
          clipboard.mode === "cut" ? "/node/files/move" : "/node/files/copy",
          {
            id: machineId,
            from: operation.source,
            to: operation.target
          }
        );
        if (generation !== state.generation || machineId !== state.machineId) {
          return 0;
        }
        if (result?.ok === false) {
          throw new Error(result.error || (
            clipboard.mode === "cut"
              ? t("移动失败", "Move failed")
              : t("复制失败", "Copy failed")
          ));
        }
        completed.push(operation);
      }
    } catch (error) {
      failure = error;
    }
    if (generation !== state.generation || machineId !== state.machineId) {
      return 0;
    }
    state.busy = "";
    state.busyLabel = "";
    const completedPaths = new Set(completed.map((operation) => operation.source));
    for (const operation of completed) {
      if (clipboard.mode === "cut") {
        invalidatePrefix(operation.source);
        state.cache.delete(parentRemotePath(operation.source));
        if (state.preview?.path === operation.source) {
          state.preview = null;
          state.previewRequest += 1;
          releasePdfPreview();
        }
      }
    }
    state.cache.delete(destinationDir);
    if (clipboard.mode === "cut") {
      const remaining = clipboard.entries.filter(
        (item) => !completedPaths.has(normalizeRemotePath(item.path))
      );
      setMachineClipboard(remaining.length ? { ...clipboard, entries: remaining } : null, machineId);
    }
    state.selectedPaths = new Set();
    if (failure) {
      if (completed.length) {
        await listRemote(state.currentPath, { keepFilter: true });
        notify(
          t(
            `已完成 ${completed.length} 项，后续操作失败：${failure.message || failure}`,
            `Completed ${completed.length} item(s); next operation failed: ${failure.message || failure}`
          ),
          "error"
        );
      } else {
        render();
        notify(failure.message || String(failure), "error");
      }
      return completed.length;
    }
    await listRemote(state.currentPath, { keepFilter: true });
    notify(
      clipboard.mode === "cut"
        ? t(`已移动 ${completed.length} 项`, `Moved ${completed.length} item(s)`)
        : t(
            `已复制 ${completed.length} 项${alreadyHere ? `，跳过 ${alreadyHere} 项` : ""}`,
            `Copied ${completed.length} item(s)${alreadyHere ? `, skipped ${alreadyHere}` : ""}`
          ),
      "success"
    );
    return completed.length;
  }

  function renderFilterUpdate() {
    if (!state.root) return;
    if (state.searchRecursive) {
      renderSearchUpdate();
      return;
    }
    const rows = state.root.querySelector('[data-tf-region="rows"]');
    if (rows) rows.innerHTML = renderEntryRows();
    const count = state.root.querySelector('[data-tf-region="count"]');
    if (count) {
      count.textContent = state.loadingPath
        ? t("读取中…", "Loading…")
        : t(`${filteredEntries().length} 项`, `${filteredEntries().length} items`);
    }
    updateSelectionUi();
  }

  function syncSelectionControls() {
    if (!state.root) return;
    const selectable = filteredEntries();
    const selectedCount = selectable.filter((entry) =>
      state.selectedPaths.has(entry.path)
    ).length;
    const allSelected = selectable.length > 0 && selectedCount === selectable.length;
    const selectAll = state.root.querySelector('[data-tf-input="select-all"]');
    if (selectAll && typeof selectAll === "object") {
      selectAll.checked = allSelected;
      selectAll.disabled = selectable.length === 0;
      selectAll.indeterminate = selectedCount > 0 && !allSelected;
      selectAll.setAttribute(
        "aria-checked",
        selectedCount ? (allSelected ? "true" : "mixed") : "false"
      );
    }
    state.root.querySelectorAll("[data-tf-row]").forEach((row) => {
      const path = row.getAttribute?.("data-tf-row") || row.dataset?.tfRow || "";
      const checked = state.selectedPaths.has(path);
      row.classList?.toggle("is-multi-selected", checked);
      const input = row.querySelector?.('[data-tf-input="select-row"]');
      if (input) input.checked = checked;
    });
  }

  function updateSelectionUi() {
    if (!state.root) return;
    const bar = state.root.querySelector('[data-tf-region="selection"]');
    if (bar) {
      bar.innerHTML = renderSelectionBar();
      bar.classList?.toggle("is-visible", selectedEntries().length > 0);
    }
    syncSelectionControls();
  }

  function closeRowMenu() {
    if (state.rowMenu?.isConnected) state.rowMenu.remove();
    state.rowMenu = null;
    for (const button of state.root?.querySelectorAll?.('[data-tf-action="row-more"][aria-expanded="true"]') || []) {
      button.setAttribute("aria-expanded", "false");
    }
  }

  function openRowActionMenu(entry, anchorRect) {
    if (!state.root || !entry?.path) return;
    closeRowMenu();
    const directory = entryIsDirectory(entry);
    const path = entry.path;
    const name = entry.name || baseNameRemotePath(path);
    const items = [];
    if (!directory && canOpenExternal(entry)) {
      items.push(`<button class="tfiles-menu-item" type="button" role="menuitem" data-tf-action="external-open" data-path="${attr(path)}">${icon("externalLink", 13)} ${t("用本机应用打开", "Open with local app")}</button>`);
    }
    items.push(`<button class="tfiles-menu-item" type="button" role="menuitem" data-tf-action="rename-entry" data-path="${attr(path)}">${icon("edit", 13)} ${t("重命名", "Rename")}</button>`);
    if (state.hooks.permissionsEnabled) {
      items.push(`<button class="tfiles-menu-item" type="button" role="menuitem" data-tf-action="chmod-entry" data-path="${attr(path)}" data-type="${attr(entry.type)}" data-permissions="${attr(entry.permissions || entry.mode || "")}">${icon("lock", 13)} ${t("修改权限", "Change permissions")}</button>`);
    }
    if (state.hooks.trashEnabled) {
      items.push(`<button class="tfiles-menu-item" type="button" role="menuitem" data-tf-action="trash-entry" data-path="${attr(path)}" data-type="${attr(entry.type)}" data-name="${attr(name)}">${icon("trash", 13)} ${t("移入回收站", "Move to recycle bin")}</button>`);
      items.push(`<button class="tfiles-menu-item is-danger" type="button" role="menuitem" data-tf-action="delete-entry" data-path="${attr(path)}" data-type="${attr(entry.type)}" data-name="${attr(name)}">${icon("x", 13)} ${t("永久删除", "Delete permanently")}</button>`);
    } else {
      items.push(`<button class="tfiles-menu-item is-danger" type="button" role="menuitem" data-tf-action="delete-entry" data-path="${attr(path)}" data-type="${attr(entry.type)}" data-name="${attr(name)}">${icon("trash", 13)} ${t("删除", "Delete")}</button>`);
    }
    const menu = document.createElement("div");
    menu.className = "tfiles-floating-menu";
    menu.dataset.path = path;
    menu.setAttribute("role", "menu");
    menu.innerHTML = `<div class="tfiles-floating-menu-head">${escapeHtml(name)}</div>${items.join("")}`;
    state.root.appendChild(menu);
    state.rowMenu = menu;
    const rect = menu.getBoundingClientRect();
    const hasAnchorBox = Number(anchorRect?.width) > 0;
    let left = hasAnchorBox
      ? Number(anchorRect.right) - rect.width
      : Number(anchorRect?.left ?? 8);
    let top = Number(anchorRect?.bottom ?? anchorRect?.top ?? 8) + 4;
    left = Math.max(8, Math.min(left, window.innerWidth - rect.width - 8));
    if (top + rect.height > window.innerHeight - 8) {
      top = Math.max(8, Number(anchorRect?.top ?? top) - rect.height - 4);
    }
    menu.style.left = `${Math.round(left)}px`;
    menu.style.top = `${Math.round(top)}px`;
  }

  function handleContextMenu(event) {
    const row = event.target.closest?.("[data-entry-path]");
    if (!row) return;
    const path = row.dataset.entryPath || "";
    const entry = state.entries.find((item) => item.path === path) ||
      state.searchResults.find((item) => item.path === path);
    if (!entry) return;
    event.preventDefault();
    openRowActionMenu(entry, {
      left: event.clientX,
      right: event.clientX,
      top: event.clientY,
      bottom: event.clientY,
      width: 0,
      height: 0
    });
  }

  function handleClick(event) {
    if (!state.root) return;
    if (state.rowMenu &&
        !event.target.closest?.(".tfiles-floating-menu") &&
        !event.target.closest?.('[data-tf-action="row-more"]')) {
      closeRowMenu();
    }
    const button = event.target.closest("[data-tf-action]");
    if (!button || !state.root.contains(button)) return;
    if (button.closest?.(".tfiles-floating-menu")) closeRowMenu();
    const action = button.dataset.tfAction;
    if (action === "dialog-backdrop" && event.target !== button) return;
    if (action === "dialog-backdrop") {
      closeDialog();
      return;
    }
    if (action === "tree-toggle") {
      const path = normalizeRemotePath(button.dataset.path);
      if (state.expanded.has(path)) {
        state.expanded.delete(path);
        render();
      } else {
        state.expanded.add(path);
        loadTreeDirectory(path);
      }
      return;
    }
    if (action === "tree-open") {
      const path = normalizeRemotePath(button.dataset.path);
      state.expanded.add(path);
      void listRemote(path);
      return;
    }
    if (action === "tree-retry") {
      void loadTreeDirectory(button.dataset.path, { force: true });
      return;
    }
    if (action === "toggle-recursive-search") {
      toggleRecursiveSearch();
      return;
    }
    if (action === "cancel-recursive-search") {
      cancelRecursiveSearch();
      return;
    }
    if (action === "retry-recursive-search") {
      void retryRecursiveSearch();
      return;
    }
    if (action === "clear-search-filters") {
      clearRecursiveSearchFilters();
      return;
    }
    if (action === "export-search-json") {
      exportRecursiveSearch("json");
      return;
    }
    if (action === "export-search-csv") {
      exportRecursiveSearch("csv");
      return;
    }
    if (action === "open-search-result") {
      openSearchResult({
        path: button.dataset.path || "",
        type: button.dataset.type || "file",
        name: button.dataset.name || ""
      });
      return;
    }
    if (action === "crumb") {
      void listRemote(button.dataset.path);
      return;
    }
    if (action === "edit-path") {
      state.editingPath = true;
      render();
      const input = state.root.querySelector(".tfiles-path-input");
      input?.focus?.();
      input?.select?.();
      return;
    }
    if (action === "cancel-path-edit") {
      state.editingPath = false;
      render();
      return;
    }
    if (action === "row-more") {
      const path = String(button.dataset.path || "");
      const alreadyOpen = state.rowMenu?.dataset?.path === path;
      closeRowMenu();
      if (alreadyOpen) return;
      const entry = {
        path,
        type: button.dataset.type || "file",
        name: button.dataset.name || baseNameRemotePath(path),
        permissions: button.dataset.permissions || ""
      };
      openRowActionMenu(entry, button.getBoundingClientRect());
      button.setAttribute("aria-expanded", "true");
      return;
    }
    if (action === "nav-up") {
      void listRemote(parentRemotePath(state.currentPath));
      return;
    }
    if (action === "refresh") {
      state.cache.delete(normalizeRemotePath(state.currentPath));
      void listRemote(state.currentPath, { keepFilter: true });
      return;
    }
    if (action === "toggle-favorite") {
      const added = toggleFavoritePath(state.currentPath);
      notify(
        added
          ? t("已收藏当前目录", "Current folder added to favorites")
          : t("已取消收藏当前目录", "Current folder removed from favorites"),
        "info"
      );
      return;
    }
    if (action === "favorite-open" || action === "recent-open") {
      const path = normalizeRemotePath(button.dataset.path || "/");
      void listRemote(path);
      return;
    }
    if (action === "favorite-remove") {
      removeFavoritePath(button.dataset.path || "");
      return;
    }
    if (action === "recent-clear") {
      clearRecentPaths();
      return;
    }
    if (action === "sort") {
      setSort(button.dataset.sortKey || "name");
      return;
    }
    if (action === "upload") {
      void uploadToCurrent();
      return;
    }
    if (action === "upload-folder") {
      void uploadFolderToCurrent();
      return;
    }
    if (action === "url-download") {
      openUrlDownloadDialog();
      return;
    }
    if (action === "open-terminal") {
      if (typeof state.hooks.openTerminal === "function") {
        state.hooks.openTerminal({
          machine: state.machine,
          path: normalizeRemotePath(state.currentPath),
          name: baseNameRemotePath(state.currentPath)
        });
      }
      return;
    }
    if (action === "create-shortcut") {
      if (typeof state.hooks.createShortcut === "function") {
        state.hooks.createShortcut({
          machine: state.machine,
          path: normalizeRemotePath(state.currentPath),
          name: baseNameRemotePath(state.currentPath)
        });
      }
      return;
    }
    if (action === "download-selected") {
      void downloadSelected();
      return;
    }
    if (action === "download-archive") {
      void downloadSelectedArchive();
      return;
    }
    if (action === "download-entry-archive") {
      const path = normalizeRemotePath(button.dataset.path || "");
      const entry = findEntry(path) || {
        path,
        name: baseNameRemotePath(path),
        type: "directory"
      };
      void downloadEntryArchive(entry);
      return;
    }
    if (action === "archive-selected") {
      openArchiveDialog();
      return;
    }
    if (action === "batch-rename") {
      openBatchRenameDialog();
      return;
    }
    if (action === "extract-selected") {
      const path = normalizeRemotePath(button.dataset.path || "");
      openExtractDialog(findEntry(path) || { path, name: baseNameRemotePath(path) });
      return;
    }
    if (action === "selected-properties") {
      const path = normalizeRemotePath(button.dataset.path || "");
      void openProperties(findEntry(path) || { path, name: baseNameRemotePath(path) });
      return;
    }
    if (action === "external-open") {
      if (button.dataset.scope === "selection") {
        const entries = selectedEntries().filter(canOpenExternal);
        void openExternalDialog(entries);
      } else {
        const path = normalizeRemotePath(button.dataset.path || "");
        const entry = findEntry(path) || state.preview || {
          path,
          name: baseNameRemotePath(path),
          type: "file"
        };
        void openExternalDialog([entry]);
      }
      return;
    }
    if (action === "external-backdrop") {
      if (event.target === button) closeExternalDialog();
      return;
    }
    if (action === "external-cancel" || action === "external-writeback-cancel") {
      closeExternalDialog();
      return;
    }
    if (action === "external-confirm") {
      void confirmExternalDialog();
      return;
    }
    if (action === "external-queue-toggle") {
      state.externalQueueCollapsed = !state.externalQueueCollapsed;
      render();
      return;
    }
    if (action === "external-check-all") {
      void checkAllExternalChanges();
      return;
    }
    if (action === "external-writeback-changed") {
      void writeBackChangedExternal();
      return;
    }
    if (action === "external-check") {
      void checkExternalChanges(button.dataset.sessionId || "");
      return;
    }
    if (action === "external-reveal") {
      void revealExternalSession(button.dataset.sessionId || "");
      return;
    }
    if (action === "external-writeback-one") {
      void writeBackExternalEntry(button.dataset.sessionId || "", false);
      return;
    }
    if (action === "external-writeback-confirm") {
      const ids = (state.externalDialog?.sessions || []).map((session) => session.id);
      void writeBackExternalEntry(ids, true);
      return;
    }
    if (action === "external-retry-open") {
      void retryExternalOpen(button.dataset.sessionId || "");
      return;
    }
    if (action === "external-dismiss") {
      void dismissExternalSession(button.dataset.sessionId || "");
      return;
    }
    if (action === "external-app") {
      const dialog = state.externalDialog;
      if (!dialog || state.externalDialogLoading) return;
      const selected = button.dataset.tfExternalApp || "default";
      const index = Number(button.dataset.tfExternalIndex);
      dialog.selected = selected;
      dialog.selectedIndex = Number.isInteger(index) && index >= 0 ? index : 0;
      state.externalDialogError = "";
      render();
      focusExternalDialog();
      return;
    }
    if (action === "send-ai") {
      const entries = selectedEntries();
      if (entries.length && typeof state.hooks.sendToAi === "function") {
        state.hooks.sendToAi({
          machine: state.machine,
          entries: entries.map((entry) => ({
            path: normalizeRemotePath(entry.path),
            name: entry.name || baseNameRemotePath(entry.path),
            type: entryIsDirectory(entry) ? "directory" : "file",
            size: Number(entry.size) || 0
          }))
        });
      }
      return;
    }
    if (action === "copy-selected") {
      copySelected();
      return;
    }
    if (action === "cut-selected") {
      cutSelected();
      return;
    }
    if (action === "paste-clipboard") {
      void pasteClipboard();
      return;
    }
    if (action === "clear-clipboard") {
      clearClipboard();
      return;
    }
    if (action === "clear-selection") {
      clearSelection();
      return;
    }
    if (action === "toggle-transfer-panel") {
      const queue = queueForMachine(state.machineId);
      if (!queue) return;
      queue.collapsed = !queue.collapsed;
      renderQueueUpdate(queue.machineId);
      emitTransferCenterChange();
      return;
    }
    if (action === "clear-finished-transfers") {
      clearFinishedTransfers(state.machineId);
      return;
    }
    if (action === "cleanup-transfer-partials") {
      void cleanupExpiredTransferPartials(false);
      return;
    }
    if (action === "cancel-transfer" ||
        action === "retry-transfer" ||
        action === "remove-transfer") {
      const id = button.dataset.transferId || "";
      if (action === "cancel-transfer") {
        cancelQueuedTransfer(state.machineId, id);
      } else if (action === "retry-transfer") {
        retryTransfer(state.machineId, id);
      } else {
        removeTransfer(state.machineId, id);
      }
      return;
    }
    if (action === "mkdir") {
      openDialog({
        type: "mkdir",
        path: state.currentPath,
        value: ""
      });
      return;
    }
    if (action === "newfile") {
      openDialog({
        type: "newfile",
        path: state.currentPath,
        value: ""
      });
      return;
    }
    if (action === "trash-selected") {
      void moveEntriesToTrash(selectedEntries());
      return;
    }
    if (action === "open-entry") {
      const path = normalizeRemotePath(button.dataset.path);
      const entry = findEntry(path) || {
        path,
        name: button.dataset.name || baseNameRemotePath(path),
        type: button.dataset.type || "file"
      };
      setSelected(path);
      if (entryIsDirectory(entry)) {
        void listRemote(path);
      } else {
        void openPreview(entry);
      }
      return;
    }
    if (action === "download-entry") {
      const entry = findEntry(button.dataset.path) || {
        path: normalizeRemotePath(button.dataset.path)
      };
      void downloadEntry(entry);
      return;
    }
    if (action === "rename-entry") {
      const entry = findEntry(button.dataset.path);
      if (!entry) return;
      openDialog({
        type: "rename",
        path: entry.path,
        value: baseNameRemotePath(entry.path)
      });
      return;
    }
    if (action === "delete-entry") {
      const path = normalizeRemotePath(button.dataset.path);
      openDialog({
        type: "delete",
        path,
        name: button.dataset.name || baseNameRemotePath(path),
        entryType: button.dataset.type || "file"
      });
      return;
    }
    if (action === "trash-entry") {
      const path = normalizeRemotePath(button.dataset.path);
      const entry = findEntry(path) || {
        path,
        name: button.dataset.name || baseNameRemotePath(path),
        type: button.dataset.type || "file"
      };
      void moveEntriesToTrash([entry]);
      return;
    }
    if (action === "chmod-entry") {
      const path = normalizeRemotePath(button.dataset.path);
      const entry = findEntry(path);
      const symbolic = button.dataset.permissions || entry?.permissions || "";
      const directory = button.dataset.type === "directory" ||
        entryIsDirectory(entry) ||
        String(symbolic).startsWith("d");
      openDialog({
        type: "chmod",
        path,
        value: permissionsToMode(symbolic, directory),
        permissions: symbolic
      });
      return;
    }
    if (action === "preview-close") {
      closePreview();
      return;
    }
    if (action === "preview-office-view") {
      const current = state.preview;
      if (!current?.officeLayout) return;
      current.officeView = button.dataset.view === "text" ? "text" : "layout";
      render();
      focusAfterFrame(() => {
        state.root?.querySelector?.(
          `[data-office-view-tab][data-view="${current.officeView}"]`
        )?.focus?.();
      });
      return;
    }
    if (action === "preview-office-section") {
      const current = state.preview;
      const sections = current?.officeLayout?.sections;
      if (!Array.isArray(sections) || !sections.length) return;
      const index = Number(button.dataset.index);
      current.officeSection = Number.isInteger(index)
        ? Math.max(0, Math.min(sections.length - 1, index))
        : 0;
      current.officePage = 0;
      current.officeView = "layout";
      render();
      focusAfterFrame(() => {
        state.root?.querySelector?.(
          `[data-office-section-tab][data-index="${current.officeSection}"]`
        )?.focus?.();
      });
      return;
    }
    if (action === "preview-office-page") {
      const current = state.preview;
      if (!current?.officeLayout || current.officeContinuous) return;
      const direction = String(
        button.dataset.officePageDirection || button.dataset.direction || ""
      );
      if (direction !== "prev" && direction !== "next") return;
      stepOfficePage(
        current,
        direction === "prev" ? -1 : 1,
        `[data-office-page-direction="${direction}"]`
      );
      return;
    }
    if (action === "preview-pdf-view") {
      setPdfPreviewView(button.dataset.view);
      return;
    }
    if (action === "preview-pdf-prev") {
      stepPdfPage(-1);
      return;
    }
    if (action === "preview-pdf-next") {
      stepPdfPage(1);
      return;
    }
    if (action === "preview-pdf-zoom-out") {
      stepPdfZoom(-1);
      return;
    }
    if (action === "preview-pdf-zoom-in") {
      stepPdfZoom(1);
      return;
    }
    if (action === "preview-pdf-zoom-reset") {
      setPdfZoom(1);
      return;
    }
    if (action === "preview-pdf-fit") {
      fitPdfWidth();
      return;
    }
    if (action === "preview-pdf-toggle-sidebar") {
      const session = state.pdfPreview;
      if (!currentPdfSession(session)) return;
      session.sidebarVisible = session.sidebarVisible === false;
      render();
      return;
    }
    if (action === "preview-pdf-sidebar") {
      const session = state.pdfPreview;
      if (!currentPdfSession(session)) return;
      session.sidebar = button.dataset.sidebar === "bookmarks"
        ? "bookmarks"
        : "annotations";
      session.sidebarVisible = true;
      render();
      return;
    }
    if (action === "preview-pdf-capture-selection") {
      capturePdfSelection();
      return;
    }
    if (action === "preview-pdf-discard-selection") {
      const session = state.pdfPreview;
      if (!currentPdfSession(session)) return;
      session.selectionPreview = null;
      session.noteStatus = "";
      render();
      return;
    }
    if (action === "preview-pdf-add-highlight") {
      addPdfAnnotation({ type: "highlight" });
      return;
    }
    if (action === "preview-pdf-add-note") {
      addPdfAnnotation({ type: "note", note: sessionNoteDraft() });
      return;
    }
    if (action === "preview-pdf-save-note") {
      const session = state.pdfPreview;
      if (!currentPdfSession(session) || !session.activeAnnotationId) return;
      const field = state.root?.querySelector?.('[data-tf-input="pdf-note"]');
      const note = field && typeof field.value === "string"
        ? field.value
        : session.noteDraft;
      updatePdfAnnotationNote(session.activeAnnotationId, note);
      return;
    }
    if (action === "preview-pdf-annotation-jump") {
      jumpToPdfAnnotation(button.dataset.annotationId || "");
      return;
    }
    if (action === "preview-pdf-annotation-delete") {
      removePdfAnnotation(button.dataset.annotationId || "");
      return;
    }
    if (action === "preview-pdf-clear") {
      clearPdfAnnotations();
      return;
    }
    if (action === "preview-pdf-toggle-bookmark") {
      togglePdfBookmark(button.dataset.page);
      return;
    }
    if (action === "preview-pdf-bookmark-jump") {
      jumpToPdfBookmark(button.dataset.bookmarkId || "");
      return;
    }
    if (action === "preview-pdf-bookmark-delete") {
      removePdfBookmark(button.dataset.bookmarkId || "");
      return;
    }
    if (action === "preview-pdf-search-prev") {
      stepPdfSearch(-1);
      return;
    }
    if (action === "preview-pdf-search-next") {
      stepPdfSearch(1);
      return;
    }
    if (action === "preview-pdf-export-json") {
      void copyPdfAnnotationJson();
      return;
    }
    if (action === "preview-retry") {
      const current = state.preview;
      if (current) {
        void openPreview({
          path: current.path,
          name: current.name,
          type: current.type
        });
      }
      return;
    }
    if (action === "preview-download") {
      const current = state.preview;
      if (current) {
        void downloadEntry({
          path: current.path,
          name: current.name,
          type: current.type
        });
      }
      return;
    }
    if (action === "preview-edit") {
      const current = state.preview;
      if (current && typeof state.hooks.openEditor === "function") {
        state.hooks.openEditor({
          machine: state.machine,
          path: current.path,
          name: current.name
        });
      }
      return;
    }
    if (action === "preview-extract") {
      const current = state.preview;
      if (current) openExtractDialog(current);
      return;
    }
    if (action === "preview-archive-list") {
      void loadArchivePreview();
      return;
    }
    if (action === "preview-archive-entry") {
      void loadArchiveEntry(button.dataset.tfEntry || "");
      return;
    }
    if (action === "preview-archive-back") {
      closeArchiveEntry();
      return;
    }
    if (action === "preview-archive-entry-retry") {
      const entry = state.preview?.archive?.member?.entry;
      if (entry) void loadArchiveEntry(entry);
      return;
    }
    if (action === "preview-properties") {
      const current = state.preview;
      if (current) void openProperties(current);
      return;
    }
    if (action === "properties-retry") {
      const current = state.dialog;
      if (current?.type === "properties") {
        void openProperties({ path: current.path, name: current.name });
      }
      return;
    }
    if (action === "properties-copy") {
      const path = state.dialog?.data?.path || state.dialog?.path || "";
      if (!path) return;
      if (navigator.clipboard?.writeText) {
        navigator.clipboard.writeText(path)
          .then(() => notify(t("路径已复制", "Path copied"), "success"))
          .catch(() => notify(t("复制失败", "Copy failed"), "error"));
      } else {
        notify(t("当前环境无法访问剪贴板", "Clipboard is unavailable"), "warning");
      }
      return;
    }
    if (action === "preview-copy") {
      void copyPreviewText();
      return;
    }
    if (action === "dialog-skip") {
      settleOverwrite("skip");
      return;
    }
    if (action === "dialog-close") {
      closeDialog();
    }
  }

  function handleSubmit(event) {
    const form = event.target.closest("[data-tf-form]");
    if (!form) return;
    event.preventDefault();
    if (form.dataset.tfForm === "path") {
      const value = String(form.elements.path?.value || "").trim();
      state.editingPath = false;
      void listRemote(value || "/");
      return;
    }
    if (form.dataset.tfForm === "pdf-page") {
      setPdfPage(form.elements.page?.value);
      return;
    }
    if (form.dataset.tfForm === "pdf-search") {
      const query = String(
        form.elements.pdfSearch?.value ??
        form.elements["pdf-search"]?.value ??
        state.pdfPreview.searchQuery ??
        ""
      ).trim();
      updatePdfSearchState(state.pdfPreview, query, {
        immediate: true,
        targetIndex: 0
      });
      return;
    }
    if (form.dataset.tfForm === "dialog") {
      void submitDialog(form);
    }
  }

  function handleInput(event) {
    const searchFilter = event.target.closest?.("[data-tf-search-filter]") ||
      (event.target.matches?.("[data-tf-search-filter]")
        ? event.target
        : null);
    if (searchFilter && state.searchRecursive) {
      changeRecursiveSearchFilter(
        searchFilter.dataset.tfSearchFilter,
        searchFilter.value
      );
      return;
    }
    const batchField = event.target.closest?.("[data-tf-batch-field]");
    if (batchField && state.dialog?.type === "batch-rename") {
      const field = String(batchField.dataset.tfBatchField || "");
      if (field === "mode") return;
      if (field === "start" || field === "padding") {
        state.dialog[field] = Number(batchField.value);
      } else {
        state.dialog[field] = String(batchField.value || "");
      }
      updateBatchRenamePreview();
      return;
    }
    if (event.target.matches?.('[data-tf-input="pdf-search"]')) {
      const query = String(event.target.value || "");
      updatePdfSearchState(state.pdfPreview, query);
      return;
    }
    if (event.target.matches?.('[data-tf-input="pdf-note"]')) {
      const session = state.pdfPreview;
      if (currentPdfSession(session)) {
        session.noteDraft = String(event.target.value || "").slice(0, PDF_NOTE_LIMIT);
      }
      return;
    }
    if (!event.target.matches?.('[data-tf-input="filter"]')) return;
    state.filter = String(event.target.value || "");
    if (state.searchRecursive) {
      scheduleRecursiveSearch();
      return;
    }
    scheduleFilterRender();
  }

  function handleChange(event) {
    const target = event.target;
    const searchFilter = target.closest?.("[data-tf-search-filter]") ||
      (target.matches?.("[data-tf-search-filter]") ? target : null);
    if (searchFilter && state.searchRecursive) {
      changeRecursiveSearchFilter(
        searchFilter.dataset.tfSearchFilter,
        searchFilter.value
      );
      return;
    }
    if (target.matches?.('[data-tf-input="pdf-note"]')) {
      const session = state.pdfPreview;
      if (!currentPdfSession(session)) return;
      session.noteDraft = String(target.value || "").slice(0, PDF_NOTE_LIMIT);
      if (session.activeAnnotationId) {
        updatePdfAnnotationNote(session.activeAnnotationId, session.noteDraft);
      }
      return;
    }
    if (target.matches?.("[data-office-page-select]")) {
      const current = state.preview;
      if (!current?.officeLayout) return;
      applyOfficePage(
        current,
        Number(target.value),
        "[data-office-page-select]"
      );
      return;
    }
    if (target.matches?.("[data-office-continuous-toggle]")) {
      const current = state.preview;
      if (!current?.officeLayout) return;
      applyOfficeContinuous(
        current,
        Boolean(target.checked),
        "[data-office-continuous-toggle]"
      );
      return;
    }
    if (target.closest?.("[data-tf-batch-field]") && state.dialog?.type === "batch-rename") {
      const field = String(target.dataset.tfBatchField || "");
      if (field === "mode") {
        state.dialog.mode = BATCH_RENAME_MODES.includes(target.value)
          ? target.value
          : "replace";
        state.dialogError = "";
        render();
        focusAfterFrame(focusDialogInput);
        return;
      }
      if (field === "caseSensitive") {
        state.dialog.caseSensitive = Boolean(target.checked);
        updateBatchRenamePreview();
        return;
      }
      if (field === "start" || field === "padding") {
        state.dialog[field] = Number(target.value);
      } else {
        state.dialog[field] = String(target.value || "");
      }
      updateBatchRenamePreview();
      return;
    }
    if (target.matches?.('[data-tf-input="transfer-priority"]')) {
      setTransferPriority(
        String(target.dataset.transferId || ""),
        target.value
      );
      return;
    }
    if (target.matches?.('[data-tf-input="transfer-policy"]')) {
      const value = String(target.value || "ask");
      state.transferPolicy = TRANSFER_POLICIES.includes(value) ? value : "ask";
      renderQueueUpdate(state.machineId);
      return;
    }
    if (target.matches?.('[data-tf-input="transfer-rate-limit"]')) {
      setTransferRateLimit(target.value);
      return;
    }
    if (target.matches?.('[data-tf-input="select-row"]')) {
      const path = normalizeRemotePath(target.dataset.path || "");
      if (!path) return;
      if (target.checked) state.selectedPaths.add(path);
      else state.selectedPaths.delete(path);
      updateSelectionUi();
      return;
    }
    if (target.matches?.('[data-tf-input="select-all"]')) {
      const entries = filteredEntries();
      entries.forEach((entry) => {
        if (target.checked) state.selectedPaths.add(entry.path);
        else state.selectedPaths.delete(entry.path);
      });
      updateSelectionUi();
    }
  }

  function handleKeydown(event) {
    if (event.key === "Escape" && state.rowMenu) {
      event.preventDefault();
      closeRowMenu();
      return true;
    }
    if (!state.root || !state.root.contains(event.target)) return false;
    const target = event.target;
    if (state.externalDialog && !event.isComposing) {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        if (!state.externalDialogLoading) closeExternalDialog();
        return true;
      }
      const option = target?.closest?.("[data-tf-external-app]");
      if (!state.externalDialogLoading &&
          option &&
          ["ArrowDown", "ArrowUp", "Home", "End", "Enter", " "].includes(event.key)) {
        const list = [...(state.root.querySelectorAll?.("[data-tf-external-app]") || [])];
        const index = list.indexOf(option);
        if (index >= 0) {
          let next = index;
          if (event.key === "ArrowDown") next = (index + 1) % list.length;
          if (event.key === "ArrowUp") next = (index - 1 + list.length) % list.length;
          if (event.key === "Home") next = 0;
          if (event.key === "End") next = list.length - 1;
          if (event.key === "ArrowDown" || event.key === "ArrowUp" ||
              event.key === "Home" || event.key === "End") {
            event.preventDefault();
            const id = list[next]?.dataset?.tfExternalApp || "default";
            const numericIndex = Number(list[next]?.dataset?.tfExternalIndex);
            state.externalDialog.selected = id;
            state.externalDialog.selectedIndex = Number.isInteger(numericIndex) ? numericIndex : next;
            render();
            focusExternalDialog();
            return true;
          }
          if (event.key === "Enter" || event.key === " ") {
            event.preventDefault();
            const id = option.dataset.tfExternalApp || "default";
            const numericIndex = Number(option.dataset.tfExternalIndex);
            state.externalDialog.selected = id;
            state.externalDialog.selectedIndex = Number.isInteger(numericIndex) ? numericIndex : index;
            render();
            focusExternalDialog();
            return true;
          }
        }
      }
      if (event.key === "Tab") {
        const dialog = state.root.querySelector(".tfiles-external-dialog, .tfiles-external-confirm");
        const focusable = dialog
          ? [...dialog.querySelectorAll("button:not([disabled])")].filter((element) => !element.hidden)
          : [];
        if (focusable.length) {
          const first = focusable[0];
          const last = focusable[focusable.length - 1];
          if (event.shiftKey && document.activeElement === first) {
            event.preventDefault();
            last.focus();
            return true;
          }
          if (!event.shiftKey && document.activeElement === last) {
            event.preventDefault();
            first.focus();
            return true;
          }
        }
      }
      return false;
    }
    const inPdfSearch = Boolean(
      target?.matches?.('[data-tf-input="pdf-search"]') ||
      target?.closest?.('[data-tf-input="pdf-search"]')
    );
    if (inPdfSearch &&
        ["Enter", "ArrowDown", "ArrowUp"].includes(event.key) &&
        !event.isComposing) {
      if (event.key === "Enter") {
        const query = String(target.value || "").trim();
        event.preventDefault();
        updatePdfSearchState(state.pdfPreview, query, {
          immediate: true,
          targetIndex: 0
        });
      } else {
        event.preventDefault();
        stepPdfSearch(event.key === "ArrowUp" ? -1 : 1);
      }
      return true;
    }
    if (inPdfSearch && event.key === "Escape" && !event.isComposing) {
      const query = String(target.value || "");
      if (query) {
        event.preventDefault();
        event.stopPropagation();
        updatePdfSearchState(state.pdfPreview, "", { immediate: true });
        return true;
      }
    }
    const officeTab = target?.closest?.(
      "[data-office-view-tab], [data-office-section-tab]"
    );
    if (officeTab &&
        ["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key) &&
        !event.isComposing) {
      const current = state.preview;
      if (!current) return false;
      const isViewTab = Boolean(
        officeTab.dataset &&
        Object.prototype.hasOwnProperty.call(officeTab.dataset, "officeViewTab")
      );
      event.preventDefault();
      event.stopPropagation?.();
      if (isViewTab) {
        const views = ["layout", "text"];
        const currentIndex = current.officeView === "text" ? 1 : 0;
        const next = event.key === "Home"
          ? 0
          : event.key === "End"
            ? views.length - 1
            : event.key === "ArrowLeft"
              ? Math.max(0, currentIndex - 1)
              : Math.min(views.length - 1, currentIndex + 1);
        current.officeView = views[next];
        render();
        focusAfterFrame(() => {
          state.root?.querySelector?.(
            `[data-office-view-tab][data-view="${current.officeView}"]`
          )?.focus?.();
        });
        return true;
      }
      const sections = current.officeLayout?.sections;
      if (!Array.isArray(sections) || !sections.length) return false;
      const currentIndex = Math.min(
        Math.max(0, Number(current.officeSection) || 0),
        sections.length - 1
      );
      const next = event.key === "Home"
        ? 0
        : event.key === "End"
          ? sections.length - 1
          : event.key === "ArrowLeft"
            ? (currentIndex - 1 + sections.length) % sections.length
            : (currentIndex + 1) % sections.length;
      current.officeSection = next;
      current.officePage = 0;
      current.officeView = "layout";
      render();
      focusAfterFrame(() => {
        state.root?.querySelector?.(
          `[data-office-section-tab][data-index="${next}"]`
        )?.focus?.();
      });
      return true;
    }
    if (!event.isComposing &&
        state.preview?.officeLayout &&
        state.preview.officeView !== "text" &&
        !state.preview.officeContinuous &&
        (event.key === "PageUp" || event.key === "PageDown")) {
      const interactive = Boolean(
        target?.matches?.("input, textarea, select, [contenteditable='true']") ||
        target?.closest?.("input, textarea, select, [contenteditable='true']")
      );
      if (!interactive) {
        const changed = stepOfficePage(
          state.preview,
          event.key === "PageUp" ? -1 : 1,
          "[data-office-pager]"
        );
        if (changed) {
          event.preventDefault();
          event.stopPropagation?.();
          return true;
        }
      }
    }
    if (event.key === "Escape" && !event.isComposing) {
      if (state.preview?.archive?.member) {
        event.preventDefault();
        event.stopPropagation();
        closeArchiveEntry();
        return true;
      }
      if (state.dialog) {
        event.preventDefault();
        event.stopPropagation();
        closeDialog();
        return true;
      }
      if (state.preview) {
        event.preventDefault();
        event.stopPropagation();
        closePreview();
        return true;
      }
      return false;
    }
    const editable = Boolean(
      target?.matches?.("input, textarea, select, [contenteditable='true']") ||
      target?.closest?.("input, textarea, select, [contenteditable='true']")
    );
    const inPreview = Boolean(target?.closest?.(".tfiles-preview"));
    const primary = (event.metaKey || event.ctrlKey) && !event.altKey;
    if (primary && event.shiftKey &&
        String(event.key || "").toLowerCase() === "e" &&
        !editable && !inPreview && !state.dialog && !state.externalDialog) {
      const candidates = selectedEntries().filter(canOpenExternal);
      if (candidates.length) {
        event.preventDefault();
        event.stopPropagation?.();
        void openExternalDialog(candidates);
        return true;
      }
    }
    if (primary && !editable && !inPreview && !state.dialog) {
      const key = String(event.key || "").toLowerCase();
      if (key === "c" && selectedEntries().length) {
        event.preventDefault();
        event.stopPropagation?.();
        copySelected();
        return true;
      }
      if (key === "x" && selectedEntries().length) {
        event.preventDefault();
        event.stopPropagation?.();
        cutSelected();
        return true;
      }
      if (key === "v" && currentClipboard()) {
        event.preventDefault();
        event.stopPropagation?.();
        void pasteClipboard();
        return true;
      }
      if (key === "a" && selectAllVisible()) {
        event.preventDefault();
        event.stopPropagation?.();
        return true;
      }
    }
    if (event.key !== "Tab" || !state.dialog) return false;
    const dialog = state.root.querySelector(".tfiles-dialog");
    const focusable = dialog
      ? [...dialog.querySelectorAll("button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled])")]
          .filter((element) => !element.hidden)
      : [];
    if (!focusable.length) return false;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
      return true;
    }
    if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
      return true;
    }
    return false;
  }

  function pdfStageFromTarget(target) {
    if (!target) return null;
    if (target.matches?.('[data-tf-region="pdf-stage"]')) return target;
    return target.closest?.('[data-tf-region="pdf-stage"]') || null;
  }

  function handlePdfStagePointerDown(event) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session) ||
        session.phase !== "ready" ||
        session.view !== "pages" ||
        !session.pagePlan) {
      return;
    }
    if (event.button !== undefined && event.button !== 0) return;
    if (event.target?.closest?.("[data-tf-action], button, input, textarea, select")) {
      session.stagePointer = null;
      return;
    }
    const stage = pdfStageFromTarget(event.target);
    if (!stage) return;
    session.stagePointer = {
      x: Number(event.clientX),
      y: Number(event.clientY),
      pageNumber: session.pageNumber
    };
  }

  function handlePdfStageMouseUp(event) {
    const session = state.pdfPreview;
    const pointer = session?.stagePointer;
    session.stagePointer = null;
    if (!pointer ||
        !currentPdfSession(session) ||
        session.phase !== "ready" ||
        session.view !== "pages" ||
        pointer.pageNumber !== session.pageNumber) {
      return;
    }
    const moved = Math.hypot(
      Number(event.clientX) - pointer.x,
      Number(event.clientY) - pointer.y
    );
    if (moved < 3) return;
    const selection = window.getSelection?.() || document.getSelection?.();
    if (selection && pdfSelectionText(selection)) {
      capturePdfSelection();
    }
  }

  function handlePdfStageClick(event) {
    if (event.target?.closest?.(
      "[data-tf-action], button, input, textarea, select, form, .tfiles-pdf-sidebar"
    )) {
      return;
    }
    const session = state.pdfPreview;
    if (!currentPdfSession(session) ||
        session.phase !== "ready" ||
        session.view !== "pages" ||
        !session.pagePlan) {
      return;
    }
    const stage = pdfStageFromTarget(event.target);
    if (!stage) return;
    const selection = window.getSelection?.() || document.getSelection?.();
    if (selection && pdfSelectionText(selection)) {
      capturePdfSelection();
      return;
    }
    const pointer = session.stagePointer;
    const clientX = Number.isFinite(Number(event.clientX))
      ? Number(event.clientX)
      : pointer?.x;
    const clientY = Number.isFinite(Number(event.clientY))
      ? Number(event.clientY)
      : pointer?.y;
    if (!Number.isFinite(clientX) || !Number.isFinite(clientY)) return;
    const point = pdfStagePointToPageFraction(
      stage,
      session.pagePlan,
      clientX,
      clientY
    );
    if (!point) return;
    const width = 0.42;
    const height = 0.065;
    const rect = normalizePdfRect({
      x: Math.min(1 - width, Math.max(0, point.x - width / 2)),
      y: Math.min(1 - height, Math.max(0, point.y - height / 2)),
      width,
      height
    });
    session.selectionPreview = normalizePdfAnnotation({
      type: "highlight",
      pageNumber: session.pageNumber,
      rect
    }, session.annotations.length, session.pageCount);
    session.activeAnnotationId = "";
    session.sidebar = "annotations";
    session.sidebarVisible = true;
    session.noteStatus = t(
      `已选择第 ${session.pageNumber} 页坐标区域`,
      `Selected a page-coordinate area on page ${session.pageNumber}`
    );
    render();
  }

  function handlePdfStageKeydown(event) {
    const session = state.pdfPreview;
    if (!currentPdfSession(session) ||
        session.phase !== "ready" ||
        session.view !== "pages") {
      return false;
    }
    const target = event.target;
    const withinPreview = Boolean(target?.closest?.(".tfiles-pdf-shell"));
    const primary = (event.metaKey || event.ctrlKey) && !event.altKey;
    if (withinPreview && primary &&
        String(event.key || "").toLowerCase() === "f" &&
        !event.isComposing) {
      const input = state.root?.querySelector?.('[data-tf-input="pdf-search"]');
      if (input) {
        event.preventDefault();
        event.stopPropagation?.();
        input.focus?.();
        input.select?.();
        return true;
      }
    }
    const stage = pdfStageFromTarget(target);
    if (!stage || target !== stage || event.metaKey || event.ctrlKey || event.altKey) {
      return false;
    }
    const key = String(event.key || "").toLowerCase();
    if (key === "b") {
      event.preventDefault();
      togglePdfBookmark(session.pageNumber);
      return true;
    }
    if (key === "n") {
      event.preventDefault();
      const plan = session.pagePlan;
      if (!plan) return true;
      const snapshot = session.selectionPreview;
      if (!snapshot || snapshot.pageNumber !== session.pageNumber) {
        const rect = normalizePdfRect({
          x: 0.38,
          y: 0.18,
          width: 0.24,
          height: 0.08
        });
        session.selectionPreview = normalizePdfAnnotation({
          type: "note",
          pageNumber: session.pageNumber,
          rect
        }, session.annotations.length, session.pageCount);
      }
      addPdfAnnotation({ type: "note" });
      return true;
    }
    if (key === "h") {
      event.preventDefault();
      capturePdfSelection();
      return true;
    }
    if (key === "arrowleft" || key === "pageup") {
      event.preventDefault();
      stepPdfPage(-1);
      return true;
    }
    if (key === "arrowright" || key === "pagedown") {
      event.preventDefault();
      stepPdfPage(1);
      return true;
    }
    return false;
  }

  function mount(root, options = {}) {
    if (!root) return false;
    if (state.root === root && state.bound) {
      state.hooks = { ...state.hooks, ...options };
      return true;
    }
    if (state.root && state.bound) {
      state.root.removeEventListener("click", handleClick);
      state.root.removeEventListener("submit", handleSubmit);
      state.root.removeEventListener("input", handleInput);
      state.root.removeEventListener("change", handleChange);
      state.root.removeEventListener("keydown", handleKeydown);
      state.root.removeEventListener("contextmenu", handleContextMenu);
      state.root.removeEventListener("pointerdown", handlePdfStagePointerDown);
      state.root.removeEventListener("click", handlePdfStageClick);
      state.root.removeEventListener("keydown", handlePdfStageKeydown);
      window.removeEventListener?.("mouseup", handlePdfStageMouseUp);
    }
    state.root = root;
    state.hooks = { ...options };
    root.addEventListener("click", handleClick);
    root.addEventListener("contextmenu", handleContextMenu);
    root.addEventListener("submit", handleSubmit);
    root.addEventListener("input", handleInput);
    root.addEventListener("change", handleChange);
    root.addEventListener("keydown", handleKeydown);
    root.addEventListener("pointerdown", handlePdfStagePointerDown);
    root.addEventListener("click", handlePdfStageClick);
    root.addEventListener("keydown", handlePdfStageKeydown);
    window.addEventListener?.("mouseup", handlePdfStageMouseUp);
    state.bound = true;
    if (!state.transferRateLimitLoaded) {
      state.transferRateLimitKbps = loadTransferRateLimit();
      state.transferRateLimitLoaded = true;
    }
    render();
    return true;
  }

  function resetMachine(machine, options = {}) {
    closeRowMenu();
    cancelOverwriteRequests();
    clearSearchDebounce();
    if (state.filterDebounceTimer) {
      clearTimeout(state.filterDebounceTimer);
      state.filterDebounceTimer = null;
    }
    if (state.searchAbortController) {
      try {
        state.searchAbortController.abort();
      } catch {}
      state.searchAbortController = null;
    }
    state.generation += 1;
    state.listRequest += 1;
    state.operationToken += 1;
    state.searchRequest += 1;
    state.machine = machine || null;
    state.machineId = machine?.id || "";
    if (machine?.id) registerTransferMachine(machine);
    state.currentPath = normalizeRemotePath(options.path || "/");
    state.entries = [];
    state.cache = new Map();
    state.expanded = new Set(["/"]);
    state.treeErrors = new Map();
    state.treeLoading = new Set();
    state.loadingPath = "";
    state.listError = "";
    state.filter = "";
    state.editingPath = false;
    state.searchRecursive = false;
    state.searchQuery = "";
    state.searchType = "all";
    state.searchMinSizeKb = "";
    state.searchMaxSizeKb = "";
    state.searchModifiedWithinDays = 0;
    state.searchResults = [];
    state.searchLoading = false;
    state.searchError = "";
    state.searchWarning = "";
    state.searchCancelled = false;
    state.searchLimited = false;
    state.sortKey = "name";
    state.sortDir = "asc";
    state.favorites = new Set();
    state.recent = [];
    state.clipboard = null;
    state.selectedPath = "";
    state.selectedPaths = new Set();
    releasePdfPreview();
    state.preview = null;
    state.previewRequest += 1;
    state.archivePreviewRequest += 1;
    state.archiveEntryRequest += 1;
    state.propertiesRequest += 1;
    state.busy = "";
    state.busyLabel = "";
    state.transferPartials = [];
    state.transferPartialsLoading = false;
    state.transferPartialsLoaded = false;
    state.dialog = null;
    state.dialogError = "";
    state.dialogLoading = false;
    resetExternalDialog();
    if (state.machineId) {
      loadNavigationState(state.machineId);
      state.clipboard = clipboardForMachine(state.machineId);
    }
  }

  function show(machine, options = {}) {
    if (!state.root || !machine?.id) return false;
    const changed = state.machineId !== machine.id;
    if (changed) {
      resetMachine(machine, options);
    } else {
      state.machine = machine;
      registerTransferMachine(machine);
    }
    render();
    const current = normalizeRemotePath(state.currentPath || "/");
    if (changed || (!state.cache.has(current) && !state.loadingPath)) {
      void listRemote(current, {
        fallbackRoot: changed && options.fallbackRoot === true
      });
    }
    if (changed || !state.transferPartialsLoaded) {
      void refreshTransferPartials(machine.id);
    }
    return true;
  }

  function clearMachine(machineId) {
    const id = String(machineId || "").trim();
    if (!id) return;
    const queue = transferQueues.get(id);
    let transferChanged = false;
    if (queue) {
      queue.items.forEach((item) => {
        if (item.status === "queued") {
          item.status = "cancelled";
          item.error = t("节点已删除", "Node removed");
          item.finishedAt = Date.now();
          recordTransferEvent(queue, item);
        }
      });
      transferQueues.delete(id);
      transferChanged = true;
    }
    transferMachines.delete(id);
    fileClipboards.delete(id);
    if (externalQueueController) {
      void externalQueueController.clearMachine(id).catch(() => {});
    }
    try {
      window.localStorage?.removeItem(navigationStorageKey(id));
    } catch {}
    if (transferChanged) emitTransferCenterChange();
    if (state.machineId === id) {
      resetMachine(null);
      render();
    }
  }

  function getTransferQueue(machineId = state.machineId) {
    return queueForMachine(machineId);
  }

  function waitForTransfersIdle(machineId = state.machineId) {
    return new Promise((resolve) => {
      const check = () => {
        const queue = transferQueues.get(String(machineId || ""));
        const active = queue?.items.some((item) =>
          item.status === "queued" || item.status === "running"
        );
        if (!active) {
          resolve();
          return;
        }
        setTimeout(check, 5);
      };
      check();
    });
  }

  window.OrbitTerminalFiles = {
    mount,
    show,
    render,
    listRemote,
    searchRecursive,
    toggleRecursiveSearch,
    cancelRecursiveSearch,
    retryRecursiveSearch,
    exportRecursiveSearch,
    buildSearchExportContent,
    searchFiltersPayload,
    openSearchResult,
    openPreview,
    closePreview,
    setPdfPreviewView,
    setPdfPage,
    stepPdfPage,
    setPdfZoom,
    stepPdfZoom,
    fitPdfWidth,
    decodePdfReadBytes,
    pdfRenderPlan,
    pdfErrorKind,
    nextPdfZoom,
    normalizePdfPageNumber,
    pdfBytesFingerprint,
    pdfAnnotationStorageKeys,
    normalizePdfRect,
    normalizePdfAnnotation,
    normalizePdfStore,
    loadPdfAnnotationStore,
    persistPdfAnnotationStore,
    pdfAnnotationDisplayRect,
    pdfStagePointToPageFraction,
    pdfSelectionToPageRect,
    findPdfSearchMatches,
    splitPdfTextIntoPages,
    updatePdfSearchState,
    stepPdfSearch,
    capturePdfSelection,
    addPdfAnnotation,
    updatePdfAnnotationNote,
    removePdfAnnotation,
    clearPdfAnnotations,
    togglePdfBookmark,
    removePdfBookmark,
    jumpToPdfBookmark,
    pdfAnnotationJson,
    uploadToCurrent,
    uploadFolderToCurrent,
    downloadEntry,
    downloadSelected,
    downloadSelectedArchive,
    downloadEntryArchive,
    openArchiveDialog,
    openBatchRenameDialog,
    openExtractDialog,
    openUrlDownloadDialog,
    openProperties,
    submitDialog,
    closeDialog,
    moveToTrash: moveEntriesToTrash,
    setSort,
    toggleFavorite: toggleFavoritePath,
    removeFavorite: removeFavoritePath,
    clearRecent: clearRecentPaths,
    copySelected,
    cutSelected,
    pasteClipboard,
    clearClipboard,
    clearSelection,
    selectAllVisible,
    enqueueUploads,
    getTransferQueue,
    waitForTransfersIdle,
    cancelTransfer: cancelQueuedTransfer,
    retryTransfer,
    setTransferPriority,
    removeTransfer,
    clearFinishedTransfers,
    getExternalQueue: () => ensureExternalQueue(),
    getTransferCenterSnapshot,
    refreshTransferCenter,
    retryTransferItem,
    cancelTransferItem,
    dismissTransferEvent,
    subscribeTransferCenter,
    resolveOverwriteDialog: settleOverwrite,
    reset: resetMachine,
    clearMachine,
    refresh: () => listRemote(state.currentPath, { keepFilter: true }),
    handleInput,
    handleKeydown,
    permissionsToMode,
    navigationStorageKey,
    normalizeTransferPriority,
    TRANSFER_PROGRESS_POLL_MS,
    normalizeRemotePath,
    joinRemotePath,
    parentRemotePath,
    baseNameRemotePath,
    isArchiveName,
    isPdfFile,
    isDocxFile,
    isSpreadsheetFile,
    isPresentationFile,
    isOfficeFile,
    isAudioFile,
    isVideoFile,
    previewMediaMime,
    loadArchivePreview,
    loadArchiveEntry,
    closeArchiveEntry,
    renderArchivePreview,
    renderArchiveMemberPreview,
    archiveEntryPreviewable,
    decodeBase64Bytes,
    formatHexDump,
    buildBatchRenamePlan,
    defaultArchiveName,
    propertyTypeLabel,
    get state() {
      return state;
    }
  };
})();
