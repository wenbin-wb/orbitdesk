const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const { atomicWriteFile: sharedAtomicWriteFile } = require("./shared/fs-safe.cjs");
const { isPathInside: sharedIsPathInside } = require("./shared/path-safe.cjs");

const BACKUP_FORMAT = "orbitdesk-encrypted-backup";
const BACKUP_VERSION = 1;
const PAYLOAD_FORMAT = "orbitdesk-workspace-payload";
const PAYLOAD_VERSION = 1;
const ALLOWED_WORKSPACE_FILES = Object.freeze([
  "orbit-data.json",
  "orbit-secret.key",
  "known-hosts"
]);
const REQUIRED_WORKSPACE_FILE = "orbit-data.json";
const SCRYPT_SETTINGS = Object.freeze({
  N: 16384,
  r: 8,
  p: 1,
  keyLength: 32,
  maxmem: 64 * 1024 * 1024
});
const MAX_BACKUP_BYTES = 50 * 1024 * 1024;
const MAX_PAYLOAD_BYTES = 40 * 1024 * 1024;
const MAX_SOURCE_TOTAL_BYTES = 30 * 1024 * 1024;
const MAX_FILE_BYTES = Object.freeze({
  "orbit-data.json": 24 * 1024 * 1024,
  "orbit-secret.key": 32,
  "known-hosts": 4 * 1024 * 1024
});
const DEFAULT_SAFETY_BACKUP_RETENTION = 20;
const MIN_SAFETY_BACKUP_RETENTION = 1;
const MAX_SAFETY_BACKUP_RETENTION = 100;
const DEFAULT_BACKUP_CAPACITY_BYTES = 500 * 1024 * 1024;
const DEFAULT_BACKUP_CAPACITY_COUNT = 1000;
const MIN_BACKUP_CAPACITY_BYTES = 1;
const MAX_BACKUP_CAPACITY_BYTES = 1024 * 1024 * 1024 * 1024;
const MIN_BACKUP_CAPACITY_COUNT = 1;
const MAX_BACKUP_CAPACITY_COUNT = 100000;
const MAX_BACKUP_SCAN_DEPTH = 16;
const MAX_BACKUP_SCAN_ENTRIES = 100000;
const SNAPSHOT_EXPORT_FILENAME_PATTERN =
  /^[A-Za-z0-9][A-Za-z0-9._-]{0,180}\.orbitbackup$/;

class BackupError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "BackupError";
    this.code = code;
  }
}

function backupError(code, message) {
  return new BackupError(code, message);
}

function rejectSymlinkWithoutNoFollow(filePath, fsImpl, constants, onSymlink) {
  if (constants.O_NOFOLLOW || typeof fsImpl.lstatSync !== "function") return;
  let stats;
  try {
    stats = fsImpl.lstatSync(filePath);
  } catch (error) {
    if (error?.code === "ENOENT") return;
    throw error;
  }
  if (stats.isSymbolicLink()) throw onSymlink();
}

function validateBackupPassword(value) {
  if (typeof value !== "string") {
    throw backupError("INVALID_BACKUP_PASSWORD", "备份口令格式无效");
  }
  if (value.length < 8 || value.length > 128) {
    throw backupError("INVALID_BACKUP_PASSWORD", "备份口令长度需为 8–128 个字符");
  }
  if (value.includes("\0")) {
    throw backupError("INVALID_BACKUP_PASSWORD", "备份口令包含非法字符");
  }
  return value;
}

function encodeBase64(buffer) {
  return Buffer.from(buffer).toString("base64");
}

function decodeStrictBase64(value, label, options = {}) {
  const text = String(value ?? "");
  if (!text) {
    if (options.allowEmpty) return Buffer.alloc(0);
    throw backupError("INVALID_BACKUP_FORMAT", `${label}缺失`);
  }
  if (text.length % 4 !== 0 || !/^[A-Za-z0-9+/]+={0,2}$/.test(text)) {
    throw backupError("INVALID_BACKUP_FORMAT", `${label}编码无效`);
  }
  const buffer = Buffer.from(text, "base64");
  if (buffer.toString("base64") !== text) {
    throw backupError("INVALID_BACKUP_FORMAT", `${label}编码无效`);
  }
  if (Number.isInteger(options.length) && buffer.length !== options.length) {
    throw backupError("INVALID_BACKUP_FORMAT", `${label}长度无效`);
  }
  if (Number.isInteger(options.maxBytes) && buffer.length > options.maxBytes) {
    throw backupError("BACKUP_TOO_LARGE", `${label}超过安全上限`);
  }
  return buffer;
}

function validateWorkspaceDataBuffer(buffer) {
  let parsed;
  try {
    parsed = JSON.parse(buffer.toString("utf8"));
  } catch {
    throw backupError("BACKUP_INVALID_CONTENT", "工作区数据文件不是有效的 JSON");
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw backupError("BACKUP_INVALID_CONTENT", "工作区数据文件格式无效");
  }
  for (const key of ["machines", "groups", "commands", "batchTasks", "providers", "knowledge"]) {
    if (parsed[key] !== undefined && !Array.isArray(parsed[key])) {
      throw backupError("BACKUP_INVALID_CONTENT", `工作区数据字段 ${key} 格式无效`);
    }
  }
}

function validateWorkspaceFiles(input, options = {}) {
  const requireData = options.requireData !== false;
  if (!input || typeof input !== "object" || Array.isArray(input)) {
    throw backupError("BACKUP_INVALID_CONTENT", "工作区文件集合格式无效");
  }
  const entries = input instanceof Map
    ? [...input.entries()]
    : Object.entries(input);
  const files = {};
  let totalBytes = 0;
  for (const [name, raw] of entries) {
    if (!ALLOWED_WORKSPACE_FILES.includes(name)) {
      throw backupError("BACKUP_INVALID_CONTENT", "备份包含不允许的工作区文件");
    }
    if (Object.prototype.hasOwnProperty.call(files, name)) {
      throw backupError("BACKUP_INVALID_CONTENT", "备份包含重复的工作区文件");
    }
    const buffer = Buffer.isBuffer(raw)
      ? Buffer.from(raw)
      : raw instanceof Uint8Array
        ? Buffer.from(raw)
        : null;
    if (!buffer) {
      throw backupError("BACKUP_INVALID_CONTENT", `工作区文件 ${name} 内容无效`);
    }
    const limit = MAX_FILE_BYTES[name];
    if (buffer.length > limit) {
      throw backupError("BACKUP_TOO_LARGE", `工作区文件 ${name} 超过安全上限`);
    }
    if (name === "orbit-data.json") {
      validateWorkspaceDataBuffer(buffer);
    } else if (name === "orbit-secret.key" && buffer.length !== 32) {
      throw backupError("BACKUP_INVALID_CONTENT", "本机数据密钥长度无效");
    }
    totalBytes += buffer.length;
    if (totalBytes > MAX_SOURCE_TOTAL_BYTES) {
      throw backupError("BACKUP_TOO_LARGE", "工作区数据超过备份大小上限");
    }
    files[name] = buffer;
  }
  if (requireData && !files[REQUIRED_WORKSPACE_FILE]) {
    throw backupError("BACKUP_SOURCE_MISSING", "工作区数据文件缺失，无法完成备份");
  }
  return files;
}

