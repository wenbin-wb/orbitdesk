(function () {
  const service = {
    running: false,
    gmPort: 0,
    multiPort: 0,
    browserPort: 0,
    defaultPort: 21789,
    token: ""
  };
  const DEFAULT_REQUEST_TIMEOUT_MS = 30 * 1000;
  const DEFAULT_STREAM_IDLE_TIMEOUT_MS = 120 * 1000;
  const LONG_RUNNING_ROUTE_TIMEOUTS = [
    [/^\/node\/files\/(?:upload|uploadBase64|download|transferPartials|archive|extract|uploadUrl|search)/, 10 * 60 * 1000],
    [/^\/node\/(?:execute|import|script)/, 10 * 60 * 1000],
    [/^\/node\/system\/(?:networkTest|logs|overview|storage|containerBatch|containerAction|composeSchedules\/runNow|composeSnapshot(?:Create|Restore)|networkConfig\/apply|serviceAction)/, 2 * 60 * 1000],
    [/^\/api\/gmai\/tool_call/, 2 * 60 * 1000],
    [/^\/node\//, 2 * 60 * 1000],
    [/^\/tunnel\//, 60 * 1000]
  ];

  function resolveRequestTimeout(path, options = {}) {
    const requested = Number(options.timeoutMs);
    if (Number.isFinite(requested) && requested > 0) return requested;
    if (requested === 0) return 0;
    const route = String(path || "");
    for (const [pattern, timeoutMs] of LONG_RUNNING_ROUTE_TIMEOUTS) {
      if (pattern.test(route)) return timeoutMs;
    }
    return DEFAULT_REQUEST_TIMEOUT_MS;
  }

  function normalizeStatus(raw) {
    const value = raw || {};
    const running = typeof value.running === "boolean"
      ? value.running
      : Boolean(value.gmServerStatus && value.gmPort);
    return {
      running,
      gmPort: Number(value.gmPort || 0),
      multiPort: Number(value.multiPort || 0),
      browserPort: Number(value.browserPort || 0),
      token: String(
        value.accessToken ||
        value.token ||
        (running ? service.token : "") ||
        ""
      ),
      defaultPort: Number(
        value.defaultPort ||
        value.requestedPort ||
        value.gmPort ||
        service.defaultPort ||
        21789
      )
    };
  }

  function requireBridge() {
    if (!window.orbit) {
      throw new Error("桌面桥接不可用");
    }
    return window.orbit;
  }

  function updateService(raw) {
    Object.assign(service, normalizeStatus(raw));
    return { ...service };
  }

  async function refreshStatus() {
    const status = await requireBridge().getServiceStatus();
    return updateService(status);
  }

  async function startService(port) {
    const status = await requireBridge().startService(
      Number(port || service.defaultPort || service.gmPort || 21789)
    );
    return updateService(status);
  }

  async function stopService() {
    const status = await requireBridge().stopService();
    return updateService(status);
  }

  async function request(base, path, payload, method, options = {}) {
    if (!base) {
      const error = new Error("应用后台服务尚未启动");
      error.code = "SERVICE_OFFLINE";
      throw error;
    }
    const url = `${base}${path}`;
    const timeoutMs = resolveRequestTimeout(path, options);
    const controller = new AbortController();
    let timedOut = false;
    let timer = null;
    const onUserAbort = () => {
      try {
        controller.abort();
      } catch {}
    };
    if (options.signal) {
      if (options.signal.aborted) controller.abort();
      else options.signal.addEventListener("abort", onUserAbort, { once: true });
    }
    if (timeoutMs > 0) {
      timer = setTimeout(() => {
        timedOut = true;
        try {
          controller.abort();
        } catch {}
      }, timeoutMs);
    }
    const fetchOptions = {
      method,
      headers: {
        Accept: "application/json"
      },
      cache: "no-store",
      signal: controller.signal
    };
    if (method !== "GET") {
      fetchOptions.headers["Content-Type"] = "application/json";
      fetchOptions.body = JSON.stringify(payload ?? {});
    }
    if (service.token) {
      fetchOptions.headers["X-Orbit-Token"] = service.token;
    }
    try {
      const response = await fetch(url, fetchOptions);
      const text = await response.text();
      let parsed;
      try {
        parsed = text ? JSON.parse(text) : {};
      } catch {
        throw new Error(`服务返回了无效数据 (${response.status})`);
      }
      if (!response.ok) {
        throw new Error(parsed.msg || parsed.message || `请求失败 (${response.status})`);
      }
      if (parsed.code !== undefined &&
          parsed.code !== 0 &&
          parsed.code !== 200 &&
          parsed.code !== 201) {
        throw new Error(parsed.msg || parsed.message || "请求失败");
      }
      return parsed.data;
    } catch (error) {
      if (timedOut) {
        const timeoutError = new Error(
          `请求超时（${Math.round(timeoutMs / 1000)} 秒）`
        );
        timeoutError.code = "REQUEST_TIMEOUT";
        timeoutError.timeoutMs = timeoutMs;
        throw timeoutError;
      }
      if (options.signal?.aborted) {
        const cancelled = new Error("请求已取消");
        cancelled.name = "AbortError";
        cancelled.code = "REQUEST_CANCELLED";
        throw cancelled;
      }
      throw error;
    } finally {
      if (timer) clearTimeout(timer);
      options.signal?.removeEventListener?.("abort", onUserAbort);
    }
  }

  function gmBase() {
    return service.running && service.gmPort
      ? `http://127.0.0.1:${service.gmPort}`
      : "";
  }

  function multiBase() {
    return service.running && service.multiPort
      ? `http://127.0.0.1:${service.multiPort}`
      : "";
  }

  function gmGet(path, options = {}) {
    return request(gmBase(), path, undefined, "GET", options);
  }

  function gmPost(path, payload = {}, options = {}) {
    return request(gmBase(), path, payload, "POST", options);
  }

  async function gmStream(path, payload = {}, options = {}) {
    const base = gmBase();
    if (!base) {
      const error = new Error("应用后台服务尚未启动");
      error.code = "SERVICE_OFFLINE";
      throw error;
    }
    const headers = {
      Accept: "text/event-stream, application/json",
      "Content-Type": "application/json"
    };
    if (service.token) headers["X-Orbit-Token"] = service.token;
    const rawTimeout = options.timeoutMs;
    const requestedTimeout = typeof rawTimeout === "number"
      ? rawTimeout
      : (typeof rawTimeout === "string" && rawTimeout.trim() !== ""
        ? Number(rawTimeout)
        : Number.NaN);
    const idleTimeoutMs = Number.isFinite(requestedTimeout) && requestedTimeout >= 0
      ? requestedTimeout
      : DEFAULT_STREAM_IDLE_TIMEOUT_MS;
    const controller = new AbortController();
    let timedOut = false;
    let idleTimer = null;
    const onUserAbort = () => {
      try {
        controller.abort();
      } catch {}
    };
    if (options.signal) {
      if (options.signal.aborted) controller.abort();
      else options.signal.addEventListener("abort", onUserAbort, { once: true });
    }
    const resetIdleTimer = () => {
      if (idleTimer) {
        clearTimeout(idleTimer);
        idleTimer = null;
      }
      if (idleTimeoutMs <= 0) return;
      idleTimer = setTimeout(() => {
        timedOut = true;
        try {
          controller.abort();
        } catch {}
      }, idleTimeoutMs);
    };
    const cleanupStream = () => {
      if (idleTimer) {
        clearTimeout(idleTimer);
        idleTimer = null;
      }
      options.signal?.removeEventListener?.("abort", onUserAbort);
    };
    resetIdleTimer();
    let response;
    try {
      response = await fetch(`${base}${path}`, {
        method: "POST",
        headers,
        cache: "no-store",
        body: JSON.stringify(payload ?? {}),
        signal: controller.signal
      });
    } catch (error) {
      cleanupStream();
      if (timedOut) {
        const timeoutError = new Error("模型服务响应超时");
        timeoutError.code = "AI_TIMEOUT";
        throw timeoutError;
      }
      if (options.signal?.aborted || error?.name === "AbortError") {
        const cancelled = new Error("已停止生成");
        cancelled.name = "AbortError";
        cancelled.code = "AI_CANCELLED";
        throw cancelled;
      }
      throw error;
    }
    if (!response.ok) {
      cleanupStream();
      let parsed = null;
      try {
        const text = await response.text();
        parsed = text ? JSON.parse(text) : null;
      } catch {}
      const error = new Error(
        parsed?.msg || parsed?.message || `请求失败 (${response.status})`
      );
      error.code = parsed?.code || "AI_HTTP";
      throw error;
    }
    const contentType = String(response.headers?.get("content-type") || "").toLowerCase();
    if (!contentType.includes("text/event-stream") || typeof response.body?.getReader !== "function") {
      try {
        const text = await response.text();
        let parsed;
        try {
          parsed = text ? JSON.parse(text) : {};
        } catch {
          throw new Error(`服务返回了无效数据 (${response.status})`);
        }
        if (parsed.code !== undefined &&
            parsed.code !== 0 &&
            parsed.code !== 200 &&
            parsed.code !== 201) {
          throw new Error(parsed.msg || parsed.message || "请求失败");
        }
        return parsed.data;
      } finally {
        cleanupStream();
      }
    }
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let buffer = "";
    let content = "";
    let reasoning = "";
    let finalResult = null;
    const consumeFrame = (frame) => {
      const dataLines = String(frame || "")
        .split(/\r?\n/)
        .filter((line) => line.startsWith("data:"))
        .map((line) => line.slice(5).replace(/^ /, ""));
      if (!dataLines.length) return;
      const rawData = dataLines.join("\n").trim();
      if (!rawData || rawData === "[DONE]") return;
      let event;
      try {
        event = JSON.parse(rawData);
      } catch {
        return;
      }
      if (event.type === "error") {
        const error = new Error(event.message || "模型服务流式请求失败");
        error.code = event.code || "AI_STREAM_FAILED";
        throw error;
      }
      if (event.type === "delta") {
        const nextContent = String(event.content || "");
        const nextReasoning = String(event.reasoning || "");
        content += nextContent;
        reasoning += nextReasoning;
        options.onDelta?.({
          content: nextContent,
          reasoning: nextReasoning
        });
        return;
      }
      if (event.type === "done") {
        finalResult = {
          ...event,
          content: String(event.content ?? content),
          reasoning: String(event.reasoning ?? reasoning)
        };
      }
    };
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        resetIdleTimer();
        buffer += decoder.decode(value, { stream: true }).replace(/\r\n/g, "\n");
        let separator = buffer.indexOf("\n\n");
        while (separator >= 0) {
          consumeFrame(buffer.slice(0, separator));
          buffer = buffer.slice(separator + 2);
          separator = buffer.indexOf("\n\n");
        }
      }
      buffer += decoder.decode().replace(/\r\n/g, "\n");
      if (buffer.trim()) consumeFrame(buffer);
    } catch (error) {
      if (timedOut) {
        const timeoutError = new Error("模型服务响应超时");
        timeoutError.code = "AI_TIMEOUT";
        throw timeoutError;
      }
      if (options.signal?.aborted || error?.name === "AbortError" || error?.code === "AI_CANCELLED") {
        const cancelled = new Error("已停止生成");
        cancelled.name = "AbortError";
        cancelled.code = "AI_CANCELLED";
        throw cancelled;
      }
      throw error;
    } finally {
      cleanupStream();
      try {
        reader.releaseLock();
      } catch {}
    }
    if (!finalResult) {
      if (!content && !reasoning) {
        throw new Error("模型服务流式响应为空");
      }
      finalResult = { content, reasoning };
    }
    return finalResult;
  }

  function multiGet(path, options = {}) {
    return request(multiBase(), path, undefined, "GET", options);
  }

  function multiPost(path, payload = {}, options = {}) {
    return request(multiBase(), path, payload, "POST", options);
  }

  async function pickFile(options = {}) {
    return requireBridge().pickFile(options);
  }

  async function pickFiles(options = {}) {
    const bridge = requireBridge();
    if (typeof bridge.pickFiles === "function") {
      return bridge.pickFiles({ ...options, multiple: true });
    }
    const single = await bridge.pickFile(options);
    if (!single || single.canceled || !single.filePath) {
      return { canceled: true, files: [] };
    }
    return {
      canceled: false,
      files: [{ filePath: single.filePath, name: single.name || single.filePath.split("/").pop() }]
    };
  }

  async function pickUploadFolder(options = {}) {
    const bridge = requireBridge();
    if (typeof bridge.pickUploadFolder !== "function") {
      return null;
    }
    return bridge.pickUploadFolder(options);
  }

  async function chooseDirectory(options = {}) {
    const bridge = requireBridge();
    if (typeof bridge.chooseDirectory !== "function") {
      throw new Error("当前桌面桥接不支持选择目录");
    }
    return bridge.chooseDirectory(options);
  }

  async function prepareDownloadTargets(options = {}) {
    const bridge = requireBridge();
    if (typeof bridge.prepareDownloadTargets !== "function") return null;
    return bridge.prepareDownloadTargets(options);
  }

  async function chooseSavePath(options = {}) {
    return requireBridge().chooseSavePath(options);
  }

  async function readLocalFile(filePath) {
    return requireBridge().readLocalFile(filePath);
  }

  async function showItemInFolder(filePath) {
    return requireBridge().showItemInFolder(filePath);
  }

  async function listExternalApps() {
    const bridge = requireBridge();
    if (typeof bridge.listExternalApps !== "function") {
      return { ok: true, apps: [] };
    }
    try {
      return await bridge.listExternalApps();
    } catch {
      return { ok: true, apps: [] };
    }
  }

  async function prepareExternalCache(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.prepareExternalCache !== "function") {
      return { ok: false, error: "当前桌面桥接不支持外部编辑" };
    }
    return bridge.prepareExternalCache({
      machineId: payload?.machineId,
      remotePath: payload?.remotePath,
      name: payload?.name
    });
  }

  async function inspectExternalCache(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.inspectExternalCache !== "function") {
      return { ok: false, error: "当前桌面桥接不支持检查外部修改" };
    }
    return bridge.inspectExternalCache({
      sessionId: payload?.sessionId,
      remotePath: payload?.remotePath,
      machineId: payload?.machineId
    });
  }

  async function discardExternalCache(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.discardExternalCache !== "function") {
      return { ok: false, error: "当前桌面桥接不支持清理外部缓存" };
    }
    return bridge.discardExternalCache({
      sessionId: payload?.sessionId,
      remotePath: payload?.remotePath,
      machineId: payload?.machineId
    });
  }

  async function openExternalFile(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.openExternalFile !== "function") {
      throw new Error("当前桌面桥接不支持本机应用打开");
    }
    return bridge.openExternalFile({
      localPath: payload?.localPath,
      remotePath: payload?.remotePath,
      machineId: payload?.machineId,
      sessionId: payload?.sessionId,
      name: payload?.name,
      executable: payload?.executable,
      remoteMtime: payload?.remoteMtime
    });
  }

  async function readExternalFileForUpload(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.readExternalFileForUpload !== "function") {
      throw new Error("当前桌面桥接不支持读取外部修改");
    }
    return bridge.readExternalFileForUpload({
      sessionId: payload?.sessionId,
      remotePath: payload?.remotePath,
      machineId: payload?.machineId,
      sha256: payload?.sha256,
      remoteMtime: payload?.remoteMtime
    });
  }

  async function commitExternalFile(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.commitExternalFile !== "function") {
      throw new Error("当前桌面桥接不支持提交外部修改");
    }
    return bridge.commitExternalFile({
      sessionId: payload?.sessionId,
      remotePath: payload?.remotePath,
      machineId: payload?.machineId,
      sha256: payload?.sha256,
      remoteMtime: payload?.remoteMtime
    });
  }

  async function beginExternalUpload(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.beginExternalUpload !== "function") {
      return { ok: false, code: "UNSUPPORTED", error: "当前桌面桥接不支持分块上传" };
    }
    return bridge.beginExternalUpload({
      sessionId: payload?.sessionId,
      machineId: payload?.machineId,
      remotePath: payload?.remotePath,
      uploadId: payload?.uploadId,
      chunkSize: payload?.chunkSize
    });
  }

  async function appendExternalUploadChunk(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.appendExternalUploadChunk !== "function") {
      return { ok: false, code: "UNSUPPORTED", error: "当前桌面桥接不支持分块上传" };
    }
    return bridge.appendExternalUploadChunk({
      sessionId: payload?.sessionId,
      machineId: payload?.machineId,
      remotePath: payload?.remotePath,
      uploadId: payload?.uploadId,
      offset: payload?.offset
    });
  }

  async function inspectExternalUpload(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.inspectExternalUpload !== "function") {
      return { ok: false, code: "UNSUPPORTED", error: "当前桌面桥接不支持分块上传" };
    }
    return bridge.inspectExternalUpload({
      sessionId: payload?.sessionId,
      machineId: payload?.machineId,
      remotePath: payload?.remotePath,
      uploadId: payload?.uploadId
    });
  }

  async function finishExternalUpload(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.finishExternalUpload !== "function") {
      return { ok: false, code: "UNSUPPORTED", error: "当前桌面桥接不支持分块上传" };
    }
    return bridge.finishExternalUpload({
      sessionId: payload?.sessionId,
      machineId: payload?.machineId,
      remotePath: payload?.remotePath,
      uploadId: payload?.uploadId
    });
  }

  async function cancelExternalUpload(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.cancelExternalUpload !== "function") {
      return { ok: false, code: "UNSUPPORTED", error: "当前桌面桥接不支持分块上传" };
    }
    return bridge.cancelExternalUpload({
      sessionId: payload?.sessionId,
      machineId: payload?.machineId,
      remotePath: payload?.remotePath,
      uploadId: payload?.uploadId
    });
  }

  async function exportEncryptedBackup(password) {
    const bridge = requireBridge();
    if (typeof bridge.backups?.export !== "function") {
      throw new Error("当前桌面桥接不支持加密备份");
    }
    return bridge.backups.export({ password: String(password ?? "") });
  }

  async function importEncryptedBackup(password) {
    const bridge = requireBridge();
    if (typeof bridge.backups?.import !== "function") {
      throw new Error("当前桌面桥接不支持加密备份恢复");
    }
    return bridge.backups.import({ password: String(password ?? "") });
  }

  async function openServerBrowser(payload = {}) {
    const bridge = requireBridge();
    if (!bridge.browser?.open) throw new Error("桌面桥接不支持服务器浏览器");
    return bridge.browser.open(payload);
  }

  async function closeServerBrowser(machineId) {
    const bridge = requireBridge();
    if (!bridge.browser?.close) return { ok: false };
    return bridge.browser.close(machineId);
  }

  async function openExternalServerBrowser(payload = {}) {
    const bridge = requireBridge();
    if (typeof bridge.browser?.openExternal !== "function") {
      throw new Error("当前桌面桥接不支持本机 Chrome 浏览器");
    }
    return bridge.browser.openExternal(payload);
  }

  async function externalBrowserInfo() {
    const bridge = requireBridge();
    if (typeof bridge.browser?.externalInfo !== "function") {
      return { available: false, browser: null, error: "unsupported" };
    }
    return bridge.browser.externalInfo();
  }

  async function listServerBrowsers() {
    const bridge = requireBridge();
    return bridge.browser?.list?.() || [];
  }

  async function getAppInfo() {
    return requireBridge().getAppInfo();
  }

  async function checkForUpdates() {
    const bridge = requireBridge();
    if (typeof bridge.checkForUpdates !== "function") {
      return {
        ok: false,
        code: "UPDATE_CHECK_UNAVAILABLE",
        error: "当前环境不支持检查更新"
      };
    }
    return bridge.checkForUpdates();
  }

  async function openExternalUrl(url) {
    const bridge = requireBridge();
    if (typeof bridge.openExternalUrl !== "function") {
      return { ok: false, error: "当前环境不支持打开外部链接" };
    }
    return bridge.openExternalUrl(url);
  }

  async function windowAction(action) {
    const bridge = requireBridge();
    if (action === "minimize") return bridge.minimize();
    if (action === "maximize") return bridge.toggleMaximize();
    if (action === "close") return bridge.close();
    return undefined;
  }

  window.OrbitApi = {
    get serviceStatus() {
      return { ...service };
    },
    refreshStatus,
    startService,
    stopService,
    gmGet,
    gmPost,
    gmStream,
    multiGet,
    multiPost,
    pickFile,
    pickFiles,
    pickUploadFolder,
    chooseDirectory,
    prepareDownloadTargets,
    chooseSavePath,
    readLocalFile,
    showItemInFolder,
    listExternalApps,
    prepareExternalCache,
    inspectExternalCache,
    discardExternalCache,
    openExternalFile,
    readExternalFileForUpload,
    commitExternalFile,
    beginExternalUpload,
    appendExternalUploadChunk,
    inspectExternalUpload,
    finishExternalUpload,
    cancelExternalUpload,
    exportEncryptedBackup,
    importEncryptedBackup,
    openServerBrowser,
    closeServerBrowser,
    openExternalServerBrowser,
    externalBrowserInfo,
    listServerBrowsers,
    getAppInfo,
    checkForUpdates,
    openExternalUrl,
    windowAction
  };
})();
