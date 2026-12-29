(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  if (root && typeof root === "object") root.OrbitExternalEditQueue = api;
})(typeof window !== "undefined" ? window : globalThis, function () {
  "use strict";

  const EXTERNAL_EDIT_LIMIT = 64 * 1024 * 1024;
  const MAX_SESSIONS_PER_MACHINE = 20;
  const DEFAULT_OPEN_CONCURRENCY = 2;
  const DEFAULT_CHECK_CONCURRENCY = 2;
  const DEFAULT_POLL_MS = 3000;
  const ACTIVE_STATUSES = new Set([
    "queued",
    "preparing",
    "downloading",
    "opening",
    "checking",
    "saving",
    "uploading",
    "committing"
  ]);
  const POLLABLE_STATUSES = new Set(["ready", "changed", "saved"]);
  const TERMINAL_UPLOAD_ERRORS = new Set([
    "UPLOAD_SESSION_LOST",
    "UPLOAD_SESSION_MISMATCH",
    "UPLOAD_TARGET_INVALID",
    "UPLOAD_TEMP_CONFLICT",
    "UPLOAD_HASH_MISMATCH",
    "UPLOAD_REMOTE_SIZE_MISMATCH",
    "UPLOAD_OFFSET_MISMATCH",
    "UPLOAD_OFFSET_INVALID",
    "UPLOAD_CHUNK_INVALID",
    "UPLOAD_INCOMPLETE",
    "UPLOAD_PROTOCOL_ERROR",
    "UPLOAD_ID_INVALID",
    "UPLOAD_PATH_INVALID",
    "UPLOAD_HASH_INVALID",
    "UPLOAD_SIZE_INVALID",
    "UPLOAD_CHUNK_SIZE_INVALID",
    "UPLOAD_PREFLIGHT_INVALID",
    "UPLOAD_SESSION_LIMIT",
    "REMOTE_FILE_CHANGED",
    "EXTERNAL_FILE_CHANGED_DURING_UPLOAD",
    "EXTERNAL_FILE_CHANGED_DURING_READ",
    "EXTERNAL_FILE_UNCHANGED",
    "EXTERNAL_SESSION_EXPIRED",
    "EXTERNAL_SESSION_MISMATCH",
    "EXTERNAL_FILE_PATH_CHANGED"
  ]);

  function createExternalEditQueue(options = {}) {
    const api = options.api;
    if (!api || typeof api !== "object") {
      throw new TypeError("外部编辑队列需要 OrbitApi");
    }
    const translate = typeof options.translate === "function"
      ? options.translate
      : (zh) => zh;
    const now = typeof options.now === "function" ? options.now : () => Date.now();
    const pollMs = Math.max(10, Number(options.pollMs) || DEFAULT_POLL_MS);
    const autoPoll = options.autoPoll !== false;
    const maxPerMachine = Math.max(
      1,
      Number(options.maxSessionsPerMachine) || MAX_SESSIONS_PER_MACHINE
    );
    const setTimeoutImpl = options.setTimeout || setTimeout;
    const clearTimeoutImpl = options.clearTimeout || clearTimeout;
    const sessions = [];
    const machineEpochs = new Map();
    let sequence = 0;
    let pollTimer = null;
    let disposed = false;

    function t(zh, en) {
      return translate(zh, en);
    }

    function messageFor(error, fallback) {
      return String(error?.message || error || fallback || "操作失败");
    }

    function publicSession(session) {
      if (!session) return null;
      return {
        ...session,
        entry: session.entry ? { ...session.entry } : null,
        app: session.app ? { ...session.app } : null
      };
    }

    function sessionsFor(machineId) {
      return sessions
        .filter((session) => session.machineId === String(machineId || ""))
        .map(publicSession);
    }

    function emit(type, session = null, extra = {}) {
      if (typeof options.onChange !== "function") return;
      const payload = {
        type,
        session: publicSession(session),
        sessions: sessionsFor(session?.machineId || extra.machineId || ""),
        ...extra
      };
      try {
        options.onChange(payload);
      } catch {}
    }

    function findSession(id) {
      return sessions.find((session) => session.id === String(id || "")) || null;
    }

    function isBusy(session) {
      return Boolean(session && ACTIVE_STATUSES.has(session.status));
    }

    function isStale(session) {
      const epoch = machineEpochs.get(session.machineId) || 0;
      return disposed || session.epoch !== epoch || !sessions.includes(session);
    }

    function nextId() {
      sequence += 1;
      return `extq_${now().toString(36)}_${sequence}`;
    }

    function resultError(result, fallback) {
      const error = new Error(result?.error || fallback);
      if (result?.code) error.code = String(result.code);
      return error;
    }

    function clearUploadTracking(session) {
      session.uploadId = "";
      session.uploadedBytes = 0;
      session.totalBytes = 0;
      session.uploadChunkSize = 0;
      session.uploadSha256 = "";
      session.uploadResumable = false;
    }

    async function cancelTrackedUpload(session) {
      if (!session?.uploadId) {
        if (session) clearUploadTracking(session);
        return true;
      }
      if (typeof api.cancelExternalUpload === "function") {
        try {
          await api.cancelExternalUpload({
            sessionId: session.sessionId,
            machineId: session.machineId,
            remotePath: session.remotePath,
            uploadId: session.uploadId
          });
        } catch {}
      }
      clearUploadTracking(session);
      return true;
    }

    function uploadProgressFor(uploadedBytes, totalBytes) {
      const uploaded = Number(uploadedBytes);
      const total = Number(totalBytes);
      if (!Number.isFinite(uploaded) || uploaded < 0) return 0;
      if (!Number.isFinite(total) || total <= 0) return 10;
      const ratio = Math.max(0, Math.min(1, uploaded / total));
      return Math.min(96, Math.max(5, 5 + Math.round(ratio * 90)));
    }

    function isTerminalUploadError(errorOrResult) {
      return TERMINAL_UPLOAD_ERRORS.has(String(errorOrResult?.code || ""));
    }

    function updateSession(session, patch, type = "progress", extra = {}) {
      if (isStale(session)) return false;
      Object.assign(session, patch, { updatedAt: now() });
      emit(type, session, extra);
      return true;
    }

    function setStage(session, status, progress, patch = {}) {
      return updateSession(
        session,
        { status, progress, ...patch },
        status === "ready" ? "opened" : "progress"
      );
    }

    async function discardRemoteCache(session, cacheSessionId) {
      const sessionId = cacheSessionId || session?.sessionId;
      if (!sessionId ||
          typeof api.discardExternalCache !== "function") return true;
      try {
        const result = await api.discardExternalCache({
          sessionId,
          remotePath: session.remotePath,
          machineId: session.machineId
        });
        return result?.ok !== false ||
          result?.code === "EXTERNAL_SESSION_EXPIRED";
      } catch {
        return false;
      }
    }

    async function readRemoteProperties(machineId, remotePath) {
      if (typeof api.multiPost !== "function") return null;
      let result;
      try {
        result = await api.multiPost("/node/files/properties", {
          id: machineId,
          path: remotePath
        });
      } catch (error) {
        throw new Error(messageFor(error, t("无法读取远程文件状态", "Unable to read remote file state")));
      }
      if (result?.ok === false) {
        throw new Error(result.error || t("无法读取远程文件状态", "Unable to read remote file state"));
      }
      if (result?.type !== "file") return null;
      const mtime = Number(result.mtime);
      const size = Number(result.size);
      return {
        mtime: Number.isFinite(mtime) ? mtime : null,
        size: Number.isFinite(size) ? size : null
      };
    }

    function remoteChanged(session, properties) {
      if (!properties) return false;
      const mtimeChanged = session.remoteMtime !== null &&
        session.remoteMtime !== undefined &&
        properties.mtime !== null &&
        properties.mtime !== session.remoteMtime;
      const sizeChanged = session.remoteSize !== null &&
        session.remoteSize !== undefined &&
        properties.size !== null &&
        properties.size !== session.remoteSize;
      return mtimeChanged || sizeChanged;
    }

    async function openSession(session) {
      let prepared = null;
      try {
        setStage(session, "preparing", 5, {
          error: "",
          checkError: "",
          retryable: false
        });
        if (typeof api.prepareExternalCache !== "function") {
          throw new Error(t("桌面桥接不支持外部编辑", "Desktop bridge does not support external editing"));
        }
        prepared = await api.prepareExternalCache({
          machineId: session.machineId,
          remotePath: session.remotePath,
          name: session.name
        });
        if (prepared?.ok === false) {
          throw resultError(prepared, t("无法准备本机缓存", "Unable to prepare local cache"));
        }
        if (!prepared?.localPath || !prepared?.sessionId) {
          throw new Error(t("本机缓存路径无效", "Invalid local cache path"));
        }
        if (isStale(session)) {
          await discardRemoteCache(session, prepared.sessionId);
          return null;
        }
        session.sessionId = prepared.sessionId;
        session.localPath = prepared.localPath;
        setStage(session, "downloading", 18);
        const downloaded = await api.multiPost("/node/files/download", {
          id: session.machineId,
          remotePath: session.remotePath,
          localPath: prepared.localPath
        });
        if (downloaded?.ok === false) {
          throw resultError(downloaded, t("下载远程文件到本机失败", "Unable to download the remote file locally"));
        }
        const downloadedBytes = Number(downloaded?.bytes);
        if (Number.isFinite(downloadedBytes) &&
            downloadedBytes > EXTERNAL_EDIT_LIMIT) {
          throw new Error(t("文件超过 64 MB 本机编辑上限", "File exceeds the 64 MB local edit limit"));
        }
        if (isStale(session)) {
          await discardRemoteCache(session, prepared.sessionId);
          return null;
        }
        setStage(session, "opening", 42);
        let baseline = null;
        try {
          baseline = await readRemoteProperties(session.machineId, session.remotePath);
        } catch {}
        if (isStale(session)) {
          await discardRemoteCache(session, prepared.sessionId);
          return null;
        }
        const opened = await api.openExternalFile({
          localPath: prepared.localPath,
          sessionId: prepared.sessionId,
          remotePath: session.remotePath,
          machineId: session.machineId,
          name: session.name,
          executable: session.executable || "",
          remoteMtime: baseline?.mtime ?? undefined
        });
        if (opened?.ok === false) {
          throw resultError(opened, t("无法用本机应用打开", "Unable to open with the local app"));
        }
        if (isStale(session)) {
          await discardRemoteCache(session, prepared.sessionId);
          return null;
        }
        updateSession(session, {
          sessionId: opened.sessionId || prepared.sessionId,
          localPath: opened.localPath || prepared.localPath,
          appName: session.appName || session.app?.name || t("系统默认应用", "System default app"),
          remoteMtime: baseline?.mtime ?? null,
          remoteSize: baseline?.size ?? null,
          status: "ready",
          progress: 100,
          changed: false,
          error: "",
          checkError: "",
          lastCheckedAt: now()
        }, "opened");
        schedulePoll();
        return publicSession(session);
      } catch (error) {
        const message = messageFor(error, t("本机应用打开失败", "Local app open failed"));
        if (!isStale(session)) {
          updateSession(session, {
            status: "error",
            progress: 0,
            sessionId: "",
            localPath: "",
            error: message,
            retryable: true
          }, "error");
        }
        if (prepared?.sessionId) {
          await discardRemoteCache(session, prepared.sessionId);
        }
        return null;
      }
    }

    function normalizeEntries(entries) {
      const result = [];
      const seen = new Set();
      for (const raw of Array.isArray(entries) ? entries : []) {
        const remotePath = String(raw?.path || raw?.remotePath || "").trim();
        const name = String(raw?.name || remotePath.split("/").filter(Boolean).pop() || "");
        if (!remotePath || !name) {
          result.push({ skip: true, raw, reason: "invalid" });
          continue;
        }
        const size = Number(raw?.size);
        if (Number.isFinite(size) && size > EXTERNAL_EDIT_LIMIT) {
          result.push({ skip: true, raw, reason: "too-large", path: remotePath, name });
          continue;
        }
        const duplicateKey = `${remotePath}\u0000${String(raw?.type || "file")}`;
        if (seen.has(duplicateKey)) {
          result.push({ skip: true, raw, reason: "duplicate", path: remotePath, name });
          continue;
        }
        seen.add(duplicateKey);
        result.push({
          skip: false,
          entry: {
            path: remotePath,
            name,
            type: String(raw?.type || "file"),
            size: Number.isFinite(size) ? size : 0,
            mtime: Number.isFinite(Number(raw?.mtime))
              ? Number(raw.mtime)
              : null
          }
        });
      }
      return result;
    }

    async function runLimited(items, concurrency, worker) {
      const limit = Math.max(1, Math.min(6, Number(concurrency) || 1));
      let next = 0;
      const runners = Array.from(
        { length: Math.min(limit, items.length) },
        async () => {
          for (;;) {
            const index = next;
            next += 1;
            if (index >= items.length) return;
            await worker(items[index], index);
          }
        }
      );
      await Promise.all(runners);
    }

    async function openFiles(machineId, entries, app = {}) {
      const normalizedMachine = String(machineId || "").trim();
      if (!normalizedMachine) {
        return { ok: false, opened: [], skipped: [], error: "missing-machine" };
      }
      const normalized = normalizeEntries(entries);
      const skipped = normalized
        .filter((item) => item.skip)
        .map((item) => ({
          path: item.path || String(item.raw?.path || ""),
          name: item.name || String(item.raw?.name || ""),
          reason: item.reason
        }));
      const activePaths = new Set(
        sessions
          .filter((session) =>
            session.machineId === normalizedMachine &&
            session.status !== "error"
          )
          .map((session) => session.remotePath)
      );
      const machineSessionCount = sessions.filter((session) =>
        session.machineId === normalizedMachine
      ).length;
      const created = [];
      for (const item of normalized) {
        if (item.skip) continue;
        if (activePaths.has(item.entry.path)) {
          skipped.push({
            path: item.entry.path,
            name: item.entry.name,
            reason: "already-open"
          });
          continue;
        }
        if (machineSessionCount + created.length >= maxPerMachine) {
          skipped.push({
            path: item.entry.path,
            name: item.entry.name,
            reason: "limit"
          });
          continue;
        }
        activePaths.add(item.entry.path);
        const session = {
          id: nextId(),
          machineId: normalizedMachine,
          remotePath: item.entry.path,
          name: item.entry.name,
          entry: { ...item.entry },
          executable: String(app?.executable || ""),
          appName: String(app?.name || t("系统默认应用", "System default app")),
          app: app && typeof app === "object" ? { ...app } : null,
          sessionId: "",
          localPath: "",
          status: "queued",
          progress: 0,
          changed: false,
          size: 0,
          sha256: "",
          remoteMtime: null,
          remoteSize: null,
          error: "",
          checkError: "",
          retryable: false,
          uploadId: "",
          uploadedBytes: 0,
          totalBytes: 0,
          uploadChunkSize: 0,
          uploadSha256: "",
          uploadResumable: false,
          createdAt: now(),
          updatedAt: now(),
          lastCheckedAt: 0,
          savedAt: 0,
          epoch: machineEpochs.get(normalizedMachine) || 0
        };
        sessions.push(session);
        created.push(session);
        emit("added", session);
      }
      const concurrency = Math.max(
        1,
        Math.min(4, Number(options.openConcurrency) || DEFAULT_OPEN_CONCURRENCY)
      );
      await runLimited(created, concurrency, async (session) => {
        if (!isStale(session)) await openSession(session);
      });
      const opened = created
        .filter((session) => session.status === "ready")
        .map(publicSession);
      return {
        ok: true,
        opened,
        skipped,
        sessions: sessionsFor(normalizedMachine)
      };
    }

    async function retryOpen(id) {
      const session = findSession(id);
      if (!session) {
        return { ok: false, code: "NOT_FOUND", error: t("外部编辑项目不存在", "External edit item not found") };
      }
      if (session.sessionId || isBusy(session)) {
        return { ok: false, code: "BUSY", error: t("当前状态无法重新打开", "Current state cannot be reopened") };
      }
      if (isStale(session)) {
        return { ok: false, code: "STALE", error: t("该项目已失效", "This item is no longer active") };
      }
      const opened = await openSession(session);
      return opened
        ? { ok: true, session: opened }
        : { ok: false, code: "OPEN_FAILED", error: session.error, session: publicSession(session) };
    }

    async function check(id, checkOptions = {}) {
      const session = findSession(id);
      if (!session) {
        return { ok: false, code: "NOT_FOUND", error: t("外部编辑项目不存在", "External edit item not found") };
      }
      if (!session.sessionId) {
        return { ok: false, code: "NOT_READY", error: t("文件尚未打开完成", "The file is not open yet") };
      }
      if (isBusy(session)) {
        return { ok: false, code: "BUSY", error: t("文件正在处理中", "The file is busy") };
      }
      if (typeof api.inspectExternalCache !== "function") {
        return { ok: false, code: "UNSUPPORTED", error: t("当前环境不支持检查外部修改", "Checking local changes is unavailable") };
      }
      const resumeStatus = ["ready", "changed", "saved"].includes(session.status)
        ? session.status
        : "ready";
      const previousChanged = Boolean(session.changed);
      const previousSha = String(session.sha256 || "");
      updateSession(session, {
        status: "checking",
        checkError: ""
      }, "checking", { silent: Boolean(checkOptions.silent) });
      try {
        const result = await api.inspectExternalCache({
          sessionId: session.sessionId,
          machineId: session.machineId,
          remotePath: session.remotePath
        });
        let changed = false;
        if (result?.ok === false) {
          if (result.unchanged || result.code === "EXTERNAL_FILE_UNCHANGED") {
            changed = false;
          } else {
            const checkError = new Error(
              result.error || t("无法检查本机修改", "Unable to check local changes")
            );
            checkError.code = result.code || "CHECK_FAILED";
            throw checkError;
          }
        } else {
          changed = Boolean(result?.changed);
          if (result?.sha256) session.sha256 = String(result.sha256);
          if (Number.isFinite(Number(result?.size))) session.size = Number(result.size);
        }
        const nextStatus = changed
          ? "changed"
          : resumeStatus === "saved"
            ? "saved"
            : "ready";
        const freshChange = changed &&
          (!previousChanged || String(session.sha256 || "") !== previousSha);
        updateSession(session, {
          status: nextStatus,
          checkError: "",
          error: "",
          changed,
          lastCheckedAt: now(),
          checkedAt: now()
        }, changed ? "changed" : "checked", {
          silent: Boolean(checkOptions.silent),
          freshChange
        });
        schedulePoll();
        return {
          ok: true,
          changed,
          freshChange,
          session: publicSession(session)
        };
      } catch (error) {
        const message = messageFor(error, t("无法检查本机修改", "Unable to check local changes"));
        updateSession(session, {
          status: resumeStatus,
          checkError: message,
          lastCheckedAt: now()
        }, "check-error", { silent: Boolean(checkOptions.silent) });
        schedulePoll();
        return {
          ok: false,
          code: error?.code || "CHECK_FAILED",
          error: message,
          session: publicSession(session)
        };
      }
    }

    async function checkAll(machineId, checkOptions = {}) {
      const targets = sessions
        .filter((session) =>
          session.machineId === String(machineId || "") &&
          session.sessionId &&
          (POLLABLE_STATUSES.has(session.status) || session.status === "error")
        )
        .map((session) => session.id);
      const results = await runLimited(
        targets,
        Number(checkOptions.concurrency) || DEFAULT_CHECK_CONCURRENCY,
        async (id) => check(id, checkOptions)
      ).then(() => targets.map((id) => {
        const session = findSession(id);
        return {
          id,
          ok: !session?.checkError,
          changed: Boolean(session?.changed),
          error: session?.checkError || ""
        };
      }));
      return {
        ok: true,
        checked: results.length,
        changed: results.filter((item) => item.changed).length,
        failed: results.filter((item) => !item.ok).length,
        results
      };
    }

    async function writeBackChunked(session, previousStatus) {
      const identity = {
        sessionId: session.sessionId,
        remotePath: session.remotePath,
        machineId: session.machineId
      };
      const inspected = await api.inspectExternalCache(identity);
      if (inspected?.ok === false) {
        if (inspected.unchanged ||
            inspected.code === "EXTERNAL_FILE_UNCHANGED") {
          await cancelTrackedUpload(session);
          updateSession(session, {
            status: previousStatus === "saved" ? "saved" : "ready",
            progress: 0,
            changed: false,
            checkError: "",
            lastCheckedAt: now()
          }, "unchanged");
          schedulePoll();
          return {
            ok: false,
            unchanged: true,
            code: "EXTERNAL_FILE_UNCHANGED",
            error: inspected.error || t("本地文件尚未修改", "The local file has not changed"),
            session: publicSession(session)
          };
        }
        throw resultError(inspected, t("无法检查本机修改", "Unable to check local changes"));
      }
      if (inspected?.changed === false) {
        await cancelTrackedUpload(session);
        updateSession(session, {
          status: previousStatus === "saved" ? "saved" : "ready",
          progress: 0,
          changed: false,
          checkError: "",
          lastCheckedAt: now()
        }, "unchanged");
        schedulePoll();
        return {
          ok: false,
          unchanged: true,
          code: "EXTERNAL_FILE_UNCHANGED",
          error: t("本地文件尚未修改", "The local file has not changed"),
          session: publicSession(session)
        };
      }
      const inspectedSha = String(inspected?.sha256 || "");
      const inspectedSize = Number(inspected?.size);
      const hashChanged = Boolean(inspectedSha) &&
        Boolean(session.uploadSha256) &&
        session.uploadSha256 !== inspectedSha;
      const sizeChanged = Number.isFinite(inspectedSize) &&
        Number(session.totalBytes) !== inspectedSize;
      if (session.uploadId && (hashChanged || sizeChanged)) {
        await cancelTrackedUpload(session);
      }
      if (inspectedSha) session.sha256 = inspectedSha;
      if (Number.isFinite(inspectedSize) && inspectedSize >= 0) {
        session.size = inspectedSize;
      }
      if (isStale(session)) {
        await cancelTrackedUpload(session);
        await discardRemoteCache(session);
        return {
          ok: false,
          code: "STALE",
          error: t("该项目已失效", "This item is no longer active")
        };
      }
      const begun = await api.beginExternalUpload({
        ...identity,
        ...(session.uploadId ? { uploadId: session.uploadId } : {})
      });
      if (begun?.ok === false) {
        if (isTerminalUploadError(begun)) clearUploadTracking(session);
        throw resultError(begun, t("无法开始分块上传", "Unable to start chunked upload"));
      }
      const uploadId = String(begun?.uploadId || "");
      const uploadedBytes = Number(begun?.uploadedBytes);
      const totalBytes = Number(begun?.totalBytes);
      const chunkSize = Number(begun?.chunkSize);
      const uploadSha = String(begun?.sha256 || inspectedSha || session.sha256 || "");
      if (!/^up_[a-f0-9]{24}$/.test(uploadId) ||
          !Number.isSafeInteger(uploadedBytes) ||
          uploadedBytes < 0 ||
          !Number.isSafeInteger(totalBytes) ||
          totalBytes < 0 ||
          uploadedBytes > totalBytes ||
          !Number.isSafeInteger(chunkSize) ||
          chunkSize <= 0) {
        clearUploadTracking(session);
        throw resultError({
          code: "UPLOAD_PROTOCOL_ERROR",
          error: t("本地服务返回了无效的上传状态", "Invalid upload state returned by the local service")
        }, t("无法开始分块上传", "Unable to start chunked upload"));
      }
      session.uploadId = uploadId;
      session.uploadedBytes = uploadedBytes;
      session.totalBytes = totalBytes;
      session.uploadChunkSize = chunkSize;
      session.uploadSha256 = uploadSha;
      session.uploadResumable = true;
      session.sha256 = uploadSha || session.sha256;
      session.size = totalBytes;
      updateSession(session, {
        status: "uploading",
        progress: uploadProgressFor(uploadedBytes, totalBytes),
        error: "",
        checkError: "",
        remoteChanged: false
      }, "progress");
      while (session.uploadedBytes < session.totalBytes) {
        if (isStale(session)) {
          await cancelTrackedUpload(session);
          await discardRemoteCache(session);
          return {
            ok: false,
            code: "STALE",
            error: t("该项目已失效", "This item is no longer active")
          };
        }
        const offset = session.uploadedBytes;
        let chunk;
        try {
          chunk = await api.appendExternalUploadChunk({
            ...identity,
            uploadId: session.uploadId,
            offset
          });
        } catch (error) {
          if (isTerminalUploadError(error)) clearUploadTracking(session);
          throw error;
        }
        if (chunk?.ok === false) {
          const serverOffset = Number(chunk.uploadedBytes);
          if (Number.isSafeInteger(serverOffset) &&
              serverOffset >= session.uploadedBytes &&
              serverOffset <= session.totalBytes) {
            session.uploadedBytes = serverOffset;
          }
          if (isTerminalUploadError(chunk)) clearUploadTracking(session);
          else session.uploadResumable = true;
          throw resultError(
            chunk,
            t("回写远程文件失败", "Remote write-back failed")
          );
        }
        const nextBytes = Number(chunk?.uploadedBytes);
        if (!Number.isSafeInteger(nextBytes) ||
            nextBytes <= offset ||
            nextBytes > session.totalBytes) {
          clearUploadTracking(session);
          throw resultError({
            code: "UPLOAD_PROTOCOL_ERROR",
            error: t("远程分块确认进度无效", "Invalid chunk acknowledgement from the remote service")
          }, t("回写远程文件失败", "Remote write-back failed"));
        }
        session.uploadedBytes = nextBytes;
        updateSession(session, {
          progress: uploadProgressFor(nextBytes, session.totalBytes),
          uploadedBytes: nextBytes
        }, "progress");
      }
      if (isStale(session)) {
        await cancelTrackedUpload(session);
        await discardRemoteCache(session);
        return {
          ok: false,
          code: "STALE",
          error: t("该项目已失效", "This item is no longer active")
        };
      }
      updateSession(session, {
        status: "committing",
        progress: 96
      }, "progress");
      let finished;
      try {
        finished = await api.finishExternalUpload({
          ...identity,
          uploadId: session.uploadId
        });
      } catch (error) {
        if (isTerminalUploadError(error)) clearUploadTracking(session);
        throw error;
      }
      if (finished?.ok === false) {
        if (isTerminalUploadError(finished)) clearUploadTracking(session);
        throw resultError(
          finished,
          t("回写完成但无法确认本机文件状态", "Write-back completed but local state could not be confirmed")
        );
      }
      if (isStale(session)) {
        await cancelTrackedUpload(session);
        await discardRemoteCache(session);
        return {
          ok: false,
          code: "STALE",
          error: t("该项目已失效", "This item is no longer active")
        };
      }
      const finalSha = String(
        finished?.sha256 ||
        session.uploadSha256 ||
        session.sha256 ||
        ""
      );
      const finalSize = Number.isFinite(Number(finished?.size))
        ? Number(finished.size)
        : session.totalBytes;
      const finishedMtime = Number(finished?.mtime);
      clearUploadTracking(session);
      let remoteMtime = Number.isFinite(finishedMtime)
        ? finishedMtime
        : session.remoteMtime;
      let remoteSize = finalSize;
      try {
        const latest = await readRemoteProperties(
          session.machineId,
          session.remotePath
        );
        if (latest) {
          remoteMtime = latest.mtime;
          remoteSize = latest.size;
        }
      } catch {}
      updateSession(session, {
        status: "saved",
        progress: 100,
        changed: false,
        sha256: finalSha,
        size: finalSize,
        remoteMtime: remoteMtime ?? null,
        remoteSize: remoteSize ?? finalSize,
        error: "",
        checkError: "",
        savedAt: now(),
        lastCheckedAt: now()
      }, "saved");
      if (typeof options.onSaved === "function") {
        try {
          await options.onSaved(publicSession(session));
        } catch {}
      }
      schedulePoll();
      return { ok: true, session: publicSession(session) };
    }

    async function writeBack(id) {
      const session = findSession(id);
      if (!session) {
        return { ok: false, code: "NOT_FOUND", error: t("外部编辑项目不存在", "External edit item not found") };
      }
      if (!session.sessionId) {
        return { ok: false, code: "NOT_READY", error: t("文件尚未打开完成", "The file is not open yet") };
      }
      if (isBusy(session)) {
        return { ok: false, code: "BUSY", error: t("文件正在处理中", "The file is busy") };
      }
      const previousStatus = ["ready", "changed", "saved"].includes(session.status)
        ? session.status
        : "ready";
      const supportsChunkedUpload =
        typeof api.beginExternalUpload === "function" &&
        typeof api.appendExternalUploadChunk === "function" &&
        typeof api.finishExternalUpload === "function" &&
        typeof api.inspectExternalCache === "function";
      updateSession(session, {
        status: "saving",
        progress: 5,
        error: "",
        checkError: "",
        remoteChanged: false
      }, "progress");
      try {
        if (session.remoteMtime !== null && session.remoteMtime !== undefined ||
            session.remoteSize !== null && session.remoteSize !== undefined) {
          const latest = await readRemoteProperties(
            session.machineId,
            session.remotePath
          );
          if (remoteChanged(session, latest)) {
            if (supportsChunkedUpload) {
              await cancelTrackedUpload(session);
            }
            const conflict = new Error(t(
              "远程文件在打开后已被修改，已阻止覆盖。请重新打开最新版本。",
              "The remote file changed after it was opened; overwriting was blocked. Reopen the latest version."
            ));
            conflict.code = "REMOTE_FILE_CHANGED";
            throw conflict;
          }
        }
        if (isStale(session)) {
          await discardRemoteCache(session);
          return { ok: false, code: "STALE", error: t("该项目已失效", "This item is no longer active") };
        }
        if (supportsChunkedUpload) {
          return await writeBackChunked(session, previousStatus);
        }
        updateSession(session, {
          status: "uploading",
          progress: 20
        }, "progress");
        const read = await api.readExternalFileForUpload({
          sessionId: session.sessionId,
          remotePath: session.remotePath,
          machineId: session.machineId
        });
        if (read?.ok === false) {
          if (read.unchanged || read.code === "EXTERNAL_FILE_UNCHANGED") {
            updateSession(session, {
              status: previousStatus === "saved" ? "saved" : "ready",
              progress: 0,
              changed: false,
              checkError: "",
              lastCheckedAt: now()
            }, "unchanged");
            schedulePoll();
            return {
              ok: false,
              unchanged: true,
              code: "EXTERNAL_FILE_UNCHANGED",
              error: read.error || t("本地文件尚未修改", "The local file has not changed"),
              session: publicSession(session)
            };
          }
          throw resultError(read, t("无法读取本机修改", "Unable to read local changes"));
        }
        if (typeof read?.contentBase64 !== "string") {
          throw new Error(t("没有可回写的内容", "No content to write back"));
        }
        if (isStale(session)) {
          await discardRemoteCache(session);
          return { ok: false, code: "STALE", error: t("该项目已失效", "This item is no longer active") };
        }
        updateSession(session, {
          status: "uploading",
          progress: 40
        }, "progress");
        const uploaded = await api.multiPost("/node/files/uploadBase64", {
          id: session.machineId,
          remotePath: session.remotePath,
          contentBase64: read.contentBase64
        });
        if (uploaded?.ok === false) {
          throw resultError(uploaded, t("回写远程文件失败", "Remote write-back failed"));
        }
        if (isStale(session)) {
          await discardRemoteCache(session);
          return { ok: false, code: "STALE", error: t("该项目已失效", "This item is no longer active") };
        }
        updateSession(session, {
          status: "committing",
          progress: 82
        }, "progress");
        const committed = await api.commitExternalFile({
          sessionId: session.sessionId,
          remotePath: session.remotePath,
          machineId: session.machineId,
          sha256: read.sha256,
          remoteMtime: session.remoteMtime
        });
        if (committed?.ok === false) {
          throw resultError(committed, t("回写完成但无法确认本机文件状态", "Write-back completed but local state could not be confirmed"));
        }
        if (isStale(session)) {
          await discardRemoteCache(session);
          return { ok: false, code: "STALE", error: t("该项目已失效", "This item is no longer active") };
        }
        try {
          const latest = await readRemoteProperties(
            session.machineId,
            session.remotePath
          );
          session.remoteMtime = latest?.mtime ?? null;
          session.remoteSize = latest?.size ?? null;
        } catch {
          session.remoteMtime = null;
          session.remoteSize = null;
        }
        updateSession(session, {
          status: "saved",
          progress: 100,
          changed: false,
          sha256: read.sha256 || session.sha256,
          size: Number.isFinite(Number(read.size))
            ? Number(read.size)
            : session.size,
          error: "",
          checkError: "",
          savedAt: now(),
          lastCheckedAt: now()
        }, "saved");
        if (typeof options.onSaved === "function") {
          try {
            await options.onSaved(publicSession(session));
          } catch {}
        }
        schedulePoll();
        return { ok: true, session: publicSession(session) };
      } catch (error) {
        const message = messageFor(error, t("回写远程文件失败", "Remote write-back failed"));
        const resumable = supportsChunkedUpload && Boolean(session.uploadId);
        updateSession(session, {
          status: "error",
          progress: resumable
            ? uploadProgressFor(session.uploadedBytes, session.totalBytes)
            : 0,
          error: message,
          remoteChanged: error?.code === "REMOTE_FILE_CHANGED",
          retryable: false,
          uploadResumable: resumable
        }, "error");
        schedulePoll();
        return {
          ok: false,
          code: error?.code || "WRITEBACK_FAILED",
          error: message,
          session: publicSession(session)
        };
      }
    }

    async function writeBackMany(ids, writeOptions = {}) {
      const targets = (Array.isArray(ids) ? ids : [])
        .map(String)
        .filter((id, index, list) => id && list.indexOf(id) === index);
      const results = [];
      for (const id of targets) {
        if (writeOptions.stop?.aborted) {
          results.push({
            id,
            ok: false,
            code: "CANCELLED",
            error: t("已取消", "Cancelled")
          });
          continue;
        }
        const result = await writeBack(id);
        results.push({ id, ...result });
      }
      return {
        ok: results.every((item) => item.ok || item.unchanged),
        total: results.length,
        completed: results.filter((item) => item.ok).length,
        failed: results.filter((item) => !item.ok && !item.unchanged).length,
        unchanged: results.filter((item) => item.unchanged).length,
        results
      };
    }

    function pollableSessions() {
      return sessions.filter((session) =>
        session.sessionId &&
        POLLABLE_STATUSES.has(session.status)
      );
    }

    async function pollNow() {
      if (disposed) return { ok: false, checked: 0, changed: 0, failed: 0 };
      const targets = pollableSessions().map((session) => session.id);
      const results = [];
      await runLimited(
        targets,
        DEFAULT_CHECK_CONCURRENCY,
        async (id) => {
          const result = await check(id, { silent: true });
          results.push(result);
        }
      );
      return {
        ok: true,
        checked: results.length,
        changed: results.filter((item) => item.changed).length,
        failed: results.filter((item) => !item.ok).length
      };
    }

    function clearPollTimer() {
      if (pollTimer !== null) {
        clearTimeoutImpl(pollTimer);
        pollTimer = null;
      }
    }

    function schedulePoll() {
      clearPollTimer();
      if (disposed || !autoPoll || !pollableSessions().length) return;
      const timer = setTimeoutImpl(() => {
        pollTimer = null;
        if (disposed) return;
        void pollNow().finally(schedulePoll);
      }, pollMs);
      timer?.unref?.();
      pollTimer = timer;
    }

    async function remove(id, discardCache = false) {
      const index = sessions.findIndex((session) => session.id === String(id || ""));
      if (index < 0) return { ok: false, code: "NOT_FOUND", error: "not-found" };
      const session = sessions[index];
      if (isBusy(session)) {
        return { ok: false, code: "BUSY", error: t("文件正在处理中，暂时无法移除", "The file is busy and cannot be removed yet") };
      }
      if (discardCache && session.sessionId) {
        const discarded = await discardRemoteCache(session);
        if (!discarded) {
          const message = t("无法清理本机缓存", "Unable to clean the local cache");
          updateSession(session, { error: message }, "error");
          return { ok: false, code: "DISCARD_FAILED", error: message, session: publicSession(session) };
        }
      }
      await cancelTrackedUpload(session);
      const currentIndex = sessions.indexOf(session);
      if (currentIndex >= 0) sessions.splice(currentIndex, 1);
      emit("removed", session, { machineId: session.machineId });
      schedulePoll();
      return { ok: true, session: publicSession(session) };
    }

    function discard(id) {
      return remove(id, true);
    }

    function dismiss(id) {
      return remove(id, false);
    }

    async function clearMachine(machineId) {
      const target = String(machineId || "");
      const epoch = (machineEpochs.get(target) || 0) + 1;
      machineEpochs.set(target, epoch);
      const removed = sessions.filter((session) => session.machineId === target);
      for (let index = sessions.length - 1; index >= 0; index -= 1) {
        if (sessions[index].machineId === target) sessions.splice(index, 1);
      }
      for (const session of removed) {
        if (!ACTIVE_STATUSES.has(session.status)) {
          await cancelTrackedUpload(session);
        }
        if (session.sessionId && !ACTIVE_STATUSES.has(session.status)) {
          await discardRemoteCache(session);
        }
      }
      clearPollTimer();
      schedulePoll();
      if (removed.length) {
        emit("cleared", null, { machineId: target, removed: removed.length });
      }
      return { ok: true, removed: removed.length };
    }

    function summary(machineId) {
      const list = sessionsFor(machineId);
      return {
        total: list.length,
        changed: list.filter((item) => item.changed || item.status === "changed").length,
        saved: list.filter((item) => item.status === "saved").length,
        failed: list.filter((item) => item.status === "error").length,
        busy: list.filter((item) => ACTIVE_STATUSES.has(item.status)).length,
        ready: list.filter((item) => item.status === "ready").length
      };
    }

    function dispose() {
      disposed = true;
      clearPollTimer();
    }

    return {
      EXTERNAL_EDIT_LIMIT,
      openFiles,
      retryOpen,
      check,
      checkAll,
      writeBack,
      writeBackMany,
      pollNow,
      discard,
      dismiss,
      clearMachine,
      summary,
      dispose,
      sessions: sessionsFor,
      getSession: (id) => publicSession(findSession(id)),
      hasBusy: (machineId) => sessionsFor(machineId).some((item) =>
        ACTIVE_STATUSES.has(item.status)
      )
    };
  }

  return {
    EXTERNAL_EDIT_LIMIT,
    MAX_SESSIONS_PER_MACHINE,
    createExternalEditQueue
  };
});