function normalizeMetadata(metadata = {}) {
  const createdDate = metadata.createdAt
    ? new Date(metadata.createdAt)
    : new Date();
  const createdAt = Number.isNaN(createdDate.getTime())
    ? new Date().toISOString()
    : createdDate.toISOString();
  const appVersion = String(metadata.appVersion || "").slice(0, 64);
  return { createdAt, appVersion };
}

function deriveBackupKey(password, salt) {
  return crypto.scryptSync(
    String(password),
    salt,
    SCRYPT_SETTINGS.keyLength,
    {
      N: SCRYPT_SETTINGS.N,
      r: SCRYPT_SETTINGS.r,
      p: SCRYPT_SETTINGS.p,
      maxmem: SCRYPT_SETTINGS.maxmem
    }
  );
}

function authenticatedHeader(metadata, kdf, cipher) {
  return {
    format: BACKUP_FORMAT,
    version: BACKUP_VERSION,
    createdAt: metadata.createdAt,
    appVersion: metadata.appVersion,
    kdf: {
      algorithm: "scrypt",
      N: SCRYPT_SETTINGS.N,
      r: SCRYPT_SETTINGS.r,
      p: SCRYPT_SETTINGS.p,
      salt: kdf.salt
    },
    cipher: {
      algorithm: "aes-256-gcm",
      iv: cipher.iv
    }
  };
}

function encryptionAad(header) {
  return Buffer.from(JSON.stringify(header), "utf8");
}

function encryptBackupFiles(filesInput, passwordInput, metadataInput = {}) {
  const password = validateBackupPassword(passwordInput);
  const files = validateWorkspaceFiles(filesInput);
  const metadata = normalizeMetadata(metadataInput);
  const payload = {
    format: PAYLOAD_FORMAT,
    version: PAYLOAD_VERSION,
    createdAt: metadata.createdAt,
    appVersion: metadata.appVersion,
    files: ALLOWED_WORKSPACE_FILES
      .filter((name) => Object.prototype.hasOwnProperty.call(files, name))
      .map((name) => ({
        name,
        encoding: "base64",
        data: encodeBase64(files[name])
      }))
  };
  const payloadBuffer = Buffer.from(JSON.stringify(payload), "utf8");
  if (payloadBuffer.length > MAX_PAYLOAD_BYTES) {
    throw backupError("BACKUP_TOO_LARGE", "备份明文载荷超过安全上限");
  }
  const salt = crypto.randomBytes(16);
  const iv = crypto.randomBytes(12);
  const kdf = { salt: encodeBase64(salt) };
  const cipherHeader = { iv: encodeBase64(iv) };
  const header = authenticatedHeader(metadata, kdf, cipherHeader);
  const key = deriveBackupKey(password, salt);
  let encrypted;
  let tag;
  try {
    const cipher = crypto.createCipheriv("aes-256-gcm", key, iv);
    cipher.setAAD(encryptionAad(header));
    encrypted = Buffer.concat([
      cipher.update(payloadBuffer),
      cipher.final()
    ]);
    tag = cipher.getAuthTag();
  } finally {
    key.fill(0);
  }
  const envelope = {
    format: BACKUP_FORMAT,
    version: BACKUP_VERSION,
    createdAt: metadata.createdAt,
    appVersion: metadata.appVersion,
    kdf: {
      algorithm: "scrypt",
      N: SCRYPT_SETTINGS.N,
      r: SCRYPT_SETTINGS.r,
      p: SCRYPT_SETTINGS.p,
      salt: kdf.salt
    },
    cipher: {
      algorithm: "aes-256-gcm",
      iv: cipherHeader.iv,
      tag: encodeBase64(tag)
    },
    payload: encodeBase64(encrypted)
  };
  const buffer = Buffer.from(`${JSON.stringify(envelope)}\n`, "utf8");
  if (buffer.length > MAX_BACKUP_BYTES) {
    throw backupError("BACKUP_TOO_LARGE", "加密备份文件超过 50 MB 安全上限");
  }
  return {
    buffer,
    metadata: {
      format: BACKUP_FORMAT,
      version: BACKUP_VERSION,
      createdAt: metadata.createdAt,
      appVersion: metadata.appVersion
    }
  };
}

