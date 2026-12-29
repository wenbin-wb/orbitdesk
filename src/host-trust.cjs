const { spawn } = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs");
const { resolveRuntimeTools } = require("./platform.cjs");

const DEFAULT_PROBE_TIMEOUT_MS = 6000;
const DEFAULT_TRUST_CACHE_MS = 5 * 60 * 1000;
const MAX_KEYSCAN_OUTPUT_BYTES = 256 * 1024;
const MAX_KEYSCAN_ERROR_BYTES = 32 * 1024;
const ALLOWED_KEY_TYPES = new Set([
  "ssh-ed25519",
  "ssh-rsa",
  "rsa-sha2-256",
  "rsa-sha2-512",
  "ecdsa-sha2-nistp256",
  "ecdsa-sha2-nistp384",
  "ecdsa-sha2-nistp521",
  "sk-ssh-ed25519@openssh.com",
  "sk-ecdsa-sha2-nistp256@openssh.com"
]);
const TARGET_HOST_PATTERN = /^(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*|(?:\d{1,3}\.){3}\d{1,3}|[0-9A-Fa-f:]+)$/;

class HostTrustError extends Error {
  constructor(code, message, details = {}) {
    super(message);
    this.name = "HostTrustError";
    this.code = code;
    Object.assign(this, details);
  }
}

function normalizeTargetHost(value) {
  let host = String(value ?? "").trim();
  if (host.startsWith("[") && host.endsWith("]")) host = host.slice(1, -1);
  if (!host || host.length > 255 || !TARGET_HOST_PATTERN.test(host)) {
    throw new HostTrustError("INVALID_HOST", "主机地址格式无效");
  }
  return host;
}

function normalizeTargetPort(value) {
  const port = Number(value ?? 22);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new HostTrustError("INVALID_PORT", "主机端口必须是 1-65535 的整数");
  }
  return port;
}

function normalizeFingerprint(value) {
  const raw = String(value ?? "").trim();
  if (!raw) return "";
  const body = raw.replace(/^SHA256:/i, "").replace(/=+$/g, "");
  if (/^[A-Za-z0-9+/]{43}$/.test(body)) return `SHA256:${body}`;
  throw new HostTrustError("INVALID_FINGERPRINT", "主机指纹必须为 SHA256 Base64 格式");
}

function keyPriority(type) {
  if (type === "ssh-ed25519") return 0;
  if (type === "sk-ssh-ed25519@openssh.com") return 1;
  if (type.startsWith("ecdsa-sha2-")) return 2;
  if (type === "rsa-sha2-512") return 3;
  if (type === "rsa-sha2-256") return 4;
  if (type === "ssh-rsa") return 5;
  if (type === "sk-ecdsa-sha2-nistp256@openssh.com") return 6;
  return 10;
}

function fingerprintBlob(blob) {
  return `SHA256:${crypto
    .createHash("sha256")
    .update(blob)
    .digest("base64")
    .replace(/=+$/g, "")}`;
}

function decodePublicKey(keyType, encoded) {
  if (!ALLOWED_KEY_TYPES.has(keyType)) {
    throw new HostTrustError("UNSUPPORTED_KEY_TYPE", `不支持的主机密钥算法: ${keyType}`);
  }
  const value = String(encoded || "").trim();
  if (!value ||
      value.length > 16 * 1024 ||
      !/^[A-Za-z0-9+/]+={0,2}$/.test(value) ||
      value.length % 4 === 1) {
    throw new HostTrustError("MALFORMED_PUBLIC_KEY", "主机公钥 Base64 格式无效");
  }
  const blob = Buffer.from(value, "base64");
  if (blob.length < 8) {
    throw new HostTrustError("MALFORMED_PUBLIC_KEY", "主机公钥数据过短");
  }
  const algorithmLength = blob.readUInt32BE(0);
  if (algorithmLength <= 0 ||
      algorithmLength > 128 ||
      4 + algorithmLength >= blob.length) {
    throw new HostTrustError("MALFORMED_PUBLIC_KEY", "主机公钥算法字段无效");
  }
  const embeddedType = blob.subarray(4, 4 + algorithmLength).toString("ascii");
  const expectedWireType = keyType === "rsa-sha2-256" || keyType === "rsa-sha2-512"
    ? "ssh-rsa"
    : keyType;
  if (embeddedType !== expectedWireType) {
    throw new HostTrustError("MALFORMED_PUBLIC_KEY", "主机公钥类型与数据不一致");
  }
  return {
    blob,
    fingerprint: fingerprintBlob(blob),
    publicKey: `${embeddedType} ${blob.toString("base64")}`
  };
}

