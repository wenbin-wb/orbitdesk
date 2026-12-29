const fs = require("node:fs");

const DEFAULT_CHUNK_BYTES = 2 * 1024 * 1024;
const MAX_BINDINGS = 32;
const TERMINAL_UPLOAD_CODES = new Set([
  "UPLOAD_SESSION_LOST",
  "UPLOAD_SESSION_MISMATCH",
  "UPLOAD_TARGET_INVALID",
  "REMOTE_FILE_CHANGED",
  "UPLOAD_HASH_MISMATCH",
  "UPLOAD_REMOTE_SIZE_MISMATCH"
]);

function coordinatorResult(code, message, extra = {}) {
  return {
    ok: false,
    code,
    error: String(message || "分块上传失败"),
    ...extra
  };
}

function normalizeUploadId(value) {
  const uploadId = String(value || "").trim();
  if (!/^up_[a-f0-9]{24}$/.test(uploadId)) {
    return "";
  }
  return uploadId;
}

function readLocalChunk(localPath, offset, length, expectedSize, fsImpl = fs) {
  let stats;
  try {
    stats = fsImpl.lstatSync(localPath, { throwIfNoEntry: false });
  } catch {
    stats = null;
  }
  if (!stats || stats.isSymbolicLink() || !stats.isFile()) {
    const error = new Error("本地缓存文件已变化，请重新回写");
    error.code = "EXTERNAL_FILE_CHANGED_DURING_UPLOAD";
    throw error;
  }
  if (stats.size !== expectedSize) {
    const error = new Error("本地文件大小在上传期间发生变化，请重新回写");
    error.code = "EXTERNAL_FILE_CHANGED_DURING_UPLOAD";
    throw error;
  }
  const flags = fsImpl.constants.O_RDONLY |
    (fsImpl.constants.O_NOFOLLOW || 0);
  const fd = fsImpl.openSync(localPath, flags);
  try {
    const current = fsImpl.fstatSync(fd);
    if (!current.isFile() || current.size !== expectedSize) {
      const error = new Error("本地文件在上传期间发生变化，请重新回写");
      error.code = "EXTERNAL_FILE_CHANGED_DURING_UPLOAD";
      throw error;
    }
    const buffer = Buffer.allocUnsafe(length);
    let total = 0;
    while (total < length) {
      const read = fsImpl.readSync(
        fd,
        buffer,
        total,
        length - total,
        offset + total
      );
      if (!read) break;
      total += read;
    }
    if (total !== length) {
      const error = new Error("无法读取完整本地分块，请重新回写");
      error.code = "EXTERNAL_FILE_CHANGED_DURING_UPLOAD";
      throw error;
    }
    return buffer;
  } finally {
    fsImpl.closeSync(fd);
  }
}

