const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const { execFileSync } = require("node:child_process");
const { resolveRuntimeTools } = require("./platform.cjs");
const { sha256FileNoFollow } = require("./shared/fs-safe.cjs");
const { createAppError } = require("./shared/errors.cjs");
const runtimeTools = resolveRuntimeTools();

const RESOURCE_KEYS = [
  "gs",
  "gc",
  "ga",
  "browser",
  "web",
  "new_web",
  "appcenter"
];
const MAX_ARCHIVE_BYTES = 256 * 1024 * 1024;
const MAX_EXPANDED_BYTES = 1024 * 1024 * 1024;
const MAX_ENTRIES = 12000;
const MAX_TRUSTED_KEYS = 32;
const MAX_PUBLIC_KEY_BYTES = 32 * 1024;
const MAX_SIGNATURE_BYTES = 16 * 1024;
const MAX_REVOCATIONS = 256;
const MAX_REVOCATION_REASON_CHARS = 240;
const MIN_VALID_TIMESTAMP_MS = Date.UTC(2000, 0, 1);
const MAX_VALID_TIMESTAMP_MS = Date.UTC(2100, 0, 1);
const TRUSTED_KEY_ID_PATTERN = /^ed25519:[0-9a-f]{16}$/;
const MANIFEST_HASH_PATTERN = /^[0-9a-f]{64}$/;

function componentError(code, message) {
  return createAppError(code, message);
}

function stableStringify(value) {
  if (value === null || typeof value !== "object") {
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) {
    return `[${value.map((item) => stableStringify(item)).join(",")}]`;
  }
  const keys = Object.keys(value)
    .filter((key) => value[key] !== undefined)
    .sort();
  return `{${keys.map((key) =>
    `${JSON.stringify(key)}:${stableStringify(value[key])}`
  ).join(",")}}`;
}

function manifestSignaturePayload(input) {
  if (!input || typeof input !== "object" || Array.isArray(input)) {
    throw componentError("INVALID_MANIFEST", "资源清单格式无效");
  }
  const payload = { ...input };
  delete payload.signature;
  return Buffer.from(stableStringify(payload), "utf8");
}

function manifestHash(input) {
  let payload;
  if (Buffer.isBuffer(input)) {
    payload = input;
  } else if (input && typeof input === "object" && !Array.isArray(input)) {
    payload = Buffer.from(stableStringify(input), "utf8");
  } else {
    throw componentError("INVALID_MANIFEST", "无法计算无效清单的签名哈希");
  }
  return crypto.createHash("sha256").update(payload).digest("hex");
}

function normalizeTimestamp(value, label) {
  let milliseconds;
  if (typeof value === "number") {
    milliseconds = value;
  } else if (typeof value === "string" && value.trim()) {
    const raw = value.trim();
    if (/^\d+$/.test(raw)) {
      milliseconds = Number(raw);
    } else {
      const match = raw.match(
        /^(\d{4})-(\d{2})-(\d{2})(?:T(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,3}))?)?(Z|([+-])(\d{2}):(\d{2}))?)?$/
      );
      if (!match) {
        throw componentError("INVALID_TIMESTAMP", `${label}必须是 ISO 时间或毫秒时间戳`);
      }
      const [, year, month, day, hour, minute, second, fraction, , sign, zoneHour, zoneMinute] = match;
      const yearNumber = Number(year);
      const monthNumber = Number(month);
      const dayNumber = Number(day);
      const hourNumber = Number(hour || 0);
      const minuteNumber = Number(minute || 0);
      const secondNumber = Number(second || 0);
      const millisecondNumber = Number((fraction || "").padEnd(3, "0"));
      const daysInMonth = monthNumber >= 1 && monthNumber <= 12
        ? new Date(Date.UTC(yearNumber, monthNumber, 0)).getUTCDate()
        : 0;
      if (dayNumber < 1 || dayNumber > daysInMonth ||
          hourNumber > 23 || minuteNumber > 59 || secondNumber > 59) {
        throw componentError("INVALID_TIMESTAMP", `${label}不是有效日历时间`);
      }
      const offsetHours = Number(zoneHour || 0);
      const offsetMinutes = Number(zoneMinute || 0);
      if (sign && (offsetHours > 23 || offsetMinutes > 59)) {
        throw componentError("INVALID_TIMESTAMP", `${label}包含无效时区偏移`);
      }
      const offsetMilliseconds = sign === "-"
        ? -(offsetHours * 60 + offsetMinutes) * 60_000
        : (offsetHours * 60 + offsetMinutes) * 60_000;
      milliseconds = Date.UTC(
        yearNumber,
        monthNumber - 1,
        dayNumber,
        hourNumber,
        minuteNumber,
        secondNumber,
        millisecondNumber
      ) - (sign ? offsetMilliseconds : 0);
    }
    if (!Number.isSafeInteger(milliseconds)) {
      throw componentError("INVALID_TIMESTAMP", `${label}必须是 ISO 时间或毫秒时间戳`);
    }
  } else {
    throw componentError("INVALID_TIMESTAMP", `${label}必须是 ISO 时间或毫秒时间戳`);
  }
  if (!Number.isSafeInteger(milliseconds) ||
      milliseconds < MIN_VALID_TIMESTAMP_MS ||
      milliseconds > MAX_VALID_TIMESTAMP_MS) {
    throw componentError("INVALID_TIMESTAMP", `${label}超出允许的时间范围`);
  }
  const date = new Date(milliseconds);
  if (Number.isNaN(date.getTime())) {
    throw componentError("INVALID_TIMESTAMP", `${label}不是有效时间`);
  }
  return { milliseconds, iso: date.toISOString() };
}

function optionalTimestamp(value, label) {
  if (value === undefined || value === null || value === "") return null;
  return normalizeTimestamp(value, label);
}

