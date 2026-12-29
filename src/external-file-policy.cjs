const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const EXTERNAL_FILE_LIMIT_BYTES = 64 * 1024 * 1024;
const EXTERNAL_CACHE_NAME = "external-file-cache";
const HIGH_RISK_EXECUTABLE_EXTENSIONS = new Set([
  ".app",
  ".bat",
  ".cmd",
  ".com",
  ".command",
  ".desktop",
  ".exe",
  ".msi",
  ".pif",
  ".ps1",
  ".scr",
  ".sh",
  ".bash",
  ".zsh",
  ".vbs",
  ".vbe",
  ".wsf",
  ".wsh"
]);

function externalFileError(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

function safeFileLeaf(value) {
  const name = String(value || "");
  if (!name ||
      name.length > 160 ||
      name === "." ||
      name === ".." ||
      name.includes("/") ||
      name.includes("\\") ||
      /[\u0000-\u001f\u007f]/.test(name)) {
    return "";
  }
  return name;
}

function safeLocalName(name) {
  const raw = safeFileLeaf(path.basename(String(name || "")));
  if (!raw) return "remote-file";
  const cleaned = raw.replace(/[<>:"|?*]/g, "_").replace(/[ .]+$/g, "");
  if (!cleaned) return "remote-file";
  if (/^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\..*)?$/i.test(cleaned)) {
    return `file-${cleaned}`;
  }
  return cleaned;
}

function isHighRiskExecutablePath(filePath) {
  const extension = path.extname(String(filePath || "")).toLowerCase();
  return HIGH_RISK_EXECUTABLE_EXTENSIONS.has(extension);
}

function externalCacheRoot(userDataDirectory, create = false) {
  const root = String(userDataDirectory || "").trim();
  if (!root) throw externalFileError("EXTERNAL_CACHE_INVALID", "缺少应用数据目录");
  const requestedRoot = path.resolve(root);
  if (create) {
    fs.mkdirSync(requestedRoot, { recursive: true, mode: 0o700 });
  }
  let resolvedRoot;
  try {
    resolvedRoot = fs.realpathSync(requestedRoot);
  } catch {
    if (!create) return path.join(requestedRoot, EXTERNAL_CACHE_NAME);
    throw externalFileError("EXTERNAL_CACHE_INVALID", "应用数据目录不可用");
  }
  const cache = path.join(resolvedRoot, EXTERNAL_CACHE_NAME);
  if (create) {
    fs.mkdirSync(cache, { recursive: true, mode: 0o700 });
  }
  let cacheStats = null;
  try {
    cacheStats = fs.lstatSync(cache);
  } catch {}
  if (cacheStats && (cacheStats.isSymbolicLink() || !cacheStats.isDirectory())) {
    throw externalFileError("EXTERNAL_CACHE_INVALID", "外部文件缓存路径不是安全目录");
  }
  if (create) {
    fs.chmodSync(cache, 0o700);
  }
  if (!cacheStats) return cache;
  let resolvedCache;
  try {
    resolvedCache = fs.realpathSync(cache);
  } catch {
    throw externalFileError("EXTERNAL_CACHE_INVALID", "外部文件缓存目录不可访问");
  }
  if (!isInsideOrEqual(resolvedRoot, resolvedCache) ||
      resolvedCache !== path.join(resolvedRoot, EXTERNAL_CACHE_NAME)) {
    throw externalFileError("EXTERNAL_CACHE_INVALID", "外部文件缓存目录越界");
  }
  return resolvedCache;
}

function ensureExternalCacheDirectory(userDataDirectory, machineId, sessionId) {
  const root = externalCacheRoot(userDataDirectory, true);
  const machine = safeFileLeaf(String(machineId || ""));
  const session = safeFileLeaf(String(sessionId || ""));
  if (!machine || !session) {
    throw externalFileError("EXTERNAL_CACHE_INVALID", "外部文件缓存标识无效");
  }
  const directory = path.join(root, machine, session);
  const relative = path.relative(root, directory);
  if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) {
    throw externalFileError("EXTERNAL_CACHE_INVALID", "外部文件缓存路径越界");
  }
  const machineDir = path.join(root, machine);
  ensureCacheDirectory(machineDir);
  ensureCacheDirectory(directory);
  return directory;
}

function ensureCacheDirectory(directory) {
  let stats = null;
  try {
    stats = fs.lstatSync(directory);
  } catch (error) {
    if (error?.code !== "ENOENT") throw error;
  }
  if (!stats) {
    fs.mkdirSync(directory, { mode: 0o700 });
    stats = fs.lstatSync(directory);
  }
  if (stats.isSymbolicLink() || !stats.isDirectory()) {
    throw externalFileError("EXTERNAL_CACHE_INVALID", "外部文件缓存路径不是安全目录");
  }
  fs.chmodSync(directory, 0o700);
}

function isInsideOrEqual(root, candidate) {
  const base = path.resolve(root);
  const target = path.resolve(candidate);
  return target === base || target.startsWith(`${base}${path.sep}`);
}

function sha256File(filePath) {
  const digest = crypto.createHash("sha256");
  const flags = fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW || 0);
  const fd = fs.openSync(filePath, flags);
  try {
    const stats = fs.fstatSync(fd);
    if (!stats.isFile() || stats.size > EXTERNAL_FILE_LIMIT_BYTES) {
      throw externalFileError(
        stats.size > EXTERNAL_FILE_LIMIT_BYTES
          ? "EXTERNAL_FILE_TOO_LARGE"
          : "EXTERNAL_FILE_TYPE",
        stats.size > EXTERNAL_FILE_LIMIT_BYTES
          ? "本地文件超过 64 MB 安全上限"
          : "只能读取普通本地文件"
      );
    }
    const buffer = Buffer.allocUnsafe(1024 * 1024);
    let count = 0;
    while ((count = fs.readSync(fd, buffer, 0, buffer.length, null)) > 0) {
      digest.update(buffer.subarray(0, count));
    }
  } finally {
    fs.closeSync(fd);
  }
  return digest.digest("hex");
}

