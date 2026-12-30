const { contextBridge, ipcRenderer, webFrame } = require("electron");

contextBridge.exposeInMainWorld("__orbitdeskConsumeLegacyStorage", () => {
  try {
    return ipcRenderer.sendSync("orbit:legacy-storage-get") || {};
  } catch {
    return {};
  }
});

function lockZoomAndReload() {
  const defaultZoomFactor = process.platform === "win32" ? 1.1 : 1;
  const applyZoomLock = () => {
    webFrame?.setVisualZoomLevelLimits?.(1, 1);
    webFrame?.setZoomFactor?.(defaultZoomFactor);
  };
  const isReload = (event) => {
    const key = String(event.key || "").toLowerCase();
    return key === "f5" || ((event.metaKey || event.ctrlKey) && key === "r");
  };
  const isZoomKey = (event) => {
    if (!(event.metaKey || event.ctrlKey)) return false;
    const key = String(event.key || "").toLowerCase();
    return ["=", "+", "-", "_", "0"].includes(key);
  };
  window.addEventListener("keydown", (event) => {
    const terminalFocused = Boolean(
      document.activeElement?.closest?.("#terminal-root")
    );
    if (!isReload(event) && (!isZoomKey(event) || terminalFocused)) return;
    event.preventDefault();
    event.stopPropagation();
    applyZoomLock();
  }, true);
  window.addEventListener("wheel", (event) => {
    if (!(event.metaKey || event.ctrlKey)) return;
    event.preventDefault();
    applyZoomLock();
  }, { capture: true, passive: false });
  applyZoomLock();
}

lockZoomAndReload();