function parseEnvelope(bufferInput) {
  const buffer = Buffer.isBuffer(bufferInput)
    ? bufferInput
    : Buffer.from(bufferInput ?? []);
  if (!buffer.length || buffer.length > MAX_BACKUP_BYTES) {
    throw backupError(
      buffer.length ? "BACKUP_TOO_LARGE" : "INVALID_BACKUP_FORMAT",
      buffer.length ? "备份文件超过安全上限" : "备份文件为空"
    );
  }
  let envelope;
  try {
    envelope = JSON.parse(buffer.toString("utf8"));
  } catch {
    throw backupError("INVALID_BACKUP_FORMAT", "不是有效的 OrbitDesk 备份文件");
  }
  if (!envelope || typeof envelope !== "object" || Array.isArray(envelope)) {
    throw backupError("INVALID_BACKUP_FORMAT", "备份文件格式无效");
  }
  if (envelope.format !== BACKUP_FORMAT || envelope.version !== BACKUP_VERSION) {
    throw backupError("INVALID_BACKUP_FORMAT", "备份格式或版本不受支持");
  }
  if (typeof envelope.createdAt !== "string" ||
      envelope.createdAt.length > 64 ||
      !Number.isFinite(Date.parse(envelope.createdAt))) {
    throw backupError("INVALID_BACKUP_FORMAT", "备份创建时间无效");
  }
  if (typeof envelope.appVersion !== "string" || envelope.appVersion.length > 64) {
    throw backupError("INVALID_BACKUP_FORMAT", "备份版本信息无效");
  }
  const kdf = envelope.kdf;
  const cipher = envelope.cipher;
  if (!kdf || typeof kdf !== "object" || Array.isArray(kdf) ||
      kdf.algorithm !== "scrypt" ||
      kdf.N !== SCRYPT_SETTINGS.N ||
      kdf.r !== SCRYPT_SETTINGS.r ||
      kdf.p !== SCRYPT_SETTINGS.p) {
    throw backupError("INVALID_BACKUP_FORMAT", "备份密钥派生参数无效");
  }
  if (!cipher || typeof cipher !== "object" || Array.isArray(cipher) ||
      cipher.algorithm !== "aes-256-gcm") {
    throw backupError("INVALID_BACKUP_FORMAT", "备份加密参数无效");
  }
  const salt = decodeStrictBase64(kdf.salt, "KDF 盐值", { length: 16 });
  const iv = decodeStrictBase64(cipher.iv, "加密向量", { length: 12 });
  const tag = decodeStrictBase64(cipher.tag, "认证标签", { length: 16 });
  const encrypted = decodeStrictBase64(envelope.payload, "密文载荷", {
    maxBytes: MAX_PAYLOAD_BYTES
  });
  const metadata = {
    createdAt: envelope.createdAt,
    appVersion: envelope.appVersion
  };
  const header = authenticatedHeader(
    metadata,
    { salt: encodeBase64(salt) },
    { iv: encodeBase64(iv) }
  );
  return { metadata, salt, iv, tag, encrypted, header };
}

function decryptBackupFiles(bufferInput, passwordInput) {
  const password = validateBackupPassword(passwordInput);
  const parsed = parseEnvelope(bufferInput);
  const key = deriveBackupKey(password, parsed.salt);
  let payloadBuffer;
  try {
    const decipher = crypto.createDecipheriv("aes-256-gcm", key, parsed.iv);
    decipher.setAAD(encryptionAad(parsed.header));
    decipher.setAuthTag(parsed.tag);
    payloadBuffer = Buffer.concat([
      decipher.update(parsed.encrypted),
      decipher.final()
    ]);
  } catch {
    throw backupError(
      "BACKUP_AUTH_FAILED",
      "备份口令错误，或备份文件已被篡改"
    );
  } finally {
    key.fill(0);
  }
  if (payloadBuffer.length > MAX_PAYLOAD_BYTES) {
    throw backupError("BACKUP_TOO_LARGE", "备份明文载荷超过安全上限");
  }
  let payload;
  try {
    payload = JSON.parse(payloadBuffer.toString("utf8"));
  } catch {
    throw backupError("BACKUP_INVALID_CONTENT", "备份内容不是有效的 JSON");
  }
  if (!payload || typeof payload !== "object" || Array.isArray(payload) ||
      payload.format !== PAYLOAD_FORMAT ||
      payload.version !== PAYLOAD_VERSION ||
      !Array.isArray(payload.files)) {
    throw backupError("BACKUP_INVALID_CONTENT", "备份载荷格式无效");
  }
  if (payload.createdAt !== parsed.metadata.createdAt ||
      String(payload.appVersion || "") !== parsed.metadata.appVersion) {
    throw backupError("INVALID_BACKUP_FORMAT", "备份元数据不一致");
  }
  const files = {};
  for (const entry of payload.files) {
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw backupError("BACKUP_INVALID_CONTENT", "备份文件条目无效");
    }
    const name = String(entry.name || "");
    if (!ALLOWED_WORKSPACE_FILES.includes(name)) {
      throw backupError("BACKUP_INVALID_CONTENT", "备份包含不允许的文件路径");
    }
    if (Object.prototype.hasOwnProperty.call(files, name)) {
      throw backupError("BACKUP_INVALID_CONTENT", "备份包含重复文件");
    }
    if (entry.encoding !== "base64") {
      throw backupError("BACKUP_INVALID_CONTENT", "备份文件编码不受支持");
    }
    const fileBuffer = decodeStrictBase64(entry.data, `备份文件 ${name}`, {
      allowEmpty: name === "known-hosts",
      maxBytes: MAX_FILE_BYTES[name]
    });
    files[name] = fileBuffer;
  }
  const validated = validateWorkspaceFiles(files);
  return {
    files: validated,
    metadata: {
      format: BACKUP_FORMAT,
      version: BACKUP_VERSION,
      createdAt: parsed.metadata.createdAt,
      appVersion: parsed.metadata.appVersion
    }
  };
}

function readWorkspaceFiles(dataDir, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const validate = options.validate !== false;
  const requireData = options.requireData !== false;
  const files = {};
  for (const name of ALLOWED_WORKSPACE_FILES) {
    const filePath = path.join(dataDir, name);
    let stats;
    try {
      stats = fsImpl.lstatSync(filePath);
    } catch (error) {
      if (error?.code === "ENOENT") continue;
      throw error;
    }
    if (!stats.isFile() || stats.isSymbolicLink()) {
      throw backupError(
        "WORKSPACE_FILE_INVALID",
        `工作区文件 ${name} 不是普通文件`
      );
    }
    if (stats.size > MAX_FILE_BYTES[name]) {
      throw backupError(
        "BACKUP_TOO_LARGE",
        `工作区文件 ${name} 超过安全上限`
      );
    }
    files[name] = Buffer.from(fsImpl.readFileSync(filePath));
  }
  if (requireData && !files[REQUIRED_WORKSPACE_FILE]) {
    throw backupError("BACKUP_SOURCE_MISSING", "尚未创建工作区数据，无法备份");
  }
  return validate
    ? validateWorkspaceFiles(files, { requireData })
    : files;
}

function atomicWriteFile(filePath, data, fsImpl = fs, mode = 0o600) {
  return sharedAtomicWriteFile(filePath, data, {
    fsImpl,
    mode,
    directoryMode: 0o700
  });
}

