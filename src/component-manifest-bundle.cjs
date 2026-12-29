const fs = require("node:fs");
const path = require("node:path");
const crypto = require("node:crypto");
const {
  manifestSignaturePayload,
  normalizeManifest,
  stableStringify
} = require("./component-manager.cjs");

const MAX_MANIFEST_SOURCES = 8;
const MAX_MANIFEST_BYTES = 1024 * 1024;
const MAX_SIDECAR_BYTES = 64 * 1024;

function compareComponentVersions(left, right) {
  const parts = (value) => String(value || "")
    .trim()
    .replace(/^v/i, "")
    .replace(/[-+].*$/, "")
    .split(".")
    .map((part) => {
      const numeric = Number.parseInt(part, 10);
      return Number.isFinite(numeric) && numeric > 0 ? numeric : 0;
    });
  const a = parts(left);
  const b = parts(right);
  const length = Math.max(a.length, b.length);
  for (let index = 0; index < length; index += 1) {
    if ((a[index] || 0) > (b[index] || 0)) return 1;
    if ((a[index] || 0) < (b[index] || 0)) return -1;
  }
  return 0;
}

function readBoundedText(filePath, maxBytes) {
  const flags = fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW || 0);
  let fd;
  try {
    fd = fs.openSync(filePath, flags);
  } catch (error) {
    if (error && (error.code === "ELOOP" || error.code === "EMLINK")) {
      throw new Error("文件不能是符号链接，且必须是不超过限制的普通文件");
    }
    throw error;
  }
  try {
    const stats = fs.fstatSync(fd);
    if (!stats.isFile() || stats.size <= 0 || stats.size > maxBytes) {
      throw new Error(
        `文件必须是不超过 ${Math.round(maxBytes / 1024)} KB 的普通文件`
      );
    }
    const buffer = Buffer.alloc(stats.size);
    let offset = 0;
    while (offset < stats.size) {
      const read = fs.readSync(fd, buffer, offset, stats.size - offset, offset);
      if (read <= 0) break;
      offset += read;
    }
    if (offset !== stats.size) throw new Error("文件读取不完整");
    return buffer.toString("utf8");
  } finally {
    fs.closeSync(fd);
  }
}

function readManifestJson(manifestPath, maxBytes = MAX_MANIFEST_BYTES) {
  return JSON.parse(readBoundedText(manifestPath, maxBytes));
}

function normalizedManifestHash(normalized) {
  return crypto
    .createHash("sha256")
    .update(manifestSignaturePayload(normalized))
    .digest("hex");
}

function rawManifestHash(parsed) {
  return crypto
    .createHash("sha256")
    .update(Buffer.from(stableStringify(parsed), "utf8"))
    .digest("hex");
}

function loadManifestWithSidecarSignature(manifestPath) {
  const parsed = readManifestJson(manifestPath);
  if (parsed && typeof parsed === "object" && !Array.isArray(parsed) &&
      parsed.signature !== undefined && parsed.signature !== null) {
    return parsed;
  }
  for (const suffix of [".sig.json", ".sig"]) {
    const signaturePath = `${manifestPath}${suffix}`;
    if (!fs.existsSync(signaturePath)) continue;
    try {
      const signature = readManifestJson(signaturePath, MAX_SIDECAR_BYTES);
      return {
        ...parsed,
        signature: signature && typeof signature === "object" &&
            !Array.isArray(signature)
          ? signature
          : { invalid: true }
      };
    } catch {
      return { ...parsed, signature: { invalid: true } };
    }
  }
  return parsed;
}

