const crypto = require("node:crypto");

const ENVELOPE_FORMAT = "orbitdesk-github-sync";
const ENVELOPE_VERSION = 1;
const PAYLOAD_FORMAT = "orbitdesk-sync-payload";
const PAYLOAD_VERSION = 1;
const DEFAULT_SYNC_PATH = "orbitdesk/workspace-sync.json";
const DEFAULT_SYNC_INTERVAL_MINUTES = 15;
const MIN_SYNC_INTERVAL_MINUTES = 1;
const MAX_SYNC_INTERVAL_MINUTES = 1440;
const MAX_SYNC_FILE_BYTES = 48 * 1024 * 1024;
const MIN_PASSPHRASE_LENGTH = 8;
const MAX_PASSPHRASE_LENGTH = 128;
const GITHUB_API_BASE = "https://api.github.com";
const GITHUB_REQUEST_TIMEOUT_MS = 20000;
const SCRYPT_SETTINGS = Object.freeze({
  N: 16384,
  r: 8,
  p: 1,
  maxmem: 64 * 1024 * 1024
});
const REPO_PATTERN = /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/;
const BRANCH_PATTERN = /^[A-Za-z0-9._/-]{1,120}$/;
const PATH_PATTERN = /^[A-Za-z0-9._/-]{1,240}$/;
const S3_BUCKET_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._-]{0,62}$/;
const S3_REGION_PATTERN = /^[A-Za-z0-9-]{1,48}$/;
const TOKEN_PATTERN = /^[^\s\u0000-\u001f\u007f]{8,500}$/;
const SECRET_PATTERN = /^[^\s\u0000-\u001f\u007f]{1,500}$/;
const SYNC_PROVIDERS = Object.freeze(["github", "webdav", "s3"]);

const SCOPE_DEFINITIONS = Object.freeze({
  machines: Object.freeze(["groups", "machines"]),
  commands: Object.freeze(["commands", "commandLabels", "commandCategories", "commandGroups"]),
  tasks: Object.freeze(["batchTasks", "composeSchedules"]),
  aiProviders: Object.freeze(["providers"]),
  aiKnowledge: Object.freeze([
    "skills",
    "knowledge",
    "customTools",
    "tools",
    "toolOptions",
    "settingsOptions"
  ]),
  settings: Object.freeze(["settings"])
});
const DEFAULT_SCOPES = Object.freeze({
  machines: true,
  commands: true,
  tasks: true,
  aiProviders: true,
  aiKnowledge: true,
  settings: false,
  credentials: false
});
const SCOPE_KEYS = Object.keys(DEFAULT_SCOPES);
const MACHINE_RUNTIME_FIELDS = Object.freeze([
  "statusState",
  "online",
  "lastCheckedAt",
  "latencyMs",
  "refreshError",
  "cpu",
  "memory",
  "disk",
  "disks",
  "uptime",
  "processCount",
  "hostKeyFingerprint",
  "hostKeyAlgorithm",
  "hostKeyVerifiedAt",
  "metricsVersion",
  "loginShell",
  "rebootState"
]);
const MACHINE_SECRET_FIELDS = Object.freeze([
  "authValue",
  "authValueEnc",
  "password",
  "keyPass",
  "keyPassEnc",
  "sudoPassword",
  "sudoPasswordEnc",
  "hasCredential",
  "hasSudoPassword"
]);