function assertDestinationAvailable(filePath, fsImpl = fs) {
  let stats;
  try {
    stats = fsImpl.lstatSync(filePath);
  } catch (error) {
    if (error?.code === "ENOENT") return;
    throw backupError(
      "BACKUP_DESTINATION_UNSAFE",
      "无法检查导出目标路径"
    );
  }
  if (stats.isSymbolicLink() || !stats.isFile()) {
    throw backupError(
      "BACKUP_DESTINATION_UNSAFE",
      "导出目标必须是尚不存在的普通文件路径"
    );
  }
  throw backupError("BACKUP_DESTINATION_EXISTS", "导出目标已存在，拒绝覆盖");
}

function atomicWriteFileExclusive(filePath, data, fsImpl = fs, mode = 0o600) {
  const directory = path.dirname(filePath);
  try {
    fsImpl.mkdirSync(directory, { recursive: true, mode: 0o700 });
  } catch {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "无法创建导出目录");
  }
  assertDestinationAvailable(filePath, fsImpl);
  const temporaryFile = path.join(
    directory,
    `.${path.basename(filePath)}.tmp-${process.pid}-${crypto.randomBytes(6).toString("hex")}`
  );
  let descriptor;
  let created = false;
  try {
    descriptor = fsImpl.openSync(temporaryFile, "wx", mode);
    fsImpl.writeFileSync(descriptor, data);
    try {
      fsImpl.fsyncSync?.(descriptor);
    } catch {}
    fsImpl.closeSync(descriptor);
    descriptor = undefined;
    try {
      fsImpl.chmodSync(temporaryFile, mode);
    } catch {}
    try {
      fsImpl.linkSync(temporaryFile, filePath);
      created = true;
    } catch (error) {
      if (error?.code === "EEXIST") {
        throw backupError("BACKUP_DESTINATION_EXISTS", "导出目标已存在，拒绝覆盖");
      }
      const unsupported = [
        "EPERM",
        "EACCES",
        "ENOTSUP",
        "EOPNOTSUPP",
        "ENOSYS"
      ].includes(error?.code);
      if (!unsupported || typeof fsImpl.copyFileSync !== "function") throw error;
      const copyFlag = fsImpl.constants?.COPYFILE_EXCL ??
        fs.constants.COPYFILE_EXCL;
      try {
        fsImpl.copyFileSync(temporaryFile, filePath, copyFlag);
        created = true;
      } catch (copyError) {
        if (copyError?.code === "EEXIST") {
          throw backupError("BACKUP_DESTINATION_EXISTS", "导出目标已存在，拒绝覆盖");
        }
        throw copyError;
      }
    }
    try {
      fsImpl.chmodSync(filePath, mode);
    } catch {}
  } catch (error) {
    if (descriptor !== undefined) {
      try {
        fsImpl.closeSync(descriptor);
      } catch {}
    }
    if (created) {
      try {
        fsImpl.unlinkSync(filePath);
      } catch {}
    }
    if (error instanceof BackupError) throw error;
    if (error?.code === "EEXIST") {
      throw backupError("BACKUP_DESTINATION_EXISTS", "导出目标已存在，拒绝覆盖");
    }
    throw backupError("BACKUP_EXPORT_FAILED", "无法写入安全快照导出文件");
  } finally {
    try {
      fsImpl.unlinkSync(temporaryFile);
    } catch {}
  }
}

function removeIfPresent(filePath, fsImpl = fs) {
  try {
    fsImpl.rmSync(filePath, { force: true });
  } catch (error) {
    if (error?.code !== "ENOENT") throw error;
  }
}

function writeFileSet(dataDir, files, options = {}) {
  const fsImpl = options.fsImpl || fs;
  fsImpl.mkdirSync(dataDir, { recursive: true, mode: 0o700 });
  for (const name of ALLOWED_WORKSPACE_FILES) {
    const target = path.join(dataDir, name);
    if (Object.prototype.hasOwnProperty.call(files, name)) {
      atomicWriteFile(target, files[name], fsImpl, 0o600);
    } else {
      removeIfPresent(target, fsImpl);
    }
  }
}

function applyWorkspaceFiles(dataDir, filesInput, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const requireData = options.requireData !== undefined ? options.requireData : true;
  const nextFiles = validateWorkspaceFiles(filesInput, { requireData });
  let previousRaw = {};
  try {
    previousRaw = readWorkspaceFiles(dataDir, {
      fsImpl,
      requireData: false,
      validate: false
    });
  } catch (error) {
    throw backupError(
      "BACKUP_ROLLBACK_UNAVAILABLE",
      `无法读取当前工作区数据以建立回滚点：${error?.message || error}`
    );
  }
  try {
    writeFileSet(dataDir, nextFiles, { fsImpl });
  } catch (error) {
    let rollbackSucceeded = true;
    let rollbackError = null;
    try {
      writeFileSet(dataDir, previousRaw, { fsImpl });
    } catch (failure) {
      rollbackSucceeded = false;
      rollbackError = failure;
    }
    const restoreError = backupError(
      "BACKUP_RESTORE_FAILED",
      rollbackSucceeded
        ? `写入工作区数据失败，已回滚：${error?.message || error}`
        : `写入工作区数据失败，且回滚失败：${error?.message || error}；回滚错误：${rollbackError?.message || rollbackError}`
    );
    restoreError.rollbackSucceeded = rollbackSucceeded;
    restoreError.rollbackError = rollbackError
      ? String(rollbackError.stack || rollbackError.message || rollbackError)
      : "";
    restoreError.cause = error;
    throw restoreError;
  }
  return {
    restored: true,
    files: Object.keys(nextFiles).sort()
  };
}