function normalizeKeyEntry(keyTypeInput, encoded) {
  const keyType = String(keyTypeInput || "").trim().toLowerCase();
  const decoded = decodePublicKey(keyType, encoded);
  return {
    type: keyType,
    fingerprint: decoded.fingerprint,
    publicKey: decoded.publicKey
  };
}

function buildKeyResult(host, port, keysInput) {
  const byFingerprint = new Map();
  for (const key of keysInput) {
    const identity = `${key.type}|${key.fingerprint}`;
    if (!byFingerprint.has(identity)) byFingerprint.set(identity, key);
  }
  const keys = [...byFingerprint.values()].sort((left, right) => {
    const priority = keyPriority(left.type) - keyPriority(right.type);
    if (priority !== 0) return priority;
    if (left.type !== right.type) return left.type.localeCompare(right.type);
    return left.fingerprint.localeCompare(right.fingerprint);
  });
  if (!keys.length) {
    throw new HostTrustError("HOST_KEY_PARSE_FAILED", "未解析到有效的主机公钥");
  }
  const primary = keys[0];
  return {
    ok: true,
    host: host || "",
    port: Number(port) || 22,
    keys,
    fingerprint: primary.fingerprint,
    algorithm: primary.type
  };
}

function parseHostField(field) {
  const token = String(field || "").trim();
  if (!token || token.startsWith("|") || token.startsWith("@")) return [];
  const results = [];
  for (const rawPart of token.split(",")) {
    const part = rawPart.trim();
    if (!part || part.startsWith("|") || part.startsWith("@")) continue;
    const bracket = part.match(/^\[(.+)\]:(\d{1,5})$/);
    if (bracket) {
      try {
        results.push({
          host: normalizeTargetHost(bracket[1]),
          port: normalizeTargetPort(bracket[2])
        });
      } catch {}
      continue;
    }
    if (part.includes(":")) {
      if (/^[0-9A-Fa-f:]+$/.test(part)) {
        try {
          results.push({ host: normalizeTargetHost(part), port: 22 });
        } catch {}
      }
      continue;
    }
    try {
      results.push({ host: normalizeTargetHost(part), port: 22 });
    } catch {}
  }
  return results;
}

function matchesTarget(hostField, targetHost, targetPort) {
  if (!targetHost) return true;
  const targets = parseHostField(hostField);
  return targets.some((target) =>
    target.host.toLowerCase() === targetHost.toLowerCase() &&
    Number(target.port) === Number(targetPort)
  );
}

function parseKeyscanOutput(text, options = {}) {
  const targetHost = options.host ? normalizeTargetHost(options.host) : "";
  const targetPort = options.port !== undefined
    ? normalizeTargetPort(options.port)
    : 22;
  const keys = [];
  for (const rawLine of String(text || "").replace(/\r/g, "").split("\n")) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;
    const fields = line.split(/\s+/);
    if (fields.length < 3) continue;
    if (!matchesTarget(fields[0], targetHost, targetPort)) continue;
    try {
      keys.push(normalizeKeyEntry(fields[1], fields[2]));
    } catch {}
  }
  return buildKeyResult(targetHost, targetPort, keys);
}

function readKnownHostsEntries(filePath) {
  let text;
  try {
    text = fs.readFileSync(filePath, "utf8");
  } catch (error) {
    if (error?.code === "ENOENT") return [];
    throw error;
  }
  const entries = [];
  for (const rawLine of text.replace(/\r/g, "").split("\n")) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;
    const fields = line.split(/\s+/);
    if (fields.length < 3 || fields[0].startsWith("@")) continue;
    let key;
    try {
      key = normalizeKeyEntry(fields[1], fields[2]);
    } catch {
      continue;
    }
    for (const target of parseHostField(fields[0])) {
      entries.push({
        host: target.host,
        port: target.port,
        ...key
      });
    }
  }
  return entries;
}

function readKnownHostsFingerprints(filePath, targetHost, targetPort) {
  const entries = readKnownHostsEntries(filePath);
  if (targetHost === undefined || targetHost === null || targetHost === "") {
    return entries;
  }
  const host = normalizeTargetHost(targetHost);
  const port = normalizeTargetPort(targetPort);
  const matched = entries.filter((entry) =>
    entry.host.toLowerCase() === host.toLowerCase() &&
    Number(entry.port) === port
  );
  if (!matched.length) return null;
  const result = buildKeyResult(host, port, matched.map((entry) => ({
    type: entry.type,
    fingerprint: entry.fingerprint,
    publicKey: entry.publicKey
  })));
  return result;
}