function syncError(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

function clone(value) {
  if (value === undefined) return undefined;
  return JSON.parse(JSON.stringify(value));
}

function isPlainObject(value) {
  return Boolean(value) &&
    typeof value === "object" &&
    !Array.isArray(value);
}

function deepEqual(left, right) {
  if (left === right) return true;
  if (typeof left !== typeof right || left === null || right === null) return false;
  if (Array.isArray(left) || Array.isArray(right)) {
    if (!Array.isArray(left) || !Array.isArray(right) || left.length !== right.length) {
      return false;
    }
    return left.every((item, index) => deepEqual(item, right[index]));
  }
  if (typeof left !== "object") return false;
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  if (leftKeys.length !== rightKeys.length) return false;
  return leftKeys.every((key) =>
    Object.prototype.hasOwnProperty.call(right, key) &&
    deepEqual(left[key], right[key])
  );
}

function normalizeScopes(input) {
  const source = isPlainObject(input) ? input : {};
  const scopes = {};
  for (const key of SCOPE_KEYS) {
    scopes[key] = source[key] === undefined
      ? DEFAULT_SCOPES[key] === true
      : source[key] === true;
  }
  return scopes;
}

function validateRepo(repo) {
  return REPO_PATTERN.test(String(repo || ""));
}

function validateBranch(branch) {
  const value = String(branch || "");
  return BRANCH_PATTERN.test(value) &&
    !value.includes("..") &&
    !value.startsWith("/") &&
    !value.endsWith("/") &&
    !value.endsWith(".");
}

function validateSyncPath(syncPath) {
  const value = String(syncPath || "");
  if (!PATH_PATTERN.test(value) || value.startsWith("/") || value.includes("//")) {
    return false;
  }
  return !value.split("/").some((part) => !part || part === "." || part === "..");
}

function validateHttpUrl(value, label) {
  let parsed;
  try {
    parsed = new URL(String(value || ""));
  } catch {
    throw syncError("INVALID_SYNC_URL", `${label}必须是有效的 HTTP/HTTPS 地址`);
  }
  if (!["http:", "https:"].includes(parsed.protocol)) {
    throw syncError("INVALID_SYNC_URL", `${label}仅支持 HTTP/HTTPS 地址`);
  }
  if (parsed.username || parsed.password) {
    throw syncError("INVALID_SYNC_URL", `${label}不能包含账号密码，请填写在凭据字段中`);
  }
  return parsed;
}

function validateSyncPassphrase(passphrase) {
  if (typeof passphrase !== "string" ||
      passphrase.length < MIN_PASSPHRASE_LENGTH ||
      passphrase.length > MAX_PASSPHRASE_LENGTH ||
      passphrase.includes("\0")) {
    throw syncError(
      "INVALID_SYNC_PASSPHRASE",
      `同步口令长度需为 ${MIN_PASSPHRASE_LENGTH}–${MAX_PASSPHRASE_LENGTH} 个字符`
    );
  }
  return passphrase;
}

function normalizeGithubSyncConfig(input) {
  const source = isPlainObject(input) ? input : {};
  const interval = Number(source.intervalMinutes);
  const scopes = normalizeScopes(source.scopes);
  const provider = SYNC_PROVIDERS.includes(String(source.provider || ""))
    ? String(source.provider)
    : "github";
  return {
    enabled: source.enabled === true,
    provider,
    repo: String(source.repo || "").trim(),
    branch: String(source.branch || "main").trim() || "main",
    path: String(source.path || DEFAULT_SYNC_PATH).trim() || DEFAULT_SYNC_PATH,
    webdavUrl: String(source.webdavUrl || "").trim(),
    webdavUsername: String(source.webdavUsername || "").trim(),
    s3Endpoint: String(source.s3Endpoint || "").trim(),
    s3Region: String(source.s3Region || "us-east-1").trim() || "us-east-1",
    s3Bucket: String(source.s3Bucket || "").trim(),
    s3AccessKeyId: String(source.s3AccessKeyId || "").trim(),
    mode: source.mode === "pull" ? "pull" : "bidirectional",
    intervalMinutes: Number.isInteger(interval)
      ? Math.min(MAX_SYNC_INTERVAL_MINUTES, Math.max(MIN_SYNC_INTERVAL_MINUTES, interval))
      : DEFAULT_SYNC_INTERVAL_MINUTES,
    scopes,
    deviceId: String(source.deviceId || "").trim().slice(0, 100),
    lastSyncedAt: Number(source.lastSyncedAt) > 0 ? Number(source.lastSyncedAt) : 0,
    lastResult: isPlainObject(source.lastResult) ? clone(source.lastResult) : null,
    token: typeof source.token === "string" ? source.token.trim() : "",
    tokenEnc: typeof source.tokenEnc === "string" ? source.tokenEnc : "",
    webdavPassword: typeof source.webdavPassword === "string"
      ? source.webdavPassword
      : "",
    webdavPasswordEnc: typeof source.webdavPasswordEnc === "string"
      ? source.webdavPasswordEnc
      : "",
    s3SecretAccessKey: typeof source.s3SecretAccessKey === "string"
      ? source.s3SecretAccessKey
      : "",
    s3SecretAccessKeyEnc: typeof source.s3SecretAccessKeyEnc === "string"
      ? source.s3SecretAccessKeyEnc
      : "",
    passphrase: typeof source.passphrase === "string" ? source.passphrase : "",
    passphraseEnc: typeof source.passphraseEnc === "string" ? source.passphraseEnc : ""
  };
}

function validateGithubSyncConfig(config, options = {}) {
  const normalized = normalizeGithubSyncConfig(config);
  if (!validateSyncPath(normalized.path)) {
    throw syncError("INVALID_SYNC_PATH", "同步文件路径必须是相对安全路径");
  }
  if (normalized.provider === "github") {
    if (!validateRepo(normalized.repo)) {
      throw syncError("INVALID_SYNC_REPO", "GitHub 仓库格式应为 owner/repo");
    }
    if (!validateBranch(normalized.branch)) {
      throw syncError("INVALID_SYNC_BRANCH", "GitHub 分支名称格式无效");
    }
  } else if (normalized.provider === "webdav") {
    const webdavUrl = validateHttpUrl(normalized.webdavUrl, "WebDAV 地址");
    if (webdavUrl.search || webdavUrl.hash) {
      throw syncError("INVALID_SYNC_URL", "WebDAV 地址不能包含查询参数或锚点");
    }
    if (!normalized.webdavUsername ||
        normalized.webdavUsername.length > 200 ||
        /[\u0000-\u001f\u007f]/.test(normalized.webdavUsername)) {
      throw syncError("INVALID_WEBDAV_USERNAME", "WebDAV 用户名无效");
    }
  } else if (normalized.provider === "s3") {
    const s3Endpoint = validateHttpUrl(normalized.s3Endpoint, "S3 Endpoint");
    if (s3Endpoint.search || s3Endpoint.hash) {
      throw syncError("INVALID_SYNC_URL", "S3 Endpoint 不能包含查询参数或锚点");
    }
    if (!S3_REGION_PATTERN.test(normalized.s3Region)) {
      throw syncError("INVALID_S3_REGION", "S3 区域格式无效");
    }
    if (!S3_BUCKET_PATTERN.test(normalized.s3Bucket)) {
      throw syncError("INVALID_S3_BUCKET", "S3 Bucket 名称无效");
    }
    if (!TOKEN_PATTERN.test(normalized.s3AccessKeyId)) {
      throw syncError("INVALID_S3_ACCESS_KEY", "请填写有效的 S3 Access Key ID");
    }
  }
  if (options.requireEnabled && !normalized.enabled) {
    throw syncError("SYNC_DISABLED", "云同步尚未启用");
  }
  if (options.requireEnabled || options.requireCredentials) {
    if (normalized.provider === "github" && !TOKEN_PATTERN.test(normalized.token)) {
      throw syncError("INVALID_GITHUB_TOKEN", "请填写有效的 GitHub 访问令牌");
    }
    if (normalized.provider === "webdav" &&
        (!SECRET_PATTERN.test(normalized.webdavPassword))) {
      throw syncError("INVALID_WEBDAV_PASSWORD", "请填写有效的 WebDAV 密码或应用令牌");
    }
    if (normalized.provider === "s3" &&
        !SECRET_PATTERN.test(normalized.s3SecretAccessKey)) {
      throw syncError("INVALID_S3_SECRET", "请填写有效的 S3 Secret Access Key");
    }
    if (options.requirePassphrase !== false) {
      validateSyncPassphrase(normalized.passphrase);
    }
  }
  if (!Object.entries(SCOPE_DEFINITIONS).some(([key]) => normalized.scopes[key])) {
    throw syncError("NO_SYNC_SCOPES", "至少选择一项要同步的内容");
  }
  return normalized;
}

function deriveSyncKey(passphrase, salt) {
  return crypto.scryptSync(
    passphrase,
    salt,
    32,
    SCRYPT_SETTINGS
  );
}

function encryptSyncPayload(payload, passphrase) {
  validateSyncPassphrase(passphrase);
  const salt = crypto.randomBytes(16);
  const iv = crypto.randomBytes(12);
  const key = deriveSyncKey(passphrase, salt);
  const cipher = crypto.createCipheriv("aes-256-gcm", key, iv);
  cipher.setAAD(Buffer.from(`${ENVELOPE_FORMAT}:${ENVELOPE_VERSION}`, "utf8"));
  const plaintext = Buffer.from(JSON.stringify(payload), "utf8");
  const ciphertext = Buffer.concat([cipher.update(plaintext), cipher.final()]);
  return {
    format: ENVELOPE_FORMAT,
    version: ENVELOPE_VERSION,
    createdAt: new Date().toISOString(),
    kdf: {
      algorithm: "scrypt",
      N: SCRYPT_SETTINGS.N,
      r: SCRYPT_SETTINGS.r,
      p: SCRYPT_SETTINGS.p,
      salt: salt.toString("base64")
    },
    cipher: {
      algorithm: "aes-256-gcm",
      iv: iv.toString("base64"),
      tag: cipher.getAuthTag().toString("base64")
    },
    payload: ciphertext.toString("base64")
  };
}

function decryptSyncPayload(envelope, passphrase) {
  validateSyncPassphrase(passphrase);
  if (!isPlainObject(envelope) ||
      envelope.format !== ENVELOPE_FORMAT ||
      Number(envelope.version) !== ENVELOPE_VERSION) {
    throw syncError("INVALID_SYNC_FILE", "不是有效的 OrbitDesk GitHub 同步文件");
  }
  const kdf = envelope.kdf;
  const cipherInfo = envelope.cipher;
  if (!isPlainObject(kdf) ||
      kdf.algorithm !== "scrypt" ||
      !isPlainObject(cipherInfo) ||
      cipherInfo.algorithm !== "aes-256-gcm") {
    throw syncError("INVALID_SYNC_FILE", "同步文件加密参数不受支持");
  }
  const salt = Buffer.from(String(kdf.salt || ""), "base64");
  const iv = Buffer.from(String(cipherInfo.iv || ""), "base64");
  const tag = Buffer.from(String(cipherInfo.tag || ""), "base64");
  const ciphertext = Buffer.from(String(envelope.payload || ""), "base64");
  if (salt.length !== 16 || iv.length !== 12 || tag.length !== 16 || !ciphertext.length) {
    throw syncError("INVALID_SYNC_FILE", "同步文件内容不完整");
  }
  try {
    const key = deriveSyncKey(passphrase, salt);
    const decipher = crypto.createDecipheriv("aes-256-gcm", key, iv);
    decipher.setAAD(Buffer.from(`${ENVELOPE_FORMAT}:${ENVELOPE_VERSION}`, "utf8"));
    decipher.setAuthTag(tag);
    const plaintext = Buffer.concat([
      decipher.update(ciphertext),
      decipher.final()
    ]).toString("utf8");
    const parsed = JSON.parse(plaintext);
    if (!isPlainObject(parsed) ||
        parsed.format !== PAYLOAD_FORMAT ||
        Number(parsed.version) !== PAYLOAD_VERSION ||
        !isPlainObject(parsed.data)) {
      throw syncError("INVALID_SYNC_PAYLOAD", "同步文件数据结构无效");
    }
    return parsed;
  } catch (error) {
    if (error?.code === "INVALID_SYNC_PAYLOAD") throw error;
    throw syncError("SYNC_DECRYPT_FAILED", "同步口令错误或同步文件已损坏");
  }
}

function sanitizeMachine(machine, includeCredentials) {
  const out = clone(machine || {});
  for (const key of MACHINE_RUNTIME_FIELDS) delete out[key];
  if (includeCredentials) {
    delete out.authValueEnc;
    delete out.keyPassEnc;
    delete out.sudoPasswordEnc;
    delete out.password;
  } else {
    for (const key of MACHINE_SECRET_FIELDS) delete out[key];
  }
  return out;
}

function sanitizeProvider(provider, includeCredentials) {
  const out = clone(provider || {});
  const syncId = providerSyncKey(out);
  if (syncId) out.syncId = syncId;
  delete out.apiKey;
  if (includeCredentials) {
    delete out.api_key_enc;
  } else {
    delete out.api_key;
    delete out.api_key_enc;
  }
  return out;
}

function providerSyncKey(provider) {
  if (!isPlainObject(provider)) return "";
  if (provider.syncId) return String(provider.syncId).slice(0, 100);
  const parts = [
    provider.provider,
    provider.endpoint,
    provider.name,
    provider.created_at
  ].map((value) => String(value ?? "").trim());
  if (!parts.some(Boolean)) return "";
  const digest = crypto
    .createHash("sha256")
    .update(parts.join("\u0000"), "utf8")
    .digest("hex")
    .slice(0, 24);
  return `provider-${digest}`;
}

function ensureProviderSyncIds(state) {
  if (!state || !Array.isArray(state.providers)) return false;
  let changed = false;
  for (const provider of state.providers) {
    if (!isPlainObject(provider)) continue;
    const syncId = providerSyncKey(provider);
    if (syncId && provider.syncId !== syncId) {
      provider.syncId = syncId;
      changed = true;
    }
  }
  return changed;
}

function selectedFields(config) {
  const scopes = normalizeScopes(config?.scopes);
  const fields = [];
  for (const [scope, scopeFields] of Object.entries(SCOPE_DEFINITIONS)) {
    if (scopes[scope]) fields.push(...scopeFields);
  }
  return fields;
}

function extractSyncPayload(state, config = {}) {
  const scopes = normalizeScopes(config.scopes);
  const data = {};
  for (const field of selectedFields(config)) {
    if (field === "machines") {
      data.machines = (Array.isArray(state.machines) ? state.machines : [])
        .map((machine) => sanitizeMachine(machine, scopes.credentials));
    } else if (field === "providers") {
      data.providers = (Array.isArray(state.providers) ? state.providers : [])
        .map((provider) => sanitizeProvider(provider, scopes.credentials));
    } else if (field === "settings") {
      const settings = clone(isPlainObject(state.settings) ? state.settings : {});
      delete settings.githubSync;
      data.settings = settings;
    } else if (field === "groups") {
      data.groups = clone(Array.isArray(state.groups) ? state.groups : []);
    } else {
      data[field] = clone(Array.isArray(state[field]) ? state[field] : []);
    }
  }
  return {
    format: PAYLOAD_FORMAT,
    version: PAYLOAD_VERSION,
    generatedAt: Date.now(),
    scopes: { ...scopes },
    data
  };
}

function selectSyncData(dataInput, config = {}) {
  const source = isPlainObject(dataInput) ? dataInput : {};
  const scopes = normalizeScopes(config.scopes);
  const includeCredentials = scopes.credentials === true;
  const data = {};
  for (const field of selectedFields(config)) {
    if (Object.prototype.hasOwnProperty.call(source, field)) {
      if (field === "machines" && Array.isArray(source[field])) {
        data[field] = source[field].map((machine) =>
          sanitizeMachine(machine, includeCredentials)
        );
      } else if (field === "providers" && Array.isArray(source[field])) {
        data[field] = source[field].map((provider) =>
          sanitizeProvider(provider, includeCredentials)
        );
      } else {
        data[field] = clone(source[field]);
      }
    }
  }
  return data;
}

function entityKeyField(arrays) {
  const candidates = ["syncId", "id", "model_id", "key"];
  for (const candidate of candidates) {
    let sawObject = false;
    let valid = true;
    for (const array of arrays) {
      if (!Array.isArray(array)) continue;
      for (const item of array) {
        if (!isPlainObject(item)) continue;
        sawObject = true;
        const value = item[candidate];
        if (value === undefined || value === null || String(value) === "") {
          valid = false;
          break;
        }
      }
      if (!valid) break;
    }
    if (sawObject && valid) return candidate;
  }
  return "";
}

function entityTime(value) {
  if (!isPlainObject(value)) return null;
  const raw = value.updatedAt ?? value.updated_at ?? value.modifiedAt;
  if (typeof raw === "number" && Number.isFinite(raw)) return raw;
  if (typeof raw === "string" && raw.trim()) {
    const numeric = Number(raw);
    if (Number.isFinite(numeric) && numeric > 0) return numeric;
    const parsed = Date.parse(raw);
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

function unionObjectKeys(...objects) {
  const keys = [];
  const seen = new Set();
  for (const object of objects) {
    if (!isPlainObject(object)) continue;
    for (const key of Object.keys(object)) {
      if (seen.has(key)) continue;
      seen.add(key);
      keys.push(key);
    }
  }
  return keys;
}

function mergeValue(base, local, remote, context = {}) {
  if (deepEqual(local, remote)) {
    return { value: clone(local), conflicts: 0 };
  }
  if (deepEqual(local, base)) {
    return { value: clone(remote), conflicts: 0 };
  }
  if (deepEqual(remote, base)) {
    return { value: clone(local), conflicts: 0 };
  }
  if (Array.isArray(local) && Array.isArray(remote)) {
    const baseArray = Array.isArray(base) ? base : [];
    const keyField = entityKeyField([baseArray, local, remote]);
    if (keyField) {
      return mergeEntityArray(baseArray, local, remote, keyField);
    }
    if (local.every((item) => typeof item !== "object") &&
        remote.every((item) => typeof item !== "object")) {
      const merged = [];
      for (const item of [...baseArray, ...local, ...remote]) {
        if (!merged.some((existing) => deepEqual(existing, item))) {
          merged.push(clone(item));
        }
      }
      return { value: merged, conflicts: 0 };
    }
    return {
      value: clone(context.preferLocal === false ? remote : local),
      conflicts: 1
    };
  }
  if (isPlainObject(local) && isPlainObject(remote)) {
    const baseObject = isPlainObject(base) ? base : {};
    const output = {};
    let conflicts = 0;
    for (const key of unionObjectKeys(local, remote, baseObject)) {
      const hasBase = Object.prototype.hasOwnProperty.call(baseObject, key);
      const hasLocal = Object.prototype.hasOwnProperty.call(local, key);
      const hasRemote = Object.prototype.hasOwnProperty.call(remote, key);
      if (!hasLocal && !hasRemote) continue;
      if (!hasLocal && hasRemote) {
        if (!hasBase) {
          output[key] = clone(remote[key]);
        } else if (!deepEqual(remote[key], baseObject[key])) {
          output[key] = clone(remote[key]);
          conflicts += 1;
        }
        continue;
      }
      if (hasLocal && !hasRemote) {
        if (!hasBase) {
          output[key] = clone(local[key]);
        } else if (!deepEqual(local[key], baseObject[key])) {
          output[key] = clone(local[key]);
          conflicts += 1;
        }
        continue;
      }
      const merged = mergeValue(
        hasBase ? baseObject[key] : undefined,
        local[key],
        remote[key],
        context
      );
      if (merged.value !== undefined) output[key] = merged.value;
      conflicts += merged.conflicts;
    }
    return { value: output, conflicts };
  }
  return {
    value: clone(context.preferLocal === false ? remote : local),
    conflicts: 1
  };
}

function mergeEntityArray(baseArray, localArray, remoteArray, keyField) {
  const toMap = (array) => {
    const map = new Map();
    for (const item of array) {
      if (!isPlainObject(item)) continue;
      const key = String(item[keyField]);
      if (!key) continue;
      map.set(key, item);
    }
    return map;
  };
  const baseMap = toMap(baseArray);
  const localMap = toMap(localArray);
  const remoteMap = toMap(remoteArray);
  const order = [];
  const seen = new Set();
  for (const map of [localMap, remoteMap, baseMap]) {
    for (const key of map.keys()) {
      if (seen.has(key)) continue;
      seen.add(key);
      order.push(key);
    }
  }
  const output = [];
  let conflicts = 0;
  for (const key of order) {
    const baseline = baseMap.get(key);
    const local = localMap.get(key);
    const remote = remoteMap.get(key);
    if (!local && !remote) continue;
    if (local && !remote) {
      if (!baseline) {
        output.push(clone(local));
      } else if (!deepEqual(local, baseline)) {
        output.push(clone(local));
        conflicts += 1;
      }
      continue;
    }
    if (!local && remote) {
      if (!baseline) {
        output.push(clone(remote));
      } else if (!deepEqual(remote, baseline)) {
        output.push(clone(remote));
        conflicts += 1;
      }
      continue;
    }
    if (deepEqual(local, remote)) {
      output.push(clone(local));
      continue;
    }
    if (baseline && deepEqual(local, baseline)) {
      output.push(clone(remote));
      continue;
    }
    if (baseline && deepEqual(remote, baseline)) {
      output.push(clone(local));
      continue;
    }
    const localTime = entityTime(local);
    const remoteTime = entityTime(remote);
    const preferLocal = localTime === null || remoteTime === null
      ? true
      : localTime >= remoteTime;
    const merged = mergeValue(baseline, local, remote, { preferLocal });
    if (merged.value !== undefined) output.push(merged.value);
    conflicts += merged.conflicts;
  }
  return { value: output, conflicts };
}

function mergeSyncPayload(baseData, localData, remoteData, config = {}) {
  const data = {};
  let conflicts = 0;
  for (const field of selectedFields(config)) {
    const hasBase = isPlainObject(baseData) &&
      Object.prototype.hasOwnProperty.call(baseData, field);
    const hasLocal = isPlainObject(localData) &&
      Object.prototype.hasOwnProperty.call(localData, field);
    const hasRemote = isPlainObject(remoteData) &&
      Object.prototype.hasOwnProperty.call(remoteData, field);
    if (!hasLocal && !hasRemote) continue;
    const merged = mergeValue(
      hasBase ? baseData[field] : undefined,
      hasLocal ? localData[field] : undefined,
      hasRemote ? remoteData[field] : undefined,
      { preferLocal: true }
    );
    if (merged.value !== undefined) data[field] = merged.value;
    conflicts += merged.conflicts;
  }
  return { data, conflicts };
}

function connectionChanged(previous, next) {
  if (!previous) return true;
  return previous.ip !== next.ip ||
    Number(previous.port || 22) !== Number(next.port || 22) ||
    String(previous.userName || previous.user || "root") !==
      String(next.userName || next.user || "root") ||
    String(previous.authType || "password") !== String(next.authType || "password") ||
    String(previous.proxyJump || "") !== String(next.proxyJump || "");
}

function reconcileMachines(localMachines, remoteMachines, includeCredentials) {
  const localMap = new Map(
    (Array.isArray(localMachines) ? localMachines : [])
      .filter((machine) => machine && machine.id)
      .map((machine) => [String(machine.id), machine])
  );
  return (Array.isArray(remoteMachines) ? remoteMachines : []).map((remoteMachine) => {
    const remote = clone(remoteMachine || {});
    const id = String(remote.id || "");
    const local = id ? localMap.get(id) : null;
    const next = { ...(local || {}), ...remote };
    if (includeCredentials) {
      next.authValue = String(remote.authValue ?? "");
      next.keyPass = String(remote.keyPass ?? "");
      next.sudoPassword = String(remote.sudoPassword ?? "");
      delete next.authValueEnc;
      delete next.keyPassEnc;
      delete next.sudoPasswordEnc;
      delete next.password;
    } else {
      for (const key of MACHINE_SECRET_FIELDS) delete next[key];
      if (local) {
        for (const key of MACHINE_SECRET_FIELDS) {
          if (Object.prototype.hasOwnProperty.call(local, key)) next[key] = local[key];
        }
      } else {
        next.authValue = "";
        next.keyPass = "";
        next.sudoPassword = "";
        delete next.authValueEnc;
        delete next.keyPassEnc;
        delete next.sudoPasswordEnc;
        delete next.password;
      }
    }
    if (!local || connectionChanged(local, next)) {
      for (const key of MACHINE_RUNTIME_FIELDS) delete next[key];
      next.statusState = "unchecked";
      next.online = false;
      next.lastCheckedAt = null;
      next.latencyMs = null;
      next.refreshError = "";
    } else {
      for (const key of MACHINE_RUNTIME_FIELDS) {
        if (Object.prototype.hasOwnProperty.call(local, key)) next[key] = local[key];
      }
    }
    return next;
  });
}

function reconcileProviders(localProviders, remoteProviders, includeCredentials) {
  const localList = (Array.isArray(localProviders) ? localProviders : [])
    .filter((provider) => provider && typeof provider === "object");
  const localBySyncId = new Map();
  const localById = new Map();
  let maxId = 0;
  for (const provider of localList) {
    const syncId = providerSyncKey(provider);
    if (syncId) localBySyncId.set(syncId, provider);
    if (provider.id !== undefined && provider.id !== null && provider.id !== "") {
      localById.set(String(provider.id), provider);
      const numeric = Number(provider.id);
      if (Number.isFinite(numeric) && numeric > maxId) maxId = numeric;
    }
  }
  const assignedIds = new Set();
  const allocateId = () => {
    do {
      maxId += 1;
    } while (assignedIds.has(String(maxId)) || localById.has(String(maxId)));
    return maxId;
  };
  return (Array.isArray(remoteProviders) ? remoteProviders : []).map((remoteProvider) => {
    const remote = clone(remoteProvider || {});
    const remoteSyncId = providerSyncKey(remote);
    if (remoteSyncId) remote.syncId = remoteSyncId;
    let local = remoteSyncId ? localBySyncId.get(remoteSyncId) : null;
    if (!local && remote.id !== undefined && remote.id !== null && remote.id !== "") {
      const candidate = localById.get(String(remote.id));
      if (candidate &&
          String(candidate.provider || "") === String(remote.provider || "") &&
          String(candidate.endpoint || "") === String(remote.endpoint || "")) {
        local = candidate;
      }
    }
    let nextId = local?.id ?? remote.id;
    if (nextId === undefined ||
        nextId === null ||
        nextId === "" ||
        assignedIds.has(String(nextId)) ||
        (!local && localById.has(String(nextId)))) {
      nextId = allocateId();
    }
    assignedIds.add(String(nextId));
    const numericNextId = Number(nextId);
    if (Number.isFinite(numericNextId) && numericNextId > maxId) {
      maxId = numericNextId;
    }
    const next = { ...(local || {}), ...remote, id: nextId };
    delete next.apiKey;
    if (includeCredentials) {
      next.api_key = String(remote.api_key ?? "");
      delete next.api_key_enc;
    } else {
      delete next.api_key;
      delete next.api_key_enc;
      if (local) {
        if (Object.prototype.hasOwnProperty.call(local, "api_key")) {
          next.api_key = local.api_key;
        }
        if (Object.prototype.hasOwnProperty.call(local, "api_key_enc")) {
          next.api_key_enc = local.api_key_enc;
        }
      }
    }
    if (remoteSyncId) next.syncId = remoteSyncId;
    return next;
  });
}

function applySyncPayload(state, payload, config = {}) {
  const scopes = normalizeScopes(config.scopes);
  const data = payload && isPlainObject(payload.data) ? payload.data : payload;
  if (!isPlainObject(data)) return false;
  const includeCredentials = scopes.credentials === true;
  if (scopes.machines) {
    if (Object.prototype.hasOwnProperty.call(data, "groups")) {
      state.groups = clone(Array.isArray(data.groups) ? data.groups : []);
    }
    if (Object.prototype.hasOwnProperty.call(data, "machines")) {
      state.machines = reconcileMachines(state.machines, data.machines, includeCredentials);
    }
  }
  if (scopes.commands) {
    for (const field of ["commands", "commandLabels", "commandCategories", "commandGroups"]) {
      if (Object.prototype.hasOwnProperty.call(data, field)) {
        state[field] = clone(Array.isArray(data[field]) ? data[field] : []);
      }
    }
  }
  if (scopes.tasks) {
    for (const field of ["batchTasks", "composeSchedules"]) {
      if (Object.prototype.hasOwnProperty.call(data, field)) {
        state[field] = clone(Array.isArray(data[field]) ? data[field] : []);
      }
    }
  }
  if (scopes.aiProviders && Object.prototype.hasOwnProperty.call(data, "providers")) {
    state.providers = reconcileProviders(
      state.providers,
      data.providers,
      includeCredentials
    );
  }
  if (scopes.aiKnowledge) {
    for (const field of [
      "skills",
      "knowledge",
      "customTools",
      "tools",
      "toolOptions",
      "settingsOptions"
    ]) {
      if (Object.prototype.hasOwnProperty.call(data, field)) {
        state[field] = clone(Array.isArray(data[field]) ? data[field] : []);
      }
    }
  }
  if (scopes.settings &&
      isPlainObject(data.settings) &&
      Object.prototype.hasOwnProperty.call(data, "settings")) {
    const remoteSettings = clone(data.settings);
    delete remoteSettings.githubSync;
    const githubSync = state.settings?.githubSync;
    state.settings = {
      ...remoteSettings,
      ...(githubSync ? { githubSync } : {})
    };
  }
  return true;
}

function encodeBranchPath(branch) {
  return String(branch).split("/").map(encodeURIComponent).join("/");
}

function createGithubClient(options = {}) {
  const token = String(options.token || "").trim();
  const repo = String(options.repo || "").trim();
  const branch = String(options.branch || "main").trim();
  const syncPath = String(options.path || DEFAULT_SYNC_PATH).trim();
  const fetchImpl = options.fetchImpl || globalThis.fetch;
  const apiBase = String(options.apiBase || GITHUB_API_BASE).replace(/\/+$/, "");
  const timeoutMs = Number(options.timeoutMs) > 0
    ? Number(options.timeoutMs)
    : GITHUB_REQUEST_TIMEOUT_MS;
  if (!token) throw syncError("INVALID_GITHUB_TOKEN", "缺少 GitHub 访问令牌");
  if (!validateRepo(repo)) throw syncError("INVALID_SYNC_REPO", "GitHub 仓库格式应为 owner/repo");
  if (!validateBranch(branch)) throw syncError("INVALID_SYNC_BRANCH", "GitHub 分支名称格式无效");
  if (!validateSyncPath(syncPath)) throw syncError("INVALID_SYNC_PATH", "同步文件路径格式无效");
  if (typeof fetchImpl !== "function") {
    throw syncError("SYNC_UNAVAILABLE", "当前运行环境不支持 GitHub 请求");
  }
  const repoPath = repo.split("/").map(encodeURIComponent).join("/");
  const branchPath = encodeBranchPath(branch);

  async function request(method, route, body) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), timeoutMs);
    if (typeof timer.unref === "function") timer.unref();
    try {
      const response = await fetchImpl(`${apiBase}${route}`, {
        method,
        headers: {
          Accept: "application/vnd.github+json",
          Authorization: `Bearer ${token}`,
          "X-GitHub-Api-Version": "2022-11-28",
          "User-Agent": "OrbitDesk-GitHub-Sync",
          ...(body === undefined ? {} : { "Content-Type": "application/json" })
        },
        body: body === undefined ? undefined : JSON.stringify(body),
        signal: controller.signal
      });
      const text = await response.text();
      if (Buffer.byteLength(text, "utf8") > MAX_SYNC_FILE_BYTES + 1024 * 1024) {
        throw syncError("SYNC_FILE_TOO_LARGE", "GitHub 返回内容超过同步大小上限");
      }
      let data = null;
      if (text) {
        try {
          data = JSON.parse(text);
        } catch {
          data = null;
        }
      }
      if (!response.ok) {
        const message = data?.message || `GitHub API 请求失败 (${response.status})`;
        const error = syncError(
          response.status === 401 || response.status === 403
            ? "GITHUB_AUTH_FAILED"
            : response.status === 409 || response.status === 422
              ? "SYNC_CONFLICT"
              : "GITHUB_REQUEST_FAILED",
          message
        );
        error.status = response.status;
        throw error;
      }
      return data;
    } catch (error) {
      if (error?.name === "AbortError") {
        throw syncError("GITHUB_TIMEOUT", "GitHub 请求超时，请检查网络后重试");
      }
      if (error?.code) throw error;
      throw syncError("GITHUB_REQUEST_FAILED", error?.message || "GitHub 请求失败");
    } finally {
      clearTimeout(timer);
    }
  }

  async function getHead() {
    const ref = await request(
      "GET",
      `/repos/${repoPath}/git/ref/heads/${branchPath}`
    );
    const commitSha = ref?.object?.sha;
    if (!commitSha) {
      throw syncError("GITHUB_BRANCH_EMPTY", "目标分支尚无提交，无法同步");
    }
    const commit = await request(
      "GET",
      `/repos/${repoPath}/git/commits/${encodeURIComponent(commitSha)}`
    );
    const treeSha = commit?.tree?.sha;
    if (!treeSha) {
      throw syncError("GITHUB_BRANCH_EMPTY", "无法读取目标分支的文件树");
    }
    return { commitSha, treeSha };
  }

  async function readFile() {
    const head = await getHead();
    const tree = await request(
      "GET",
      `/repos/${repoPath}/git/trees/${encodeURIComponent(head.treeSha)}?recursive=1`
    );
    const entry = (Array.isArray(tree?.tree) ? tree.tree : [])
      .find((item) => item.path === syncPath && item.type === "blob");
    if (!entry) {
      return { exists: false, content: "", ...head };
    }
    const blob = await request(
      "GET",
      `/repos/${repoPath}/git/blobs/${encodeURIComponent(entry.sha)}`
    );
    const content = Buffer.from(
      String(blob?.content || "").replace(/\s+/g, ""),
      "base64"
    ).toString("utf8");
    if (Buffer.byteLength(content, "utf8") > MAX_SYNC_FILE_BYTES) {
      throw syncError("SYNC_FILE_TOO_LARGE", "远端同步文件超过 48 MB 上限");
    }
    return {
      exists: true,
      content,
      blobSha: entry.sha,
      ...head
    };
  }

  async function writeFile(content, message, headInput) {
    const head = headInput || await getHead();
    const blob = await request(
      "POST",
      `/repos/${repoPath}/git/blobs`,
      {
        content: Buffer.from(String(content), "utf8").toString("base64"),
        encoding: "base64"
      }
    );
    if (!blob?.sha) throw syncError("GITHUB_WRITE_FAILED", "无法创建 GitHub 文件对象");
    const tree = await request(
      "POST",
      `/repos/${repoPath}/git/trees`,
      {
        base_tree: head.treeSha,
        tree: [{
          path: syncPath,
          mode: "100644",
          type: "blob",
          sha: blob.sha
        }]
      }
    );
    if (!tree?.sha) throw syncError("GITHUB_WRITE_FAILED", "无法创建 GitHub 目录树");
    const commit = await request(
      "POST",
      `/repos/${repoPath}/git/commits`,
      {
        message,
        tree: tree.sha,
        parents: [head.commitSha]
      }
    );
    if (!commit?.sha) throw syncError("GITHUB_WRITE_FAILED", "无法创建 GitHub 提交");
    await request(
      "PATCH",
      `/repos/${repoPath}/git/refs/heads/${branchPath}`,
      {
        sha: commit.sha,
        force: false
      }
    );
    return { commitSha: commit.sha };
  }

  async function testConnection() {
    const info = await request("GET", `/repos/${repoPath}`);
    const remote = await readFile();
    return {
      ok: true,
      repo: info?.full_name || repo,
      defaultBranch: info?.default_branch || branch,
      branch,
      path: syncPath,
      canWrite: !info?.permissions || info.permissions.push === true,
      fileExists: remote.exists === true,
      headCommit: remote.commitSha || ""
    };
  }

  return {
    getHead,
    readFile,
    writeFile,
    testConnection
  };
}