function normalizeRevocationReason(value, required = true) {
  const reason = String(value ?? "")
    .replace(/[\u0000-\u001f\u007f]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  if (required && !reason) {
    throw componentError("INVALID_REVOCATION", "吊销原因不能为空");
  }
  if ([...reason].length > MAX_REVOCATION_REASON_CHARS ||
      Buffer.byteLength(reason, "utf8") > MAX_REVOCATION_REASON_CHARS * 4) {
    throw componentError(
      "INVALID_REVOCATION",
      `吊销原因不能超过 ${MAX_REVOCATION_REASON_CHARS} 个字符`
    );
  }
  return reason;
}

function normalizePublicKeyPem(value) {
  const raw = String(value ?? "").trim();
  if (!raw || Buffer.byteLength(raw, "utf8") > MAX_PUBLIC_KEY_BYTES) {
    throw componentError("INVALID_PUBLIC_KEY", "Ed25519 公钥为空或超过大小限制");
  }
  if (!/^-----BEGIN PUBLIC KEY-----/.test(raw) ||
      !/-----END PUBLIC KEY-----$/.test(raw)) {
    throw componentError("INVALID_PUBLIC_KEY", "公钥必须是 PEM 格式的 Ed25519 SPKI 公钥");
  }
  let key;
  try {
    key = crypto.createPublicKey({ key: raw, format: "pem", type: "spki" });
  } catch {
    throw componentError("INVALID_PUBLIC_KEY", "无法解析 Ed25519 公钥");
  }
  if (key.asymmetricKeyType !== "ed25519") {
    throw componentError("INVALID_PUBLIC_KEY", "只支持 Ed25519 组件清单公钥");
  }
  const der = key.export({ type: "spki", format: "der" });
  const publicKeyPem = key.export({ type: "spki", format: "pem" }).toString().trim();
  const fingerprint = crypto.createHash("sha256").update(der).digest("hex");
  return {
    key,
    publicKeyPem,
    fingerprint,
    keyId: `ed25519:${fingerprint.slice(0, 16)}`
  };
}

function normalizeTrustedKeyRecord(raw) {
  if (!raw || typeof raw !== "object") return null;
  try {
    const info = normalizePublicKeyPem(raw.publicKeyPem);
    const requestedKeyId = String(raw.keyId || "").trim();
    if (requestedKeyId && requestedKeyId !== info.keyId) return null;
    const expiresAt = optionalTimestamp(
      raw.expiresAt ?? raw.validUntil,
      "受信任公钥有效期"
    );
    return {
      keyId: info.keyId,
      algorithm: "ed25519",
      publicKeyPem: info.publicKeyPem,
      fingerprint: info.fingerprint,
      label: String(raw.label || "").replace(/[\u0000-\u001f\u007f]/g, " ").trim().slice(0, 80),
      createdAt: String(raw.createdAt || "").trim().slice(0, 40),
      expiresAt: expiresAt ? expiresAt.iso : null
    };
  } catch {
    return null;
  }
}

function normalizeTrustedKeyList(value) {
  const source = Array.isArray(value)
    ? value
    : Array.isArray(value?.keys)
      ? value.keys
      : [];
  const seen = new Set();
  const keys = [];
  for (const raw of source) {
    const normalized = normalizeTrustedKeyRecord(raw);
    if (!normalized || seen.has(normalized.keyId)) continue;
    seen.add(normalized.keyId);
    keys.push(normalized);
    if (keys.length >= MAX_TRUSTED_KEYS) break;
  }
  return keys;
}

function trustedKeyMetadata(key) {
  return {
    keyId: key.keyId,
    algorithm: key.algorithm,
    fingerprint: key.fingerprint,
    label: key.label,
    createdAt: key.createdAt,
    expiresAt: key.expiresAt || null
  };
}

function normalizeRevocationRecord(raw, nowMilliseconds = Date.now()) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  try {
    const rawKeyId = String(raw.keyId || "").trim().toLowerCase();
    const rawManifestHash = String(raw.manifestHash || "").trim().toLowerCase();
    if (Boolean(rawKeyId) === Boolean(rawManifestHash)) return null;
    if (rawKeyId && !TRUSTED_KEY_ID_PATTERN.test(rawKeyId)) return null;
    if (rawManifestHash && !MANIFEST_HASH_PATTERN.test(rawManifestHash)) return null;
    const reason = normalizeRevocationReason(raw.reason, true);
    const createdAt = optionalTimestamp(raw.createdAt, "吊销记录创建时间");
    const expiresAt = optionalTimestamp(raw.expiresAt, "吊销记录有效期");
    return {
      keyId: rawKeyId,
      manifestHash: rawManifestHash,
      reason,
      createdAt: createdAt?.iso ||
        new Date(Math.min(nowMilliseconds, MAX_VALID_TIMESTAMP_MS)).toISOString(),
      expiresAt: expiresAt?.iso || null
    };
  } catch {
    return null;
  }
}

function normalizeRevocationList(value, nowMilliseconds = Date.now()) {
  const source = Array.isArray(value)
    ? value
    : Array.isArray(value?.revocations)
      ? value.revocations
      : [];
  const seen = new Set();
  const revocations = [];
  for (const raw of source) {
    const normalized = normalizeRevocationRecord(raw, nowMilliseconds);
    if (!normalized) continue;
    const identity = normalized.keyId
      ? `key:${normalized.keyId}`
      : `manifest:${normalized.manifestHash}`;
    if (seen.has(identity)) continue;
    seen.add(identity);
    revocations.push(normalized);
    if (revocations.length >= MAX_REVOCATIONS) break;
  }
  return revocations;
}

function findRevocation(inputHash, revocations, keyId = "", nowMilliseconds = Date.now()) {
  const active = normalizeRevocationList(revocations, nowMilliseconds);
  const unexpired = active.filter((record) =>
    !record.expiresAt || Date.parse(record.expiresAt) > nowMilliseconds
  );
  const byManifest = unexpired.find((record) => record.manifestHash === inputHash);
  if (byManifest) return byManifest;
  if (keyId) {
    return unexpired.find((record) => record.keyId === keyId) || null;
  }
  return null;
}

function signatureResultBase(status, message, fields = {}) {
  return {
    status,
    signed: fields.signed === undefined
      ? !["unsigned", "revoked"].includes(status)
      : fields.signed,
    verified: status === "verified",
    keyId: fields.keyId || "",
    fingerprint: fields.fingerprint || "",
    manifestHash: fields.manifestHash || "",
    expiresAt: fields.expiresAt || null,
    revoked: status === "revoked" || Boolean(fields.revoked),
    reason: fields.reason || message,
    message
  };
}