function readBackupFile(filePath, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const constants = fsImpl.constants || fs.constants;
  const target = String(filePath || "");
  if (!target) throw backupError("INVALID_BACKUP_FORMAT", "未选择备份文件");
  const flags = constants.O_RDONLY | (constants.O_NOFOLLOW || 0);
  let descriptor;
  try {
    rejectSymlinkWithoutNoFollow(target, fsImpl, constants, () => {
      throw backupError("INVALID_BACKUP_FORMAT", "备份文件不能是符号链接");
    });
    descriptor = fsImpl.openSync(target, flags);
    const stats = fsImpl.fstatSync(descriptor);
    if (!stats.isFile()) {
      throw backupError("INVALID_BACKUP_FORMAT", "备份路径不是普通文件");
    }
    if (stats.size > MAX_BACKUP_BYTES) {
      throw backupError("BACKUP_TOO_LARGE", "备份文件超过 50 MB 安全上限");
    }
    if (stats.size <= 0) {
      throw backupError("INVALID_BACKUP_FORMAT", "备份文件为空");
    }
    const buffer = Buffer.alloc(stats.size);
    let offset = 0;
    while (offset < stats.size) {
      const read = fsImpl.readSync(
        descriptor,
        buffer,
        offset,
        stats.size - offset,
        offset
      );
      if (read <= 0) break;
      offset += read;
    }
    if (offset !== stats.size) {
      throw backupError("INVALID_BACKUP_FORMAT", "备份文件读取不完整");
    }
    return buffer;
  } catch (error) {
    if (error instanceof BackupError) throw error;
    if (error?.code === "ELOOP") {
      throw backupError("INVALID_BACKUP_FORMAT", "备份文件不能是符号链接");
    }
    throw backupError("INVALID_BACKUP_FORMAT", "无法读取备份文件");
  } finally {
    if (descriptor !== undefined) {
      try {
        fsImpl.closeSync(descriptor);
      } catch {}
    }
  }
}

function exportWorkspaceBackup(options = {}) {
  const fsImpl = options.fsImpl || fs;
  const dataDir = path.resolve(String(options.dataDir || ""));
  const destination = path.resolve(String(options.destination || ""));
  if (!options.dataDir || !destination) {
    throw backupError("INVALID_BACKUP_FORMAT", "缺少备份目标路径");
  }
  if (destination === dataDir || destination.startsWith(`${dataDir}${path.sep}`)) {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "备份不能写入工作区数据目录");
  }
  if (ALLOWED_WORKSPACE_FILES.some((name) => destination === path.join(dataDir, name))) {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "备份路径与工作区数据冲突");
  }
  const password = validateBackupPassword(options.password);
  const files = readWorkspaceFiles(dataDir, {
    fsImpl,
    requireData: true,
    validate: true
  });
  const encrypted = encryptBackupFiles(files, password, {
    appVersion: options.appVersion || ""
  });
  atomicWriteFile(destination, encrypted.buffer, fsImpl, 0o600);
  return {
    filePath: destination,
    size: encrypted.buffer.length,
    createdAt: encrypted.metadata.createdAt,
    appVersion: encrypted.metadata.appVersion
  };
}

function createSafetyBackup(filesInput, backupDirectory, passwordInput, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const password = validateBackupPassword(passwordInput);
  const files = validateWorkspaceFiles(filesInput);
  const directory = path.resolve(String(backupDirectory || ""));
  if (!backupDirectory) {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "缺少安全快照目录");
  }
  fsImpl.mkdirSync(directory, { recursive: true, mode: 0o700 });
  try {
    fsImpl.chmodSync(directory, 0o700);
  } catch {}
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const filePath = path.join(
    directory,
    `pre-restore-${stamp}-${crypto.randomBytes(4).toString("hex")}.orbitbackup`
  );
  const encrypted = encryptBackupFiles(files, password, {
    appVersion: options.appVersion || ""
  });
  atomicWriteFile(filePath, encrypted.buffer, fsImpl, 0o600);
  return {
    filePath,
    size: encrypted.buffer.length,
    createdAt: encrypted.metadata.createdAt
  };
}

const SAFETY_BACKUP_PATTERN = /^pre-restore-[A-Za-z0-9._-]+\.orbitbackup$/;

function normalizeSafetyBackupId(value) {
  const id = String(value ?? "").trim();
  if (!id ||
      id !== path.basename(id) ||
      id.includes("/") ||
      id.includes("\\") ||
      id.includes("..") ||
      !SAFETY_BACKUP_PATTERN.test(id)) {
    throw backupError("INVALID_BACKUP_ID", "安全快照标识无效");
  }
  return id;
}

function safetyBackupPath(backupDirectory, idInput, fsImpl = fs) {
  const directory = path.resolve(String(backupDirectory || ""));
  if (!backupDirectory) {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "缺少安全快照目录");
  }
  const id = normalizeSafetyBackupId(idInput);
  const filePath = path.resolve(directory, id);
  if (path.dirname(filePath) !== directory) {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "安全快照路径越界");
  }
  let stats;
  try {
    stats = fsImpl.lstatSync(filePath);
  } catch {
    throw backupError("BACKUP_SNAPSHOT_NOT_FOUND", "安全快照不存在");
  }
  if (stats.isSymbolicLink() || !stats.isFile()) {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "安全快照必须是普通文件");
  }
  if (stats.size > MAX_BACKUP_BYTES) {
    throw backupError("BACKUP_TOO_LARGE", "安全快照超过 50 MB 安全上限");
  }
  return { directory, id, filePath, stats };
}