function httpStatusError(provider, status, message) {
  const error = syncError(
    status === 401 || status === 403
      ? "CLOUD_AUTH_FAILED"
      : status === 409 || status === 412
        ? "SYNC_CONFLICT"
        : "CLOUD_REQUEST_FAILED",
    message || `${provider} 请求失败 (${status})`
  );
  error.status = status;
  return error;
}

function createWebdavClient(options = {}) {
  const baseUrl = String(options.url || "").trim().replace(/\/+$/, "");
  const username = String(options.username || "").trim();
  const password = String(options.password || "");
  const syncPath = String(options.path || DEFAULT_SYNC_PATH).trim();
  const fetchImpl = options.fetchImpl || globalThis.fetch;
  const timeoutMs = Number(options.timeoutMs) > 0
    ? Number(options.timeoutMs)
    : GITHUB_REQUEST_TIMEOUT_MS;
  validateHttpUrl(baseUrl, "WebDAV 地址");
  if (!validateSyncPath(syncPath)) {
    throw syncError("INVALID_SYNC_PATH", "WebDAV 同步文件路径无效");
  }
  const encodedPath = syncPath.split("/").map(encodeURIComponent).join("/");
  const fileUrl = `${baseUrl}/${encodedPath}`;
  const authHeaders = username
    ? {
        Authorization: `Basic ${Buffer.from(`${username}:${password}`, "utf8").toString("base64")}`
      }
    : {};

  async function request(method, url, headers = {}, body) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), timeoutMs);
    if (typeof timer.unref === "function") timer.unref();
    try {
      const response = await fetchImpl(url, {
        method,
        headers: {
          "User-Agent": "OrbitDesk-Cloud-Sync",
          ...authHeaders,
          ...headers
        },
        body,
        signal: controller.signal
      });
      const text = method === "HEAD" ? "" : await response.text();
      if (Buffer.byteLength(text, "utf8") > MAX_SYNC_FILE_BYTES + 1024 * 1024) {
        throw syncError("SYNC_FILE_TOO_LARGE", "WebDAV 返回内容超过同步大小上限");
      }
      return {
        status: response.status,
        ok: response.status >= 200 && response.status < 300,
        headers: response.headers,
        text
      };
    } catch (error) {
      if (error?.name === "AbortError") {
        throw syncError("CLOUD_TIMEOUT", "WebDAV 请求超时，请检查网络后重试");
      }
      if (error?.code) throw error;
      throw syncError("CLOUD_REQUEST_FAILED", error?.message || "WebDAV 请求失败");
    } finally {
      clearTimeout(timer);
    }
  }

  async function ensureParentCollections() {
    const segments = syncPath.split("/").slice(0, -1);
    let current = baseUrl;
    for (const segment of segments) {
      current = `${current}/${encodeURIComponent(segment)}`;
      const response = await request("MKCOL", current);
      if ([200, 201, 204, 405].includes(response.status)) continue;
      if (response.status === 301 || response.status === 302) continue;
      throw httpStatusError("WebDAV", response.status, `无法创建 WebDAV 目录 (${response.status})`);
    }
  }

  async function readFile() {
    const response = await request("GET", fileUrl);
    if (response.status === 404) {
      return { exists: false, content: "", etag: "", commitSha: "" };
    }
    if (!response.ok) {
      throw httpStatusError("WebDAV", response.status, response.status === 401 || response.status === 403
        ? "WebDAV 认证失败，请检查用户名和密码"
        : `WebDAV 读取失败 (${response.status})`);
    }
    if (Buffer.byteLength(response.text, "utf8") > MAX_SYNC_FILE_BYTES) {
      throw syncError("SYNC_FILE_TOO_LARGE", "远端同步文件超过 48 MB 上限");
    }
    const etag = response.headers.get("etag") || "";
    return {
      exists: true,
      content: response.text,
      etag,
      commitSha: etag
    };
  }

  async function writeFile(content, _message, head) {
    await ensureParentCollections();
    const headers = { "Content-Type": "application/json" };
    if (head?.etag) headers["If-Match"] = head.etag;
    const response = await request("PUT", fileUrl, headers, String(content));
    if (response.status === 412 || response.status === 409) {
      throw httpStatusError("WebDAV", response.status, "远端同步文件已被其他设备更新，请重试");
    }
    if (!response.ok) {
      throw httpStatusError(
        "WebDAV",
        response.status,
        response.status === 401 || response.status === 403
          ? "WebDAV 认证或写入权限不足"
          : `WebDAV 写入失败 (${response.status})`
      );
    }
    const etag = response.headers.get("etag") || "";
    return { commitSha: etag };
  }

  async function testConnection() {
    const response = await request("PROPFIND", `${baseUrl}/`, { Depth: "0" });
    if ([405, 501].includes(response.status)) {
      const remote = await readFile();
      return {
        ok: true,
        provider: "webdav",
        target: baseUrl,
        fileExists: remote.exists,
        canWrite: true,
        headCommit: remote.commitSha || ""
      };
    }
    if (response.status === 404) {
      throw syncError("WEBDAV_NOT_FOUND", "WebDAV 地址不存在");
    }
    if (!response.ok) {
      throw httpStatusError(
        "WebDAV",
        response.status,
        response.status === 401 || response.status === 403
          ? "WebDAV 认证失败，请检查用户名和密码"
          : `WebDAV 连接失败 (${response.status})`
      );
    }
    const remote = await readFile();
    return {
      ok: true,
      provider: "webdav",
      target: baseUrl,
      fileExists: remote.exists,
      canWrite: true,
      headCommit: remote.commitSha || ""
    };
  }

  return {
    getHead: async () => ({ commitSha: (await readFile()).commitSha || "", treeSha: "" }),
    readFile,
    writeFile,
    testConnection
  };
}