function verifyManifestSignature(input, trustedKeys, revocationOptions = {}) {
  const nowMilliseconds = Number.isFinite(revocationOptions?.nowMs)
    ? revocationOptions.nowMs
    : Date.now();
  if (!input || typeof input !== "object" || Array.isArray(input)) {
    return signatureResultBase("invalid", "资源清单格式无效", { signed: false });
  }
  const signature = input.signature;
  if (signature === undefined || signature === null) {
    let inputHash = "";
    try {
      inputHash = manifestHash(input);
    } catch (error) {
      return signatureResultBase(
        "invalid",
        error instanceof Error ? error.message : String(error),
        { signed: false }
      );
    }
    if (revocationOptions?.revocationError) {
      return signatureResultBase(
        "invalid",
        `吊销列表无法读取，已拒绝签名校验：${revocationOptions.revocationError}`,
        { signed: false, manifestHash: inputHash, reason: "吊销列表读取失败" }
      );
    }
    if (revocationOptions?.revocationListInvalid === true) {
      return signatureResultBase(
        "invalid",
        "吊销列表格式无效，已拒绝签名校验",
        { signed: false, manifestHash: inputHash, reason: "吊销列表格式无效" }
      );
    }
    const revocation = findRevocation(
      inputHash,
      revocationOptions?.revocations,
      "",
      nowMilliseconds
    );
    if (revocation) {
      return signatureResultBase(
        "revoked",
        revocation.reason
          ? `清单签名已吊销：${revocation.reason}`
          : "清单签名已吊销",
        {
          signed: false,
          manifestHash: inputHash,
          revoked: true,
          reason: revocation.reason
        }
      );
    }
    return signatureResultBase(
      "unsigned",
      "清单未签名；仍会执行 SHA-256 与归档结构校验",
      { signed: false, manifestHash: inputHash }
    );
  }
  if (typeof signature !== "object" || Array.isArray(signature)) {
    return signatureResultBase("invalid", "清单签名格式无效");
  }
  const algorithm = String(signature.algorithm || "").trim().toLowerCase();
  const keyId = String(signature.keyId || "").trim().toLowerCase();
  const value = String(signature.value || "").trim();
  if (algorithm !== "ed25519" || !TRUSTED_KEY_ID_PATTERN.test(keyId) ||
      !/^[A-Za-z0-9+/]+={0,2}$/.test(value) ||
      Buffer.byteLength(value, "utf8") > MAX_SIGNATURE_BYTES) {
    return signatureResultBase("invalid", "清单签名参数无效", { keyId });
  }

  let expiresAt;
  try {
    expiresAt = optionalTimestamp(
      signature.expiresAt ?? signature.validUntil ?? input.expiresAt,
      "签名有效期"
    );
  } catch (error) {
    return signatureResultBase(
      "invalid",
      error instanceof Error ? error.message : String(error),
      { keyId }
    );
  }

  let inputHash = "";
  let signaturePayloadHash = "";
  let payload;
  try {
    payload = manifestSignaturePayload(input);
    signaturePayloadHash = crypto
      .createHash("sha256")
      .update(payload)
      .digest("hex");
    inputHash = manifestHash(input);
  } catch (error) {
    return signatureResultBase(
      "invalid",
      error instanceof Error ? error.message : String(error),
      { keyId, expiresAt: expiresAt?.iso || null }
    );
  }

  if (revocationOptions?.revocationError || revocationOptions?.revocationListInvalid === true) {
    const reason = revocationOptions?.revocationError
      ? `吊销列表无法读取，已拒绝签名校验：${revocationOptions.revocationError}`
      : "吊销列表格式无效，已拒绝签名校验";
    return signatureResultBase(
      "invalid",
      reason,
      {
        keyId,
        manifestHash: inputHash,
        expiresAt: expiresAt?.iso || null,
        reason: revocationOptions?.revocationError
          ? "吊销列表读取失败"
          : "吊销列表格式无效"
      }
    );
  }
  const keys = normalizeTrustedKeyList(trustedKeys);
  const trusted = keys.find((key) => key.keyId === keyId);
  const revocation = findRevocation(
    inputHash,
    revocationOptions?.revocations,
    keyId,
    nowMilliseconds
  ) || findRevocation(
    signaturePayloadHash,
    revocationOptions?.revocations,
    keyId,
    nowMilliseconds
  );
  if (revocation) {
    return signatureResultBase(
      "revoked",
      revocation.reason
        ? `签名已吊销：${revocation.reason}`
        : "签名已吊销",
      {
        keyId,
        fingerprint: trusted?.fingerprint || "",
        manifestHash: inputHash,
        expiresAt: expiresAt?.iso || null,
        revoked: true,
        reason: revocation.reason
      }
    );
  }
  if (!trusted) {
    return signatureResultBase(
      "untrusted",
      `签名公钥 ${keyId} 尚未加入受信任列表`,
      {
        keyId,
        manifestHash: inputHash,
        expiresAt: expiresAt?.iso || null
      }
    );
  }

  if (signature.expiresAt !== undefined && signature.expiresAt !== null &&
      signature.expiresAt !== "" && expiresAt && expiresAt.milliseconds <= nowMilliseconds) {
    return signatureResultBase(
      "expired",
      `签名已于 ${expiresAt.iso} 过期`,
      {
        keyId,
        fingerprint: trusted.fingerprint,
        manifestHash: inputHash,
        expiresAt: expiresAt.iso,
        reason: "签名有效期已届满"
      }
    );
  }

  if (trusted.expiresAt && Date.parse(trusted.expiresAt) <= nowMilliseconds &&
      crypto.verify(null, payload, normalizePublicKeyPem(trusted.publicKeyPem).key,
        Buffer.from(value, "base64"))) {
    return signatureResultBase(
      "expired",
      `签名公钥已于 ${trusted.expiresAt} 过期`,
      {
        keyId,
        fingerprint: trusted.fingerprint,
        manifestHash: inputHash,
        expiresAt: trusted.expiresAt,
        reason: "签名公钥有效期已届满"
      }
    );
  }

  try {
    const signatureBytes = Buffer.from(value, "base64");
    if (signatureBytes.length !== 64) {
      throw new Error("invalid signature length");
    }
    const keyInfo = normalizePublicKeyPem(trusted.publicKeyPem);
    const verified = crypto.verify(
      null,
      payload,
      keyInfo.key,
      signatureBytes
    );
    if (revocation?.keyId && !verified) {
      return signatureResultBase(
        "revoked",
        revocation.reason
          ? `签名已吊销：${revocation.reason}`
          : "签名已吊销",
        {
          keyId,
          fingerprint: keyInfo.fingerprint,
          manifestHash: inputHash,
          expiresAt: expiresAt?.iso || null,
          revoked: true,
          reason: revocation.reason
        }
      );
    }
    return signatureResultBase(
      verified ? "verified" : "invalid",
      verified
        ? "Ed25519 签名验证通过"
        : "Ed25519 签名与清单内容不匹配",
      {
        keyId,
        fingerprint: keyInfo.fingerprint,
        manifestHash: inputHash,
        expiresAt: expiresAt?.iso || null
      }
    );
  } catch {
    return signatureResultBase(
      "invalid",
      "Ed25519 签名验证失败",
      {
        keyId,
        fingerprint: trusted.fingerprint,
        manifestHash: inputHash,
        expiresAt: expiresAt?.iso || null
      }
    );
  }
}

function sha256(filePath) {
  try {
    return sha256FileNoFollow(filePath, { allowEmpty: true });
  } catch (error) {
    if (error?.code === "SYMLINK_REJECTED" || error?.code === "ELOOP") {
      throw componentError("SYMLINK_REJECTED", "资源包不能是符号链接");
    }
    throw componentError("INVALID_ARCHIVE", "无法读取资源包");
  }
}

function privateFile(filePath, content, mode = 0o600) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true, mode: 0o700 });
  fs.writeFileSync(filePath, content, { mode });
  try {
    fs.chmodSync(filePath, mode);
  } catch {}
  return filePath;
}

function sanitizeRelativePath(value) {
  const raw = String(value || "").replace(/\\/g, "/");
  if (!raw || raw.includes("\0") || raw.startsWith("/") || /^[A-Za-z]:/.test(raw)) {
    throw componentError("INVALID_PATH", "资源路径非法");
  }
  const parts = raw.split("/").filter((part) => part && part !== ".");
  if (!parts.length || parts.some((part) => part === "..")) {
    throw componentError("INVALID_PATH", "资源路径包含非法目录穿越");
  }
  return parts.join("/");
}

function normalizeManifest(input) {
  if (!input || typeof input !== "object" || Array.isArray(input)) {
    throw componentError("INVALID_MANIFEST", "资源清单格式无效");
  }
  const normalizedComponents = Array.isArray(input.components)
    ? input.components
    : null;
  const entries = normalizedComponents
    ? null
    : (input.components || input.resources || input.url || input);
  const candidates = [];
  if (normalizedComponents) {
    const seen = new Set();
    for (const item of normalizedComponents) {
      if (!item || typeof item !== "object" || Array.isArray(item)) continue;
      const key = String(item.key || "").trim();
      if (!RESOURCE_KEYS.includes(key)) continue;
      if (seen.has(key)) {
        throw componentError("INVALID_MANIFEST", `清单包含重复资源: ${key}`);
      }
      seen.add(key);
      candidates.push([key, item]);
    }
  } else {
    for (const key of RESOURCE_KEYS) {
      const source = entries?.[key];
      if (!source || typeof source !== "object") continue;
      candidates.push([key, source]);
    }
  }
  const components = [];
  for (const [key, source] of candidates) {
    const archive = String(source.archive || source.file || "").trim();
    if (!archive || path.isAbsolute(archive) || /^[A-Za-z]:/.test(archive)) {
      throw componentError("INVALID_MANIFEST", `资源 ${key} 归档路径必须是清单目录内的相对路径`);
    }
    const target = sanitizeRelativePath(source.target || source.path || "");
    const version = String(source.version || "").trim();
    const digest = String(source.sha256 || "").trim().toLowerCase();
    if (!archive || !version || !/^[0-9a-f]{64}$/.test(digest)) {
      throw componentError("INVALID_MANIFEST", `资源 ${key} 清单不完整`);
    }
    components.push({
      key,
      name: String(source.name || key),
      version,
      archive,
      target,
      sha256: digest,
      sourceUrl: String(source.url || "").trim(),
      description: String(source.description || "").trim()
    });
  }
  if (!components.length) {
    throw componentError("EMPTY_MANIFEST", "清单不包含受支持的资源");
  }
  return {
    version: 1,
    source: String(input.source || ""),
    components
  };
}