function killChild(child, signal = "SIGTERM") {
  try {
    if (child && typeof child.kill === "function") child.kill(signal);
  } catch {}
}

function normalizeProbeResult(result, host, port) {
  if (result && typeof result === "object" &&
      Array.isArray(result.keys) &&
      result.fingerprint) {
    return {
      ...result,
      ok: true,
      host: result.host || host,
      port: Number(result.port) || port
    };
  }
  if (typeof result === "string") {
    return parseKeyscanOutput(result, { host, port });
  }
  throw new HostTrustError(
    "HOST_KEY_PROBE_FAILED",
    "主机密钥探测未返回有效结果"
  );
}

async function probeHostKeys(machine, options = {}) {
  const host = normalizeTargetHost(machine?.ip ?? machine?.host ?? options.host);
  const port = normalizeTargetPort(machine?.port ?? options.port ?? 22);
  const timeoutMs = Number.isFinite(Number(options.timeoutMs))
    ? Math.min(30000, Math.max(100, Number(options.timeoutMs)))
    : DEFAULT_PROBE_TIMEOUT_MS;
  if (typeof options.probeImpl === "function") {
    const result = await options.probeImpl({ host, port, timeoutMs, signal: options.signal });
    return normalizeProbeResult(result, host, port);
  }
  const command = options.sshKeyscanCommand || resolveRuntimeTools().sshKeyscan;
  const timeoutSeconds = Math.max(1, Math.min(10, Math.ceil(timeoutMs / 1000)));
  const args = ["-T", String(timeoutSeconds), "-p", String(port), host];
  const spawnImpl = options.runtime?.spawn || spawn;

  return new Promise((resolve, reject) => {
    let settled = false;
    let timedOut = false;
    let aborted = false;
    let stdout = "";
    let stderr = "";
    let child;
    const finish = (error, value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (options.signal) options.signal.removeEventListener("abort", abortHandler);
      if (error) reject(error);
      else resolve(value);
    };
    const abortHandler = () => {
      aborted = true;
      killChild(child, "SIGTERM");
      setTimeout(() => killChild(child, "SIGKILL"), 200).unref?.();
      finish(new HostTrustError("HOST_KEY_PROBE_ABORTED", "主机密钥探测已取消"));
    };
    const timer = setTimeout(() => {
      timedOut = true;
      killChild(child, "SIGTERM");
      setTimeout(() => killChild(child, "SIGKILL"), 200).unref?.();
      finish(new HostTrustError("HOST_KEY_PROBE_TIMEOUT", "主机密钥探测超时", { timeoutMs }));
    }, timeoutMs);
    if (options.signal) {
      if (options.signal.aborted) {
        abortHandler();
        return;
      }
      options.signal.addEventListener("abort", abortHandler, { once: true });
    }
    try {
      child = spawnImpl(command, args, {
        shell: false,
        stdio: ["ignore", "pipe", "pipe"],
        env: { ...process.env, LC_ALL: "C" }
      });
    } catch (error) {
      finish(new HostTrustError(
        "HOST_KEY_PROBE_FAILED",
        `无法启动 ssh-keyscan: ${error?.message || error}`
      ));
      return;
    }
    if (!child || typeof child.on !== "function") {
      finish(new HostTrustError("HOST_KEY_PROBE_FAILED", "ssh-keyscan 进程句柄无效"));
      return;
    }
    child.stdout?.on?.("data", (chunk) => {
      if (Buffer.byteLength(stdout, "utf8") >= MAX_KEYSCAN_OUTPUT_BYTES) {
        killChild(child, "SIGTERM");
        finish(new HostTrustError("HOST_KEY_PROBE_FAILED", "ssh-keyscan 输出过大"));
        return;
      }
      stdout += Buffer.from(chunk).toString("utf8").slice(
        0,
        MAX_KEYSCAN_OUTPUT_BYTES - Buffer.byteLength(stdout, "utf8")
      );
    });
    child.stderr?.on?.("data", (chunk) => {
      stderr = `${stderr}${Buffer.from(chunk).toString("utf8")}`.slice(
        -MAX_KEYSCAN_ERROR_BYTES
      );
    });
    child.on("error", (error) => {
      finish(new HostTrustError(
        "HOST_KEY_PROBE_FAILED",
        `ssh-keyscan 执行失败: ${error?.message || error}`,
        { stderr: stderr.trim() }
      ));
    });
    child.on("close", (exitCode) => {
      if (settled) return;
      if (timedOut || aborted) return;
      if (stdout.trim()) {
        try {
          finish(null, parseKeyscanOutput(stdout, { host, port }));
          return;
        } catch (error) {
          if (exitCode === 0) {
            finish(error);
            return;
          }
        }
      }
      finish(new HostTrustError(
        "HOST_KEY_PROBE_FAILED",
        stderr.trim() || `ssh-keyscan 退出码 ${exitCode ?? "未知"}`,
        { exitCode: exitCode ?? null, stderr: stderr.trim() }
      ));
    });
  });
}