function sha256Hex(value) {
  return crypto.createHash("sha256").update(value).digest("hex");
}

function hmacSha256(key, value) {
  return crypto.createHmac("sha256", key).update(value).digest();
}

function encodeRfc3986(value) {
  return encodeURIComponent(String(value)).replace(/[!'()*]/g, (char) =>
    `%${char.charCodeAt(0).toString(16).toUpperCase()}`
  );
}

function encodeS3Key(key) {
  return String(key).split("/").map(encodeRfc3986).join("/");
}

function createS3Client(options = {}) {
  const endpointInput = String(options.endpoint || "").trim();
  const region = String(options.region || "us-east-1").trim();
  const bucket = String(options.bucket || "").trim();
  const syncPath = String(options.path || DEFAULT_SYNC_PATH).trim();
  const accessKeyId = String(options.accessKeyId || "").trim();
  const secretAccessKey = String(options.secretAccessKey || "");
  const fetchImpl = options.fetchImpl || globalThis.fetch;
  const timeoutMs = Number(options.timeoutMs) > 0
    ? Number(options.timeoutMs)
    : GITHUB_REQUEST_TIMEOUT_MS;
  const endpointUrl = validateHttpUrl(endpointInput, "S3 Endpoint");
  if (endpointUrl.search || endpointUrl.hash) {
    throw syncError("INVALID_SYNC_URL", "S3 Endpoint 不能包含查询参数或锚点");
  }
  if (!S3_BUCKET_PATTERN.test(bucket)) {
    throw syncError("INVALID_S3_BUCKET", "S3 Bucket 名称无效");
  }
  if (!validateSyncPath(syncPath)) {
    throw syncError("INVALID_SYNC_PATH", "S3 对象路径无效");
  }
  if (!TOKEN_PATTERN.test(accessKeyId)) {
    throw syncError("INVALID_S3_ACCESS_KEY", "S3 Access Key ID 无效");
  }
  if (!SECRET_PATTERN.test(secretAccessKey)) {
    throw syncError("INVALID_S3_SECRET", "S3 Secret Access Key 无效");
  }
  const endpointPrefix = endpointUrl.pathname.replace(/\/+$/, "");
  const objectUrl = new URL(endpointUrl.toString());
  objectUrl.pathname = `${endpointPrefix}/${encodeRfc3986(bucket)}/${encodeS3Key(syncPath)}`;

  async function request(method, url, body, extraHeaders = {}) {
    const bodyText = body === undefined ? "" : String(body);
    const payloadHash = sha256Hex(Buffer.from(bodyText, "utf8"));
    const now = new Date();
    const amzDate = now.toISOString().replace(/[:\-]|\.\d{3}/g, "");
    const dateStamp = amzDate.slice(0, 8);
    const canonicalHeadersSource = {
      host: url.host,
      "x-amz-content-sha256": payloadHash,
      "x-amz-date": amzDate
    };
    for (const [name, value] of Object.entries(extraHeaders)) {
      canonicalHeadersSource[name.toLowerCase()] = String(value).trim().replace(/\s+/g, " ");
    }
    const signedHeaderNames = Object.keys(canonicalHeadersSource).sort();
    const canonicalHeaders = signedHeaderNames
      .map((name) => `${name}:${canonicalHeadersSource[name]}\n`)
      .join("");
    const canonicalRequest = [
      method,
      url.pathname || "/",
      url.search.replace(/^\?/, ""),
      canonicalHeaders,
      signedHeaderNames.join(";"),
      payloadHash
    ].join("\n");
    const credentialScope = `${dateStamp}/${region}/s3/aws4_request`;
    const stringToSign = [
      "AWS4-HMAC-SHA256",
      amzDate,
      credentialScope,
      sha256Hex(Buffer.from(canonicalRequest, "utf8"))
    ].join("\n");
    const signingKey = hmacSha256(
      hmacSha256(
        hmacSha256(
          hmacSha256(`AWS4${secretAccessKey}`, dateStamp),
          region
        ),
        "s3"
      ),
      "aws4_request"
    );
    const signature = hmacSha256(signingKey, stringToSign).toString("hex");
    const authorization =
      `AWS4-HMAC-SHA256 Credential=${accessKeyId}/${credentialScope}, ` +
      `SignedHeaders=${signedHeaderNames.join(";")}, Signature=${signature}`;
    const sendHeaders = {
      authorization,
      "x-amz-content-sha256": payloadHash,
      "x-amz-date": amzDate
    };
    for (const [name, value] of Object.entries(extraHeaders)) {
      sendHeaders[name.toLowerCase()] = String(value);
    }
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), timeoutMs);
    if (typeof timer.unref === "function") timer.unref();
    try {
      const response = await fetchImpl(url.toString(), {
        method,
        headers: sendHeaders,
        body: bodyText === "" && (method === "GET" || method === "HEAD")
          ? undefined
          : bodyText,
        signal: controller.signal
      });
      const text = method === "HEAD" ? "" : await response.text();
      if (Buffer.byteLength(text, "utf8") > MAX_SYNC_FILE_BYTES + 1024 * 1024) {
        throw syncError("SYNC_FILE_TOO_LARGE", "S3 返回内容超过同步大小上限");
      }
      return {
        status: response.status,
        ok: response.status >= 200 && response.status < 300,
        headers: response.headers,
        text
      };
    } catch (error) {
      if (error?.name === "AbortError") {
        throw syncError("CLOUD_TIMEOUT", "S3 请求超时，请检查网络后重试");
      }
      if (error?.code) throw error;
      throw syncError("CLOUD_REQUEST_FAILED", error?.message || "S3 请求失败");
    } finally {
      clearTimeout(timer);
    }
  }

  function s3ErrorCode(text) {
    const match = String(text || "").match(/<Code>([^<]+)<\/Code>/i);
    return match ? match[1] : "";
  }

  function ensureS3Response(response, action) {
    if (response.ok) return;
    const code = s3ErrorCode(response.text);
    if (response.status === 404 && ["NoSuchBucket", "NoSuchKey"].includes(code)) {
      if (code === "NoSuchBucket") {
        throw syncError("S3_BUCKET_NOT_FOUND", "S3 Bucket 不存在");
      }
      return;
    }
    throw httpStatusError(
      "S3",
      response.status,
      response.status === 401 || response.status === 403
        ? "S3 认证失败或权限不足"
        : `S3 ${action}失败 (${response.status}${code ? ` · ${code}` : ""})`
    );
  }

  async function readFile() {
    const response = await request("GET", objectUrl);
    if (response.status === 404) {
      const code = s3ErrorCode(response.text);
      if (code === "NoSuchBucket") {
        throw syncError("S3_BUCKET_NOT_FOUND", "S3 Bucket 不存在");
      }
      if (code === "NoSuchKey" || !code) {
        return { exists: false, content: "", etag: "", commitSha: "" };
      }
    }
    ensureS3Response(response, "读取");
    const etag = response.headers.get("etag") || "";
    return {
      exists: true,
      content: response.text,
      etag,
      commitSha: etag
    };
  }

  async function writeFile(content, _message, head) {
    const headers = { "content-type": "application/json" };
    if (head?.etag) headers["if-match"] = head.etag;
    let response = await request("PUT", objectUrl, content, headers);
    if (!response.ok &&
        head?.etag &&
        [400, 501].includes(response.status) &&
        /not implemented|unsupported/i.test(response.text)) {
      delete headers["if-match"];
      response = await request("PUT", objectUrl, content, headers);
    }
    if (response.status === 412 || response.status === 409) {
      throw httpStatusError("S3", response.status, "远端同步文件已被其他设备更新，请重试");
    }
    ensureS3Response(response, "写入");
    const etag = response.headers.get("etag") || "";
    return { commitSha: etag };
  }

  async function testConnection() {
    const remote = await readFile();
    return {
      ok: true,
      provider: "s3",
      target: `${bucket}/${syncPath}`,
      bucket,
      path: syncPath,
      endpoint: endpointUrl.origin,
      fileExists: remote.exists,
      canWrite: true,
      headCommit: remote.commitSha || ""
    };
  }

  return {
    getHead: async () => ({ commitSha: (await readFile()).commitSha || "", treeSha: "" }),
    readFile,
    writeFile,
    testConnection
  };
}