contextBridge.exposeInMainWorld("orbit", {
  getAppInfo: () => ipcRenderer.invoke("orbit:app-info"),
  checkForUpdates: () => ipcRenderer.invoke("orbit:updates:check"),
  openExternalUrl: (url) => ipcRenderer.invoke("orbit:open-external-url", url),
  clipboardRead: () => ipcRenderer.invoke("orbit:clipboard-read"),
  clipboardWrite: (text) => ipcRenderer.invoke("orbit:clipboard-write", String(text ?? "")),
  lookupIpLocation: (ip) => ipcRenderer.invoke("orbit:ip-location", String(ip ?? "")),
  getServiceStatus: () => ipcRenderer.invoke("orbit:service-status"),
  startService: (port) => ipcRenderer.invoke("orbit:service-start", port),
  stopService: () => ipcRenderer.invoke("orbit:service-stop"),
  pickFile: (options) => ipcRenderer.invoke("orbit:file-pick", options),
  pickFiles: (options) => ipcRenderer.invoke("orbit:files-pick", options),
  pickUploadFolder: (options) => ipcRenderer.invoke("orbit:upload-folder-pick", options),
  chooseDirectory: (options) => ipcRenderer.invoke("orbit:directory-pick", options),
  prepareDownloadTargets: (options) => ipcRenderer.invoke("orbit:prepare-downloads", options),
  chooseSavePath: (options) => ipcRenderer.invoke("orbit:save-path", options),
  readLocalFile: (filePath) => ipcRenderer.invoke("orbit:file-read", filePath),
  showItemInFolder: (itemPath) => ipcRenderer.invoke("orbit:show-item", itemPath),
  listExternalApps: () => ipcRenderer.invoke("orbit:external-apps").catch(() => ({ ok: true, apps: [] })),
  prepareExternalCache: (payload) => ipcRenderer.invoke("orbit:external-cache-prepare", {
    machineId: payload?.machineId,
    remotePath: payload?.remotePath,
    name: payload?.name
  }),
  inspectExternalCache: (payload) => ipcRenderer.invoke("orbit:external-cache-snapshot", {
    sessionId: payload?.sessionId,
    remotePath: payload?.remotePath,
    machineId: payload?.machineId
  }),
  discardExternalCache: (payload) => ipcRenderer.invoke("orbit:external-cache-discard", {
    sessionId: payload?.sessionId,
    remotePath: payload?.remotePath,
    machineId: payload?.machineId
  }),
  openExternalFile: (payload) => ipcRenderer.invoke("orbit:external-file-open", {
    localPath: payload?.localPath,
    remotePath: payload?.remotePath,
    machineId: payload?.machineId,
    sessionId: payload?.sessionId,
    name: payload?.name,
    executable: payload?.executable,
    remoteMtime: payload?.remoteMtime
  }),
  readExternalFileForUpload: (payload) => ipcRenderer.invoke(
    "orbit:external-file-read",
    {
      sessionId: payload?.sessionId,
      remotePath: payload?.remotePath,
      machineId: payload?.machineId,
      sha256: payload?.sha256,
      remoteMtime: payload?.remoteMtime
    }
  ),
  commitExternalFile: (payload) => ipcRenderer.invoke(
    "orbit:external-file-commit",
    {
      sessionId: payload?.sessionId,
      remotePath: payload?.remotePath,
      machineId: payload?.machineId,
      sha256: payload?.sha256,
      remoteMtime: payload?.remoteMtime
    }
  ),
  beginExternalUpload: (payload) => ipcRenderer.invoke(
    "orbit:external-upload-begin",
    {
      sessionId: payload?.sessionId,
      machineId: payload?.machineId,
      remotePath: payload?.remotePath,
      uploadId: payload?.uploadId,
      chunkSize: payload?.chunkSize
    }
  ),
  appendExternalUploadChunk: (payload) => ipcRenderer.invoke(
    "orbit:external-upload-chunk",
    {
      sessionId: payload?.sessionId,
      machineId: payload?.machineId,
      remotePath: payload?.remotePath,
      uploadId: payload?.uploadId,
      offset: payload?.offset
    }
  ),
  inspectExternalUpload: (payload) => ipcRenderer.invoke(
    "orbit:external-upload-status",
    {
      sessionId: payload?.sessionId,
      machineId: payload?.machineId,
      remotePath: payload?.remotePath,
      uploadId: payload?.uploadId
    }
  ),
  finishExternalUpload: (payload) => ipcRenderer.invoke(
    "orbit:external-upload-finish",
    {
      sessionId: payload?.sessionId,
      machineId: payload?.machineId,
      remotePath: payload?.remotePath,
      uploadId: payload?.uploadId
    }
  ),
  cancelExternalUpload: (payload) => ipcRenderer.invoke(
    "orbit:external-upload-cancel",
    {
      sessionId: payload?.sessionId,
      machineId: payload?.machineId,
      remotePath: payload?.remotePath,
      uploadId: payload?.uploadId
    }
  ),
  minimize: () => ipcRenderer.invoke("orbit:window-minimize"),
  toggleMaximize: () => ipcRenderer.invoke("orbit:window-toggle-maximize"),
  close: () => ipcRenderer.invoke("orbit:window-close"),
  browser: {
    open: (payload) => ipcRenderer.invoke("orbit:browser-open", payload),
    openExternal: (payload) => ipcRenderer.invoke("orbit:browser-open-external", payload),
    externalInfo: () => ipcRenderer.invoke("orbit:browser-external-info"),
    close: (machineId) => ipcRenderer.invoke("orbit:browser-close", { machineId }),
    list: () => ipcRenderer.invoke("orbit:browser-list"),
    onExternalEvent: (callback) => {
      if (typeof callback !== "function") return () => {};
      const listener = (_event, payload) => callback(payload);
      ipcRenderer.on("orbit:external-browser-event", listener);
      return () => ipcRenderer.removeListener("orbit:external-browser-event", listener);
    }
  },
  tunnels: {
    start: (payload) => ipcRenderer.invoke("orbit:tunnel-start", payload),
    stop: (id) => ipcRenderer.invoke("orbit:tunnel-stop", { id }),
    list: () => ipcRenderer.invoke("orbit:tunnel-list")
  },
  backups: {
    export: (payload) => ipcRenderer.invoke("orbit:backup-export", {
      password: payload?.password
    }),
    import: (payload) => ipcRenderer.invoke("orbit:backup-import", {
      password: payload?.password
    }),
    listSnapshots: () => ipcRenderer.invoke("orbit:backup-snapshots-list"),
    exportSnapshot: (payload) => ipcRenderer.invoke("orbit:backup-snapshots-export", {
      id: payload?.id
    }),
    deleteSnapshot: (payload) => ipcRenderer.invoke("orbit:backup-snapshots-delete", {
      id: payload?.id
    }),
    restoreSnapshot: (payload) => ipcRenderer.invoke("orbit:backup-snapshots-restore", {
      id: payload?.id,
      password: payload?.password
    }),
    getPolicy: () => ipcRenderer.invoke("orbit:backup-snapshots-policy-get"),
    setPolicy: (payload) => ipcRenderer.invoke("orbit:backup-snapshots-policy-set", {
      retentionCount: payload?.retentionCount,
      capacityBytes: payload?.capacityBytes,
      capacityCount: payload?.capacityCount
    }),
    pruneSnapshots: (payload) => ipcRenderer.invoke("orbit:backup-snapshots-prune", {
      retentionCount: payload?.retentionCount
    })
  },
  notifications: {
    show: (payload) => ipcRenderer.invoke("orbit:notification-show", {
      title: payload?.title,
      body: payload?.body,
      silent: payload?.silent === true
    })
  },
  components: {
    getStatus: () => ipcRenderer.invoke("orbit:components-status"),
    verifyInstalled: (payload = {}) => ipcRenderer.invoke("orbit:components-verify", {
      key: payload?.key
    }),
    importManifest: () => ipcRenderer.invoke("orbit:components-import-manifest"),
    listTrustedKeys: () => ipcRenderer.invoke("orbit:components-trusted-keys"),
    addTrustedKey: () => ipcRenderer.invoke("orbit:components-add-trusted-key"),
    removeTrustedKey: (keyId) => ipcRenderer.invoke(
      "orbit:components-remove-trusted-key",
      { keyId }
    ),
    listRevocations: () => ipcRenderer.invoke("orbit:components-revocations"),
    addRevocation: (payload = {}) => ipcRenderer.invoke(
      "orbit:components-add-revocation",
      {
        keyId: payload?.keyId,
        manifestHash: payload?.manifestHash,
        reason: payload?.reason,
        expiresAt: payload?.expiresAt
      }
    ),
    removeRevocation: (payload = {}) => ipcRenderer.invoke(
      "orbit:components-remove-revocation",
      {
        keyId: payload?.keyId,
        manifestHash: payload?.manifestHash
      }
    ),
    install: (payload) => ipcRenderer.invoke("orbit:components-install", payload),
    rollback: (key) => ipcRenderer.invoke("orbit:components-rollback", { key }),
    remove: (key) => ipcRenderer.invoke("orbit:components-remove", { key }),
    openFolder: () => ipcRenderer.invoke("orbit:components-open-folder")
  },
  terminal: {
    openTerminal: (machineId, cols, rows, sessionId, options = {}) =>
      ipcRenderer.invoke("orbit:terminal-open", {
        machineId,
        cols,
        rows,
        sessionId,
        containerId: options?.containerId
      }),
    sendTerminalInput: (sessionId, data) =>
      ipcRenderer.send("orbit:terminal-input", sessionId, data),
    resizeTerminal: (sessionId, cols, rows) =>
      ipcRenderer.send("orbit:terminal-resize", sessionId, cols, rows),
    ackTerminal: (sessionId, bytes) =>
      ipcRenderer.send("orbit:terminal-ack", sessionId, bytes),
    closeTerminal: (sessionId) =>
      ipcRenderer.invoke("orbit:terminal-close", sessionId),
    onTerminalData: (callback) => {
      if (typeof callback !== "function") return () => {};
      const listener = (_event, message) => callback(message);
      ipcRenderer.on("orbit:terminal-event", listener);
      return () => ipcRenderer.removeListener("orbit:terminal-event", listener);
    }
  }
});