function zipEntries(archivePath) {
  const output = execFileSync(runtimeTools.unzip, ["-Z", "-1", archivePath], {
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
    timeout: 30_000,
    stdio: ["ignore", "pipe", "pipe"]
  });
  const entries = output.split("\n").filter(Boolean);
  if (!entries.length || entries.length > MAX_ENTRIES) {
    throw componentError("INVALID_ARCHIVE", "ZIP 条目数量无效");
  }
  return entries.map((entry) => {
    const normalized = sanitizeRelativePath(entry.replace(/\/+$/, ""));
    return normalized;
  });
}

function verifyArchive(archivePath, expectedSha256, expectedTarget) {
  const resolved = path.resolve(archivePath);
  const stats = fs.lstatSync(resolved);
  if (!stats.isFile()) throw componentError("INVALID_ARCHIVE", "资源包不是普通文件");
  if (stats.size <= 0 || stats.size > MAX_ARCHIVE_BYTES) {
    throw componentError("ARCHIVE_TOO_LARGE", "资源包大小超过限制");
  }
    const expectedTargetNormalized = expectedTarget
      ? sanitizeRelativePath(expectedTarget)
      : "";
  const actual = sha256(resolved);
  if (actual !== expectedSha256) {
    throw componentError(
      "CHECKSUM_MISMATCH",
      `资源包 SHA-256 校验失败：期望 ${expectedSha256}，实际 ${actual}`
    );
  }
  const entries = zipEntries(resolved);
  const prefix = expectedTargetNormalized ? `${expectedTargetNormalized}/` : "";
  let expandedBytes = 0;
  let parsedEntries = 0;
  const detail = execFileSync(runtimeTools.unzip, ["-Z", "-l", resolved], {
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
    timeout: 30_000,
    stdio: ["ignore", "pipe", "pipe"]
  });
  for (const line of detail.split("\n")) {
    const trimmed = line.trimStart();
    if (!trimmed) continue;
    const type = trimmed[0];
    if (type === "l") {
      throw componentError("SYMLINK_REJECTED", "资源包禁止包含符号链接");
    }
    if (type === "b" || type === "c" || type === "p" || type === "s") {
      throw componentError("INVALID_ARCHIVE", "资源包禁止包含特殊文件");
    }
    const columns = trimmed.split(/\s+/);
    if (!/^[d\-][rwxstST\-]{9}$/.test(columns[0] || "")) continue;
    parsedEntries += 1;
    const bytes = Number(columns[3]);
    if (!Number.isFinite(bytes) || bytes < 0) {
      throw componentError("INVALID_ARCHIVE", "资源包条目大小无效");
    }
    expandedBytes += bytes;
    if (expandedBytes > MAX_EXPANDED_BYTES) {
      throw componentError("ARCHIVE_TOO_LARGE", "资源包解压后大小超过限制");
    }
  }
  if (parsedEntries !== entries.length) {
    throw componentError("INVALID_ARCHIVE", "资源包包含无法安全解析的条目名称");
  }
  if (prefix && expectedTargetNormalized !== ".") {
    const allowedParents = new Set();
    const targetParts = expectedTargetNormalized.split("/");
    for (let index = 1; index < targetParts.length; index += 1) {
      allowedParents.add(targetParts.slice(0, index).join("/"));
    }
    for (const entry of entries) {
      if (entry !== expectedTargetNormalized &&
          !entry.startsWith(prefix) &&
          !allowedParents.has(entry)) {
        throw componentError("INVALID_ARCHIVE", `资源包包含越界条目: ${entry}`);
      }
    }
  }
  return {
    bytes: stats.size,
    sha256: actual,
    entries: entries.length,
    expandedBytes
  };
}

function copyPrivateDirectory(source, destination) {
  fs.mkdirSync(destination, { recursive: true, mode: 0o700 });
  const names = fs.readdirSync(source, { withFileTypes: true });
  for (const entry of names) {
    const from = path.join(source, entry.name);
    const to = path.join(destination, entry.name);
    if (entry.isSymbolicLink()) {
      throw componentError("SYMLINK_REJECTED", "暂存目录禁止符号链接");
    }
    if (entry.isDirectory()) {
      copyPrivateDirectory(from, to);
    } else if (entry.isFile()) {
      fs.copyFileSync(from, to);
      try {
        fs.chmodSync(to, fs.statSync(from).mode & 0o777);
      } catch {}
    } else {
      throw componentError("INVALID_FILE", "暂存目录包含不支持的文件类型");
    }
  }
}

function copyPrivateArchiveNoFollow(source, destination) {
  const flags = fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW || 0);
  if (!fs.constants.O_NOFOLLOW) {
    try {
      if (fs.lstatSync(source).isSymbolicLink()) {
        throw componentError("SYMLINK_REJECTED", "资源包不能是符号链接");
      }
    } catch (error) {
      if (error?.code === "SYMLINK_REJECTED") throw error;
      if (error?.code !== "ENOENT") {
        throw componentError("INVALID_ARCHIVE", "无法读取资源包");
      }
    }
  }
  let inputFd;
  try {
    inputFd = fs.openSync(source, flags);
  } catch (error) {
    if (error && (error.code === "ELOOP" || error.code === "EMLINK")) {
      throw componentError("SYMLINK_REJECTED", "资源包不能是符号链接");
    }
    throw componentError("INVALID_ARCHIVE", "无法读取资源包");
  }
  let outputFd;
  try {
    const stats = fs.fstatSync(inputFd);
    if (!stats.isFile()) {
      throw componentError("INVALID_ARCHIVE", "资源包不是普通文件");
    }
    if (stats.size <= 0 || stats.size > MAX_ARCHIVE_BYTES) {
      throw componentError("ARCHIVE_TOO_LARGE", "资源包大小超过限制");
    }
    outputFd = fs.openSync(destination, "w", 0o600);
    const buffer = Buffer.alloc(64 * 1024);
    let position = 0;
    while (position < stats.size) {
      const read = fs.readSync(
        inputFd,
        buffer,
        0,
        Math.min(buffer.length, stats.size - position),
        position
      );
      if (read <= 0) break;
      fs.writeSync(outputFd, buffer, 0, read);
      position += read;
    }
    if (position !== stats.size) {
      throw componentError("INVALID_ARCHIVE", "资源包读取不完整");
    }
  } finally {
    fs.closeSync(inputFd);
    if (outputFd !== undefined) fs.closeSync(outputFd);
  }
  try {
    fs.chmodSync(destination, 0o600);
  } catch {}
}