function readEnvelopeMetadataHead(filePath, fsImpl = fs) {
  const constants = fsImpl.constants || fs.constants;
  let fd;
  try {
    rejectSymlinkWithoutNoFollow(filePath, fsImpl, constants, () => {
      throw backupError("INVALID_BACKUP_FORMAT", "安全快照不能是符号链接");
    });
    fd = fsImpl.openSync(
      filePath,
      constants.O_RDONLY | (constants.O_NOFOLLOW || 0)
    );
    const chunk = Buffer.alloc(8 * 1024);
    const chunks = [];
    let total = 0;
    let newlineOffset = -1;
    const maxHeadBytes = 256 * 1024;
    while (total < maxHeadBytes && newlineOffset < 0) {
      const read = fsImpl.readSync(fd, chunk, 0, chunk.length, total);
      if (read <= 0) break;
      const slice = Buffer.from(chunk.subarray(0, read));
      const relativeNewline = slice.indexOf(0x0a);
      if (relativeNewline >= 0) newlineOffset = total + relativeNewline;
      chunks.push(slice);
      total += read;
    }
    const combined = Buffer.concat(chunks);
    const headBytes = newlineOffset >= 0
      ? combined.subarray(0, newlineOffset)
      : combined;
    let envelope;
    try {
      envelope = JSON.parse(headBytes.toString("utf8"));
    } catch {
      throw backupError("INVALID_BACKUP_FORMAT", "安全快照元数据无效");
    }
    if (!envelope || typeof envelope !== "object" || Array.isArray(envelope)) {
      throw backupError("INVALID_BACKUP_FORMAT", "安全快照元数据无效");
    }
    const format = envelope.format;
    const version = Number(envelope.version);
    const createdAt = typeof envelope.createdAt === "string"
      ? envelope.createdAt
      : "";
    const appVersion = typeof envelope.appVersion === "string"
      ? envelope.appVersion
      : "";
    if (format !== BACKUP_FORMAT || version !== BACKUP_VERSION) {
      throw backupError("INVALID_BACKUP_FORMAT", "安全快照格式或版本不受支持");
    }
    if (!createdAt || createdAt.length > 64 || !Number.isFinite(Date.parse(createdAt))) {
      throw backupError("INVALID_BACKUP_FORMAT", "安全快照创建时间无效");
    }
    if (appVersion.length > 64) {
      throw backupError("INVALID_BACKUP_FORMAT", "安全快照版本信息无效");
    }
    return { createdAt, appVersion };
  } catch (error) {
    if (error?.code === "INVALID_BACKUP_FORMAT") throw error;
    throw backupError("INVALID_BACKUP_FORMAT", "无法读取安全快照元数据");
  } finally {
    if (fd !== undefined) {
      try {
        fsImpl.closeSync(fd);
      } catch {}
    }
  }
}

function listSafetyBackups(backupDirectoryInput, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const directory = path.resolve(String(backupDirectoryInput || ""));
  if (!backupDirectoryInput) return [];
  let entries;
  try {
    entries = fsImpl.readdirSync(directory, { withFileTypes: true });
  } catch (error) {
    if (error?.code === "ENOENT") return [];
    throw backupError("BACKUP_SNAPSHOT_LIST_FAILED", "无法读取安全快照目录");
  }
  const snapshots = [];
  for (const entry of entries) {
    if (!entry || !SAFETY_BACKUP_PATTERN.test(String(entry.name || ""))) continue;
    if (entry.isSymbolicLink?.() || !entry.isFile?.()) continue;
    try {
      const resolved = safetyBackupPath(directory, entry.name, fsImpl);
      const metadata = readEnvelopeMetadataHead(resolved.filePath, fsImpl);
      snapshots.push({
        id: resolved.id,
        name: resolved.id,
        size: resolved.stats.size,
        createdAt: metadata.createdAt,
        appVersion: metadata.appVersion
      });
    } catch {}
  }
  snapshots.sort((left, right) => {
    const timeDiff = Date.parse(right.createdAt) - Date.parse(left.createdAt);
    return timeDiff || right.name.localeCompare(left.name);
  });
  return snapshots.slice(0, 100);
}

function readSafetyBackupMetadata(backupDirectory, id, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const resolved = safetyBackupPath(backupDirectory, id, fsImpl);
  const metadata = readEnvelopeMetadataHead(resolved.filePath, fsImpl);
  return {
    id: resolved.id,
    name: resolved.id,
    size: resolved.stats.size,
    createdAt: metadata.createdAt,
    appVersion: metadata.appVersion
  };
}

function deleteSafetyBackup(backupDirectory, id, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const resolved = safetyBackupPath(backupDirectory, id, fsImpl);
  try {
    fsImpl.unlinkSync(resolved.filePath);
  } catch {
    throw backupError("BACKUP_SNAPSHOT_DELETE_FAILED", "无法删除安全快照");
  }
  return { deleted: true, id: resolved.id };
}

function readSafetyBackupFile(backupDirectory, id, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const resolved = safetyBackupPath(backupDirectory, id, fsImpl);
  return readBackupFile(resolved.filePath, { fsImpl });
}

function normalizeSnapshotExportFilename(value) {
  const name = String(value ?? "");
  if (!name ||
      name.length > 200 ||
      name !== path.basename(name) ||
      name.includes("/") ||
      name.includes("\\") ||
      name.includes("..") ||
      /[\0\r\n]/.test(name) ||
      !SNAPSHOT_EXPORT_FILENAME_PATTERN.test(name)) {
    throw backupError(
      "BACKUP_DESTINATION_UNSAFE",
      "导出文件名必须是以 .orbitbackup 结尾的安全文件名"
    );
  }
  return name;
}

function readSafetyBackupBytesForExport(filePath, fsImpl = fs) {
  const constants = fsImpl.constants || fs.constants;
  const flags = constants.O_RDONLY | (constants.O_NOFOLLOW || 0);
  let descriptor;
  try {
    rejectSymlinkWithoutNoFollow(filePath, fsImpl, constants, () => {
      throw backupError("BACKUP_DESTINATION_UNSAFE", "安全快照不能是符号链接");
    });
    descriptor = fsImpl.openSync(filePath, flags);
    const stats = fsImpl.fstatSync(descriptor);
    if (!stats.isFile() || stats.size > MAX_BACKUP_BYTES) {
      throw backupError(
        stats.size > MAX_BACKUP_BYTES ? "BACKUP_TOO_LARGE" : "BACKUP_DESTINATION_UNSAFE",
        stats.size > MAX_BACKUP_BYTES
          ? "安全快照超过 50 MB 安全上限"
          : "安全快照必须是普通文件"
      );
    }
    return Buffer.from(fsImpl.readFileSync(descriptor));
  } catch (error) {
    if (error instanceof BackupError) throw error;
    if (error?.code === "ELOOP") {
      throw backupError("BACKUP_DESTINATION_UNSAFE", "安全快照不能是符号链接");
    }
    throw backupError("BACKUP_EXPORT_FAILED", "无法读取安全快照内容");
  } finally {
    if (descriptor !== undefined) {
      try {
        fsImpl.closeSync(descriptor);
      } catch {}
    }
  }
}

function isPathInside(parentDirectory, candidatePath) {
  return sharedIsPathInside(parentDirectory, candidatePath, { allowEqual: true });
}

function canonicalDirectoryPath(input, fsImpl = fs) {
  const resolved = path.resolve(String(input || ""));
  try {
    return fsImpl.realpathSync(resolved);
  } catch {
    return resolved;
  }
}