function createSyncClient(configInput = {}, options = {}) {
  const config = normalizeGithubSyncConfig(configInput);
  const common = {
    fetchImpl: options.fetchImpl,
    timeoutMs: options.timeoutMs
  };
  if (config.provider === "webdav") {
    return createWebdavClient({
      url: config.webdavUrl,
      username: config.webdavUsername,
      password: config.webdavPassword,
      path: config.path,
      ...common
    });
  }
  if (config.provider === "s3") {
    return createS3Client({
      endpoint: config.s3Endpoint,
      region: config.s3Region,
      bucket: config.s3Bucket,
      path: config.path,
      accessKeyId: config.s3AccessKeyId,
      secretAccessKey: config.s3SecretAccessKey,
      ...common
    });
  }
  return createGithubClient({
    token: config.token,
    repo: config.repo,
    branch: config.branch,
    path: config.path,
    apiBase: options.apiBase,
    fetchImpl: options.fetchImpl,
    timeoutMs: options.timeoutMs
  });
}

module.exports = {
  ENVELOPE_FORMAT,
  ENVELOPE_VERSION,
  PAYLOAD_FORMAT,
  PAYLOAD_VERSION,
  DEFAULT_SYNC_PATH,
  DEFAULT_SYNC_INTERVAL_MINUTES,
  MIN_SYNC_INTERVAL_MINUTES,
  MAX_SYNC_INTERVAL_MINUTES,
  MAX_SYNC_FILE_BYTES,
  DEFAULT_SCOPES,
  SCOPE_DEFINITIONS,
  normalizeScopes,
  normalizeGithubSyncConfig,
  validateGithubSyncConfig,
  validateSyncPassphrase,
  validateRepo,
  validateBranch,
  validateSyncPath,
  validateHttpUrl,
  encryptSyncPayload,
  decryptSyncPayload,
  extractSyncPayload,
  selectSyncData,
  mergeSyncPayload,
  applySyncPayload,
  deepEqual,
  ensureProviderSyncIds,
  createGithubClient,
  createWebdavClient,
  createS3Client,
  createSyncClient
};