function buildImportedComponentBundle(selectedPaths, options = {}) {
  if (!Array.isArray(selectedPaths) || !selectedPaths.length) {
    throw new Error("未选择组件清单");
  }
  if (selectedPaths.length > MAX_MANIFEST_SOURCES) {
    throw new Error(`一次最多导入 ${MAX_MANIFEST_SOURCES} 个组件清单来源`);
  }
  const verify = typeof options.verifyManifestSignature === "function"
    ? options.verifyManifestSignature
    : () => ({
        status: "unsigned",
        signed: false,
        verified: false,
        keyId: "",
        fingerprint: "",
        message: "清单未签名；仍会执行 SHA-256 与归档结构校验"
      });
  const sources = [];
  const candidatesByKey = new Map();
  for (const manifestPath of selectedPaths) {
    const resolvedPath = path.resolve(manifestPath);
    let parsed;
    let normalized;
    let signature;
    let manifestDigest = "";
    let sourceRaw = "";
    let signatureRaw = null;
    let signatureKind = "none";
    try {
      sourceRaw = readBoundedText(resolvedPath, MAX_MANIFEST_BYTES);
      const parsedSource = JSON.parse(sourceRaw);
      const hasInlineSignature = parsedSource?.signature !== undefined &&
        parsedSource?.signature !== null;
      parsed = loadManifestWithSidecarSignature(resolvedPath);
      if (hasInlineSignature) {
        signatureKind = "inline";
        signatureRaw = JSON.stringify(parsed.signature);
      } else if (parsed?.signature === undefined || parsed?.signature === null) {
        signatureRaw = null;
      } else {
        signatureKind = "sidecar";
        signatureRaw = null;
        for (const suffix of [".sig.json", ".sig"]) {
          const signaturePath = `${resolvedPath}${suffix}`;
          if (!fs.existsSync(signaturePath)) continue;
          try {
            signatureRaw = readBoundedText(signaturePath, MAX_SIDECAR_BYTES);
          } catch {
            signatureRaw = null;
          }
          break;
        }
      }
      normalized = normalizeManifest(parsed);
      signature = verify(parsed);
      manifestDigest = rawManifestHash(parsed);
    } catch (error) {
      sources.push({
        name: path.basename(resolvedPath),
        status: "invalid",
        verified: false,
        keyId: "",
        fingerprint: "",
        manifestHash: "",
        expiresAt: null,
        revoked: false,
        reason: error instanceof Error ? error.message : String(error),
        message: error instanceof Error ? error.message : String(error),
        componentCount: 0
      });
      continue;
    }
    const accepted = signature?.status === "verified" ||
      signature?.status === "unsigned";
    const source = {
      name: path.basename(resolvedPath),
      origin: String(normalized.source || ""),
      status: signature?.status || "invalid",
      verified: signature?.verified === true,
      keyId: signature?.keyId || "",
      fingerprint: signature?.fingerprint || "",
      manifestHash: manifestDigest,
      expiresAt: signature?.expiresAt || null,
      revoked: signature?.revoked === true,
      reason: signature?.reason || "",
      message: signature?.message || "签名状态未知",
      componentCount: accepted ? normalized.components.length : 0
    };
    sources.push(source);
    if (!accepted) continue;
    const originRoot = path.dirname(resolvedPath);
    for (const component of normalized.components) {
      if (!candidatesByKey.has(component.key)) {
        candidatesByKey.set(component.key, []);
      }
      candidatesByKey.get(component.key).push({
        component,
        originRoot,
        sourceName: source.name,
        signatureStatus: source.status,
        signatureExpiresAt: source.expiresAt,
        signatureReason: source.reason,
        signatureManifestHash: source.manifestHash,
        signedManifest: parsed,
        manifestPath: resolvedPath,
        sourceRaw,
        signatureRaw,
        signatureKind
      });
    }
  }
  const components = [];
  const componentRoots = {};
  for (const key of Array.from(candidatesByKey.keys())) {
    const candidates = candidatesByKey.get(key).slice().sort((left, right) => {
      const versionOrder = compareComponentVersions(
        right.component.version,
        left.component.version
      );
      if (versionOrder !== 0) return versionOrder;
      return Number(right.signatureStatus === "verified") -
        Number(left.signatureStatus === "verified");
    });
    let chosen = candidates[0];
    const topVersion = chosen.component.version;
    const sameVersion = candidates.filter((item) =>
      compareComponentVersions(item.component.version, topVersion) === 0
    );
    const distinctPayloads = new Set(
      sameVersion.map((item) =>
        `${item.component.sha256}:${item.component.target}`
      )
    );
    if (distinctPayloads.size > 1) {
      const verified = sameVersion.filter((item) =>
        item.signatureStatus === "verified"
      );
      if (verified.length === 1) {
        chosen = verified[0];
      } else {
        throw new Error(
          `多个来源为组件 ${key} 提供了同版本但内容冲突的清单（${topVersion}）`
        );
      }
    }
    componentRoots[key] = chosen.originRoot;
    components.push({
      ...chosen.component,
      sourceName: chosen.sourceName,
      signatureStatus: chosen.signatureStatus,
      signatureExpiresAt: chosen.signatureExpiresAt,
      signatureReason: chosen.signatureReason,
      signatureManifestHash: chosen.signatureManifestHash,
      signedManifest: chosen.signedManifest,
      sourceManifestPath: chosen.manifestPath,
      sourceRaw: chosen.sourceRaw,
      signatureRaw: chosen.signatureRaw,
      signatureKind: chosen.signatureKind
    });
  }
  if (!components.length) {
    const detail = sources
      .filter((item) => item.status !== "verified" && item.status !== "unsigned")
      .map((item) => `${item.name}: ${item.message}`)
      .slice(0, 3)
      .join("；");
    throw new Error(detail || "没有可安装的组件清单来源");
  }
  return {
    sources,
    components,
    componentRoots,
    manifestHashes: Object.fromEntries(
      components.map((item) => [item.key, item.signatureManifestHash || ""])
    ),
    warnings: sources
      .filter((item) => item.status !== "verified")
      .map((item) => `${item.name}: ${item.message}`)
  };
}

module.exports = {
  MAX_MANIFEST_SOURCES,
  MAX_MANIFEST_BYTES,
  MAX_SIDECAR_BYTES,
  compareComponentVersions,
  readManifestJson,
  loadManifestWithSidecarSignature,
  rawManifestHash,
  buildImportedComponentBundle
};