function exportSafetyBackup(
  backupDirectoryInput,
  idInput,
  destinationInput,
  options = {}
) {
  const fsImpl = options.fsImpl || fs;
  const directory = path.resolve(String(backupDirectoryInput || ""));
  if (!backupDirectoryInput) {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "缺少安全快照目录");
  }
  const rawDestination = String(destinationInput || "");
  if (!rawDestination ||
      rawDestination.includes("\0") ||
      /[\\/]$/.test(rawDestination) ||
      rawDestination.split(/[\\/]/).some((segment) => segment === "..")) {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "导出目标路径无效");
  }
  const destination = path.resolve(rawDestination);
  const name = normalizeSnapshotExportFilename(path.basename(destination));
  if (name !== path.basename(destination)) {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "导出目标文件名无效");
  }

  const resolved = safetyBackupPath(directory, idInput, fsImpl);
  const metadata = readEnvelopeMetadataHead(resolved.filePath, fsImpl);

  let destinationDirectory;
  try {
    fsImpl.mkdirSync(path.dirname(destination), { recursive: true, mode: 0o700 });
    destinationDirectory = fsImpl.realpathSync(path.dirname(destination));
  } catch {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "无法访问导出目录");
  }
  const canonicalBackupDirectory = canonicalDirectoryPath(directory, fsImpl);
  const canonicalDestination = path.join(destinationDirectory, name);
  if (isPathInside(canonicalBackupDirectory, canonicalDestination)) {
    throw backupError(
      "BACKUP_DESTINATION_UNSAFE",
      "安全快照不能导出到备份数据目录"
    );
  }
  if (options.dataDir) {
    const canonicalDataDirectory = canonicalDirectoryPath(options.dataDir, fsImpl);
    if (isPathInside(canonicalDataDirectory, canonicalDestination)) {
      throw backupError(
        "BACKUP_DESTINATION_UNSAFE",
        "安全快照不能导出到工作区数据目录"
      );
    }
  }
  assertDestinationAvailable(destination, fsImpl);
  const buffer = readSafetyBackupBytesForExport(resolved.filePath, fsImpl);
  if (buffer.length > MAX_BACKUP_BYTES) {
    throw backupError("BACKUP_TOO_LARGE", "安全快照超过 50 MB 安全上限");
  }
  const sha256 = crypto.createHash("sha256").update(buffer).digest("hex");
  atomicWriteFileExclusive(destination, buffer, fsImpl, 0o600);
  return {
    id: resolved.id,
    name,
    filePath: destination,
    size: buffer.length,
    sha256,
    hash: sha256,
    createdAt: metadata.createdAt,
    appVersion: metadata.appVersion
  };
}

function normalizeSafetyBackupRetention(value) {
  const numeric = Number(value);
  if (!Number.isInteger(numeric) ||
      numeric < MIN_SAFETY_BACKUP_RETENTION ||
      numeric > MAX_SAFETY_BACKUP_RETENTION) {
    throw backupError(
      "INVALID_BACKUP_RETENTION",
      `安全快照保留数量必须是 ${MIN_SAFETY_BACKUP_RETENTION}–${MAX_SAFETY_BACKUP_RETENTION} 的整数`
    );
  }
  return numeric;
}

function normalizeBackupCapacityInteger(value, label, minimum, maximum) {
  let numeric = value;
  if (typeof numeric === "string" && /^\d+$/.test(numeric)) {
    numeric = Number(numeric);
  }
  if (typeof numeric !== "number" ||
      !Number.isSafeInteger(numeric) ||
      numeric < minimum ||
      numeric > maximum) {
    throw backupError(
      "INVALID_BACKUP_CAPACITY_THRESHOLD",
      `${label}必须是 ${minimum}–${maximum} 之间的整数`
    );
  }
  return numeric;
}

function normalizeBackupCapacityBytes(value) {
  return normalizeBackupCapacityInteger(
    value,
    "备份容量阈值（字节）",
    MIN_BACKUP_CAPACITY_BYTES,
    MAX_BACKUP_CAPACITY_BYTES
  );
}

function normalizeBackupCapacityCount(value) {
  return normalizeBackupCapacityInteger(
    value,
    "备份数量阈值",
    MIN_BACKUP_CAPACITY_COUNT,
    MAX_BACKUP_CAPACITY_COUNT
  );
}

function calculateBackupStorageUsage(backupDirectoryInput, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const directory = path.resolve(String(backupDirectoryInput || ""));
  const empty = {
    totalBytes: 0,
    totalCount: 0,
    snapshotBytes: 0,
    snapshotCount: 0,
    otherBytes: 0,
    otherCount: 0
  };
  if (!backupDirectoryInput) return empty;
  let rootStats;
  try {
    rootStats = fsImpl.lstatSync(directory);
  } catch (error) {
    if (error?.code === "ENOENT") return empty;
    throw backupError("BACKUP_STORAGE_USAGE_FAILED", "无法读取备份目录容量");
  }
  if (rootStats.isSymbolicLink() || !rootStats.isDirectory()) {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "备份目录必须是普通目录");
  }

  let totalBytes = 0;
  let totalCount = 0;
  let snapshotBytes = 0;
  let snapshotCount = 0;
  let scannedEntries = 0;
  const stack = [{ directory, depth: 0, root: true }];
  while (stack.length) {
    const current = stack.pop();
    let entries;
    try {
      entries = fsImpl.readdirSync(current.directory, { withFileTypes: true });
    } catch (error) {
      throw backupError(
        "BACKUP_STORAGE_USAGE_FAILED",
        `无法读取备份目录容量：${error?.message || "目录不可访问"}`
      );
    }
    for (const entry of entries) {
      scannedEntries += 1;
      if (scannedEntries > MAX_BACKUP_SCAN_ENTRIES) {
        throw backupError("BACKUP_STORAGE_USAGE_FAILED", "备份目录条目过多，无法完成容量统计");
      }
      const name = String(entry?.name || "");
      if (!name || name === "." || name === "..") continue;
      const entryPath = path.join(current.directory, name);
      let stats;
      try {
        stats = fsImpl.lstatSync(entryPath);
      } catch (error) {
        if (error?.code === "ENOENT") continue;
        throw backupError("BACKUP_STORAGE_USAGE_FAILED", "无法读取备份目录条目");
      }
      if (stats.isSymbolicLink()) continue;
      if (stats.isDirectory()) {
        if (current.depth < MAX_BACKUP_SCAN_DEPTH) {
          stack.push({
            directory: entryPath,
            depth: current.depth + 1,
            root: false
          });
        }
        continue;
      }
      if (!stats.isFile()) continue;
      const size = Math.max(0, Number(stats.size) || 0);
      totalBytes += size;
      totalCount += 1;
      if (current.root && SAFETY_BACKUP_PATTERN.test(name)) {
        snapshotBytes += size;
        snapshotCount += 1;
      }
    }
  }
  return {
    totalBytes,
    totalCount,
    snapshotBytes,
    snapshotCount,
    otherBytes: totalBytes - snapshotBytes,
    otherCount: totalCount - snapshotCount
  };
}