function readRegularFileBuffer(filePath, limit = EXTERNAL_FILE_LIMIT_BYTES) {
  let initialStats;
  try {
    initialStats = fs.lstatSync(filePath);
  } catch {
    throw externalFileError("EXTERNAL_FILE_MISSING", "本地文件不存在或不可访问");
  }
  if (!initialStats.isFile() || initialStats.isSymbolicLink()) {
    throw externalFileError("EXTERNAL_FILE_TYPE", "只能读取普通本地文件");
  }
  let resolved;
  try {
    resolved = fs.realpathSync(filePath);
  } catch {
    throw externalFileError("EXTERNAL_FILE_MISSING", "本地文件不存在或不可访问");
  }
  const flags = fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW || 0);
  let fd;
  try {
    fd = fs.openSync(resolved, flags);
  } catch {
    throw externalFileError("EXTERNAL_FILE_TYPE", "只能读取普通本地文件");
  }
  try {
    const stats = fs.fstatSync(fd);
    if (!stats.isFile()) {
      throw externalFileError("EXTERNAL_FILE_TYPE", "只能读取普通本地文件");
    }
    if (stats.size > limit) {
      throw externalFileError(
        "EXTERNAL_FILE_TOO_LARGE",
        `文件超过 ${Math.floor(limit / 1024 / 1024)} MB 安全上限`
      );
    }
    const buffer = fs.readFileSync(fd);
    const finalStats = fs.fstatSync(fd);
    if (finalStats.size !== stats.size ||
        finalStats.mtimeMs !== stats.mtimeMs ||
        buffer.length !== finalStats.size) {
      throw externalFileError(
        "EXTERNAL_FILE_CHANGED_DURING_READ",
        "本地文件在读取期间发生变化，请重试"
      );
    }
    if (buffer.length > limit) {
      throw externalFileError(
        "EXTERNAL_FILE_TOO_LARGE",
        `文件超过 ${Math.floor(limit / 1024 / 1024)} MB 安全上限`
      );
    }
    return { resolved, stats, buffer };
  } finally {
    fs.closeSync(fd);
  }
}

function verifySessionLocalFile(session) {
  let resolved;
  let stats;
  try {
    resolved = fs.realpathSync(session.localPath);
    stats = fs.lstatSync(resolved);
  } catch {
    throw externalFileError("EXTERNAL_FILE_MISSING", "本地文件已被移动或删除");
  }
  if (resolved !== session.localPath || !stats.isFile() || stats.isSymbolicLink()) {
    throw externalFileError(
      "EXTERNAL_FILE_PATH_CHANGED",
      "本地文件路径发生安全变化，请重新打开"
    );
  }
  if (stats.size > EXTERNAL_FILE_LIMIT_BYTES) {
    throw externalFileError(
      "EXTERNAL_FILE_TOO_LARGE",
      "本地修改后的文件超过 64 MB"
    );
  }
  return { resolved, stats };
}

module.exports = {
  EXTERNAL_FILE_LIMIT_BYTES,
  EXTERNAL_CACHE_NAME,
  HIGH_RISK_EXECUTABLE_EXTENSIONS,
  externalFileError,
  safeFileLeaf,
  safeLocalName,
  isHighRiskExecutablePath,
  externalCacheRoot,
  ensureExternalCacheDirectory,
  isInsideOrEqual,
  sha256File,
  readRegularFileBuffer,
  verifySessionLocalFile
};