function createComponentManager(options = {}) {
  const rootDirectory = path.resolve(options.rootDirectory);
  const packagesDirectory = path.join(rootDirectory, "packages");
  const modulesDirectory = path.join(rootDirectory, "modules");
  const stagingDirectory = path.join(rootDirectory, "staging");
  const backupsDirectory = path.join(rootDirectory, "backups");
  const stateFile = path.join(rootDirectory, "components-state.json");
  const transactionFile = path.join(rootDirectory, "transaction.json");
  let lastRecovery = null;
  const trustedKeysFile = path.join(rootDirectory, "trusted-keys.json");
  const revocationsFile = path.join(rootDirectory, "revoked-keys.json");
  fs.mkdirSync(rootDirectory, { recursive: true, mode: 0o700 });
  for (const directory of [
    packagesDirectory,
    modulesDirectory,
    stagingDirectory,
    backupsDirectory
  ]) {
    fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
    try {
      fs.chmodSync(directory, 0o700);
    } catch {}
  }

  function readState() {
    try {
      const parsed = JSON.parse(fs.readFileSync(stateFile, "utf8"));
      return {
        installed: parsed.installed && typeof parsed.installed === "object"
          ? parsed.installed
          : {}
      };
    } catch {
      return { installed: {} };
    }
  }

  function writeState(state) {
    privateFile(stateFile, `${JSON.stringify(state, null, 2)}\n`, 0o600);
  }

  function readTrustedKeys() {
    let content;
    try {
      content = fs.readFileSync(trustedKeysFile, "utf8");
    } catch (error) {
      if (error?.code === "ENOENT") return [];
      throw componentError("TRUSTED_KEY_STORE_UNREADABLE", "受信任公钥列表无法读取");
    }
    let parsed;
    try {
      parsed = JSON.parse(content);
    } catch {
      throw componentError("TRUSTED_KEY_STORE_INVALID", "受信任公钥列表格式无效");
    }
    const source = Array.isArray(parsed)
      ? parsed
      : (parsed && typeof parsed === "object" && Array.isArray(parsed.keys)
        ? parsed.keys
        : null);
    if (!source || source.length > MAX_TRUSTED_KEYS) {
      throw componentError("TRUSTED_KEY_STORE_INVALID", "受信任公钥列表格式无效");
    }
    const normalized = normalizeTrustedKeyList(parsed);
    if (normalized.length !== source.length) {
      throw componentError("TRUSTED_KEY_STORE_INVALID", "受信任公钥列表包含无效或重复记录");
    }
    return normalized;
  }

  function readTrustedKeysForVerification() {
    try {
      return { keys: readTrustedKeys(), error: "" };
    } catch (error) {
      return {
        keys: [],
        error: error instanceof Error ? error.message : String(error)
      };
    }
  }

  function writeTrustedKeys(keys) {
    privateFile(
      trustedKeysFile,
      `${JSON.stringify({ version: 1, keys }, null, 2)}\n`,
      0o600
    );
  }

  function readRevocations() {
    let content;
    try {
      content = fs.readFileSync(revocationsFile, "utf8");
    } catch (error) {
      if (error?.code === "ENOENT") return [];
      throw componentError("REVOCATION_STORE_UNREADABLE", "吊销列表无法读取，已拒绝操作");
    }
    let parsed;
    try {
      parsed = JSON.parse(content);
    } catch {
      throw componentError("REVOCATION_STORE_INVALID", "吊销列表已损坏，已拒绝操作");
    }
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed) ||
        (parsed.revocations !== undefined && !Array.isArray(parsed.revocations))) {
      throw componentError("REVOCATION_STORE_INVALID", "吊销列表格式无效，已拒绝操作");
    }
    const rawRecords = Array.isArray(parsed) ? parsed : (parsed.revocations || []);
    const normalized = [];
    const seen = new Set();
    for (const rawRecord of rawRecords) {
      const record = normalizeRevocationRecord(rawRecord);
      if (!record) {
        throw componentError("REVOCATION_STORE_INVALID", "吊销列表包含无效记录，已拒绝操作");
      }
      const identity = record.keyId
        ? `key:${record.keyId}`
        : `manifest:${record.manifestHash}`;
      if (seen.has(identity)) {
        throw componentError("REVOCATION_STORE_INVALID", "吊销列表包含重复记录，已拒绝操作");
      }
      seen.add(identity);
      normalized.push(record);
    }
    if (normalized.length > MAX_REVOCATIONS) {
      throw componentError("REVOCATION_STORE_INVALID", "吊销列表记录数量超出限制");
    }
    return normalized;
  }

  function writeRevocations(revocations) {
    privateFile(
      revocationsFile,
      `${JSON.stringify({ version: 1, revocations }, null, 2)}\n`,
      0o600
    );
  }

  function listTrustedKeys() {
    let keys;
    try {
      keys = readTrustedKeys();
    } catch (error) {
      return {
        keys: [],
        storeError: error instanceof Error ? error.message : String(error)
      };
    }
    return {
      keys: keys.map(trustedKeyMetadata)
    };
  }

  function addTrustedKey(publicKeyPem, options = {}) {
    const info = normalizePublicKeyPem(publicKeyPem);
    const expiresAt = optionalTimestamp(
      options.expiresAt ?? options.validUntil,
      "受信任公钥有效期"
    );
    const keys = readTrustedKeys();
    const existing = keys.find((item) => item.keyId === info.keyId);
    if (existing) {
      return {
        ok: true,
        added: false,
        key: trustedKeyMetadata(existing),
        keys: keys.map(trustedKeyMetadata)
      };
    }
    if (keys.length >= MAX_TRUSTED_KEYS) {
      throw componentError(
        "TRUSTED_KEY_LIMIT",
        `受信任公钥数量不能超过 ${MAX_TRUSTED_KEYS} 个`
      );
    }
    const record = {
      keyId: info.keyId,
      algorithm: "ed25519",
      publicKeyPem: info.publicKeyPem,
      fingerprint: info.fingerprint,
      label: String(options.label || "")
        .replace(/[\u0000-\u001f\u007f]/g, " ")
        .replace(/\s+/g, " ")
        .trim()
        .slice(0, 80),
      createdAt: new Date().toISOString(),
      expiresAt: expiresAt?.iso || null
    };
    keys.push(record);
    writeTrustedKeys(keys);
    return {
      ok: true,
      added: true,
      key: trustedKeyMetadata(record),
      keys: keys.map(trustedKeyMetadata)
    };
  }

  function removeTrustedKey(keyIdInput) {
    const keyId = String(keyIdInput || "").trim();
    if (!TRUSTED_KEY_ID_PATTERN.test(keyId)) {
      throw componentError("INVALID_KEY_ID", "受信任公钥标识无效");
    }
    const keys = readTrustedKeys();
    const next = keys.filter((item) => item.keyId !== keyId);
    if (next.length === keys.length) {
      throw componentError("TRUSTED_KEY_NOT_FOUND", "受信任公钥不存在");
    }
    writeTrustedKeys(next);
    return {
      ok: true,
      removed: keyId,
      keys: next.map(trustedKeyMetadata)
    };
  }

  function verifyManifestSignatureWithTrustedKeys(input, options = {}) {
    let revocations = [];
    let trustedKeys = [];
    try {
      revocations = readRevocations();
    } catch (error) {
      return verifyManifestSignature(input, [], {
        revocationError: error instanceof Error ? error.message : String(error),
        nowMs: options?.nowMs
      });
    }
    const trustRead = readTrustedKeysForVerification();
    if (trustRead.error) {
      return verifyManifestSignature(input, [], {
        revocationError: trustRead.error,
        revocations,
        nowMs: options?.nowMs
      });
    }
    trustedKeys = trustRead.keys;
    return verifyManifestSignature(input, trustedKeys, {
      revocations,
      nowMs: options?.nowMs
    });
  }

  function listRevocations() {
    return {
      revocations: readRevocations()
    };
  }

  function addRevocation(input = {}) {
    if (!input || typeof input !== "object" || Array.isArray(input)) {
      throw componentError("INVALID_REVOCATION", "吊销记录参数无效");
    }
    const rawKeyId = String(input.keyId || "").trim().toLowerCase();
    const rawManifestHash = String(input.manifestHash || "").trim().toLowerCase();
    if (Boolean(rawKeyId) === Boolean(rawManifestHash)) {
      throw componentError(
        "INVALID_REVOCATION",
        "必须且只能指定签名公钥 keyId 或清单 SHA-256 之一"
      );
    }
    if (rawKeyId && !TRUSTED_KEY_ID_PATTERN.test(rawKeyId)) {
      throw componentError("INVALID_KEY_ID", "待吊销的签名公钥标识无效");
    }
    if (rawManifestHash && !MANIFEST_HASH_PATTERN.test(rawManifestHash)) {
      throw componentError("INVALID_MANIFEST_HASH", "待吊销的清单 SHA-256 无效");
    }
    const reason = normalizeRevocationReason(input.reason, true);
    const expiresAt = optionalTimestamp(
      input.expiresAt ?? input.validUntil,
      "吊销记录有效期"
    );
    const nowMilliseconds = Number.isFinite(input.nowMs)
      ? input.nowMs
      : Date.now();
    if (expiresAt && expiresAt.milliseconds <= nowMilliseconds) {
      throw componentError("INVALID_TIMESTAMP", "吊销记录有效期必须晚于当前时间");
    }
    const revocations = readRevocations();
    const existing = revocations.find((item) =>
      rawKeyId
        ? item.keyId === rawKeyId
        : item.manifestHash === rawManifestHash
    );
    if (existing) {
      return {
        ok: true,
        added: false,
        revocation: existing,
        revocations
      };
    }
    if (revocations.length >= MAX_REVOCATIONS) {
      throw componentError(
        "REVOCATION_LIMIT",
        `吊销记录数量不能超过 ${MAX_REVOCATIONS} 条`
      );
    }
    const record = {
      keyId: rawKeyId,
      manifestHash: rawManifestHash,
      reason,
      createdAt: new Date(nowMilliseconds).toISOString(),
      expiresAt: expiresAt?.iso || null
    };
    const next = [...revocations, record];
    writeRevocations(next);
    return {
      ok: true,
      added: true,
      revocation: record,
      revocations: next
    };
  }

  function removeRevocation(input = {}) {
    const rawKeyId = String(input.keyId || "").trim().toLowerCase();
    const rawManifestHash = String(input.manifestHash || "").trim().toLowerCase();
    if (Boolean(rawKeyId) === Boolean(rawManifestHash)) {
      throw componentError(
        "INVALID_REVOCATION",
        "必须且只能指定签名公钥 keyId 或清单 SHA-256 之一"
      );
    }
    if (rawKeyId && !TRUSTED_KEY_ID_PATTERN.test(rawKeyId)) {
      throw componentError("INVALID_KEY_ID", "吊销记录的公钥标识无效");
    }
    if (rawManifestHash && !MANIFEST_HASH_PATTERN.test(rawManifestHash)) {
      throw componentError("INVALID_MANIFEST_HASH", "吊销记录的清单 SHA-256 无效");
    }
    const revocations = readRevocations();
    const next = revocations.filter((item) =>
      rawKeyId
        ? item.keyId !== rawKeyId
        : item.manifestHash !== rawManifestHash
    );
    if (next.length === revocations.length) {
      throw componentError("REVOCATION_NOT_FOUND", "吊销记录不存在");
    }
    writeRevocations(next);
    return {
      ok: true,
      removed: rawKeyId || rawManifestHash,
      revocations: next
    };
  }

  function recoverInterruptedTransaction() {
    if (!fs.existsSync(transactionFile)) return { recovered: false };
    let transaction;
    try {
      transaction = JSON.parse(fs.readFileSync(transactionFile, "utf8"));
    } catch (error) {
      const corruptFile = path.join(
        rootDirectory,
        `transaction.corrupt-${Date.now()}.json`
      );
      try {
        fs.renameSync(transactionFile, corruptFile);
      } catch {
        fs.rmSync(transactionFile, { force: true });
      }
      let integrity = null;
      try {
        integrity = verifyAllInstalled();
      } catch {}
      lastRecovery = {
        recovered: false,
        corrupt: true,
        corruptFile: fs.existsSync(corruptFile) ? corruptFile : "",
        warning: "事务日志损坏，已保留现场并执行组件完整性自检",
        reason: error instanceof Error ? error.message : String(error),
        integrity
      };
      return lastRecovery;
    }
    if (transaction?.phase === "replacing") {
      const modules = transaction.modules || [];
      for (const entry of modules) {
        const target = path.join(modulesDirectory, sanitizeRelativePath(entry.key));
        const backup = path.join(backupsDirectory, sanitizeRelativePath(entry.backup));
        if (fs.existsSync(backup)) {
          fs.rmSync(target, { recursive: true, force: true });
          copyPrivateDirectory(backup, target);
        } else if (!transaction.hadPrevious?.includes(entry.key)) {
          fs.rmSync(target, { recursive: true, force: true });
        }
      }
    }
    fs.rmSync(transactionFile, { force: true });
    fs.rmSync(stagingDirectory, { recursive: true, force: true });
    fs.mkdirSync(stagingDirectory, { recursive: true, mode: 0o700 });
    lastRecovery = { recovered: true, transaction };
    return lastRecovery;
  }

  function list() {
    const state = readState();
    return {
      rootDirectory,
      components: RESOURCE_KEYS.map((key) => {
        const installed = state.installed[key] || null;
        return {
          key,
          name: installed?.name || key,
          installed: Boolean(installed),
          version: installed?.version || "",
          target: installed?.target || "",
          installedAt: installed?.installedAt || null,
          verified: Boolean(installed?.verified),
          source: installed?.source || ""
        };
      })
    };
  }

  function runtimeStatus() {
    const checks = [];
    const check = (name, command, args, required = true) => {
      try {
        execFileSync(command, args, {
          encoding: "utf8",
          timeout: 5000,
          stdio: ["ignore", "pipe", "pipe"]
        });
        checks.push({ name, ok: true, required });
      } catch (error) {
        checks.push({
          name,
          ok: false,
          required,
          error: error instanceof Error ? error.message : String(error)
        });
      }
    };
    check("system-ssh", runtimeTools.ssh, ["-V"]);
    check("system-sftp", runtimeTools.sftp, ["-V"]);
    check("python3", runtimeTools.python, [...runtimeTools.pythonArgs, "--version"]);
    return {
      platform: process.platform,
      arch: process.arch,
      checks,
      coreReady: checks.filter((item) => item.required).every((item) => item.ok),
      optionalInstalled: Object.keys(readState().installed).length,
      recovery: lastRecovery
    };
  }

  function verify(archivePath, expectedSha256, expectedTarget) {
    return verifyArchive(archivePath, expectedSha256, expectedTarget);
  }

  function verifyInstalledEntry(key, record) {
    const recordSignatureStatus = String(record?.signatureStatus || "");
    const result = {
      key,
      name: record?.name || key,
      installed: Boolean(record),
      ok: false,
      modulePresent: false,
      moduleEmpty: true,
      archivePresent: false,
      archiveBytes: 0,
      hashVerified: false,
      legacyHash: false,
      expectedSha256: "",
      actualSha256: "",
      signatureStatus: recordSignatureStatus || "legacy",
      signatureExpiresAt: record?.signatureExpiresAt || null,
      signatureReason: "",
      revoked: false,
      error: "",
      warning: ""
    };
    if (record?.signature) {
      const verification = verifyManifestSignatureWithTrustedKeys(
        record.signature.manifest || record.signature,
        { nowMs: options.nowMs }
      );
      result.signatureStatus = verification.status;
      result.signatureExpiresAt = verification.expiresAt;
      result.signatureReason = verification.reason;
      result.revoked = verification.revoked;
      if (["revoked", "expired", "invalid", "untrusted"].includes(
        verification.status
      )) {
        result.signatureError = verification.message;
      }
    } else if (recordSignatureStatus === "revoked") {
      result.signatureStatus = "revoked";
      result.revoked = true;
      result.signatureReason = record.signatureReason || "";
      result.signatureError = result.signatureReason || "签名已吊销";
    } else if (record?.signatureStatus === "invalid" ||
        record?.signatureStatus === "untrusted" ||
        record?.signatureStatus === "verification-error") {
      result.signatureStatus = record.signatureStatus;
      result.signatureReason = record.signatureReason || "";
      result.signatureError = result.signatureReason || "签名验证失败";
    }
    const modulePath = path.join(modulesDirectory, key);
    try {
      const stats = fs.lstatSync(modulePath);
      if (stats.isDirectory() && !stats.isSymbolicLink()) {
        result.modulePresent = true;
        result.moduleEmpty = fs.readdirSync(modulePath).length === 0;
      }
    } catch {}

    const expected = String(record?.sha256 || "").trim().toLowerCase();
    if (/^[0-9a-f]{64}$/.test(expected)) {
      result.expectedSha256 = expected;
    } else {
      result.legacyHash = true;
      result.warning = "旧安装缺少历史 SHA-256 记录";
    }
    const fallbackArchive = path.join(packagesDirectory, `${key}.zip`);
    const archivePath = path.resolve(
      String(record?.archiveFile || fallbackArchive)
    );
    const insidePackages = archivePath === packagesDirectory ||
      archivePath.startsWith(`${packagesDirectory}${path.sep}`);
    if (!insidePackages) {
      result.error = "资源包路径越出组件目录";
    } else {
      try {
        const stats = fs.lstatSync(archivePath);
        if (stats.isSymbolicLink() || !stats.isFile()) {
          result.error = "资源包不是普通文件";
        } else if (stats.size <= 0 || stats.size > MAX_ARCHIVE_BYTES) {
          result.error = "资源包大小超过限制";
        } else {
          result.archivePresent = true;
          result.archiveBytes = stats.size;
          result.actualSha256 = sha256(archivePath);
          if (result.expectedSha256) {
            result.hashVerified = result.actualSha256 === result.expectedSha256;
          }
        }
      } catch {
        result.error = "资源包缺失或无法读取";
      }
    }

    if (!result.modulePresent) {
      result.error = result.error || "模块目录缺失";
    } else if (result.moduleEmpty) {
      result.error = result.error || "模块目录为空";
    }
    if (result.expectedSha256 &&
        result.archivePresent &&
        !result.hashVerified) {
      result.error = result.error ||
        `资源包 SHA-256 校验失败：期望 ${result.expectedSha256}，实际 ${result.actualSha256}`;
    }
    if (result.signatureError) {
      result.error = result.error || result.signatureError;
    } else if (result.error) {
      result.signatureError = "";
    }
    result.ok = result.modulePresent &&
      !result.moduleEmpty &&
      result.archivePresent &&
      (result.legacyHash || result.hashVerified) &&
      !result.signatureError;
    if (result.ok) {
      result.error = "";
    }
    return result;
  }

  function verifyInstalled(keyInput) {
    const key = String(keyInput || "").trim();
    if (!RESOURCE_KEYS.includes(key)) {
      throw componentError("INVALID_COMPONENT", "不支持的组件校验资源");
    }
    const state = readState();
    const record = state.installed[key];
    if (!record) {
      return {
        key,
        name: key,
        installed: false,
        ok: false,
        modulePresent: false,
        moduleEmpty: true,
        archivePresent: false,
        archiveBytes: 0,
        hashVerified: false,
        legacyHash: false,
        expectedSha256: "",
        actualSha256: "",
      signatureStatus: "legacy",
      signatureExpiresAt: null,
      signatureReason: "",
      revoked: false,
        error: "组件未安装",
        warning: ""
      };
    }
    return verifyInstalledEntry(key, record);
  }

  function verifyAllInstalled() {
    const state = readState();
    const results = RESOURCE_KEYS
      .filter((key) => state.installed[key])
      .map((key) => verifyInstalledEntry(key, state.installed[key]));
    const verified = results.filter((item) => item.ok).length;
    const failed = results.length - verified;
    return {
      ok: failed === 0,
      total: results.length,
      verified,
      failed,
      results
    };
  }

  function install(manifestInput, installOptions = {}) {
    if (manifestInput?.signature !== undefined &&
        manifestInput?.signature !== null) {
      const verification = verifyManifestSignatureWithTrustedKeys(manifestInput, {
        nowMs: installOptions.nowMs
      });
      if (["revoked", "expired", "invalid", "untrusted"].includes(
        verification.status
      )) {
        const code = verification.status === "expired"
          ? "SIGNATURE_EXPIRED"
          : verification.status === "revoked"
            ? "SIGNATURE_REVOKED"
            : "SIGNATURE_REJECTED";
        throw componentError(code, verification.message);
      }
      if (manifestInput.signature &&
          verification.status !== "verified") {
        throw componentError("SIGNATURE_REJECTED", verification.message);
      }
    } else {
      const manifestRevocation = findRevocation(
        manifestHash(manifestInput),
        readRevocations(),
        "",
        installOptions.nowMs
      );
      if (manifestRevocation) {
        throw componentError(
          "SIGNATURE_REVOKED",
          manifestRevocation.reason
            ? `清单已吊销：${manifestRevocation.reason}`
            : "清单已吊销"
        );
      }
    }
    const manifest = normalizeManifest(manifestInput);
    const archiveRoot = installOptions.archiveRoot
      ? path.resolve(installOptions.archiveRoot)
      : packagesDirectory;
    const componentRoots = installOptions.componentRoots &&
      typeof installOptions.componentRoots === "object"
      ? installOptions.componentRoots
      : {};
    const selected = Array.isArray(installOptions.keys) && installOptions.keys.length
      ? manifest.components.filter((item) => installOptions.keys.includes(item.key))
      : manifest.components;
    if (!selected.length) {
      throw componentError("EMPTY_SELECTION", "没有选中的资源");
    }
    const transactionId = `tx_${Date.now()}_${crypto.randomBytes(5).toString("hex")}`;
    const stage = path.join(stagingDirectory, transactionId);
    const state = readState();
    const prepared = [];
    try {
      for (const component of selected) {
        let originRoot = archiveRoot;
        if (Object.prototype.hasOwnProperty.call(componentRoots, component.key)) {
          const requestedRoot = String(componentRoots[component.key] || "").trim();
          if (!requestedRoot || !path.isAbsolute(requestedRoot)) {
            throw componentError("INVALID_PATH", "资源包来源目录必须是绝对路径");
          }
          originRoot = path.resolve(requestedRoot);
        }
        const archivePath = path.resolve(originRoot, component.archive);
        if (!archivePath.startsWith(`${originRoot}${path.sep}`)) {
          throw componentError("INVALID_PATH", "资源包路径越出授权目录");
        }
        const localArchive = path.join(packagesDirectory, `${component.key}.zip`);
        const temporaryArchive = path.join(
          packagesDirectory,
          `${component.key}.${transactionId}.zip.tmp`
        );
        let verified;
        try {
          copyPrivateArchiveNoFollow(archivePath, temporaryArchive);
          verified = verifyArchive(
            temporaryArchive,
            component.sha256,
            component.target
          );
          fs.renameSync(temporaryArchive, localArchive);
        } catch (error) {
          fs.rmSync(temporaryArchive, { force: true });
          throw error;
        }
        const extractDirectory = path.join(stage, component.key);
        fs.mkdirSync(extractDirectory, { recursive: true, mode: 0o700 });
        const targetPrefix = component.target === "."
          ? ""
          : `${component.target.replace(/\/+$/, "")}/`;
        const args = ["-q", "-o", localArchive];
        if (targetPrefix) {
          args.push(`${targetPrefix}*`);
        }
        args.push("-d", extractDirectory);
        execFileSync(runtimeTools.unzip, args, {
          encoding: "utf8",
          timeout: 120_000,
          maxBuffer: 8 * 1024 * 1024,
          stdio: ["ignore", "pipe", "pipe"]
        });
        const extractedSource = targetPrefix
          ? path.join(extractDirectory, component.target)
          : extractDirectory;
        if (!fs.existsSync(extractedSource) ||
            !fs.statSync(extractedSource).isDirectory() ||
            !fs.readdirSync(extractedSource).length) {
          throw componentError("EXTRACT_FAILED", `资源 ${component.key} 解压目录为空`);
        }
        prepared.push({
          key: component.key,
          component,
          verified,
          archiveFile: localArchive,
          extractDirectory: extractedSource
        });
      }

      const backupSuffix = transactionId;
      const transaction = {
        id: transactionId,
        phase: "replacing",
        startedAt: new Date().toISOString(),
        hadPrevious: [],
        modules: []
      };
      for (const item of prepared) {
        const target = path.join(modulesDirectory, item.key);
        const backup = `${item.key}.${backupSuffix}`;
        if (fs.existsSync(target)) transaction.hadPrevious.push(item.key);
        transaction.modules.push({
          key: item.key,
          backup
        });
      }
      privateFile(transactionFile, `${JSON.stringify(transaction, null, 2)}\n`, 0o600);
      for (const item of prepared) {
        const target = path.join(modulesDirectory, item.key);
        if (fs.existsSync(target)) {
          const backupPath = path.join(
            backupsDirectory,
            `${item.key}.${backupSuffix}`
          );
          copyPrivateDirectory(target, backupPath);
          fs.rmSync(target, { recursive: true, force: true });
        }
        copyPrivateDirectory(item.extractDirectory, target);
        state.installed[item.key] = {
          key: item.key,
          name: item.component.name,
          version: item.component.version,
          target: item.component.target,
          archiveFile: item.archiveFile,
          archiveBytes: item.verified.bytes,
          sha256: item.verified.sha256,
          installedAt: new Date().toISOString(),
          verified: true,
          source: item.component.sourceUrl || manifest.source || "offline",
          signatureStatus: item.component.signatureStatus || "unsigned",
          signatureExpiresAt: item.component.signatureExpiresAt || null,
          signatureReason: item.component.signatureReason || ""
        };
      }
      writeState(state);
      fs.rmSync(transactionFile, { force: true });
      fs.rmSync(stage, { recursive: true, force: true });
      const retainedBackups = transaction.modules
        .map((entry) => path.join(backupsDirectory, entry.backup))
        .filter((entry) => fs.existsSync(entry));
      return {
        ok: true,
        installed: selected.map((item) => state.installed[item.key]),
        verified: prepared.map((item) => ({
          key: item.key,
          bytes: item.verified.bytes,
          sha256: item.verified.sha256,
          entries: item.verified.entries
        })),
        rollbackAvailable: retainedBackups.length > 0
      };
    } catch (error) {
      if (fs.existsSync(transactionFile)) {
        recoverInterruptedTransaction();
      }
      fs.rmSync(stage, { recursive: true, force: true });
      throw error;
    }
  }

  function rollback(key) {
    const normalized = sanitizeRelativePath(key);
    if (!RESOURCE_KEYS.includes(normalized)) {
      throw componentError("INVALID_COMPONENT", "不支持的回滚资源");
    }
    const candidates = fs.readdirSync(backupsDirectory)
      .filter((name) => name.startsWith(`${normalized}.`))
      .sort();
    if (!candidates.length) {
      throw componentError("NO_BACKUP", "没有可用的回滚备份");
    }
    const backupPath = path.join(backupsDirectory, candidates[candidates.length - 1]);
    const target = path.join(modulesDirectory, normalized);
    fs.rmSync(target, { recursive: true, force: true });
    copyPrivateDirectory(backupPath, target);
    const state = readState();
    state.installed[normalized] = {
      ...(state.installed[normalized] || { key: normalized, name: normalized, version: "backup" }),
      installedAt: new Date().toISOString(),
      source: "rollback"
    };
    writeState(state);
    fs.rmSync(backupPath, { recursive: true, force: true });
    return { ok: true, key: normalized, restoredFrom: path.basename(backupPath) };
  }

  function remove(key) {
    const normalized = sanitizeRelativePath(key);
    if (!RESOURCE_KEYS.includes(normalized)) {
      throw componentError("INVALID_COMPONENT", "不支持的资源");
    }
    const target = path.join(modulesDirectory, normalized);
    fs.rmSync(target, { recursive: true, force: true });
    const state = readState();
    delete state.installed[normalized];
    writeState(state);
    return { ok: true, key: normalized };
  }

  recoverInterruptedTransaction();
  return {
    list,
    runtimeStatus,
    verify,
    verifyInstalled,
    verifyAllInstalled,
    listTrustedKeys,
    addTrustedKey,
    removeTrustedKey,
    listRevocations,
    addRevocation,
    removeRevocation,
    verifyManifestSignature: verifyManifestSignatureWithTrustedKeys,
    install,
    rollback,
    remove,
    normalizeManifest,
    recoverInterruptedTransaction,
    paths: {
      rootDirectory,
      packagesDirectory,
      modulesDirectory,
      stagingDirectory,
      backupsDirectory,
      stateFile,
      trustedKeysFile,
      revocationsFile
    }
  };
}

module.exports = {
  RESOURCE_KEYS,
  MAX_ARCHIVE_BYTES,
  MAX_EXPANDED_BYTES,
  MAX_ENTRIES,
  MAX_TRUSTED_KEYS,
  MAX_REVOCATIONS,
  componentError,
  stableStringify,
  manifestSignaturePayload,
  manifestHash,
  normalizeTimestamp,
  normalizeRevocationList,
  normalizePublicKeyPem,
  normalizeTrustedKeyList,
  verifyManifestSignature,
  normalizeManifest,
  sanitizeRelativePath,
  verifyArchive,
  createComponentManager
};