function createExternalUploadCoordinator(options = {}) {
  const sessions = options.externalFileSessions;
  if (!sessions ||
      typeof sessions.snapshotSession !== "function" ||
      typeof sessions.commitSession !== "function") {
    throw new TypeError("外部上传协调器需要外部文件会话存储");
  }
  const callLocalService = options.callLocalService;
  if (typeof callLocalService !== "function") {
    throw new TypeError("外部上传协调器需要本地服务请求函数");
  }
  const fsImpl = options.fsImpl || fs;
  const bindings = new Map();

  function pruneBindings() {
    while (bindings.size > MAX_BINDINGS) {
      const oldest = bindings.keys().next().value;
      if (oldest === undefined) break;
      const binding = bindings.get(oldest);
      bindings.delete(oldest);
      if (binding) {
        void cancelRemoteUpload(binding).catch(() => {});
      }
    }
  }

  function lookupBinding(payload = {}) {
    const uploadId = normalizeUploadId(payload.uploadId);
    if (!uploadId) {
      return coordinatorResult(
        "UPLOAD_ID_INVALID",
        "上传会话标识无效"
      );
    }
    const binding = bindings.get(uploadId);
    if (!binding) {
      return coordinatorResult(
        "UPLOAD_SESSION_LOST",
        "上传会话已失效，请重新开始上传"
      );
    }
    if ((payload.sessionId &&
          String(payload.sessionId) !== binding.sessionId) ||
        (payload.machineId &&
          String(payload.machineId) !== binding.machineId) ||
        (payload.remotePath &&
          String(payload.remotePath) !== binding.remotePath)) {
      return coordinatorResult(
        "UPLOAD_SESSION_MISMATCH",
        "上传会话与当前文件或节点不匹配"
      );
    }
    return { ok: true, uploadId, binding };
  }

  async function cancelRemoteUpload(bindingOrId) {
    const binding = typeof bindingOrId === "string"
      ? { uploadId: bindingOrId, machineId: "" }
      : bindingOrId;
    if (!binding?.uploadId) return { ok: true, canceled: false };
    try {
      return await callLocalService(
        "/node/files/uploadChunk/cancel",
        {
          id: binding.machineId,
          uploadId: binding.uploadId
        },
        { timeoutMs: 12_000 }
      );
    } catch (error) {
      return coordinatorResult(
        "UPLOAD_CANCEL_FAILED",
        error?.message || "无法取消远程分块上传"
      );
    }
  }

  function errorResponse(error, fallback) {
    return coordinatorResult(
      error?.code || "EXTERNAL_UPLOAD_ERROR",
      error?.message || fallback || "外部上传失败"
    );
  }

  async function begin(payload = {}) {
    const identity = {
      sessionId: payload.sessionId,
      remotePath: payload.remotePath,
      machineId: payload.machineId
    };
    let snapshot;
    try {
      snapshot = sessions.snapshotSession(identity);
    } catch (error) {
      return errorResponse(error, "无法读取本地外部文件状态");
    }
    if (!snapshot.changed) {
      return coordinatorResult(
        "EXTERNAL_FILE_UNCHANGED",
        "本地文件尚未修改",
        { unchanged: true }
      );
    }
    let resumeId = "";
    if (payload.uploadId) {
      const requestedId = normalizeUploadId(payload.uploadId);
      if (!requestedId) {
        return coordinatorResult("UPLOAD_ID_INVALID", "上传会话标识无效");
      }
      const existing = bindings.get(requestedId);
      if (existing &&
          existing.sessionId === snapshot.id &&
          existing.machineId === snapshot.machineId &&
          existing.remotePath === snapshot.remotePath &&
          existing.expectedSha256 === snapshot.sha256 &&
          existing.totalBytes === snapshot.size) {
        resumeId = requestedId;
      } else if (existing) {
        await cancelRemoteUpload(existing);
        bindings.delete(requestedId);
      }
    }
    const baseRequest = {
      id: snapshot.machineId,
      remotePath: snapshot.remotePath,
      expectedSha256: snapshot.sha256,
      totalBytes: snapshot.size,
      expectedRemoteMtime: snapshot.remoteMtime ?? undefined
    };
    if (payload.chunkSize !== undefined) {
      baseRequest.chunkSize = payload.chunkSize;
    }
    let result;
    try {
      result = await callLocalService(
        "/node/files/uploadChunk/begin",
        {
          ...baseRequest,
          ...(resumeId ? { uploadId: resumeId } : {})
        },
        { timeoutMs: 60_000 }
      );
    } catch (error) {
      return errorResponse(error, "无法开始分块上传");
    }
    if (!result?.ok &&
        resumeId &&
        ["UPLOAD_SESSION_LOST", "UPLOAD_SESSION_MISMATCH"].includes(result.code)) {
      bindings.delete(resumeId);
      resumeId = "";
      try {
        result = await callLocalService(
          "/node/files/uploadChunk/begin",
          baseRequest,
          { timeoutMs: 60_000 }
        );
      } catch (error) {
        return errorResponse(error, "无法开始分块上传");
      }
    }
    if (!result?.ok) {
      return result || coordinatorResult(
        "UPLOAD_BEGIN_FAILED",
        "无法开始分块上传"
      );
    }
    const uploadId = normalizeUploadId(result.uploadId);
    if (!uploadId) {
      return coordinatorResult(
        "UPLOAD_PROTOCOL_ERROR",
        "本地服务返回了无效的上传会话标识"
      );
    }
    const chunkSize = Number(result.chunkSize);
    const totalBytes = Number(result.totalBytes);
    const uploadedBytes = Number(result.uploadedBytes);
    if (!Number.isSafeInteger(chunkSize) ||
        chunkSize <= 0 ||
        totalBytes !== snapshot.size ||
        !Number.isSafeInteger(uploadedBytes) ||
        uploadedBytes < 0 ||
        uploadedBytes > totalBytes) {
      return coordinatorResult(
        "UPLOAD_PROTOCOL_ERROR",
        "本地服务返回了无效的分块上传状态"
      );
    }
    bindings.set(uploadId, {
      uploadId,
      sessionId: snapshot.id,
      machineId: snapshot.machineId,
      remotePath: snapshot.remotePath,
      localPath: snapshot.localPath,
      expectedSha256: snapshot.sha256,
      totalBytes,
      chunkSize,
      uploadedBytes,
      createdAt: Date.now(),
      updatedAt: Date.now()
    });
    pruneBindings();
    return {
      ok: true,
      uploadId,
      uploadedBytes,
      totalBytes,
      chunkSize,
      sha256: snapshot.sha256,
      resumed: Boolean(result.resumed)
    };
  }

  async function appendChunk(payload = {}) {
    const checked = lookupBinding(payload);
    if (!checked.ok) return checked;
    const { binding, uploadId } = checked;
    const offset = Number(payload.offset);
    if (!Number.isSafeInteger(offset) ||
        offset < 0 ||
        offset !== binding.uploadedBytes) {
      return coordinatorResult(
        "UPLOAD_OFFSET_MISMATCH",
        `分块偏移不连续，期望 ${binding.uploadedBytes}，收到 ${String(payload.offset)}`,
        {
          uploadedBytes: binding.uploadedBytes,
          totalBytes: binding.totalBytes
        }
      );
    }
    if (offset >= binding.totalBytes) {
      return coordinatorResult(
        "UPLOAD_COMPLETE",
        "所有分块已发送，请完成上传",
        {
          uploadedBytes: binding.uploadedBytes,
          totalBytes: binding.totalBytes
        }
      );
    }
    const length = Math.min(
      binding.chunkSize,
      binding.totalBytes - offset
    );
    let buffer;
    try {
      buffer = readLocalChunk(
        binding.localPath,
        offset,
        length,
        binding.totalBytes,
        fsImpl
      );
    } catch (error) {
      bindings.delete(uploadId);
      await cancelRemoteUpload(binding);
      return errorResponse(error, "无法读取本地分块");
    }
    let result;
    try {
      result = await callLocalService(
        "/node/files/uploadChunk/chunk",
        {
          id: binding.machineId,
          uploadId,
          offset,
          contentBase64: buffer.toString("base64")
        },
        { timeoutMs: 150_000 }
      );
    } catch (error) {
      return errorResponse(error, "远程分块写入失败");
    }
    if (!result?.ok) {
      if (TERMINAL_UPLOAD_CODES.has(result?.code)) {
        bindings.delete(uploadId);
      }
      return result || coordinatorResult(
        "UPLOAD_CHUNK_FAILED",
        "远程分块写入失败"
      );
    }
    const next = Number(result.uploadedBytes);
    if (!Number.isSafeInteger(next) || next !== offset + length) {
      return coordinatorResult(
        "UPLOAD_PROTOCOL_ERROR",
        "远程分块确认偏移无效"
      );
    }
    binding.uploadedBytes = next;
    binding.updatedAt = Date.now();
    return {
      ...result,
      uploadId,
      uploadedBytes: next,
      totalBytes: binding.totalBytes,
      offset,
      chunkBytes: length
    };
  }

  async function status(payload = {}) {
    const checked = lookupBinding(payload);
    if (!checked.ok) return checked;
    const { binding, uploadId } = checked;
    let result;
    try {
      result = await callLocalService(
        "/node/files/uploadChunk/status",
        {
          id: binding.machineId,
          uploadId
        },
        { timeoutMs: 20_000 }
      );
    } catch (error) {
      return errorResponse(error, "无法读取上传进度");
    }
    if (!result?.ok) {
      if (result?.code === "UPLOAD_SESSION_LOST") {
        bindings.delete(uploadId);
      }
      return result || coordinatorResult(
        "UPLOAD_STATUS_FAILED",
        "无法读取上传进度"
      );
    }
    const uploadedBytes = Number(result.uploadedBytes);
    if (Number.isSafeInteger(uploadedBytes) &&
        uploadedBytes >= binding.uploadedBytes &&
        uploadedBytes <= binding.totalBytes) {
      binding.uploadedBytes = uploadedBytes;
      binding.updatedAt = Date.now();
    }
    return {
      ...result,
      uploadId,
      uploadedBytes: binding.uploadedBytes,
      totalBytes: binding.totalBytes,
      sha256: binding.expectedSha256
    };
  }

  async function finish(payload = {}) {
    const checked = lookupBinding(payload);
    if (!checked.ok) return checked;
    const { binding, uploadId } = checked;
    let snapshot;
    try {
      snapshot = sessions.snapshotSession({
        sessionId: binding.sessionId,
        machineId: binding.machineId,
        remotePath: binding.remotePath
      });
    } catch (error) {
      bindings.delete(uploadId);
      await cancelRemoteUpload(binding);
      return errorResponse(error, "无法确认本地文件状态");
    }
    if (snapshot.sha256 !== binding.expectedSha256) {
      bindings.delete(uploadId);
      await cancelRemoteUpload(binding);
      return coordinatorResult(
        "EXTERNAL_FILE_CHANGED_DURING_UPLOAD",
        "上传期间本地文件再次发生变化，请重新回写最新版本"
      );
    }
    let result;
    try {
      result = await callLocalService(
        "/node/files/uploadChunk/finish",
        {
          id: binding.machineId,
          uploadId
        },
        { timeoutMs: 150_000 }
      );
    } catch (error) {
      return errorResponse(error, "无法完成远程分块上传");
    }
    if (!result?.ok) {
      if (TERMINAL_UPLOAD_CODES.has(result?.code) ||
          result?.code === "UPLOAD_SESSION_LOST") {
        bindings.delete(uploadId);
      }
      return result || coordinatorResult(
        "UPLOAD_FINISH_FAILED",
        "无法完成远程分块上传"
      );
    }
    let committed;
    try {
      committed = sessions.commitSession(
        {
          sessionId: binding.sessionId,
          machineId: binding.machineId,
          remotePath: binding.remotePath
        },
        {
          sha256: binding.expectedSha256,
          remoteMtime: Number.isFinite(Number(result.mtime))
            ? Number(result.mtime)
            : binding.remoteMtime
        }
      );
    } catch (error) {
      bindings.delete(uploadId);
      return coordinatorResult(
        error?.code || "EXTERNAL_COMMIT_FAILED",
        "远程文件已上传，但本地文件在确认前发生变化，请重新检查",
        { remoteWritten: true }
      );
    }
    bindings.delete(uploadId);
    const bytes = Number.isSafeInteger(Number(result.bytes))
      ? Number(result.bytes)
      : committed.size;
    return {
      ok: true,
      uploadId,
      remotePath: binding.remotePath,
      bytes,
      size: committed.size,
      sha256: committed.sha256,
      mtime: Number.isFinite(Number(result.mtime))
        ? Number(result.mtime)
        : committed.mtimeMs,
      remoteSize: Number.isFinite(Number(result.size))
        ? Number(result.size)
        : bytes,
      resumed: Boolean(result.resumed)
    };
  }

  async function cancel(payload = {}) {
    const uploadId = normalizeUploadId(payload.uploadId);
    if (!uploadId) {
      return coordinatorResult("UPLOAD_ID_INVALID", "上传会话标识无效");
    }
    const binding = bindings.get(uploadId);
    if (!binding) {
      return { ok: true, uploadId, canceled: false };
    }
    if ((payload.sessionId &&
          String(payload.sessionId) !== binding.sessionId) ||
        (payload.machineId &&
          String(payload.machineId) !== binding.machineId) ||
        (payload.remotePath &&
          String(payload.remotePath) !== binding.remotePath)) {
      return coordinatorResult(
        "UPLOAD_SESSION_MISMATCH",
        "上传会话与当前文件或节点不匹配"
      );
    }
    const result = await cancelRemoteUpload(binding);
    if (result?.ok || result?.code === "UPLOAD_SESSION_LOST") {
      bindings.delete(uploadId);
      return { ...result, uploadId };
    }
    return result || coordinatorResult(
      "UPLOAD_CANCEL_FAILED",
      "无法取消远程分块上传"
    );
  }

  async function cancelAll() {
    const active = [...bindings.values()];
    bindings.clear();
    await Promise.allSettled(
      active.map((binding) => cancelRemoteUpload(binding))
    );
    return active.length;
  }

  return {
    begin,
    appendChunk,
    status,
    finish,
    cancel,
    cancelAll,
    listBindings: () => [...bindings.values()].map((binding) => ({
      ...binding
    }))
  };
}

module.exports = {
  createExternalUploadCoordinator,
  readLocalChunk
};
