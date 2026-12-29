const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const {
  EXTERNAL_FILE_LIMIT_BYTES,
  externalFileError,
  safeFileLeaf,
  safeLocalName,
  externalCacheRoot,
  ensureExternalCacheDirectory,
  isInsideOrEqual,
  sha256File,
  readRegularFileBuffer,
  verifySessionLocalFile
} = require("./external-file-policy.cjs");

function createExternalFileSessionStore(options = {}) {
  const fsImpl = options.fsImpl || fs;
  const maxSessions = options.maxSessions || 100;
  const sessions = new Map();
  const pendingSessions = new Map();
  let sequence = 0;

  function userDataRoot() {
    if (typeof options.userDataDirectory === "function") {
      return String(options.userDataDirectory() || "");
    }
    return String(options.userDataDirectory || "");
  }

  function prune() {
    while (sessions.size > maxSessions) {
      sessions.delete(sessions.keys().next().value);
    }
    while (pendingSessions.size > maxSessions) {
      pendingSessions.delete(pendingSessions.keys().next().value);
    }
  }

  function createSessionId() {
    sequence += 1;
    return `ext_${Date.now().toString(36)}_${sequence}`;
  }

  function resolveCacheDirectory(machineId, sessionId) {
    const root = externalCacheRoot(userDataRoot(), true);
    const directory = ensureExternalCacheDirectory(
      userDataRoot(),
      machineId,
      sessionId
    );
    const resolved = fsImpl.realpathSync(directory);
    if (!isInsideOrEqual(root, resolved)) {
      throw externalFileError("EXTERNAL_CACHE_INVALID", "外部文件缓存路径越界");
    }
    return resolved;
  }

  function prepareCacheFile(payload = {}) {
    const machineId = safeFileLeaf(String(payload.machineId || ""));
    const remotePath = String(payload.remotePath || "");
    if (!machineId || !remotePath || remotePath.includes("\0") ||
        /[\r\n]/.test(remotePath)) {
      return { ok: false, error: "缺少安全的远程文件信息" };
    }
    const originalName = safeLocalName(payload.name || path.posix.basename(remotePath));
    const sessionId = createSessionId();
    const directory = resolveCacheDirectory(machineId, sessionId);
    let localName = originalName;
    if (fsImpl.existsSync(path.join(directory, localName))) {
      const extension = path.extname(originalName);
      const stem = extension ? originalName.slice(0, -extension.length) : originalName;
      localName = `${stem} (${sessionId.slice(-6)})${extension}`;
    }
    const prepared = {
      id: sessionId,
      machineId,
      remotePath,
      name: originalName,
      localPath: path.join(directory, localName),
      localName,
      cacheDirectory: directory,
      size: 0,
      mtimeMs: 0,
      sha256: "",
      remoteMtime: null,
      openedAt: Date.now()
    };
    pendingSessions.set(sessionId, prepared);
    prune();
    return {
      ok: true,
      sessionId,
      machineId,
      remotePath,
      originalName,
      localPath: path.join(directory, localName),
      localName,
      cacheDirectory: directory,
      maxBytes: EXTERNAL_FILE_LIMIT_BYTES
    };
  }

  function registerOpened(payload = {}) {
    const sessionId = String(payload.sessionId || "");
    const machineId = String(payload.machineId || "");
    const remotePath = String(payload.remotePath || "");
    const expectedPath = String(payload.localPath || "");
    if (!sessionId || !machineId || !remotePath || !expectedPath) {
      throw externalFileError("EXTERNAL_SESSION_INVALID", "缺少外部文件会话信息");
    }
    const prepared = pendingSessions.get(sessionId);
    if (!prepared) {
      throw externalFileError("EXTERNAL_SESSION_INVALID", "外部文件缓存会话未授权或已使用");
    }
    if (prepared.machineId !== machineId || prepared.remotePath !== remotePath) {
      throw externalFileError("EXTERNAL_SESSION_MISMATCH", "外部文件缓存与远程目标不匹配");
    }
    if (path.resolve(expectedPath) !== prepared.localPath) {
      throw externalFileError("EXTERNAL_FILE_PATH_CHANGED", "本地缓存路径与授权会话不匹配");
    }
    const root = externalCacheRoot(userDataRoot(), true);
    let cacheDirectory;
    try {
      cacheDirectory = fsImpl.realpathSync(path.dirname(expectedPath));
    } catch {
      throw externalFileError("EXTERNAL_FILE_MISSING", "本地缓存文件不存在");
    }
    if (!isInsideOrEqual(root, cacheDirectory)) {
      throw externalFileError("EXTERNAL_FILE_PATH_INVALID", "本地缓存目录不在授权范围");
    }
    if (cacheDirectory !== prepared.cacheDirectory) {
      throw externalFileError("EXTERNAL_FILE_PATH_CHANGED", "本地缓存目录发生安全变化，请重新准备");
    }
    const expectedResolved = path.join(cacheDirectory, path.basename(expectedPath));
    const rawStats = fsImpl.lstatSync(expectedResolved, { throwIfNoEntry: false });
    if (rawStats && (rawStats.isSymbolicLink() || !rawStats.isFile())) {
      throw externalFileError("EXTERNAL_FILE_TYPE", "只能登记普通本地文件");
    }
    const opened = readRegularFileBuffer(expectedResolved, EXTERNAL_FILE_LIMIT_BYTES);
    if (opened.resolved !== prepared.localPath) {
      throw externalFileError("EXTERNAL_FILE_PATH_CHANGED", "本地缓存路径发生安全变化，请重新准备");
    }
    const record = {
      id: sessionId,
      machineId,
      remotePath,
      localPath: opened.resolved,
      name: safeLocalName(payload.name || path.basename(opened.resolved)),
      size: opened.stats.size,
      mtimeMs: opened.stats.mtimeMs,
      sha256: crypto.createHash("sha256").update(opened.buffer).digest("hex"),
      remoteMtime: Number(payload.remoteMtime) || null,
      openedAt: Date.now()
    };
    pendingSessions.delete(sessionId);
    sessions.set(sessionId, record);
    prune();
    return { ...record };
  }

  function getSession(payload = {}) {
    const session = sessions.get(String(payload.sessionId || ""));
    if (!session) {
      throw externalFileError("EXTERNAL_SESSION_EXPIRED", "外部文件会话已失效，请重新打开");
    }
    if (String(payload.machineId || "") !== session.machineId ||
        String(payload.remotePath || "") !== session.remotePath) {
      throw externalFileError("EXTERNAL_SESSION_MISMATCH", "外部文件会话与远程目标不匹配");
    }
    return session;
  }

  function verifySession(payload = {}) {
    const session = getSession(payload);
    const verified = verifySessionLocalFile(session);
    if (verified.resolved !== session.localPath) {
      throw externalFileError("EXTERNAL_FILE_PATH_CHANGED", "本地文件路径发生安全变化，请重新打开");
    }
    return { session, ...verified };
  }

  function snapshotSession(payload = {}) {
    const { session, stats } = verifySession(payload);
    if (stats.size > EXTERNAL_FILE_LIMIT_BYTES) {
      throw externalFileError("EXTERNAL_FILE_TOO_LARGE", "本地修改后的文件超过 64 MB");
    }
    if (stats.size === session.size && stats.mtimeMs === session.mtimeMs) {
      return {
        ...session,
        size: stats.size,
        mtimeMs: stats.mtimeMs,
        sha256: session.sha256,
        changed: false
      };
    }
    const sha256 = sha256File(session.localPath);
    const metadata = {
      stats,
      sha256,
      changed: sha256 !== session.sha256
    };
    return {
      ...session,
      size: metadata.stats.size,
      mtimeMs: metadata.stats.mtimeMs,
      sha256: metadata.sha256,
      changed: metadata.changed
    };
  }

  function prepareExternalUpload(payload = {}) {
    const session = getSession(payload);
    const verified = verifySessionLocalFile(session);
    if (verified.resolved !== session.localPath) {
      throw externalFileError("EXTERNAL_FILE_PATH_CHANGED", "本地文件路径发生安全变化，请重新打开");
    }
    const opened = readRegularFileBuffer(verified.resolved, EXTERNAL_FILE_LIMIT_BYTES);
    const bytes = opened.buffer;
    if (!bytes.length) {
      throw externalFileError("EXTERNAL_FILE_EMPTY", "本地文件为空，无法回写");
    }
    const sha256 = crypto.createHash("sha256").update(bytes).digest("hex");
    if (sha256 === session.sha256) {
      throw externalFileError("EXTERNAL_FILE_UNCHANGED", "本地文件尚未修改");
    }
    return {
      session,
      bytes,
      expectedSha256: sha256,
      size: bytes.length,
      localPath: verified.resolved
    };
  }

  function commitSession(payload = {}, metadata = {}) {
    const session = getSession(payload);
    const verified = verifySessionLocalFile(session);
    if (verified.resolved !== session.localPath) {
      throw externalFileError("EXTERNAL_FILE_PATH_CHANGED", "本地文件路径发生安全变化，请重新打开");
    }
    const opened = readRegularFileBuffer(verified.resolved, EXTERNAL_FILE_LIMIT_BYTES);
    const currentHash = crypto.createHash("sha256").update(opened.buffer).digest("hex");
    const expected = String(metadata.sha256 || payload.sha256 || "");
    if (expected && currentHash !== expected) {
      throw externalFileError(
        "EXTERNAL_FILE_CHANGED_DURING_UPLOAD",
        "上传期间本地文件再次发生变化：远程已收到上一份快照，请重新回写最新版本"
      );
    }
    session.mtimeMs = opened.stats.mtimeMs;
    session.sha256 = currentHash;
    session.size = opened.buffer.length;
    session.committedAt = Date.now();
    if (metadata.remoteMtime !== undefined && metadata.remoteMtime !== null) {
      session.remoteMtime = Number(metadata.remoteMtime);
    }
    return {
      sha256: currentHash,
      size: opened.buffer.length,
      mtimeMs: opened.stats.mtimeMs,
      remotePath: session.remotePath,
      machineId: session.machineId,
      localPath: session.localPath,
      remoteMtime: session.remoteMtime
    };
  }

  function discardCache(payload = {}) {
    const sessionId = String(payload.sessionId || "");
    const session = sessions.get(sessionId) || pendingSessions.get(sessionId);
    if (!session) {
      throw externalFileError("EXTERNAL_SESSION_EXPIRED", "外部文件会话已失效");
    }
    if (String(payload.machineId || "") !== session.machineId ||
        String(payload.remotePath || "") !== session.remotePath) {
      throw externalFileError("EXTERNAL_SESSION_MISMATCH", "外部文件会话与远程目标不匹配");
    }
    const directory = path.dirname(session.localPath);
    const root = externalCacheRoot(userDataRoot(), true);
    if (!isInsideOrEqual(root, directory) || directory === root) {
      throw externalFileError("EXTERNAL_CACHE_INVALID", "拒绝清理授权缓存之外的路径");
    }
    const machineDirectory = path.dirname(directory);
    fsImpl.rmSync(directory, { recursive: true, force: true });
    sessions.delete(session.id);
    pendingSessions.delete(session.id);
    try {
      if (fsImpl.existsSync(machineDirectory) &&
          fsImpl.readdirSync(machineDirectory).length === 0) {
        fsImpl.rmdirSync(machineDirectory);
      }
    } catch {}
    return { ok: true };
  }

  function clearAll() {
    sessions.clear();
    pendingSessions.clear();
    let root = "";
    try {
      root = externalCacheRoot(userDataRoot(), false);
      fsImpl.rmSync(root, { recursive: true, force: true });
    } catch {}
  }

  return {
    prepareCacheFile,
    registerOpened,
    getSession,
    verifySession,
    snapshotSession,
    prepareExternalUpload,
    commitSession,
    discardCache,
    clearAll,
    listSessions: () => [...sessions.values()].map((session) => ({ ...session }))
  };
}

module.exports = {
  createExternalFileSessionStore
};