async function verifyTrustedHost(machine, options = {}) {
  let expected;
  try {
    expected = normalizeFingerprint(
      options.expectedFingerprint ??
      machine?.hostKeyFingerprint ??
      ""
    );
  } catch (error) {
    return {
      ok: false,
      code: "INVALID_FINGERPRINT",
      error: error.message
    };
  }
  if (!expected) {
    return {
      ok: true,
      unknown: true,
      fingerprint: "",
      algorithm: "",
      keys: []
    };
  }
  const proxyJump = String(
    options.proxyJump ?? machine?.proxyJump ?? ""
  ).trim();
  const targetHost = machine?.ip ?? machine?.host;
  const targetPort = machine?.port ?? 22;
  const verifyFromKnownHosts = () => {
    if (!options.knownHostsFile) return null;
    const known = readKnownHostsFingerprints(
      options.knownHostsFile,
      targetHost,
      targetPort
    );
    if (!known?.keys?.length) return null;
    const match = known.keys.find((entry) => entry.fingerprint === expected);
    if (match) {
      return {
        ok: true,
        fallback: true,
        fingerprint: match.fingerprint,
        algorithm: match.type,
        keys: known.keys
      };
    }
    return {
      ok: false,
      code: "HOST_KEY_CHANGED",
      error: "主机密钥指纹已变化，已阻止连接",
      expectedFingerprint: expected,
      actualFingerprint: known.fingerprint,
      actualAlgorithm: known.algorithm,
      keys: known.keys
    };
  };
  const verifiedAt = Number(
    options.hostKeyVerifiedAt ?? machine?.hostKeyVerifiedAt ?? 0
  );
  const trustCacheMs = Number.isFinite(Number(options.trustCacheMs))
    ? Math.max(0, Number(options.trustCacheMs))
    : DEFAULT_TRUST_CACHE_MS;
  if (options.useCache !== false &&
      verifiedAt > 0 &&
      Date.now() - verifiedAt >= 0 &&
      Date.now() - verifiedAt <= trustCacheMs) {
    return {
      ok: true,
      cached: true,
      fingerprint: expected,
      algorithm: String(
        options.algorithm ??
        machine?.hostKeyAlgorithm ??
        ""
      ),
      keys: []
    };
  }
  if (proxyJump) {
    try {
      const knownResult = verifyFromKnownHosts();
      if (knownResult) {
        return knownResult.proxyJump
          ? knownResult
          : { ...knownResult, proxyJump: true };
      }
    } catch {}
    return {
      ok: false,
      code: "HOST_KEY_PROBE_FAILED",
      error: "跳板机链路需要隔离 known_hosts 中已有且匹配的主机密钥指纹",
      expectedFingerprint: expected
    };
  }
  try {
    const probe = await probeHostKeys(machine, {
      ...options,
      timeoutMs: options.timeoutMs,
      signal: options.signal
    });
    const match = probe.keys.find((entry) => entry.fingerprint === expected);
    if (!match) {
      return {
        ok: false,
        code: "HOST_KEY_CHANGED",
        error: "主机密钥指纹已变化，已阻止连接",
        expectedFingerprint: expected,
        actualFingerprint: probe.fingerprint,
        actualAlgorithm: probe.algorithm,
        keys: probe.keys
      };
    }
    return {
      ok: true,
      fingerprint: match.fingerprint,
      algorithm: match.type,
      keys: probe.keys
    };
  } catch (error) {
    if (options.allowKnownHostsFallback && options.knownHostsFile) {
      try {
        const knownResult = verifyFromKnownHosts();
        if (knownResult) return knownResult;
      } catch {}
    }
    return {
      ok: false,
      code: "HOST_KEY_PROBE_FAILED",
      error: error?.message || String(error),
      causeCode: error?.code || "",
      expectedFingerprint: expected
    };
  }
}

module.exports = {
  HostTrustError,
  DEFAULT_PROBE_TIMEOUT_MS,
  DEFAULT_TRUST_CACHE_MS,
  normalizeTargetHost,
  normalizeTargetPort,
  normalizeFingerprint,
  parseHostField,
  parseKeyscanOutput,
  probeHostKeys,
  readKnownHostsEntries,
  readKnownHostsFingerprints,
  verifyTrustedHost
};