function evaluateBackupCapacity(usageInput = {}, thresholdsInput = {}) {
  const usage = usageInput && typeof usageInput === "object" ? usageInput : {};
  const thresholds = thresholdsInput && typeof thresholdsInput === "object"
    ? thresholdsInput
    : {};
  const toCount = (value) => {
    const numeric = Number(value);
    return Number.isFinite(numeric) && numeric > 0
      ? Math.trunc(numeric)
      : 0;
  };
  const totalBytes = toCount(usage.totalBytes);
  const totalCount = toCount(usage.totalCount);
  const snapshotBytes = toCount(usage.snapshotBytes);
  const snapshotCount = toCount(usage.snapshotCount);
  const otherBytes = usage.otherBytes === undefined
    ? Math.max(0, totalBytes - snapshotBytes)
    : toCount(usage.otherBytes);
  const otherCount = usage.otherCount === undefined
    ? Math.max(0, totalCount - snapshotCount)
    : toCount(usage.otherCount);
  const capacityBytes = normalizeBackupCapacityBytes(
    thresholds.capacityBytes === undefined
      ? DEFAULT_BACKUP_CAPACITY_BYTES
      : thresholds.capacityBytes
  );
  const capacityCount = normalizeBackupCapacityCount(
    thresholds.capacityCount === undefined
      ? DEFAULT_BACKUP_CAPACITY_COUNT
      : thresholds.capacityCount
  );
  const bytesAtLimit = totalBytes >= capacityBytes;
  const countAtLimit = totalCount >= capacityCount;
  return {
    totalBytes,
    totalCount,
    snapshotBytes,
    snapshotCount,
    otherBytes,
    otherCount,
    capacityBytes,
    capacityCount,
    bytesAtLimit,
    countAtLimit,
    alert: bytesAtLimit || countAtLimit
  };
}

function pruneSafetyBackups(backupDirectoryInput, keepCountInput, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const retentionCount = normalizeSafetyBackupRetention(keepCountInput);
  const directory = path.resolve(String(backupDirectoryInput || ""));
  if (!backupDirectoryInput) {
    throw backupError("BACKUP_DESTINATION_UNSAFE", "缺少安全快照目录");
  }
  let entries;
  try {
    entries = fsImpl.readdirSync(directory, { withFileTypes: true });
  } catch (error) {
    if (error?.code === "ENOENT") {
      return {
        ok: true,
        retentionCount,
        kept: 0,
        deleted: 0,
        deletedIds: []
      };
    }
    throw backupError("BACKUP_SNAPSHOT_LIST_FAILED", "无法读取安全快照目录");
  }
  const snapshots = [];
  for (const entry of entries) {
    if (!entry || !SAFETY_BACKUP_PATTERN.test(String(entry.name || ""))) continue;
    if (entry.isSymbolicLink?.() || !entry.isFile?.()) continue;
    try {
      const resolved = safetyBackupPath(directory, entry.name, fsImpl);
      const metadata = readEnvelopeMetadataHead(resolved.filePath, fsImpl);
      snapshots.push({
        id: resolved.id,
        createdAt: metadata.createdAt
      });
    } catch {}
  }
  snapshots.sort((left, right) => {
    const timeDiff = Date.parse(right.createdAt) - Date.parse(left.createdAt);
    return timeDiff || right.id.localeCompare(left.id);
  });
  const kept = snapshots.slice(0, retentionCount);
  const toDelete = snapshots.slice(retentionCount);
  const deletedIds = [];
  for (const snapshot of toDelete) {
    try {
      const resolved = safetyBackupPath(directory, snapshot.id, fsImpl);
      fsImpl.unlinkSync(resolved.filePath);
      deletedIds.push(snapshot.id);
    } catch {}
  }
  return {
    ok: deletedIds.length === toDelete.length,
    retentionCount,
    kept: kept.length,
    deleted: deletedIds.length,
    deletedIds
  };
}

module.exports = {
  BACKUP_FORMAT,
  BACKUP_VERSION,
  PAYLOAD_FORMAT,
  PAYLOAD_VERSION,
  ALLOWED_WORKSPACE_FILES,
  MAX_BACKUP_BYTES,
  MAX_PAYLOAD_BYTES,
  MAX_SOURCE_TOTAL_BYTES,
  MAX_FILE_BYTES,
  DEFAULT_SAFETY_BACKUP_RETENTION,
  MIN_SAFETY_BACKUP_RETENTION,
  MAX_SAFETY_BACKUP_RETENTION,
  DEFAULT_BACKUP_CAPACITY_BYTES,
  DEFAULT_BACKUP_CAPACITY_COUNT,
  MIN_BACKUP_CAPACITY_BYTES,
  MAX_BACKUP_CAPACITY_BYTES,
  MIN_BACKUP_CAPACITY_COUNT,
  MAX_BACKUP_CAPACITY_COUNT,
  BackupError,
  validateBackupPassword,
  validateWorkspaceFiles,
  encryptBackupFiles,
  decryptBackupFiles,
  readWorkspaceFiles,
  applyWorkspaceFiles,
  readBackupFile,
  exportWorkspaceBackup,
  createSafetyBackup,
  normalizeSafetyBackupId,
  listSafetyBackups,
  readSafetyBackupMetadata,
  deleteSafetyBackup,
  readSafetyBackupFile,
  normalizeSnapshotExportFilename,
  exportSafetyBackup,
  normalizeSafetyBackupRetention,
  normalizeBackupCapacityBytes,
  normalizeBackupCapacityCount,
  calculateBackupStorageUsage,
  evaluateBackupCapacity,
  pruneSafetyBackups
};
