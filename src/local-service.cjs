const crypto = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const {
  createSshBackend,
  buildRemoteScriptCommand,
  normalizeScriptLanguage,
  normalizeProxyJump,
  normalizeDownloadProxy,
  normalizeSearchFilterOptions,
  validateRemotePath,
  validateMutableRemotePath,
  validateLocalPath,
  shellSingleQuote,
  normalizeLoginShell,
  normalizeProcessPid,
  normalizeProcessSignal,
  LOGIN_SHELLS,
  REMOTE_COMMAND_MAX_BYTES
} = require("./ssh-backend.cjs");
const { atomicWriteFile } = require("./shared/fs-safe.cjs");
const { redactSensitiveObject } = require("./shared/redact.cjs");
const { remoteCommandError } = require("./shared/ssh-result.cjs");
const { getOfficialCatalog } = require("./official-catalog.cjs");
const githubSyncCore = require("./github-sync.cjs");

function preparePrivateSocketDirectory(directory, uid) {
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  const stats = fs.lstatSync(directory);
  if (stats.isSymbolicLink() || !stats.isDirectory()) {
    throw new Error("私有 Socket 目录不是普通目录");
  }
  if (typeof uid === "number" && stats.uid !== uid) {
    throw new Error("私有 Socket 目录不属于当前用户");
  }
  fs.chmodSync(directory, 0o700);
  return directory;
}
const {
  createAiBackend,
  AGENT_TOOL_CATALOG,
  normalizeToolPolicy,
  toolPolicyLabel,
  agentToolDefinition,
  buildAgentToolSchema,
  buildCustomToolSchema,
  normalizeCustomToolDefinition,
  normalizeCustomToolCatalog,
  customToolPolicy,
  renderCustomToolCommand,
  CUSTOM_TOOL_LIMIT,
  CUSTOM_TOOL_PARAMETER_LIMIT,
  CUSTOM_TOOL_TEMPLATE_MAX_CHARS,
  decorateToolCalls,
  extractDocxText,
  DOCX_MAX_UNCOMPRESSED_BYTES
} = require("./ai-backend.cjs");
const { createChatStreamResponse } = require("./chat-stream-response.cjs");
const remoteSystem = require("./remote-system.cjs");
const routeCompare = require("./route-compare.cjs");
const { extractPdfText } = require("./pdf-text-extractor.cjs");
const {
  extractOfficeLayout,
  extractOfficeText
} = require("./office-preview.cjs");

const MAX_BODY_BYTES = 10 * 1024 * 1024;
const MAX_BINARY_UPLOAD_BYTES = 64 * 1024 * 1024;
const MAX_BINARY_UPLOAD_ENCODED_BYTES = 88 * 1024 * 1024;
const CHUNK_UPLOAD_MAX_BYTES = 64 * 1024 * 1024;
const CHUNK_UPLOAD_DEFAULT_CHUNK_BYTES = 2 * 1024 * 1024;
const CHUNK_UPLOAD_MIN_CHUNK_BYTES = 512 * 1024;
const CHUNK_UPLOAD_MAX_CHUNK_BYTES = 4 * 1024 * 1024;
const CHUNK_UPLOAD_DEFAULT_TTL_MS = 30 * 60 * 1000;
const CHUNK_UPLOAD_MAX_SESSIONS = 16;
const ARCHIVE_PREVIEW_IMAGE_MIME_TYPES = Object.freeze({
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".gif": "image/gif",
  ".webp": "image/webp",
  ".bmp": "image/bmp"
});
const MAX_SCRIPT_BYTES = 256 * 1024;
const MAX_IMPORT_MACHINES = 1000;
const TOOL_ARGUMENT_MAX_BYTES = 64 * 1024;
const TOOL_CONTENT_MAX_CHARS = 64 * 1024;
const TOOL_FILE_READ_DEFAULT_BYTES = 64 * 1024;
const TOOL_FILE_READ_MAX_BYTES = 512 * 1024;
const TOOL_FILE_WRITE_MAX_CHARS = 512 * 1024;
const TOOL_COMMAND_MAX_CHARS = 16 * 1024;
const TOOL_COMMAND_DEFAULT_TIMEOUT_SECONDS = 30;
const TOOL_COMMAND_MAX_TIMEOUT_SECONDS = 120;
const TOOL_COMMAND_OUTPUT_BYTES = 64 * 1024;
const TOOL_PROCESS_LIMIT = 200;
const TOOL_LOG_LINE_LIMIT = 200;
const CUSTOM_TOOL_TIMEOUT_SECONDS = 30;
const COMPOSE_SCHEDULE_LIMIT = 50;
const COMPOSE_SCHEDULE_HISTORY_LIMIT = 200;
const COMPOSE_SCHEDULE_MIN_MINUTES = 5;
const COMPOSE_SCHEDULE_MAX_MINUTES = 1440;
const COMPOSE_SCHEDULE_MAX_RETRIES = 3;
const COMPOSE_SCHEDULE_MAX_TARGETS = 12;
const COMPOSE_SCHEDULE_POLL_MS = 1000;
const COMPOSE_SCHEDULE_OUTPUT_LIMIT = 512;
const TRANSFER_PART_TTL_DEFAULT_MS = 7 * 24 * 60 * 60 * 1000;
const TRANSFER_PART_TTL_MIN_MS = 60 * 1000;
const TRANSFER_PART_TTL_MAX_MS = 90 * 24 * 60 * 60 * 1000;
const TRANSFER_PART_CLEANUP_INTERVAL_DEFAULT_MS = 60 * 60 * 1000;
const TRANSFER_PART_CLEANUP_MAX_ATTEMPTS = 3;
const TRANSFER_PART_LIMIT = 500;
const UPLOAD_PART_BASENAME_PATTERN = /^\..+\.orbitdesk-[0-9a-f]{16,64}\.part$/;
const DOWNLOAD_PART_BASENAME_PATTERN = /^\..+\.orbitdesk-part$/;
const ROUTE_COMPARE_SNAPSHOT_LIMIT = 40;
const ROUTE_COMPARE_KEYS_LIMIT = 500;

function extractOfficeLayoutSafe(bytes, extension) {
  try {
    const layout = extractOfficeLayout(bytes, extension);
    if (!layout || layout.ok === false) {
      return {
        ok: false,
        error: layout?.error || "无法生成 Office 版式预览"
      };
    }
    return layout;
  } catch (error) {
    return {
      ok: false,
      error: error?.message || "无法生成 Office 版式预览"
    };
  }
}
const DEFAULT_TRASH_POLICY = Object.freeze({
  maxItems: 200,
  retentionDays: 30,
  autoTrim: true,
  maxBytes: 1024 * 1024 * 1024
});
const DANGEROUS_ARGUMENT_KEYS = new Set([
  "__proto__",
  "prototype",
  "constructor"
]);
const RUNTIME_MACHINE_FIELDS = [
  "statusState",
  "online",
  "lastCheckedAt",
  "latencyMs",
  "refreshError",
  "cpu",
  "cpuCores",
  "memory",
  "disk",
  "disks",
  "metricsVersion",
  "uptime",
  "processCount",
  "loadAverage",
  "system",
  "kernel",
  "swap",
  "gpu",
  "hostKeyFingerprint",
  "hostKeyAlgorithm",
  "hostKeyVerifiedAt",
  "rebootState",
  "loginShell",
  "hasCredential",
  "hasSudoPassword",
  "authValueEnc",
  "keyPassEnc",
  "sudoPasswordEnc"
];
const PASSWORD_FAILURE_LIMIT = 5;
const PASSWORD_COOLDOWN_MS = 10_000;
const SCRYPT_PARAMETERS = Object.freeze({
  N: 16384,
  r: 8,
  p: 1,
  keyLength: 64
});
const REFRESH_INFO_COMMAND = [
  "LC_ALL=C",
  "os=$(uname -s 2>/dev/null)",
  "kernel=$(uname -r 2>/dev/null)",
  "up=$(cut -d. -f1 /proc/uptime 2>/dev/null || printf 0)",
  "cores=$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || printf 1)",
  "mem=$(awk '/MemTotal/{t=$2}/MemAvailable/{a=$2}END{if(t>0)printf \"%.0f\",(t-a)*100/t}' /proc/meminfo 2>/dev/null)",
  "cpu=''",
  "if [ -r /proc/stat ]; then read -r _ u n s i w irq sirq st _ < /proc/stat; t1=$((u+n+s+i+w+irq+sirq+st)); i1=$((i+w)); sleep 0.3; read -r _ u n s i w irq sirq st _ < /proc/stat; t2=$((u+n+s+i+w+irq+sirq+st)); i2=$((i+w)); dt=$((t2-t1)); di=$((i2-i1)); if [ \"$dt\" -gt 0 ]; then cpu=$(awk -v dt=\"$dt\" -v di=\"$di\" 'BEGIN{v=(dt-di)*100/dt;if(v<0)v=0;if(v>100)v=100;printf \"%.0f\",v}'); fi; fi",
  "if [ -z \"$cpu\" ]; then cpu=$(top -l 2 -n 0 -s 1 2>/dev/null | awk -F'[:,]' '/CPU usage/{idle=$4;gsub(/[^0-9.]/,\"\",idle);if(idle!=\"\")v=100-idle}END{if(v<0)v=0;if(v>100)v=100;if(v!=\"\")printf \"%.0f\",v}'); fi",
  "if [ -z \"$cpu\" ]; then cpu=$(ps -A -o %cpu= 2>/dev/null | awk -v cores=\"$cores\" '{s+=$1}END{if(cores<1)cores=1;v=s/cores;if(v<0)v=0;if(v>100)v=100;printf \"%.0f\",v}'); fi",
  "disk=$(df -P / 2>/dev/null | awk 'NR==2{gsub(/%/,\"\",$5);print $5}')",
  "disks=$(df -Pk 2>/dev/null | awk 'NR>1 && $2+0>0 {pct=$5;gsub(/%/,\"\",pct);mount=$0;sub(/^[ \\t]*[^ \\t]+[ \\t]+[0-9]+[ \\t]+[0-9]+[ \\t]+[0-9]+[ \\t]+[0-9]+%[ \\t]+/,\"\",mount);dev=$1;if(mount!=\"/\" && (mount ~ /^\\/(proc|sys|dev|run|snap)(\\/|$)/ || mount ~ /^\\/System\\/Volumes\\/(Preboot|VM|Update|Recovery|Hardware)(\\/|$)/ || dev ~ /^(tmpfs|devtmpfs|proc|sysfs|cgroup|pstore|debugfs|tracefs|securityfs|mqueue|hugetlbfs|fusectl|configfs)$/)) next;printf \"DISK_ITEM=%s|%s|%s|%s|%s|%s\\n\",dev,$2,$3,$4,pct,mount}')",
  "procs=$(ps -e 2>/dev/null | wc -l | tr -d ' ')",
  "printf 'OS=%s\\nKERNEL=%s\\nUPTIME=%s\\nCORES=%s\\nMEM=%s\\nDISK=%s\\nPROCS=%s\\nCPU=%s\\n' \"$os\" \"$kernel\" \"$up\" \"$cores\" \"$mem\" \"$disk\" \"$procs\" \"$cpu\"",
  "printf '%s\\n' \"$disks\""
].join("; ");
const LOGIN_SHELL_PROBE_COMMAND = [
  "shell=$(getent passwd \"$(id -un)\" 2>/dev/null | awk -F: 'NR==1 {print $7}')",
  "if [ -z \"$shell\" ] && command -v dscl >/dev/null 2>&1; then shell=$(dscl . -read \"/Users/$(id -un)\" UserShell 2>/dev/null | awk '/UserShell:/ {print $2}'); fi",
  "if [ -z \"$shell\" ]; then shell=\"${SHELL:-}\"; fi",
  "printf '%s\\n' \"$shell\""
].join("; ");
const BOOT_MARKER_COMMAND = [
  "if [ -r /proc/sys/kernel/random/boot_id ]; then cat /proc/sys/kernel/random/boot_id",
  "elif command -v sysctl >/dev/null 2>&1; then sysctl -n kern.boottime 2>/dev/null",
  "fi"
].join("; ");

function parsePositiveNumber(value, fallback = 0) {
  const number = Number(value);
  return Number.isFinite(number) && number >= 0 ? number : fallback;
}

function parseDiskItem(value) {
  const parts = String(value || "").split("|");
  if (parts.length < 6) return null;
  const [device, blocksRaw, usedRaw, availableRaw, percentRaw, ...mountParts] = parts;
  const blocks = Number(blocksRaw);
  const used = Number(usedRaw);
  const available = Number(availableRaw);
  const percent = Number(percentRaw);
  if (!Number.isFinite(blocks) || blocks <= 0 ||
      !Number.isFinite(used) || used < 0 ||
      !Number.isFinite(available) || available < 0 ||
      !Number.isFinite(percent)) {
    return null;
  }
  const mount = mountParts.join("|").trim() || "/";
  return {
    device: String(device || "").trim(),
    mount,
    totalBytes: Math.round(blocks * 1024),
    usedBytes: Math.round(used * 1024),
    availableBytes: Math.round(available * 1024),
    percent: Math.min(100, Math.max(0, Math.round(percent)))
  };
}

function parseRefreshInfo(stdout) {
  const values = {};
  const disks = [];
  for (const line of String(stdout || "").replace(/\r/g, "").split("\n")) {
    const separator = line.indexOf("=");
    if (separator <= 0) continue;
    const key = line.slice(0, separator).trim().toUpperCase();
    const value = line.slice(separator + 1).trim();
    if (key === "DISK_ITEM") {
      const disk = parseDiskItem(value);
      if (disk) disks.push(disk);
      continue;
    }
    values[key] = value;
  }
  const cpu = Math.min(100, parsePositiveNumber(values.CPU));
  const memory = Math.min(100, parsePositiveNumber(values.MEM));
  const uniqueDisks = [];
  const seenDisks = new Set();
  for (const disk of disks) {
    const identity = `${disk.mount}|${disk.device}`;
    if (seenDisks.has(identity)) continue;
    seenDisks.add(identity);
    uniqueDisks.push(disk);
  }
  uniqueDisks.sort((left, right) => {
    if (left.mount === "/") return -1;
    if (right.mount === "/") return 1;
    if (left.mount === "/System/Volumes/Data") return -1;
    if (right.mount === "/System/Volumes/Data") return 1;
    return left.mount.localeCompare(right.mount);
  });
  const rootDisk = uniqueDisks.find((disk) => disk.mount === "/") || uniqueDisks[0];
  const dataDisk = uniqueDisks.find((disk) => disk.mount === "/System/Volumes/Data");
  const primaryDisk = dataDisk || rootDisk;
  const disk = dataDisk
    ? dataDisk.percent
    : values.DISK !== undefined && values.DISK !== ""
      ? Math.min(100, parsePositiveNumber(values.DISK))
      : (primaryDisk?.percent ?? 0);
  const systemParts = [values.OS, values.KERNEL].filter(Boolean);
  return {
    online: true,
    system: systemParts.join(" ") || "Linux",
    kernel: String(values.KERNEL || ""),
    uptime: Math.round(parsePositiveNumber(values.UPTIME)),
    cpu,
    cpuCores: Math.max(1, Math.round(parsePositiveNumber(values.CORES, 1))),
    memory,
    disk,
    disks: uniqueDisks,
    processCount: Math.max(0, Math.round(parsePositiveNumber(values.PROCS))),
    metricsVersion: 2
  };
}

function normalizeTaskType(value) {
  const type = String(value ?? "command").trim().toLowerCase();
  if (["script", "2"].includes(type)) return "script";
  if (["command", "1", ""].includes(type)) return "command";
  throw new Error(`不支持的任务类型: ${type}`);
}

function recoverInterruptedTasks(tasks) {
  let changed = false;
  const recovered = [];
  for (const task of Array.isArray(tasks) ? tasks : []) {
    if (!task || typeof task !== "object") continue;
    const status = String(task.status || "").toLowerCase();
    if (!["running", "pending", "queued"].includes(status)) continue;
    task.status = "stopped";
    task.result = "stopped";
    task.active = false;
    task.interrupted = true;
    task.finishedAt = task.finishedAt || Date.now();
    let stopped = 0;
    let completed = 0;
    let failed = 0;
    if (Array.isArray(task.results)) {
      for (const result of task.results) {
        const action = String(result?.action || "");
        if (["running", "pending", "queued"].includes(action)) {
          result.action = "stopped";
          result.error = "应用已重启，任务中断";
          result.exit_code = null;
        }
        if (result.action === "stopped") stopped += 1;
        else if (result.action === "completed") completed += 1;
        else if (result.action === "failed") failed += 1;
      }
    }
    task.stopped_count = stopped;
    task.completed_count = completed;
    task.failed_count = failed;
    changed = true;
    recovered.push(task.id);
  }
  return { tasks: Array.isArray(tasks) ? tasks : [], changed, recovered };
}

function createDefaultState() {
  return {
    schema: 1,
    groups: [],
    machines: [],
    commands: [],
    commandLabels: [],
    commandCategories: [],
    commandGroups: [],
    batchTasks: [],
    composeSchedules: [],
    composeScheduleHistory: [],
    transferPartials: [],
    routeCompareSnapshots: [],
    tunnels: [],
    trash: [],
    trashPolicy: { ...DEFAULT_TRASH_POLICY },
    trashPolicies: {},
    reboots: {},
    providers: [],
    skills: [],
    knowledge: [],
    customTools: [],
    tools: [],
    toolOptions: [],
    settingsOptions: [],
    passwordHash: null,
    settings: {
      autoRefresh: true,
      autoRefreshConfigured: true
    }
  };
}

function normalizeTrashPolicy(value, options = {}) {
  const source = value && typeof value === "object" && !Array.isArray(value)
    ? value
    : {};
  const strict = options.strict === true;
  const normalizeInteger = (raw, fallback, min, max, label) => {
    if (raw === undefined || raw === null) return fallback;
    if (raw === "") {
      if (strict) {
        throw new Error(`${label}必须是 ${min}–${max} 的整数`);
      }
      return fallback;
    }
    const numeric = Number(raw);
    if (Number.isInteger(numeric) && numeric >= min && numeric <= max) {
      return numeric;
    }
    if (strict) {
      throw new Error(`${label}必须是 ${min}–${max} 的整数`);
    }
    return fallback;
  };
  const maxItems = normalizeInteger(
    source.maxItems,
    DEFAULT_TRASH_POLICY.maxItems,
    10,
    2000,
    "回收站最大项目数"
  );
  const retentionDays = normalizeInteger(
    source.retentionDays,
    DEFAULT_TRASH_POLICY.retentionDays,
    1,
    3650,
    "回收站保留天数"
  );
  let autoTrim = DEFAULT_TRASH_POLICY.autoTrim;
  if (source.autoTrim !== undefined && source.autoTrim !== null) {
    if (typeof source.autoTrim === "boolean") {
      autoTrim = source.autoTrim;
    } else if (strict) {
      throw new Error("回收站自动裁剪必须是布尔值");
    }
  }
  let maxBytes = DEFAULT_TRASH_POLICY.maxBytes;
  if (source.maxBytes !== undefined && source.maxBytes !== null) {
    const raw = source.maxBytes;
    if (raw === "" && !strict) {
      maxBytes = DEFAULT_TRASH_POLICY.maxBytes;
    } else {
      const numeric = Number(raw);
      const valid = Number.isInteger(numeric) &&
        (numeric === 0 || (numeric >= 16 * 1024 * 1024 &&
          numeric <= 1024 * 1024 * 1024 * 1024));
      if (valid) {
        maxBytes = numeric;
      } else if (strict) {
        throw new Error("回收站容量上限必须为 0 或 16 MiB–1 TiB 的整数");
      }
    }
  }
  return { maxItems, retentionDays, autoTrim, maxBytes };
}

function clone(value) {
  return JSON.parse(JSON.stringify(value));
}

function redactSensitive(value) {
  return redactSensitiveObject(value);
}

function createId(prefix) {
  return `${prefix}_${crypto.randomUUID()}`;
}

function passwordPolicyError(password) {
  const value = String(password ?? "");
  const length = Array.from(value).length;
  if (length < 8 || length > 32) {
    return "密码长度需为 8-32 个字符";
  }
  const categories = [
    /[A-Za-z]/.test(value),
    /\d/.test(value),
    /[^A-Za-z0-9\s]/.test(value)
  ].filter(Boolean).length;
  if (categories < 2) {
    return "密码至少包含字母、数字、特殊字符中的两类";
  }
  return "";
}

function hashPasswordScrypt(password) {
  const salt = crypto.randomBytes(16);
  const hash = crypto.scryptSync(
    String(password ?? ""),
    salt,
    SCRYPT_PARAMETERS.keyLength,
    {
      N: SCRYPT_PARAMETERS.N,
      r: SCRYPT_PARAMETERS.r,
      p: SCRYPT_PARAMETERS.p,
      maxmem: 64 * 1024 * 1024
    }
  );
  return `scrypt$${salt.toString("hex")}$${hash.toString("hex")}`;
}

function verifyPasswordHash(password, storedHash) {
  const stored = String(storedHash || "");
  if (!stored) return { ok: false, legacy: false };
  if (stored.startsWith("scrypt$")) {
    const parts = stored.split("$");
    if (parts.length !== 3) return { ok: false, legacy: false };
    const salt = Buffer.from(parts[1], "hex");
    const expected = Buffer.from(parts[2], "hex");
    if (salt.length < 8 || expected.length < 16 ||
        salt.toString("hex") !== parts[1].toLowerCase() ||
        expected.toString("hex") !== parts[2].toLowerCase()) {
      return { ok: false, legacy: false };
    }
    try {
      const actual = crypto.scryptSync(
        String(password ?? ""),
        salt,
        expected.length,
        {
          N: SCRYPT_PARAMETERS.N,
          r: SCRYPT_PARAMETERS.r,
          p: SCRYPT_PARAMETERS.p,
          maxmem: 64 * 1024 * 1024
        }
      );
      return {
        ok: actual.length === expected.length &&
          crypto.timingSafeEqual(actual, expected),
        legacy: false
      };
    } catch {
      return { ok: false, legacy: false };
    }
  }
  if (/^[a-f0-9]{64}$/i.test(stored)) {
    const actual = crypto
      .createHash("sha256")
      .update(String(password ?? ""))
      .digest();
    const expected = Buffer.from(stored, "hex");
    return {
      ok: crypto.timingSafeEqual(actual, expected),
      legacy: true
    };
  }
  return { ok: false, legacy: false };
}

function wrapDataKey(dataKey, password) {
  const salt = crypto.randomBytes(16);
  const kek = crypto.scryptSync(
    String(password ?? ""),
    salt,
    32,
    {
      N: SCRYPT_PARAMETERS.N,
      r: SCRYPT_PARAMETERS.r,
      p: SCRYPT_PARAMETERS.p,
      maxmem: 64 * 1024 * 1024
    }
  );
  const iv = crypto.randomBytes(12);
  const cipher = crypto.createCipheriv("aes-256-gcm", kek, iv);
  const encrypted = Buffer.concat([
    cipher.update(dataKey),
    cipher.final()
  ]);
  return {
    version: 1,
    algorithm: "scrypt",
    N: SCRYPT_PARAMETERS.N,
    r: SCRYPT_PARAMETERS.r,
    p: SCRYPT_PARAMETERS.p,
    salt: salt.toString("hex"),
    wrappedKey: Buffer.concat([
      iv,
      cipher.getAuthTag(),
      encrypted
    ]).toString("base64")
  };
}

function isVaultMetadataValid(vault) {
  if (!vault || typeof vault !== "object") return false;
  if (vault.version !== 1 || vault.algorithm !== "scrypt") return false;
  if (vault.N !== SCRYPT_PARAMETERS.N ||
      vault.r !== SCRYPT_PARAMETERS.r ||
      vault.p !== SCRYPT_PARAMETERS.p) {
    return false;
  }
  if (!/^[a-f0-9]{32}$/i.test(String(vault.salt || ""))) return false;
  if (typeof vault.wrappedKey !== "string" || !vault.wrappedKey) return false;
  try {
    const bytes = Buffer.from(vault.wrappedKey, "base64");
    return bytes.length === 60;
  } catch {
    return false;
  }
}

function unwrapDataKey(vault, password) {
  if (!isVaultMetadataValid(vault)) return null;
  try {
    const salt = Buffer.from(vault.salt, "hex");
    const kek = crypto.scryptSync(
      String(password ?? ""),
      salt,
      32,
      {
        N: SCRYPT_PARAMETERS.N,
        r: SCRYPT_PARAMETERS.r,
        p: SCRYPT_PARAMETERS.p,
        maxmem: 64 * 1024 * 1024
      }
    );
    const payload = Buffer.from(vault.wrappedKey, "base64");
    if (payload.length !== 60) return null;
    const iv = payload.subarray(0, 12);
    const tag = payload.subarray(12, 28);
    const encrypted = payload.subarray(28);
    const decipher = crypto.createDecipheriv("aes-256-gcm", kek, iv);
    decipher.setAuthTag(tag);
    const dataKey = Buffer.concat([
      decipher.update(encrypted),
      decipher.final()
    ]);
    return dataKey.length === 32 ? dataKey : null;
  } catch {
    return null;
  }
}

function isAllowedHostHeader(value) {
  const host = String(value || "").trim().toLowerCase();
  return /^(?:127\.0\.0\.1|localhost|\[::1\])(?::\d{1,5})?$/.test(host);
}

function isAllowedOrigin(value) {
  if (value === undefined || value === null || value === "") return true;
  const origin = String(value).toLowerCase();
  return origin === "orbitdesk://renderer";
}

function safeParseRequestUrl(rawUrl) {
  try {
    const text = String(rawUrl === undefined || rawUrl === null ? "/" : rawUrl);
    if (!text || text.length > 16 * 1024) return null;
    return new URL(text, "http://127.0.0.1");
  } catch {
    return null;
  }
}

function knownHostLineMatches(hostField, targetHost, targetPort) {
  const target = String(targetHost || "").trim().replace(/^\[|\]$/g, "").toLowerCase();
  if (!target) return false;
  for (const rawPart of String(hostField || "").split(",")) {
    const part = rawPart.trim().toLowerCase();
    if (!part || part.startsWith("|") || part.startsWith("@")) continue;
    const bracketed = part.match(/^\[(.+)\]:(\d{1,5})$/);
    if (bracketed) {
      if (bracketed[1] === target && Number(bracketed[2]) === Number(targetPort)) {
        return true;
      }
      continue;
    }
    if (part.includes(":")) {
      if (Number(targetPort) === 22 && part === target) return true;
      continue;
    }
    if (part === target && Number(targetPort) === 22) return true;
  }
  return false;
}

function removeKnownHostsForTarget(filePath, host, port) {
  let content;
  try {
    content = fs.readFileSync(filePath, "utf8");
  } catch (error) {
    if (error?.code === "ENOENT") return false;
    throw error;
  }
  let changed = false;
  const kept = [];
  for (const line of content.replace(/\r/g, "").split("\n")) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) {
      kept.push(line);
      continue;
    }
    const fields = trimmed.split(/\s+/);
    if (fields.length >= 3 &&
        knownHostLineMatches(fields[0], host, port)) {
      changed = true;
      continue;
    }
    kept.push(line);
  }
  if (!changed) return false;
  const output = kept.join("\n").replace(/\n*$/, "\n");
  atomicWriteFile(filePath, output, { mode: 0o600 });
  return true;
}

function credentialKind(authType) {
  const value = String(authType || "password").trim().toLowerCase();
  return ["key", "publickey", "private_key"].includes(value) ? "key" : "password";
}

function machineStatusState(machine) {
  const explicit = String(machine?.statusState || "").trim().toLowerCase();
  if (["unchecked", "online", "offline"].includes(explicit)) return explicit;
  if (Number(machine?.lastCheckedAt) > 0) {
    return machine.online ? "online" : "offline";
  }
  return "unchecked";
}

function setMachineStatus(machine, status, details = {}) {
  const normalized = ["online", "offline"].includes(status)
    ? status
    : "unchecked";
  machine.statusState = normalized;
  machine.online = normalized === "online";
  if (normalized === "unchecked") {
    machine.lastCheckedAt = null;
    machine.latencyMs = null;
    machine.refreshError = "";
    return machine;
  }
  machine.lastCheckedAt = Number(details.checkedAt) > 0
    ? Number(details.checkedAt)
    : Date.now();
  const hasLatency = details.latencyMs !== null &&
    details.latencyMs !== undefined &&
    details.latencyMs !== "";
  const latency = hasLatency ? Number(details.latencyMs) : Number.NaN;
  machine.latencyMs = Number.isFinite(latency) && latency >= 0
    ? Math.round(latency)
    : null;
  machine.refreshError = normalized === "offline"
    ? String(details.error || "主机探测失败").trim().slice(0, 300)
    : "";
  return machine;
}

function parseSettingValue(value) {
  if (value && typeof value === "object") return value;
  try {
    const parsed = JSON.parse(String(value || "{}"));
    return parsed && typeof parsed === "object" ? parsed : {};
  } catch {
    return {};
  }
}

class ToolRequestError extends Error {
  constructor(status, code, message, extra = {}) {
    super(message);
    this.name = "ToolRequestError";
    this.status = status;
    this.code = code;
    this.extra = extra;
  }
}

function isPlainObject(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

function assertSafeArgumentValue(value, depth = 0, seen = new WeakSet()) {
  if (value === null ||
      typeof value === "string" ||
      typeof value === "boolean") {
    return;
  }
  if (typeof value === "number") {
    if (!Number.isFinite(value)) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", "参数包含非有限数值");
    }
    return;
  }
  if (depth > 4) {
    throw new ToolRequestError(400, "INVALID_ARGUMENTS", "参数嵌套层级过深");
  }
  if (Array.isArray(value)) {
    if (seen.has(value)) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", "参数不能包含循环引用");
    }
    seen.add(value);
    for (const item of value) assertSafeArgumentValue(item, depth + 1, seen);
    seen.delete(value);
    return;
  }
  if (!isPlainObject(value)) {
    throw new ToolRequestError(400, "INVALID_ARGUMENTS", "参数仅允许 JSON 纯对象与基础类型");
  }
  if (seen.has(value)) {
    throw new ToolRequestError(400, "INVALID_ARGUMENTS", "参数不能包含循环引用");
  }
  if (Object.getOwnPropertySymbols(value).length) {
    throw new ToolRequestError(400, "INVALID_ARGUMENTS", "参数不能包含 Symbol 字段");
  }
  seen.add(value);
  for (const key of Object.keys(value)) {
    if (DANGEROUS_ARGUMENT_KEYS.has(key)) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", `参数包含危险字段: ${key}`);
    }
    assertSafeArgumentValue(value[key], depth + 1, seen);
  }
  seen.delete(value);
}

function validateToolSchema(schema, value, label = "arguments") {
  if (!schema || typeof schema !== "object") return;
  const type = schema.type;
  if (type === "object") {
    if (!isPlainObject(value)) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", `${label} 必须是纯对象`);
    }
    const properties = schema.properties || {};
    for (const key of Object.keys(value)) {
      if (!Object.prototype.hasOwnProperty.call(properties, key)) {
        throw new ToolRequestError(400, "INVALID_ARGUMENTS", `不允许的参数字段: ${label}.${key}`);
      }
    }
    for (const required of Array.isArray(schema.required) ? schema.required : []) {
      if (!Object.prototype.hasOwnProperty.call(value, required) ||
          value[required] === undefined) {
        throw new ToolRequestError(400, "INVALID_ARGUMENTS", `缺少必填参数: ${label}.${required}`);
      }
    }
    for (const [key, propertySchema] of Object.entries(properties)) {
      if (!Object.prototype.hasOwnProperty.call(value, key)) continue;
      validateToolSchema(propertySchema, value[key], `${label}.${key}`);
    }
    return;
  }
  if (type === "string") {
    if (typeof value !== "string") {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", `${label} 必须是字符串`);
    }
    if (Number.isInteger(schema.minLength) && value.length < schema.minLength) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", `${label} 长度不能小于 ${schema.minLength}`);
    }
    if (Number.isInteger(schema.maxLength) && value.length > schema.maxLength) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", `${label} 长度不能超过 ${schema.maxLength}`);
    }
    if (Array.isArray(schema.enum) && !schema.enum.includes(value)) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", `${label} 取值无效`);
    }
    return;
  }
  if (type === "integer") {
    if (typeof value !== "number" || !Number.isInteger(value)) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", `${label} 必须是整数`);
    }
    if (Number.isInteger(schema.minimum) && value < schema.minimum) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", `${label} 不能小于 ${schema.minimum}`);
    }
    if (Number.isInteger(schema.maximum) && value > schema.maximum) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", `${label} 不能大于 ${schema.maximum}`);
    }
    return;
  }
  throw new ToolRequestError(400, "INVALID_ARGUMENTS", `${label} 类型不受支持`);
}

function validateToolFilePath(value, options = {}) {
  if (/[\u0000-\u001f\u007f]/.test(value)) {
    throw new ToolRequestError(400, "INVALID_ARGUMENTS", "文件路径包含控制字符");
  }
  if (!value.startsWith("/")) {
    throw new ToolRequestError(400, "INVALID_ARGUMENTS", "文件路径必须是绝对路径");
  }
  let normalized;
  try {
    normalized = options.mutable
      ? validateMutableRemotePath(value, "文件路径")
      : validateRemotePath(value, "文件路径");
  } catch (error) {
    throw new ToolRequestError(400, "INVALID_ARGUMENTS", error?.message || "文件路径无效");
  }
  const clean = path.posix.normalize(normalized);
  if (!clean || clean === "/" || clean === ".") {
    throw new ToolRequestError(400, "INVALID_ARGUMENTS", "文件路径不能是根目录");
  }
  return clean;
}

function assertSafeTerminalCommand(command, timeoutSeconds) {
  if (/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/.test(command)) {
    throw new ToolRequestError(400, "UNSAFE_COMMAND", "命令包含不允许的控制字符");
  }
  const normalized = command.replace(/\r\n?/g, "\n").trim();
  if (!normalized) {
    throw new ToolRequestError(400, "INVALID_ARGUMENTS", "命令不能为空");
  }
  if (/(^|[^&])&\s*$/.test(normalized)) {
    throw new ToolRequestError(400, "UNSAFE_COMMAND", "不允许以后台方式执行命令");
  }
  const lower = normalized.toLowerCase();
  if (/(?:^|[;&|(\n'"])\s*(?:while|until)\s+(?:true|:|1|false)\b/.test(lower)) {
    throw new ToolRequestError(400, "UNSAFE_COMMAND", "不允许明显无限循环命令");
  }
  if (/for\s*\(\s*\(\s*;\s*;\s*\)\s*\)/.test(lower)) {
    throw new ToolRequestError(400, "UNSAFE_COMMAND", "不允许明显无限循环命令");
  }
  if (/\btail\b[^\n;|&]*(?:\s|^)-[a-z0-9]*f[a-z0-9]*(?:\s|$)/i.test(lower)) {
    throw new ToolRequestError(400, "UNSAFE_COMMAND", "不允许持续跟踪日志的阻塞命令");
  }
  if (/\b(?:journalctl|docker\s+logs|kubectl\s+logs)\b[^\n;|&]*\s(?:-f|--follow)(?:\s|$)/i.test(lower)) {
    throw new ToolRequestError(400, "UNSAFE_COMMAND", "不允许持续跟踪日志的阻塞命令");
  }
  const blockedPrograms = new Set([
    "vim", "vi", "nano", "emacs", "less", "more", "man",
    "top", "htop", "watch", "tmux", "screen", "su", "ssh",
    "telnet", "ftp", "sftp", "slogin", "login", "passwd"
  ]);
  const shells = new Set(["sh", "bash", "zsh", "fish", "ksh", "csh", "tcsh", "dash"]);
  const segments = lower
    .split(/(?:&&|\|\||[;|\n])/)
    .map((segment) => segment.trim())
    .filter(Boolean);
  for (let segment of segments) {
    segment = segment.replace(
      /^(?:[a-z_][a-z0-9_]*=(?:"[^"]*"|'[^']*'|[^\s]+)\s+)+/,
      ""
    );
    const tokenMatch = segment.match(/^(?:"([^"]+)"|'([^']+)'|([^\s]+))/);
    if (!tokenMatch) continue;
    const executable = tokenMatch[1] || tokenMatch[2] || tokenMatch[3] || "";
    const base = path.posix.basename(executable).toLowerCase();
    const rest = segment.slice(tokenMatch[0].length).trim();
    if (blockedPrograms.has(base)) {
      throw new ToolRequestError(400, "UNSAFE_COMMAND", `不允许交互式命令: ${base}`);
    }
    if (shells.has(base)) {
      if (!rest ||
          /(?:^|\s)(?:-i|--interactive|-l|--login)(?:\s|$)/.test(rest) ||
          (rest.startsWith("-") &&
            !/(?:^|\s)-[a-z]*c[a-z]*(?:\s|$)/.test(rest) &&
            !/\s\S/.test(rest.replace(/^-[^\s]+(?:\s|$)/, "")))) {
        throw new ToolRequestError(400, "UNSAFE_COMMAND", "不允许直接打开交互式 Shell");
      }
    }
    if (base === "yes") {
      throw new ToolRequestError(400, "UNSAFE_COMMAND", "不允许无限输出命令");
    }
    if (base === "sleep") {
      const duration = rest.split(/\s+/)[0] || "";
      if (/^(?:infinity|inf)$/i.test(duration)) {
        throw new ToolRequestError(400, "UNSAFE_COMMAND", "不允许无限休眠命令");
      }
      const seconds = Number(duration);
      if (Number.isFinite(seconds) && seconds > timeoutSeconds) {
        throw new ToolRequestError(400, "UNSAFE_COMMAND", "休眠时间超过命令超时上限");
      }
    }
    if ((base === "ping" || base === "ping6") &&
        !/(?:^|\s)(?:-[a-z]*c|--count)(?:\s|=|\d|$)/.test(rest)) {
      throw new ToolRequestError(400, "UNSAFE_COMMAND", "ping 必须设置次数限制");
    }
  }
  return normalized;
}

function validateAgentToolArguments(toolKey, rawArguments, customDefinition = null) {
  if (!isPlainObject(rawArguments)) {
    throw new ToolRequestError(400, "INVALID_ARGUMENTS", "arguments 必须是 plain object");
  }
  assertSafeArgumentValue(rawArguments);
  let serialized;
  try {
    serialized = JSON.stringify(rawArguments);
  } catch {
    throw new ToolRequestError(400, "INVALID_ARGUMENTS", "arguments 无法序列化为 JSON");
  }
  if (typeof serialized !== "string" ||
      Buffer.byteLength(serialized, "utf8") > TOOL_ARGUMENT_MAX_BYTES) {
    throw new ToolRequestError(400, "ARGUMENTS_TOO_LARGE", "arguments JSON 不能超过 64 KiB");
  }
  if (customDefinition) {
    let rendered;
    try {
      rendered = renderCustomToolCommand(customDefinition, rawArguments);
    } catch (error) {
      throw new ToolRequestError(
        400,
        "INVALID_ARGUMENTS",
        error?.message || "自定义工具参数无效"
      );
    }
    const command = assertSafeTerminalCommand(
      rendered.command,
      CUSTOM_TOOL_TIMEOUT_SECONDS
    );
    return {
      command,
      timeout_seconds: CUSTOM_TOOL_TIMEOUT_SECONDS,
      customToolId: customDefinition.id,
      customToolName: customDefinition.name
    };
  }
  const definition = agentToolDefinition(toolKey);
  if (!definition) {
    throw new ToolRequestError(400, "UNKNOWN_TOOL", "未知工具");
  }
  if (!definition.supported) {
    throw new ToolRequestError(400, "UNSUPPORTED_TOOL", "该工具暂不支持执行");
  }
  validateToolSchema(definition.parameters, rawArguments, "arguments");
  const args = JSON.parse(serialized);
  if (toolKey === "system_info") return {};
  if (toolKey === "process_list") {
    const filter = args.filter === undefined ? "" : args.filter;
    if (/[\u0000-\u001f\u007f]/.test(filter)) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", "process_list.filter 包含控制字符");
    }
    return { filter: filter.trim() };
  }
  if (toolKey === "file_read") {
    return {
      path: validateToolFilePath(args.path),
      max_bytes: args.max_bytes ?? TOOL_FILE_READ_DEFAULT_BYTES
    };
  }
  if (toolKey === "file_write") {
    return {
      path: validateToolFilePath(args.path, { mutable: true }),
      content: args.content
    };
  }
  if (toolKey === "terminal_execute") {
    const timeoutSeconds = args.timeout_seconds ?? TOOL_COMMAND_DEFAULT_TIMEOUT_SECONDS;
    return {
      command: assertSafeTerminalCommand(args.command, timeoutSeconds),
      timeout_seconds: timeoutSeconds
    };
  }
  if (toolKey === "network_diagnose") {
    try {
      return remoteSystem.validateNetworkTarget({
        host: args.host,
        port: args.port
      });
    } catch (error) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", error?.message || "网络诊断参数无效");
    }
  }
  if (toolKey === "service_manage") {
    return { scope: args.scope || "all" };
  }
  if (toolKey === "log_search") {
    return { scope: args.scope || "system" };
  }
  if (toolKey === "knowledge_search") {
    if (/[\u0000-\u001f\u007f]/.test(args.query)) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", "knowledge_search.query 包含控制字符");
    }
    const query = args.query.trim();
    if (!query) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", "knowledge_search.query 不能为空");
    }
    return { query, limit: args.limit ?? 5 };
  }
  if (toolKey === "command_history") {
    const query = args.query === undefined ? "" : args.query;
    if (/[\u0000-\u001f\u007f]/.test(query)) {
      throw new ToolRequestError(400, "INVALID_ARGUMENTS", "command_history.query 包含控制字符");
    }
    return { query: query.trim(), limit: args.limit ?? 10 };
  }
  return args;
}

function collectToolSecrets(machine, state) {
  const values = [
    machine?.authValue,
    machine?.password,
    machine?.passphrase,
    machine?.keyPass,
    machine?.sudoPassword
  ];
  for (const entry of Array.isArray(state?.machines) ? state.machines : []) {
    values.push(
      entry?.authValue,
      entry?.password,
      entry?.passphrase,
      entry?.keyPass,
      entry?.sudoPassword
    );
  }
  for (const provider of Array.isArray(state?.providers) ? state.providers : []) {
    values.push(provider?.api_key, provider?.apiKey);
  }
  return [...new Set(values
    .filter((value) => typeof value === "string" && value.length >= 3))]
    .sort((left, right) => right.length - left.length);
}

function sanitizeToolText(value, secrets = []) {
  let text = String(value ?? "");
  for (const secret of secrets) {
    if (!secret) continue;
    text = text.split(secret).join("[REDACTED]");
  }
  return text
    .replace(/\u0000/g, "")
    .replace(
      /-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----/g,
      "[REDACTED PRIVATE KEY]"
    )
    .replace(/(Bearer\s+)[A-Za-z0-9._~+/=-]+/gi, "$1[REDACTED]")
    .replace(
      /((?:password|passwd|pwd|secret|token|api[_-]?key|authorization)\s*[:=]\s*)(?:"[^"]*"|'[^']*'|[^\s,;]+)/gi,
      "$1[REDACTED]"
    )
    .replace(/(\b[a-z][a-z0-9+.-]*:\/\/)[^/\s:@]+:[^/\s@]+@/gi, "$1[REDACTED]@");
}

function sanitizeToolData(value, secrets = [], depth = 0) {
  if (depth > 8) return "[TRUNCATED]";
  if (typeof value === "string") return sanitizeToolText(value, secrets);
  if (value === null || typeof value !== "object") return value;
  if (Array.isArray(value)) {
    return value.map((item) => sanitizeToolData(item, secrets, depth + 1));
  }
  const result = {};
  for (const [key, entry] of Object.entries(value)) {
    if (/(?:authValue|password|passwd|api_key|apiKey|secret|token|authorization)/i.test(key)) {
      result[key] = "[REDACTED]";
    } else {
      result[key] = sanitizeToolData(entry, secrets, depth + 1);
    }
  }
  return result;
}

function truncateToolContent(value, limit = TOOL_CONTENT_MAX_CHARS) {
  const text = String(value ?? "");
  if (text.length <= limit) return { content: text, truncated: false };
  let cut = text.slice(0, limit);
  const last = cut.charCodeAt(cut.length - 1);
  if (last >= 0xd800 && last <= 0xdbff) cut = cut.slice(0, -1);
  return { content: cut, truncated: true };
}

function truncateToolLines(lines, maxLines, maxChars) {
  const selected = [];
  let chars = 0;
  for (const line of Array.isArray(lines) ? lines : []) {
    if (selected.length >= maxLines) break;
    const text = String(line ?? "");
    const remaining = maxChars - chars;
    if (remaining <= 0) break;
    const clipped = text.length > remaining ? text.slice(0, remaining) : text;
    selected.push(clipped);
    chars += clipped.length + 1;
    if (clipped.length < text.length) break;
  }
  return selected;
}

function createLocalService(options) {
  const dataDir = options.dataDir;
  const dataFile = path.join(dataDir, "orbit-data.json");
  const keyFile = path.join(dataDir, "orbit-secret.key");
  const knownHostsFile = options.knownHostsFile || path.join(dataDir, "known-hosts");
  const githubSyncStateFile = path.join(dataDir, "github-sync-state.json");
  const requestLog = path.join(dataDir, "orbit-requests.log");
  const debugRequests = process.env.ORBITDESK_DEBUG === "1";
  const activeComposeProjectLocks = new Set();
  const activeComposeScheduleRuns = new Set();
  const activeDownloadProgress = new Map();
  const composeScheduleOptions = options.composeScheduler || {};
  const chunkUploadSessions = new Map();
  const chunkUploadTtlMs = Math.max(
    20,
    Number(options.externalUploadTtlMs) || CHUNK_UPLOAD_DEFAULT_TTL_MS
  );
  const transferPartTtlMs = options.transferPartTtlMs === undefined ||
    options.transferPartTtlMs === null ||
    options.transferPartTtlMs === ""
    ? TRANSFER_PART_TTL_DEFAULT_MS
    : Number(options.transferPartTtlMs);
  if (!Number.isInteger(transferPartTtlMs) ||
      transferPartTtlMs < TRANSFER_PART_TTL_MIN_MS ||
      transferPartTtlMs > TRANSFER_PART_TTL_MAX_MS) {
    throw new Error("失败分片保留时间必须在 1 分钟到 90 天之间");
  }
  const transferCleanupIntervalMs = options.transferCleanupIntervalMs === undefined ||
    options.transferCleanupIntervalMs === null ||
    options.transferCleanupIntervalMs === ""
    ? TRANSFER_PART_CLEANUP_INTERVAL_DEFAULT_MS
    : Number(options.transferCleanupIntervalMs);
  if (!Number.isInteger(transferCleanupIntervalMs) ||
      transferCleanupIntervalMs < 0 ||
      transferCleanupIntervalMs > TRANSFER_PART_TTL_MAX_MS) {
    throw new Error("失败分片清理间隔无效");
  }
  const transferNowProvider = typeof options.transferNow === "function"
    ? options.transferNow
    : null;
  let chunkUploadCleanupTimer = null;
  let transferPartialCleanupTimer = null;
  let transferPartialCleanupTask = null;

  fs.mkdirSync(dataDir, { recursive: true });

  const usesCustomCodec = Boolean(options.secretCodec);
  let activeDek = null;
  let pendingLegacyDek = null;
  let vaultUnlocked = true;
  let githubSyncTimer = null;
  let githubSyncInFlight = null;
  const githubSyncRuntime = {
    stateLoaded: false,
    syncState: null,
    lastRunAt: 0,
    nextRunAt: 0,
    lastError: "",
    lastTest: null,
    lastSummary: null
  };
  const CLOUD_SYNC_SECRET_FIELDS = [
    "token",
    "passphrase",
    "webdavPassword",
    "s3SecretAccessKey"
  ];

  function readKeyFileRaw() {
    try {
      const existing = fs.readFileSync(keyFile);
      return existing.length === 32 ? existing : null;
    } catch {}
    return null;
  }

  function writeKeyFileAtomic(dek) {
    if (!Buffer.isBuffer(dek) || dek.length !== 32) {
      throw new Error("数据密钥格式无效");
    }
    atomicWriteFile(keyFile, dek, { mode: 0o600 });
    return dek;
  }

  function removeKeyFile() {
    try {
      if (fs.existsSync(keyFile)) {
        fs.writeFileSync(keyFile, crypto.randomBytes(32), { mode: 0o600 });
      }
    } catch {}
    try {
      fs.rmSync(keyFile, { force: true });
    } catch {}
  }

  function ensureKeyFileKey() {
    if (Buffer.isBuffer(activeDek) && activeDek.length === 32) return activeDek;
    const existing = readKeyFileRaw();
    if (existing) {
      activeDek = existing;
      return activeDek;
    }
    activeDek = crypto.randomBytes(32);
    writeKeyFileAtomic(activeDek);
    return activeDek;
  }

  const secretCodec = options.secretCodec || {
    encrypt(value) {
      if (!Buffer.isBuffer(activeDek) || activeDek.length !== 32) return "";
      const iv = crypto.randomBytes(12);
      const cipher = crypto.createCipheriv("aes-256-gcm", activeDek, iv);
      const encrypted = Buffer.concat([
        cipher.update(String(value), "utf8"),
        cipher.final()
      ]);
      return Buffer.concat([iv, cipher.getAuthTag(), encrypted]).toString("base64");
    },
    decrypt(value) {
      if (!Buffer.isBuffer(activeDek) || activeDek.length !== 32) return "";
      try {
        const bytes = Buffer.from(String(value), "base64");
        if (bytes.length < 28) return "";
        const iv = bytes.subarray(0, 12);
        const tag = bytes.subarray(12, 28);
        const encrypted = bytes.subarray(28);
        const decipher = crypto.createDecipheriv("aes-256-gcm", activeDek, iv);
        decipher.setAuthTag(tag);
        return Buffer.concat([
          decipher.update(encrypted),
          decipher.final()
        ]).toString("utf8");
      } catch {
        return "";
      }
    }
  };
  const sshBackend = options.sshBackend || createSshBackend({
    knownHostsFile
  });
  const aiBackend = options.aiBackend || createAiBackend();
  const privateToolSocket = (() => {
    if (process.platform === "win32") {
      return `\\\\.\\pipe\\orbitdesk-${process.pid}-${crypto.randomBytes(8).toString("hex")}`;
    }
    const socketUid = typeof process.getuid === "function"
      ? process.getuid()
      : "user";
    const shortDir = path.join(
      "/tmp",
      `orbitdesk-${socketUid}`
    );
    try {
      preparePrivateSocketDirectory(shortDir, socketUid);
      const shortPath = path.join(
        shortDir,
        `c-${crypto.randomBytes(6).toString("hex")}.sock`
      );
      if (shortPath.length <= 100) return shortPath;
    } catch {}
    const fallbackDir = path.join(
      os.tmpdir(),
      `od-${socketUid}`
    );
    try {
      preparePrivateSocketDirectory(fallbackDir, socketUid);
      return path.join(fallbackDir, `${crypto.randomBytes(5).toString("hex")}.sock`);
    } catch {}
    const uniqueDir = fs.mkdtempSync(path.join(os.tmpdir(), `od-${socketUid}-`));
    fs.chmodSync(uniqueDir, 0o700);
    return path.join(uniqueDir, `${crypto.randomBytes(5).toString("hex")}.sock`);
  })();
  const accessToken = typeof options.accessToken === "string" &&
    options.accessToken.length > 0
    ? options.accessToken
    : crypto.randomBytes(32).toString("base64url");
  let passwordFailureCount = 0;
  let passwordCooldownUntil = 0;

  let state = createDefaultState();
  const taskControls = new Map();
  let composeScheduleTimer = null;
  let composeScheduleTickRunning = false;
  let closed = false;
  let activePorts = {
    gmPort: 0,
    multiPort: 0,
    browserPort: 0
  };
  try {
    const parsed = JSON.parse(fs.readFileSync(dataFile, "utf8"));
    const parsedSettings = parsed &&
      typeof parsed === "object" &&
      parsed.settings &&
      typeof parsed.settings === "object" &&
      !Array.isArray(parsed.settings)
      ? parsed.settings
      : {};
    const migrateAutoRefreshDefault = parsedSettings.autoRefreshConfigured !== true;
    state = { ...state, ...parsed, settings: { ...state.settings, ...parsedSettings } };
    if (migrateAutoRefreshDefault) {
      state.settings.autoRefresh = true;
      state.settings.autoRefreshConfigured = true;
    }
    let machinesMigrated = false;
    let operationsMigrated = false;
    state.machines = Array.isArray(state.machines)
      ? state.machines.map((machine) => {
          const restored = { ...machine };
          let statusState = machineStatusState(restored);
          if (statusState !== "unchecked" && !(Number(restored.lastCheckedAt) > 0)) {
            statusState = "unchecked";
          }
          if (restored.statusState !== statusState ||
              (statusState === "unchecked" && restored.lastCheckedAt)) {
            machinesMigrated = true;
          }
          restored.statusState = statusState;
          restored.online = statusState === "online";
          restored.lastCheckedAt = statusState === "unchecked"
            ? null
            : Number(restored.lastCheckedAt);
          restored.latencyMs = restored.latencyMs !== null &&
            restored.latencyMs !== undefined &&
            restored.latencyMs !== "" &&
            Number.isFinite(Number(restored.latencyMs))
            ? Math.round(Number(restored.latencyMs))
            : null;
          restored.refreshError = String(restored.refreshError || "");
          return restored;
        })
      : [];
    state.providers = Array.isArray(state.providers)
      ? state.providers.map((provider) => ({ ...provider }))
      : [];
    const rawTrash = state.trash;
    state.trash = Array.isArray(rawTrash)
      ? rawTrash.filter((entry) =>
          entry &&
          typeof entry === "object" &&
          typeof entry.id === "string" &&
          entry.id &&
          typeof entry.machineId === "string" &&
          entry.machineId &&
          typeof entry.originalPath === "string" &&
          entry.originalPath &&
          typeof entry.name === "string" &&
          entry.name &&
          typeof entry.trashId === "string" &&
          /^[A-Za-z0-9_-]{8,64}$/.test(entry.trashId)
        )
      : [];
    if (!Array.isArray(rawTrash) || state.trash.length !== rawTrash.length) {
      operationsMigrated = true;
    }
    const normalizedTrashPolicy = normalizeTrashPolicy(state.trashPolicy);
    if (JSON.stringify(normalizedTrashPolicy) !== JSON.stringify(state.trashPolicy)) {
      operationsMigrated = true;
    }
    state.trashPolicy = normalizedTrashPolicy;
    const rawTrashPolicies = state.trashPolicies &&
      typeof state.trashPolicies === "object" &&
      !Array.isArray(state.trashPolicies)
      ? state.trashPolicies
      : {};
    const cleanedTrashPolicies = {};
    for (const [machineId, policy] of Object.entries(rawTrashPolicies)) {
      if (!machineId || !policy || typeof policy !== "object") continue;
      cleanedTrashPolicies[machineId] = normalizeTrashPolicy(policy);
    }
    if (JSON.stringify(cleanedTrashPolicies) !== JSON.stringify(state.trashPolicies)) {
      operationsMigrated = true;
    }
    state.trashPolicies = cleanedTrashPolicies;
    if (!state.reboots || typeof state.reboots !== "object" || Array.isArray(state.reboots)) {
      state.reboots = {};
      operationsMigrated = true;
    } else {
      const cleanedReboots = {};
      for (const [machineId, record] of Object.entries(state.reboots)) {
        if (record &&
            typeof record === "object" &&
            Number(record.requestedAt) > 0 &&
            typeof record.markerBefore === "string" &&
            record.markerBefore) {
          cleanedReboots[machineId] = record;
        } else {
          operationsMigrated = true;
        }
      }
      state.reboots = cleanedReboots;
    }
    const recoveredTasks = recoverInterruptedTasks(state.batchTasks);
    state.batchTasks = recoveredTasks.tasks;
    const hadScheduleState = Array.isArray(state.composeSchedules) &&
      Array.isArray(state.composeScheduleHistory);
    const composeSchedulesBefore = JSON.stringify(state.composeSchedules);
    state.composeSchedules = Array.isArray(state.composeSchedules)
      ? state.composeSchedules
        .slice(0, COMPOSE_SCHEDULE_LIMIT)
        .map((schedule) => normalizeStoredComposeSchedule(schedule, Date.now()))
        .filter(Boolean)
      : [];
    const composeSchedulesMigrated =
      composeSchedulesBefore !== JSON.stringify(state.composeSchedules);
    state.composeScheduleHistory = Array.isArray(state.composeScheduleHistory)
      ? state.composeScheduleHistory
        .slice(0, COMPOSE_SCHEDULE_HISTORY_LIMIT)
        .map((entry) => normalizeStoredComposeScheduleHistoryEntry(entry, Date.now()))
        .filter(Boolean)
      : [];
    const transferPartialsBefore = JSON.stringify(state.transferPartials);
    state.transferPartials = normalizeStoredTransferPartials(
      state.transferPartials,
      transferNow()
    );
    const transferPartialsMigrated =
      transferPartialsBefore !== JSON.stringify(state.transferPartials);
    const hadRouteSnapshots = Array.isArray(state.routeCompareSnapshots);
    const routeSnapshotsBefore = JSON.stringify(state.routeCompareSnapshots);
    state.routeCompareSnapshots = Array.isArray(state.routeCompareSnapshots)
      ? state.routeCompareSnapshots
        .slice(0, ROUTE_COMPARE_SNAPSHOT_LIMIT)
        .map((snapshot) => normalizeRouteCompareSnapshot(snapshot, Date.now()))
        .filter(Boolean)
      : [];
    const routeSnapshotsMigrated = !hadRouteSnapshots ||
      routeSnapshotsBefore !== JSON.stringify(state.routeCompareSnapshots);
    const customToolsBefore = JSON.stringify(state.customTools);
    const nowIso = new Date().toISOString();
    state.customTools = normalizeCustomToolCatalog(state.customTools, { now: nowIso });
    const customToolsMigrated = customToolsBefore !== JSON.stringify(state.customTools);
    const protectedVault = Boolean(state.passwordHash || state.vault);
    if (usesCustomCodec) {
      vaultUnlocked = !protectedVault;
      if (vaultUnlocked) hydrateSecrets();
    } else if (protectedVault && state.vault) {
      vaultUnlocked = false;
      activeDek = null;
    } else if (protectedVault) {
      vaultUnlocked = false;
      activeDek = null;
      pendingLegacyDek = readKeyFileRaw();
    } else {
      vaultUnlocked = true;
      ensureKeyFileKey();
      hydrateSecrets();
    }
    if (recoveredTasks.changed ||
        machinesMigrated ||
        operationsMigrated ||
        migrateAutoRefreshDefault ||
        !hadScheduleState ||
        composeSchedulesMigrated ||
        transferPartialsMigrated ||
        routeSnapshotsMigrated ||
        customToolsMigrated) {
      persist();
    }
  } catch {
    state = createDefaultState();
    vaultUnlocked = true;
    if (!usesCustomCodec) ensureKeyFileKey();
  }

  function isProtectedVault() {
    return Boolean(state.passwordHash || state.vault);
  }

  function isVaultLocked() {
    return isProtectedVault() && !vaultUnlocked;
  }

  function stateHasEncryptedSecrets() {
    const machines = Array.isArray(state.machines) ? state.machines : [];
    const providers = Array.isArray(state.providers) ? state.providers : [];
    const githubSync = state.settings?.githubSync || {};
    return machines.some((machine) =>
      Boolean(machine?.authValueEnc || machine?.keyPassEnc || machine?.sudoPasswordEnc)
    ) || providers.some((provider) => Boolean(provider?.api_key_enc)) ||
      CLOUD_SYNC_SECRET_FIELDS.some((field) => Boolean(githubSync[`${field}Enc`]));
  }

  function hydrateSecrets() {
    if (isVaultLocked()) return;
    if (!secretCodec || typeof secretCodec.decrypt !== "function") return;
    for (const machine of state.machines || []) {
      if (!machine || typeof machine !== "object") continue;
      if (machine.authValueEnc) {
        machine.authValue = secretCodec.decrypt(machine.authValueEnc) || "";
      }
      if (machine.keyPassEnc) {
        machine.keyPass = secretCodec.decrypt(machine.keyPassEnc) || "";
      }
      if (machine.sudoPasswordEnc) {
        machine.sudoPassword = secretCodec.decrypt(machine.sudoPasswordEnc) || "";
      }
    }
    for (const provider of state.providers || []) {
      if (!provider || typeof provider !== "object") continue;
      if (provider.api_key_enc) {
        provider.api_key = secretCodec.decrypt(provider.api_key_enc) || "";
      }
    }
    const githubSync = state.settings?.githubSync;
    if (githubSync && typeof githubSync === "object") {
      for (const field of CLOUD_SYNC_SECRET_FIELDS) {
        const encField = `${field}Enc`;
        if (githubSync[encField]) {
          githubSync[field] = secretCodec.decrypt(githubSync[encField]) || "";
        }
      }
    }
  }

  function persist() {
    if (closed) return;
    const serializable = clone(state);
    serializable.machines = serializable.machines.map((machine) => {
      const safeMachine = { ...machine };
      const hasAuthValue = Object.prototype.hasOwnProperty.call(safeMachine, "authValue");
      const hasKeyPass = Object.prototype.hasOwnProperty.call(safeMachine, "keyPass");
      const hasSudoPassword = Object.prototype.hasOwnProperty.call(safeMachine, "sudoPassword");
      if (safeMachine.authValue) {
        const encrypted = secretCodec?.encrypt
          ? secretCodec.encrypt(safeMachine.authValue)
          : "";
        if (encrypted) safeMachine.authValueEnc = encrypted;
      } else if (hasAuthValue) {
        delete safeMachine.authValueEnc;
      }
      if (safeMachine.keyPass) {
        const encrypted = secretCodec?.encrypt
          ? secretCodec.encrypt(safeMachine.keyPass)
          : "";
        if (encrypted) safeMachine.keyPassEnc = encrypted;
      } else if (hasKeyPass) {
        delete safeMachine.keyPassEnc;
      }
      if (safeMachine.sudoPassword) {
        const encrypted = secretCodec?.encrypt
          ? secretCodec.encrypt(safeMachine.sudoPassword)
          : "";
        if (encrypted) safeMachine.sudoPasswordEnc = encrypted;
      } else if (hasSudoPassword) {
        delete safeMachine.sudoPasswordEnc;
      }
      delete safeMachine.authValue;
      delete safeMachine.password;
      delete safeMachine.keyPass;
      delete safeMachine.sudoPassword;
      return safeMachine;
    });
    serializable.providers = serializable.providers.map((provider) => {
      const safeProvider = { ...provider };
      const hasApiKey = Object.prototype.hasOwnProperty.call(safeProvider, "api_key");
      if (safeProvider.api_key) {
        if (secretCodec?.encrypt) {
          const encrypted = secretCodec.encrypt(safeProvider.api_key);
          if (encrypted) {
            safeProvider.api_key_enc = encrypted;
            delete safeProvider.api_key;
          } else {
            delete safeProvider.api_key;
          }
        } else {
          delete safeProvider.api_key;
        }
      } else if (hasApiKey) {
        delete safeProvider.api_key_enc;
      }
      return safeProvider;
    });
    const githubSync = serializable.settings?.githubSync;
    if (githubSync && typeof githubSync === "object") {
      const safeSync = { ...githubSync };
      for (const field of CLOUD_SYNC_SECRET_FIELDS) {
        const encField = `${field}Enc`;
        if (safeSync[field]) {
          const encrypted = secretCodec?.encrypt
            ? secretCodec.encrypt(safeSync[field])
            : "";
          if (encrypted) safeSync[encField] = encrypted;
        }
        delete safeSync[field];
      }
      serializable.settings.githubSync = safeSync;
    }
    atomicWriteFile(dataFile, `${JSON.stringify(serializable, null, 2)}\n`, {
      mode: 0o600
    });
  }

  function githubSyncConfig() {
    return githubSyncCore.normalizeGithubSyncConfig(state.settings?.githubSync || {});
  }

  function loadGithubSyncState() {
    if (githubSyncRuntime.stateLoaded && githubSyncRuntime.syncState) {
      return githubSyncRuntime.syncState;
    }
    let syncState = {
      baseData: null,
      lastRemoteCommit: "",
      lastSyncedAt: 0,
      lastResult: null
    };
    try {
      const parsed = JSON.parse(fs.readFileSync(githubSyncStateFile, "utf8"));
      if (parsed && typeof parsed.enc === "string" && parsed.enc) {
        const decoded = secretCodec?.decrypt
          ? secretCodec.decrypt(parsed.enc)
          : "";
        if (decoded) {
          const loaded = JSON.parse(decoded);
          if (loaded && typeof loaded === "object") {
            syncState = {
              baseData: loaded.baseData && typeof loaded.baseData === "object"
                ? loaded.baseData
                : null,
              lastRemoteCommit: String(loaded.lastRemoteCommit || ""),
              lastSyncedAt: Number(loaded.lastSyncedAt) > 0
                ? Number(loaded.lastSyncedAt)
                : 0,
              lastResult: loaded.lastResult && typeof loaded.lastResult === "object"
                ? loaded.lastResult
                : null
            };
          }
        }
      }
    } catch {}
    githubSyncRuntime.syncState = syncState;
    githubSyncRuntime.stateLoaded = true;
    return syncState;
  }

  function saveGithubSyncState(syncState) {
    const encoded = secretCodec?.encrypt
      ? secretCodec.encrypt(JSON.stringify(syncState))
      : "";
    if (!encoded) {
      throw new Error("无法加密保存 GitHub 同步基线");
    }
    atomicWriteFile(
      githubSyncStateFile,
      `${JSON.stringify({ enc: encoded })}\n`,
      { mode: 0o600 }
    );
    githubSyncRuntime.syncState = syncState;
    githubSyncRuntime.stateLoaded = true;
  }

  function clearGithubSyncState() {
    githubSyncRuntime.syncState = {
      baseData: null,
      lastRemoteCommit: "",
      lastSyncedAt: 0,
      lastResult: null
    };
    githubSyncRuntime.stateLoaded = true;
    try {
      fs.rmSync(githubSyncStateFile, { force: true });
    } catch {}
  }

  function githubSyncStatus() {
    const config = githubSyncConfig();
    return {
      config: {
        enabled: config.enabled,
        provider: config.provider,
        repo: config.repo,
        branch: config.branch,
        path: config.path,
        webdavUrl: config.webdavUrl,
        webdavUsername: config.webdavUsername,
        s3Endpoint: config.s3Endpoint,
        s3Region: config.s3Region,
        s3Bucket: config.s3Bucket,
        s3AccessKeyId: config.s3AccessKeyId,
        mode: config.mode,
        intervalMinutes: config.intervalMinutes,
        scopes: { ...config.scopes },
        deviceId: config.deviceId,
        hasToken: Boolean(config.token || config.tokenEnc),
        hasPassphrase: Boolean(config.passphrase || config.passphraseEnc),
        hasWebdavPassword: Boolean(config.webdavPassword || config.webdavPasswordEnc),
        hasS3SecretKey: Boolean(config.s3SecretAccessKey || config.s3SecretAccessKeyEnc),
        lastSyncedAt: config.lastSyncedAt,
        lastResult: config.lastResult
      },
      runtime: {
        running: Boolean(githubSyncInFlight),
        nextRunAt: githubSyncRuntime.nextRunAt,
        lastRunAt: githubSyncRuntime.lastRunAt,
        lastError: githubSyncRuntime.lastError,
        lastTest: githubSyncRuntime.lastTest,
        lastSummary: githubSyncRuntime.lastSummary
      },
      serviceRunning: !closed,
      locked: isVaultLocked()
    };
  }

  function githubSyncCredentialsFromInput(input, existing) {
    const next = { ...existing };
    const clearFieldKeys = {
      token: "clearToken",
      passphrase: "clearPassphrase",
      webdavPassword: "clearWebdavPassword",
      s3SecretAccessKey: "clearS3SecretAccessKey"
    };
    for (const field of CLOUD_SYNC_SECRET_FIELDS) {
      const clearKey = clearFieldKeys[field];
      if (input[clearKey] === true) {
        next[field] = "";
        next[`${field}Enc`] = "";
      } else if (typeof input[field] === "string" &&
          (field === "token" ? input[field].trim() : input[field])) {
        next[field] = field === "token" ? input[field].trim() : input[field];
        next[`${field}Enc`] = "";
      }
    }
    return next;
  }

  function saveGithubSyncConfig(input = {}) {
    const existing = githubSyncConfig();
    const raw = input && typeof input === "object" && !Array.isArray(input)
      ? input
      : {};
    const merged = {
      ...existing,
      ...raw,
      scopes: raw.scopes && typeof raw.scopes === "object"
        ? { ...existing.scopes, ...raw.scopes }
        : existing.scopes
    };
    let next = githubSyncCore.normalizeGithubSyncConfig(
      githubSyncCredentialsFromInput(raw, merged)
    );
    if (!next.deviceId) {
      next.deviceId = `device-${crypto.randomBytes(6).toString("hex")}`;
    }
    const hasDestination = next.provider === "github"
      ? Boolean(next.repo)
      : next.provider === "webdav"
        ? Boolean(next.webdavUrl)
        : Boolean(next.s3Endpoint || next.s3Bucket);
    if (next.enabled) {
      next = githubSyncCore.validateGithubSyncConfig(next, { requireEnabled: true });
    } else if (hasDestination) {
      githubSyncCore.validateGithubSyncConfig(next, {});
    }
    const connectionChanged = existing.provider !== next.provider ||
      existing.repo !== next.repo ||
      existing.branch !== next.branch ||
      existing.path !== next.path ||
      existing.webdavUrl !== next.webdavUrl ||
      existing.webdavUsername !== next.webdavUsername ||
      existing.s3Endpoint !== next.s3Endpoint ||
      existing.s3Region !== next.s3Region ||
      existing.s3Bucket !== next.s3Bucket ||
      existing.s3AccessKeyId !== next.s3AccessKeyId;
    const savedSync = { ...next };
    for (const field of CLOUD_SYNC_SECRET_FIELDS) {
      savedSync[`${field}Enc`] = savedSync[field]
        ? ""
        : (savedSync[`${field}Enc`] || "");
    }
    state.settings = {
      ...(state.settings || {}),
      githubSync: savedSync
    };
    if (connectionChanged) clearGithubSyncState();
    persist();
    scheduleGithubSync();
    return githubSyncStatus();
  }

  function githubSyncClientOptions(inputConfig, input = {}, validationOptions = {}) {
    const credentials = githubSyncCredentialsFromInput(input, inputConfig);
    const config = githubSyncCore.normalizeGithubSyncConfig({
      ...inputConfig,
      ...input,
      ...credentials,
      scopes: input.scopes && typeof input.scopes === "object"
        ? { ...inputConfig.scopes, ...input.scopes }
        : inputConfig.scopes
    });
    githubSyncCore.validateGithubSyncConfig(config, {
      requireEnabled: false,
      requireCredentials: true,
      requirePassphrase: validationOptions.requirePassphrase !== false
    });
    return config;
  }

  function stopGithubSyncScheduler() {
    if (githubSyncTimer) {
      clearTimeout(githubSyncTimer);
      githubSyncTimer = null;
    }
    githubSyncRuntime.nextRunAt = 0;
  }

  function scheduleGithubSync() {
    stopGithubSyncScheduler();
    if (closed) return;
    const config = githubSyncConfig();
    const hasSecret = config.provider === "webdav"
      ? Boolean(config.webdavPassword)
      : config.provider === "s3"
        ? Boolean(config.s3SecretAccessKey)
        : Boolean(config.token);
    if (!config.enabled || isVaultLocked() || !hasSecret || !config.passphrase) {
      return;
    }
    const delayMs = config.intervalMinutes * 60 * 1000;
    githubSyncRuntime.nextRunAt = Date.now() + delayMs;
    githubSyncTimer = setTimeout(() => {
      githubSyncTimer = null;
      if (closed || isVaultLocked()) return;
      runGithubSync({ automatic: true })
        .catch(() => {})
        .finally(() => {
          if (!closed) scheduleGithubSync();
        });
    }, delayMs);
    if (typeof githubSyncTimer.unref === "function") githubSyncTimer.unref();
  }

  async function testGithubSync(input = {}) {
    if (isVaultLocked()) {
      throw new Error("工作区已锁定，解锁后才能测试 GitHub 同步");
    }
    const config = githubSyncClientOptions(githubSyncConfig(), input, {
      requirePassphrase: false
    });
    const client = githubSyncCore.createSyncClient(config, {
      fetchImpl: options.githubSyncFetch,
      apiBase: options.githubSyncApiBase
    });
    const result = await client.testConnection();
    githubSyncRuntime.lastTest = { ...result, at: Date.now() };
    return result;
  }

  function githubSyncCommitMessage(action) {
    const host = String(os.hostname() || "device").slice(0, 60);
    const timestamp = new Date().toISOString();
    return `OrbitDesk ${action}: ${host} ${timestamp}`;
  }

  async function runGithubSync(trigger = {}) {
    if (closed) throw new Error("本地服务已关闭");
    if (isVaultLocked()) {
      throw new Error("工作区已锁定，解锁后才能同步 GitHub");
    }
    if (githubSyncInFlight) return githubSyncInFlight;
    const config = githubSyncClientOptions(githubSyncConfig());
    const client = githubSyncCore.createSyncClient(config, {
      fetchImpl: options.githubSyncFetch,
      apiBase: options.githubSyncApiBase
    });
    const task = (async () => {
      const syncState = loadGithubSyncState();
      githubSyncCore.ensureProviderSyncIds(state);
      const localPayload = githubSyncCore.extractSyncPayload(state, config);
      const remote = await client.readFile();
      let remotePayload = null;
      if (remote.exists) {
        let envelope;
        try {
          envelope = JSON.parse(remote.content);
        } catch {
          throw new Error("远端 GitHub 同步文件不是有效 JSON");
        }
        remotePayload = githubSyncCore.decryptSyncPayload(
          envelope,
          config.passphrase
        );
      }
      let mergedData;
      let uploaded = false;
      let applied = false;
      let conflicts = 0;
      let remoteCommit = remote.commitSha || "";
      if (config.mode === "pull") {
        if (!remotePayload) {
          throw new Error("远端同步文件不存在，请先在双向同步模式上传一次");
        }
        mergedData = githubSyncCore.selectSyncData(remotePayload.data, config);
        applied = githubSyncCore.applySyncPayload(
          state,
          { data: mergedData },
          config
        );
      } else if (!remotePayload) {
        mergedData = localPayload.data;
        const envelope = githubSyncCore.encryptSyncPayload({
          format: githubSyncCore.PAYLOAD_FORMAT,
          version: githubSyncCore.PAYLOAD_VERSION,
          generatedAt: Date.now(),
          scopes: { ...config.scopes },
          data: mergedData
        }, config.passphrase);
        const written = await client.writeFile(
          JSON.stringify(envelope),
          githubSyncCommitMessage("initial sync"),
          remote
        );
        remoteCommit = written.commitSha;
        uploaded = true;
      } else {
        const baseData = syncState.baseData || {};
        const remoteData = githubSyncCore.selectSyncData(remotePayload.data, config);
        const merged = githubSyncCore.mergeSyncPayload(
          baseData,
          localPayload.data,
          remoteData,
          config
        );
        mergedData = merged.data;
        conflicts = merged.conflicts;
        applied = githubSyncCore.applySyncPayload(
          state,
          { data: mergedData },
          config
        );
        const remoteChanged = !githubSyncCore.deepEqual(mergedData, remoteData);
        if (remoteChanged) {
          const writeMerged = async (head, data) => {
            const envelope = githubSyncCore.encryptSyncPayload({
              format: githubSyncCore.PAYLOAD_FORMAT,
              version: githubSyncCore.PAYLOAD_VERSION,
              generatedAt: Date.now(),
              scopes: { ...config.scopes },
              data
            }, config.passphrase);
            const written = await client.writeFile(
              JSON.stringify(envelope),
              githubSyncCommitMessage("sync"),
              head
            );
            remoteCommit = written.commitSha;
            uploaded = true;
          };
          try {
            await writeMerged(remote, mergedData);
          } catch (error) {
            if (error?.code !== "SYNC_CONFLICT") throw error;
            const latest = await client.readFile();
            if (!latest.exists) throw error;
            const latestPayload = githubSyncCore.decryptSyncPayload(
              JSON.parse(latest.content),
              config.passphrase
            );
            const latestRemote = githubSyncCore.selectSyncData(
              latestPayload.data,
              config
            );
            const retryMerge = githubSyncCore.mergeSyncPayload(
              baseData,
              githubSyncCore.extractSyncPayload(state, config).data,
              latestRemote,
              config
            );
            mergedData = retryMerge.data;
            conflicts += retryMerge.conflicts;
            applied = githubSyncCore.applySyncPayload(
              state,
              { data: mergedData },
              config
            ) || applied;
            if (!githubSyncCore.deepEqual(mergedData, latestRemote)) {
              await writeMerged(latest, mergedData);
            } else {
              remoteCommit = latest.commitSha || remoteCommit;
            }
          }
        }
      }
      const finishedAt = Date.now();
      const summary = {
        mode: config.mode,
        uploaded,
        applied: Boolean(applied),
        conflicts,
        remoteCommit,
        scopes: { ...config.scopes },
        finishedAt
      };
      const latestConfig = githubSyncConfig();
      state.settings = {
        ...(state.settings || {}),
        githubSync: {
          ...latestConfig,
          lastSyncedAt: finishedAt,
          lastResult: summary
        }
      };
      persist();
      saveGithubSyncState({
        baseData: mergedData,
        lastRemoteCommit: remoteCommit,
        lastSyncedAt: finishedAt,
        lastResult: summary
      });
      githubSyncRuntime.lastRunAt = finishedAt;
      githubSyncRuntime.lastError = "";
      githubSyncRuntime.lastSummary = summary;
      return summary;
    })();
    githubSyncInFlight = task;
    try {
      return await task;
    } catch (error) {
      githubSyncRuntime.lastRunAt = Date.now();
      githubSyncRuntime.lastError = error?.message || String(error);
      throw error;
    } finally {
      githubSyncInFlight = null;
      scheduleGithubSync();
    }
  }

  function transferNow() {
    if (!transferNowProvider) return Date.now();
    const value = Number(transferNowProvider());
    return Number.isFinite(value) && value >= 0
      ? Math.trunc(value)
      : Date.now();
  }

  function normalizeTransferPartialRecord(entry, now) {
    if (!entry || typeof entry !== "object") return null;
    const machineId = String(entry.machineId || "").trim();
    const kind = String(entry.kind || "").toLowerCase();
    if (!machineId ||
        machineId.length > 128 ||
        /[\u0000-\u001f\u007f]/.test(machineId) ||
        !["upload", "download"].includes(kind)) {
      return null;
    }
    const size = Number(entry.size);
    if (!Number.isSafeInteger(size) || size <= 0) return null;
    try {
      const remotePath = validateRemotePath(entry.remotePath, "远程路径");
      const localPath = validateLocalPath(entry.localPath, "本地路径");
      let partPath;
      let metadataPath = "";
      if (kind === "upload") {
        partPath = validateRemotePath(entry.partPath, "远程临时分片路径");
        if (partPath.endsWith("/") ||
            !UPLOAD_PART_BASENAME_PATTERN.test(path.posix.basename(partPath))) {
          return null;
        }
      } else {
        partPath = validateLocalPath(entry.partPath, "本地临时分片路径");
        metadataPath = validateLocalPath(entry.metadataPath, "分片元数据路径");
        if (!DOWNLOAD_PART_BASENAME_PATTERN.test(path.basename(partPath)) ||
            metadataPath !== `${partPath}.json`) {
          return null;
        }
      }
      const rawCreatedAt = Number(entry.createdAt);
      const rawUpdatedAt = Number(entry.updatedAt);
      const createdAt = Number.isFinite(rawCreatedAt) && rawCreatedAt > 0
        ? Math.trunc(rawCreatedAt)
        : now;
      const updatedAt = Number.isFinite(rawUpdatedAt) && rawUpdatedAt > 0
        ? Math.trunc(rawUpdatedAt)
        : createdAt;
      const rawAttempts = Number(entry.attempts);
      const attempts = Number.isInteger(rawAttempts) && rawAttempts >= 0
        ? Math.min(rawAttempts, TRANSFER_PART_CLEANUP_MAX_ATTEMPTS)
        : 0;
      const rawLastAttemptAt = Number(entry.lastAttemptAt);
      const id = typeof entry.id === "string" &&
        /^transfer_partial_[0-9a-f-]{36}$/.test(entry.id)
        ? entry.id
        : createId("transfer_partial");
      return {
        id,
        machineId,
        kind,
        remotePath,
        localPath,
        partPath,
        metadataPath,
        size,
        createdAt,
        updatedAt,
        attempts,
        lastAttemptAt: Number.isFinite(rawLastAttemptAt) && rawLastAttemptAt > 0
          ? Math.trunc(rawLastAttemptAt)
          : null,
        lastError: String(entry.lastError || "").slice(0, 300)
      };
    } catch {
      return null;
    }
  }

  function normalizeStoredTransferPartials(value, now) {
    const unique = new Map();
    for (const rawEntry of Array.isArray(value) ? value : []) {
      const entry = normalizeTransferPartialRecord(rawEntry, now);
      if (!entry) continue;
      const key = `${entry.machineId}\u0000${entry.kind}\u0000${entry.partPath}`;
      const previous = unique.get(key);
      if (!previous || entry.updatedAt >= previous.updatedAt) {
        unique.set(key, entry);
      }
    }
    return [...unique.values()]
      .sort((left, right) =>
        right.updatedAt - left.updatedAt || left.id.localeCompare(right.id)
      )
      .slice(0, TRANSFER_PART_LIMIT);
  }

  function recordTransferPartial(machineId, kind, result, body) {
    if (!result ||
        result.ok !== false ||
        result.resumable !== true ||
        !(Number(result.partialBytes) > 0)) {
      return false;
    }
    let remotePath = String(
      result.remotePath ||
      body.remotePath ||
      ""
    );
    let localPath = String(
      result.localPath ||
      (kind === "download" ? body.localPath : body.localPath) ||
      ""
    );
    let partPath = String(result.partPath || "");
    let metadataPath = kind === "download"
      ? String(result.metadataPath || "")
      : "";
    if (kind === "download" && (!partPath || !metadataPath)) {
      try {
        const target = validateLocalPath(localPath, "本地路径");
        const baseName = path.basename(target);
        const inferredPart = validateLocalPath(
          path.join(path.dirname(target), `.${baseName}.orbitdesk-part`),
          "本地临时分片路径"
        );
        partPath = partPath || inferredPart;
        metadataPath = metadataPath || `${inferredPart}.json`;
        localPath = target;
      } catch {
        return false;
      }
    }
    const now = transferNow();
    const normalized = normalizeTransferPartialRecord({
      id: "",
      machineId: String(machineId || ""),
      kind,
      remotePath,
      localPath,
      partPath,
      metadataPath,
      size: Number(result.partialBytes),
      createdAt: now,
      updatedAt: now,
      attempts: 0,
      lastAttemptAt: null,
      lastError: ""
    }, now);
    if (!normalized) return false;
    const key = `${normalized.machineId}\u0000${normalized.kind}\u0000${normalized.partPath}`;
    const existing = state.transferPartials.find((entry) =>
      `${entry.machineId}\u0000${entry.kind}\u0000${entry.partPath}` === key
    );
    const next = existing
      ? {
          ...normalized,
          id: existing.id,
          createdAt: existing.createdAt,
          updatedAt: now,
          attempts: 0,
          lastAttemptAt: null,
          lastError: ""
        }
      : normalized;
    state.transferPartials = [
      next,
      ...state.transferPartials.filter((entry) => entry.id !== next.id)
    ]
      .sort((left, right) => right.updatedAt - left.updatedAt)
      .slice(0, TRANSFER_PART_LIMIT);
    persist();
    return true;
  }

  function clearCompletedTransferPartial(machineId, kind, result, body) {
    const remotePath = String(
      result?.remotePath ||
      body.remotePath ||
      ""
    );
    let localPath = String(
      result?.localPath ||
      body.localPath ||
      ""
    );
    try {
      localPath = validateLocalPath(localPath, "本地路径");
    } catch {}
    const partPath = String(result?.partPath || "");
    const before = state.transferPartials.length;
    state.transferPartials = state.transferPartials.filter((entry) =>
      !(entry.machineId === String(machineId || "") &&
        entry.kind === kind &&
        (!remotePath || entry.remotePath === remotePath) &&
        (!localPath || entry.localPath === localPath) &&
        (!partPath || entry.partPath === partPath))
    );
    if (state.transferPartials.length !== before) {
      persist();
      return true;
    }
    return false;
  }

  async function cleanupTransferPartialRecord(machine, entry) {
    try {
      if (typeof sshBackend.cleanupTransferPartial === "function") {
        const outcome = await sshBackend.cleanupTransferPartial(machine, entry);
        if (outcome === true) {
          return { ok: true, removed: true, error: "" };
        }
        return {
          ok: outcome?.ok === true,
          removed: outcome?.removed === true,
          error: String(outcome?.error || "")
        };
      }
      if (entry.kind === "upload" &&
          typeof sshBackend.removeUploadPartial === "function") {
        const outcome = await sshBackend.removeUploadPartial(machine, entry.partPath);
        return {
          ok: outcome?.ok === true,
          removed: outcome?.removed === true,
          error: String(outcome?.error || "")
        };
      }
      if (entry.kind === "download" &&
          typeof sshBackend.removeDownloadPartials === "function") {
        const outcome = sshBackend.removeDownloadPartials(
          entry.partPath,
          entry.metadataPath
        );
        return {
          ok: outcome?.ok === true,
          removed: outcome?.removed === true,
          error: String(outcome?.error || "")
        };
      }
      return {
        ok: false,
        removed: false,
        error: "当前后端不支持清理失败分片"
      };
    } catch (error) {
      return {
        ok: false,
        removed: false,
        error: error?.message || "清理失败分片时发生错误"
      };
    }
  }

  async function cleanupTransferPartialEntries(options = {}) {
    const now = Number.isFinite(Number(options.now))
      ? Number(options.now)
      : transferNow();
    const machineId = options.machineId
      ? String(options.machineId)
      : "";
    const force = options.force === true;
    const automatic = options.automatic === true;
    const selected = state.transferPartials.filter((entry) =>
      (!machineId || entry.machineId === machineId) &&
      (force || now - entry.updatedAt >= transferPartTtlMs) &&
      (!automatic || entry.attempts < TRANSFER_PART_CLEANUP_MAX_ATTEMPTS)
    );
    let removed = 0;
    let failed = 0;
    let removedFiles = 0;
    let changed = false;
    for (const entry of selected) {
      const storedMachine = findMachine(entry.machineId);
      const machine = entry.kind === "upload" && storedMachine
        ? machineForSsh(storedMachine)
        : null;
      const outcome = await cleanupTransferPartialRecord(machine, entry);
      if (outcome.ok) {
        const before = state.transferPartials.length;
        state.transferPartials = state.transferPartials.filter((item) =>
          item.id !== entry.id
        );
        if (state.transferPartials.length !== before) {
          removed += 1;
          if (outcome.removed) removedFiles += 1;
          changed = true;
        }
        continue;
      }
      failed += 1;
      const current = state.transferPartials.find((item) => item.id === entry.id);
      if (current) {
        current.attempts = Math.min(
          TRANSFER_PART_CLEANUP_MAX_ATTEMPTS,
          current.attempts + 1
        );
        current.lastAttemptAt = now;
        current.lastError = String(
          outcome.error || "清理失败分片失败"
        ).slice(0, 300);
        changed = true;
      }
    }
    if (changed) persist();
    const remaining = state.transferPartials.filter((entry) =>
      !machineId || entry.machineId === machineId
    ).length;
    return {
      ok: failed === 0,
      selected: selected.length,
      removed,
      removedFiles,
      failed,
      remaining,
      totalRemaining: state.transferPartials.length
    };
  }

  function publicTransferPartial(entry, now = transferNow()) {
    const sourcePath = entry.kind === "upload"
      ? entry.remotePath
      : entry.localPath;
    const name = entry.kind === "upload"
      ? path.posix.basename(sourcePath)
      : path.basename(sourcePath);
    return {
      id: entry.id,
      kind: entry.kind,
      name,
      size: entry.size,
      createdAt: entry.createdAt,
      updatedAt: entry.updatedAt,
      expired: now - entry.updatedAt >= transferPartTtlMs,
      attempts: entry.attempts,
      retryable: entry.attempts < TRANSFER_PART_CLEANUP_MAX_ATTEMPTS
    };
  }

  function runTransferPartialCleanupTask() {
    if (transferPartialCleanupTask) return transferPartialCleanupTask;
    transferPartialCleanupTask = cleanupTransferPartialEntries({
      automatic: true
    }).catch(() => null).finally(() => {
      transferPartialCleanupTask = null;
    });
    return transferPartialCleanupTask;
  }

  function startTransferPartialCleanupTimer() {
    void runTransferPartialCleanupTask();
    if (transferCleanupIntervalMs === 0 || transferPartialCleanupTimer) return;
    transferPartialCleanupTimer = setInterval(() => {
      if (closed) return;
      void runTransferPartialCleanupTask();
    }, transferCleanupIntervalMs);
    transferPartialCleanupTimer.unref?.();
  }

  function stopTransferPartialCleanupTimer() {
    if (!transferPartialCleanupTimer) return;
    clearInterval(transferPartialCleanupTimer);
    transferPartialCleanupTimer = null;
  }

  function normalizeDownloadProgressTarget(value) {
    const target = typeof sshBackend.validateLocalPath === "function"
      ? sshBackend.validateLocalPath(value, "本地路径")
      : validateLocalPath(value, "本地路径");
    const resolved = path.resolve(String(target || ""));
    if (!resolved || resolved === path.parse(resolved).root) {
      throw new Error("下载目标路径不能是根目录");
    }
    let stats = null;
    try {
      stats = fs.lstatSync(resolved, { throwIfNoEntry: false });
    } catch (error) {
      throw new Error(error?.message || "无法检查下载目标路径");
    }
    if (stats?.isDirectory()) {
      throw new Error("下载目标路径不能是目录");
    }
    const partPath = path.join(
      path.dirname(resolved),
      `.${path.basename(resolved)}.orbitdesk-part`
    );
    return { localPath: resolved, partPath };
  }

  function downloadProgressSnapshot(machineId, options = {}) {
    const now = Date.now();
    const active = [];
    for (const entry of activeDownloadProgress.values()) {
      if (entry.machineId !== machineId) continue;
      if (options.partPath && entry.partPath !== options.partPath) continue;
      if (options.localPath && entry.localPath !== options.localPath) continue;
      let bytes = 0;
      let error = "";
      try {
        const stats = fs.lstatSync(entry.partPath, {
          throwIfNoEntry: false
        });
        if (!stats) {
          error = "临时分片尚未创建";
        } else if (stats.isSymbolicLink() || !stats.isFile()) {
          error = "临时分片不是普通文件";
        } else {
          bytes = stats.size;
        }
      } catch (statError) {
        error = "无法读取临时分片大小";
      }
      entry.updatedAt = now;
      active.push({
        localPath: entry.localPath,
        partPath: entry.partPath,
        bytes,
        startedAt: entry.startedAt,
        updatedAt: entry.updatedAt,
        ...(error ? { error } : {})
      });
      if (active.length >= 50) break;
    }
    return { ok: true, machineId, active };
  }

  function logRequest(method, url, body) {
    if (!debugRequests) return;
    const entry = {
      at: new Date().toISOString(),
      method,
      url,
      body: redactSensitive(body)
    };
    fs.appendFileSync(requestLog, `${JSON.stringify(entry)}\n`, {
      encoding: "utf8",
      mode: 0o600
    });
  }

  function response(data, code = 200, message = "success") {
    return {
      code,
      msg: message,
      data
    };
  }

  function accessTokenMatches(candidate) {
    if (typeof candidate !== "string" || !candidate) return false;
    const expected = crypto
      .createHash("sha256")
      .update(accessToken)
      .digest();
    const actual = crypto
      .createHash("sha256")
      .update(candidate)
      .digest();
    return crypto.timingSafeEqual(actual, expected);
  }

  function attemptPassword(password) {
    const now = Date.now();
    if (passwordCooldownUntil > now) {
      return {
        ok: false,
        legacy: false,
        rateLimited: true,
        retryAfterMs: passwordCooldownUntil - now
      };
    }
    let result;
    if (state.vault) {
      const dataKey = unwrapDataKey(state.vault, password);
      result = dataKey
        ? { ok: true, legacy: false, dataKey }
        : { ok: false, legacy: false, corrupt: isVaultMetadataValid(state.vault) };
    } else {
      result = verifyPasswordHash(password, state.passwordHash);
    }
    if (result.ok) {
      passwordFailureCount = 0;
      passwordCooldownUntil = 0;
      return result;
    }
    passwordFailureCount += 1;
    if (passwordFailureCount >= PASSWORD_FAILURE_LIMIT) {
      passwordFailureCount = 0;
      passwordCooldownUntil = now + PASSWORD_COOLDOWN_MS;
      return {
        ok: false,
        legacy: false,
        rateLimited: true,
        retryAfterMs: PASSWORD_COOLDOWN_MS
      };
    }
    return result;
  }

  function passwordFailureResponse(result) {
    return result.rateLimited
      ? response(null, 429, "密码尝试过于频繁，请稍后再试")
      : response(
          null,
          401,
          result.corrupt ? "密码错误或保险库密钥损坏" : "密码错误"
        );
  }

  function resetPasswordRateLimit() {
    passwordFailureCount = 0;
    passwordCooldownUntil = 0;
  }

  function resolveDataKeyAfterVerification(verified = {}) {
    if (verified?.dataKey && verified.dataKey.length === 32) {
      return verified.dataKey;
    }
    if (Buffer.isBuffer(activeDek) && activeDek.length === 32) {
      return activeDek;
    }
    if (pendingLegacyDek && pendingLegacyDek.length === 32) {
      return pendingLegacyDek;
    }
    const existingKeyFile = readKeyFileRaw();
    if (existingKeyFile) return existingKeyFile;
    if (!stateHasEncryptedSecrets()) {
      return crypto.randomBytes(32);
    }
    return null;
  }

  function refreshToolPolicy() {
    const tools = ensureToolState();
    return tools.map((tool) => {
      const current = normalizeToolPolicy(
        tool.policy !== undefined && tool.policy !== null
          ? tool.policy
          : tool.value,
        "ask"
      );
      return {
        id: tool.id,
        key: tool.key,
        name: tool.name || tool.label || tool.key,
        introduction: tool.introduction || tool.description || "",
        value: String(tool.value ?? tool.policy ?? "0"),
        policy: current
      };
    });
  }

  function ensureToolState() {
    if (!Array.isArray(state.tools)) state.tools = [];
    if (!state.tools.length) state.tools = defaultTools();
    return state.tools;
  }

  function ensureCustomToolState() {
    if (!Array.isArray(state.customTools)) state.customTools = [];
    return state.customTools;
  }

  function publicCustomTool(tool) {
    return tool ? clone(tool) : null;
  }

  function findCustomToolById(id) {
    const target = String(id || "").trim();
    return ensureCustomToolState().find((tool) => tool.id === target) || null;
  }

  function findCustomToolByName(toolName) {
    const target = String(toolName || "").trim();
    return ensureCustomToolState().find((tool) => tool.toolName === target) || null;
  }

  function customToolsPayload() {
    return {
      items: ensureCustomToolState().map(publicCustomTool),
      limits: {
        tools: CUSTOM_TOOL_LIMIT,
        parameters: CUSTOM_TOOL_PARAMETER_LIMIT,
        templateChars: CUSTOM_TOOL_TEMPLATE_MAX_CHARS
      }
    };
  }

  function currentToolPolicyMap() {
    const policies = new Map();
    for (const tool of ensureToolState()) {
      const key = String(tool?.key || "").trim();
      if (!key) continue;
      const raw = tool.policy !== undefined && tool.policy !== null
        ? tool.policy
        : tool.value;
      policies.set(key, normalizeToolPolicy(raw, "ask"));
    }
    return policies;
  }

  function agentToolsSnapshot() {
    const policies = currentToolPolicyMap();
    const builtin = AGENT_TOOL_CATALOG.map((definition) => ({
      key: definition.key,
      label: definition.label,
      description: definition.description,
      policy: policies.get(definition.key) || "ask",
      requiresMachine: Boolean(definition.requiresMachine),
      supported: Boolean(definition.supported),
      risk: definition.risk
    }));
    const custom = ensureCustomToolState().map((tool) => ({
      key: tool.toolName,
      label: tool.name,
      description: tool.description,
      policy: customToolPolicy(tool),
      requiresMachine: true,
      supported: true,
      risk: "high",
      custom: true,
      definitionId: tool.id
    }));
    return [...builtin, ...custom];
  }

  async function runScriptBatch(machines, language, script, commandOptions) {
    const rawConcurrency = Number(commandOptions.concurrency);
    const concurrency = Number.isInteger(rawConcurrency)
      ? Math.min(32, Math.max(1, rawConcurrency))
      : 8;
    const settled = new Array(machines.length);
    let nextIndex = 0;
    const worker = async () => {
      while (true) {
        const index = nextIndex;
        nextIndex += 1;
        if (index >= machines.length) return;
        if (commandOptions.signal?.aborted) {
          settled[index] = {
            status: "rejected",
            reason: new Error("任务已取消")
          };
          continue;
        }
        try {
          settled[index] = {
            status: "fulfilled",
            value: await sshBackend.runScript(
              machines[index],
              language,
              script,
              commandOptions
            )
          };
        } catch (error) {
          settled[index] = { status: "rejected", reason: error };
        }
      }
    };
    await Promise.all(
      Array.from(
        { length: Math.min(concurrency, machines.length) },
        () => worker()
      )
    );
    return settled.map((entry, index) => {
      const machine = machines[index];
      if (entry.status === "fulfilled") {
        return {
          id: machine.id || String(index),
          machine,
          ...entry.value
        };
      }
      return {
        id: machine.id || String(index),
        machine,
        ok: false,
        exitCode: null,
        stdout: "",
        stderr: entry.reason instanceof Error
          ? entry.reason.message
          : String(entry.reason),
        timedOut: false,
        aborted: Boolean(commandOptions.signal?.aborted),
        durationMs: 0
      };
    });
  }

  function publicMachine(machine) {
    if (!machine) return machine;
    const safeMachine = clone(machine);
    const hasCredential = Boolean(
      machine.authValue ||
      machine.authValueEnc ||
      machine.password ||
      machine.keyPass ||
      machine.keyPassEnc
    );
    const hasSudoPassword = Boolean(
      machine.sudoPassword ||
      machine.sudoPasswordEnc
    );
    delete safeMachine.authValue;
    delete safeMachine.authValueEnc;
    delete safeMachine.password;
    delete safeMachine.keyPass;
    delete safeMachine.keyPassEnc;
    delete safeMachine.sudoPassword;
    delete safeMachine.sudoPasswordEnc;
    safeMachine.hasCredential = hasCredential;
    safeMachine.hasSudoPassword = hasSudoPassword;
    const statusState = machineStatusState(machine);
    safeMachine.statusState = statusState;
    safeMachine.online = statusState === "online";
    return safeMachine;
  }

  function publicProvider(provider) {
    if (!provider) return provider;
    const safeProvider = clone(provider);
    const hasApiKey = Boolean(
      provider.api_key ||
      provider.api_key_enc ||
      provider.apiKey
    );
    delete safeProvider.api_key;
    delete safeProvider.api_key_enc;
    delete safeProvider.apiKey;
    safeProvider.has_api_key = hasApiKey;
    return safeProvider;
  }

  function machineForSsh(machineOrId) {
    const machine = typeof machineOrId === "string"
      ? findMachine(machineOrId)
      : machineOrId;
    if (!machine || typeof machine !== "object") {
      throw new Error("节点不存在");
    }
    const stored = machine.id ? findMachine(machine.id) : null;
    if (!stored) return machine;
    return {
      ...stored,
      ...machine,
      authValue: machine.authValue || stored.authValue || "",
      keyPass: machine.keyPass || stored.keyPass || ""
    };
  }

  function privateMachineSnapshot() {
    return state.machines.map((machine) => ({
      id: machine.id,
      name: machine.name,
      ip: machine.ip,
      port: machine.port,
      userName: machine.userName,
      user: machine.user,
      authType: machine.authType,
      authValue: machine.authValue || "",
      keyPath: machine.keyPath || "",
      keyPass: machine.keyPass || "",
      proxyJump: machine.proxyJump || "",
      hostKeyFingerprint: machine.hostKeyFingerprint || "",
      hostKeyAlgorithm: machine.hostKeyAlgorithm || "",
      hostKeyVerifiedAt: Number(machine.hostKeyVerifiedAt || 0)
    }));
  }

  function handlePrivateRequest(requestBody) {
    if (closed) {
      return { ok: false, error: "local service closed", closed: true };
    }
    if (isVaultLocked()) {
      return { ok: false, error: "workspace locked", locked: true };
    }
    if (requestBody?.type === "node-list") {
      return { ok: true, machines: privateMachineSnapshot() };
    }
    if (requestBody?.type === "node-get") {
      const machine = state.machines.find(
        (item) => String(item.id) === String(requestBody.id)
      );
      return {
        ok: Boolean(machine),
        machine: machine ? privateMachineSnapshot().find(
          (item) => item.id === machine.id
        ) : null
      };
    }
    if (requestBody?.type === "ping") {
      return { ok: true, service: "orbitdesk-private-control" };
    }
    return { ok: false, error: "unknown private request" };
  }

  function listenPrivateControl() {
    return new Promise((resolve, reject) => {
      try {
        if (fs.existsSync(privateToolSocket)) {
          const mode = fs.lstatSync(privateToolSocket);
          if (mode.isSocket()) fs.unlinkSync(privateToolSocket);
        }
      } catch {}
      const server = net.createServer((socket) => {
        let buffer = "";
        socket.on("data", (chunk) => {
          buffer += chunk.toString("utf8");
          if (buffer.length > 1024 * 1024) {
            socket.destroy();
            return;
          }
          if (!buffer.includes("\n")) return;
          const line = buffer.slice(0, buffer.indexOf("\n"));
          buffer = buffer.slice(buffer.indexOf("\n") + 1);
          let payload = {};
          try {
            payload = JSON.parse(line);
          } catch {
            socket.end(`${JSON.stringify({ ok: false, error: "invalid json" })}\n`);
            return;
          }
          try {
            const result = handlePrivateRequest(payload);
            socket.end(`${JSON.stringify(result)}\n`);
          } catch (error) {
            socket.end(`${JSON.stringify({
              ok: false,
              error: error.message
            })}\n`);
          }
        });
        socket.on("error", () => {});
      });
      server.on("error", reject);
      server.listen(privateToolSocket, () => {
        try {
          fs.chmodSync(privateToolSocket, 0o600);
        } catch {}
        resolve({
          server,
          close: () => new Promise((resolveClose) => {
            server.close(() => {
              try {
                if (fs.existsSync(privateToolSocket)) {
                  fs.unlinkSync(privateToolSocket);
                }
              } catch {}
              resolveClose();
            });
          })
        });
      });
    });
  }

  function getGroupId(body) {
    return String(body.groupId ?? body.group_id ?? body.group ?? "").trim();
  }

  function normalizeMachine(body, existing) {
    const previous = existing || {};
    const normalized = {
      ...previous,
      ...body,
      id: previous.id || body.id || createId("machine"),
      name: String(body.name ?? previous.name ?? "").trim(),
      ip: String(body.ip ?? previous.ip ?? "").trim(),
      port: Number(body.port ?? previous.port ?? 22),
      userName: String(body.userName ?? body.user ?? previous.userName ?? "root").trim(),
      user: String(body.user ?? body.userName ?? previous.user ?? previous.userName ?? "root").trim(),
      authType: String(body.authType ?? previous.authType ?? "password"),
      proxyJump: normalizeProxyJump(body.proxyJump ?? body.jumpHost ?? previous.proxyJump ?? ""),
      hostKeyFingerprint: String(previous.hostKeyFingerprint || ""),
      hostKeyAlgorithm: String(previous.hostKeyAlgorithm || ""),
      hostKeyVerifiedAt: Number.isFinite(Number(previous.hostKeyVerifiedAt)) &&
        Number(previous.hostKeyVerifiedAt) > 0
        ? Number(previous.hostKeyVerifiedAt)
        : 0,
      groupId: String(body.groupId ?? previous.groupId ?? ""),
      remark: String(body.remark ?? body.desc ?? previous.remark ?? ""),
      desc: String(body.desc ?? body.remark ?? previous.desc ?? ""),
      isTop: Boolean(body.isTop ?? body.top ?? previous.isTop ?? false),
      position: Number(body.position ?? body.sort ?? previous.position ?? state.machines.length),
      status: Number(body.status ?? previous.status ?? 0),
      system: String(body.system ?? previous.system ?? "Linux"),
      cpu: Number(body.cpu ?? previous.cpu ?? 0),
      cpuCores: Number(body.cpuCores ?? previous.cpuCores ?? 1),
      memory: Number(body.memory ?? previous.memory ?? 0),
      disk: Number(body.disk ?? previous.disk ?? 0),
      uptime: Number(body.uptime ?? previous.uptime ?? 0),
      processCount: Number(body.processCount ?? previous.processCount ?? 0),
      createdAt: previous.createdAt || Date.now(),
      updatedAt: Date.now()
    };
    const previousSudoScope = existing
      ? [previous.ip, Number(previous.port || 22), previous.userName || previous.user].join("|")
      : "";
    const nextSudoScope = [
      normalized.ip,
      Number(normalized.port || 22),
      normalized.userName || normalized.user
    ].join("|");
    const preserveSudo = Boolean(existing) && previousSudoScope === nextSudoScope;
    normalized.sudoPassword = preserveSudo
      ? String(previous.sudoPassword ?? "")
      : "";
    normalized.sudoPasswordEnc = preserveSudo
      ? String(previous.sudoPasswordEnc ?? "")
      : "";
    normalized.loginShell = String(previous.loginShell || "");
    if (previous.rebootState) normalized.rebootState = previous.rebootState;
    else delete normalized.rebootState;
    delete normalized.hasSudoPassword;
    delete normalized.hasCredential;
    const hasAuthValue = Object.prototype.hasOwnProperty.call(body, "authValue") ||
      Object.prototype.hasOwnProperty.call(body, "password");
    const hasKeyPass = Object.prototype.hasOwnProperty.call(body, "keyPass") ||
      Object.prototype.hasOwnProperty.call(body, "passphrase");
    const hasKeyPath = Object.prototype.hasOwnProperty.call(body, "keyPath");
    const explicitAuthValue = hasAuthValue
      ? String(body.authValue ?? body.password ?? "")
      : null;
    const explicitKeyPass = hasKeyPass
      ? String(body.keyPass ?? body.passphrase ?? "")
      : null;
    const explicitKeyPath = hasKeyPath
      ? String(body.keyPath ?? "")
      : null;
    const previousKind = credentialKind(previous.authType);
    const nextKind = credentialKind(normalized.authType);
    if (!existing) {
      normalized.authValue = explicitAuthValue ?? "";
      normalized.keyPass = nextKind === "key"
        ? explicitKeyPass ?? ""
        : "";
      normalized.keyPath = nextKind === "key"
        ? explicitKeyPath ?? ""
        : "";
    } else if (previousKind === nextKind) {
      normalized.authValue = explicitAuthValue === null
        ? String(previous.authValue ?? "")
        : explicitAuthValue;
      normalized.keyPass = explicitKeyPass === null
        ? String(previous.keyPass ?? "")
        : explicitKeyPass;
      normalized.keyPath = explicitKeyPath === null
        ? String(previous.keyPath ?? "")
        : explicitKeyPath;
    } else {
      normalized.authValue = explicitAuthValue ?? "";
      normalized.keyPass = nextKind === "key"
        ? explicitKeyPass ?? ""
        : "";
      normalized.keyPath = nextKind === "key"
        ? explicitKeyPath ?? ""
        : "";
    }
    const hasExplicitStatus = Object.prototype.hasOwnProperty.call(body, "statusState") ||
      Object.prototype.hasOwnProperty.call(body, "lastCheckedAt");
    let statusState = hasExplicitStatus
      ? machineStatusState({
          statusState: body.statusState,
          lastCheckedAt: body.lastCheckedAt,
          online: body.online
        })
      : existing
        ? machineStatusState(previous)
        : "unchecked";
    if (existing) {
      const connectionChanged =
        normalized.ip !== previous.ip ||
        Number(normalized.port) !== Number(previous.port) ||
        normalized.userName !== String(previous.userName || previous.user || "root") ||
        normalized.authType !== String(previous.authType || "password") ||
        (normalized.authValue && normalized.authValue !== previous.authValue) ||
        (normalized.keyPath && normalized.keyPath !== previous.keyPath) ||
        (normalized.keyPass && normalized.keyPass !== previous.keyPass);
      const targetChanged =
        normalized.ip !== previous.ip ||
        Number(normalized.port) !== Number(previous.port) ||
        normalized.proxyJump !== String(previous.proxyJump || "");
      if (targetChanged) {
        normalized.hostKeyFingerprint = "";
        normalized.hostKeyAlgorithm = "";
        normalized.hostKeyVerifiedAt = 0;
      }
      if (connectionChanged) statusState = "unchecked";
    }
    setMachineStatus(normalized, statusState, {
      checkedAt: hasExplicitStatus ? body.lastCheckedAt : previous.lastCheckedAt,
      latencyMs: hasExplicitStatus ? body.latencyMs : previous.latencyMs,
      error: hasExplicitStatus ? body.refreshError : previous.refreshError
    });
    return normalized;
  }

  function findMachine(id) {
    return state.machines.find((machine) => machine.id === id);
  }

  function findMachineByAnyId(value) {
    if (typeof value !== "string" && typeof value !== "number") return null;
    const id = String(value).trim();
    if (!id) return null;
    return state.machines.find((machine) => String(machine.id) === id) || null;
  }

  function findGroup(id) {
    return state.groups.find((group) => group.id === id);
  }

  function commandResultError(result, fallback) {
    return remoteCommandError(result, fallback);
  }

  function friendlySudoError(error, fallback) {
    const message = String(error || fallback || "远程操作失败").trim();
    if (/password is required|a terminal is required|no tty present|askpass/i.test(message)) {
      return "需要 sudo 权限，请先保存 sudo 密码";
    }
    return message;
  }

  async function runSystemProbe(machine, command, options = {}) {
    const startedAt = Date.now();
    const result = await sshBackend.runCommand(machineForSsh(machine), command, {
      timeoutMs: Math.max(1000, Number(options.timeoutMs || 12000)),
      maxOutputBytes: Math.max(16 * 1024, Number(options.maxOutputBytes || 256 * 1024))
    });
    if (!result?.ok) {
      throw new Error(commandResultError(result, options.fallback || "远程系统读取失败"));
    }
    return {
      ...result,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || ""),
      durationMs: Number(result.durationMs) || Date.now() - startedAt
    };
  }

  async function runSystemPrivileged(machine, command, timeoutMs = 20000, options = {}) {
    const sshMachine = machineForSsh(machine);
    const user = String(sshMachine.userName || sshMachine.user || "root");
    const sudoPassword = String(machine.sudoPassword || sshMachine.sudoPassword || "");
    const commandOptions = {
      timeoutMs: Math.max(1000, Number(timeoutMs || 20000)),
      maxOutputBytes: Math.max(128 * 1024, Number(options.maxOutputBytes || 128 * 1024))
    };
    const hasStdin = Object.prototype.hasOwnProperty.call(options, "stdinText");
    const stdinText = hasStdin ? String(options.stdinText ?? "") : "";
    let result;
    if (user === "root") {
      result = await sshBackend.runCommand(sshMachine, command, {
        ...commandOptions,
        ...(hasStdin ? { stdinText } : {})
      });
    } else if (sudoPassword) {
      result = await sshBackend.runCommand(
        sshMachine,
        `sudo -S -p '' sh -c ${remoteSystem.shellSingleQuote(command, { allowControlChars: true })}`,
        { ...commandOptions, stdinText: `${sudoPassword}\n${stdinText}` }
      );
    } else {
      result = await sshBackend.runCommand(
        sshMachine,
        `sudo -n sh -c ${remoteSystem.shellSingleQuote(command, { allowControlChars: true })}`,
        {
          ...commandOptions,
          ...(hasStdin ? { stdinText } : {})
        }
      );
    }
    return {
      ok: Boolean(result?.ok),
      exitCode: result?.exitCode ?? null,
      stdout: String(result?.stdout || ""),
      stderr: String(result?.stderr || ""),
      stdoutTruncated: Boolean(result?.stdoutTruncated),
      stderrTruncated: Boolean(result?.stderrTruncated),
      timedOut: Boolean(result?.timedOut),
      durationMs: Number(result?.durationMs) || 0,
      error: result?.ok
        ? ""
        : friendlySudoError(
            commandResultError(result, "远程系统操作失败"),
            "远程系统操作失败"
          )
    };
  }

  function chunkUploadError(code, message, status = 400) {
    const error = new Error(message || "分块上传失败");
    error.code = code;
    error.status = status;
    return error;
  }

  function chunkUploadFailureResponse(error, fallback) {
    const message = String(error?.message || fallback || "分块上传失败");
    return response({
      ok: false,
      code: error?.code || "UPLOAD_ERROR",
      error: message
    }, Number(error?.status) || 400, message);
  }

  function normalizeChunkUploadId(value) {
    const id = String(value || "").trim();
    if (!/^up_[a-f0-9]{24}$/.test(id)) {
      throw chunkUploadError("UPLOAD_ID_INVALID", "上传会话标识无效");
    }
    return id;
  }

  function normalizeChunkUploadPath(value) {
    const raw = String(value ?? "");
    if (!raw || !raw.startsWith("/") || /[\u0000-\u001f\u007f]/.test(raw)) {
      throw chunkUploadError("UPLOAD_PATH_INVALID", "远程路径无效");
    }
    let normalized;
    try {
      normalized = path.posix.normalize(
        validateMutableRemotePath(raw, "远程路径")
      );
    } catch (error) {
      throw chunkUploadError("UPLOAD_PATH_INVALID", error?.message || "远程路径无效");
    }
    normalized = normalized.replace(/\/+$/, "");
    const base = path.posix.basename(normalized);
    if (!normalized || normalized === "/" || normalized === "." ||
        !base || base === "." || base === ".." ||
        base.startsWith(".orbitdesk-upload-")) {
      throw chunkUploadError("UPLOAD_PATH_INVALID", "远程路径无效或与上传临时文件冲突");
    }
    if (Buffer.byteLength(normalized, "utf8") > 4000) {
      throw chunkUploadError("UPLOAD_PATH_INVALID", "远程路径过长");
    }
    return normalized;
  }

  function normalizeChunkUploadHash(value) {
    const hash = String(value || "").trim().toLowerCase();
    if (!/^[a-f0-9]{64}$/.test(hash)) {
      throw chunkUploadError("UPLOAD_HASH_INVALID", "文件 SHA-256 无效");
    }
    return hash;
  }

  function normalizeChunkUploadSize(value) {
    const bytes = Number(value);
    if (!Number.isSafeInteger(bytes) ||
        bytes < 0 ||
        bytes > CHUNK_UPLOAD_MAX_BYTES) {
      throw chunkUploadError(
        "UPLOAD_SIZE_INVALID",
        `文件大小必须是 0–${CHUNK_UPLOAD_MAX_BYTES} 字节的整数`
      );
    }
    return bytes;
  }

  function normalizeChunkUploadChunkSize(value) {
    if (value === undefined || value === null || value === "") {
      return CHUNK_UPLOAD_DEFAULT_CHUNK_BYTES;
    }
    const size = Number(value);
    if (!Number.isSafeInteger(size) ||
        size < CHUNK_UPLOAD_MIN_CHUNK_BYTES ||
        size > CHUNK_UPLOAD_MAX_CHUNK_BYTES ||
        size % 4096 !== 0) {
      throw chunkUploadError(
        "UPLOAD_CHUNK_SIZE_INVALID",
        "分块大小必须是 512 KiB–4 MiB 之间且为 4096 字节整数倍"
      );
    }
    return size;
  }

  function normalizeChunkUploadOffset(value) {
    const offset = Number(value);
    if (!Number.isSafeInteger(offset) ||
        offset < 0 ||
        offset > CHUNK_UPLOAD_MAX_BYTES ||
        offset % 4096 !== 0) {
      throw chunkUploadError("UPLOAD_OFFSET_INVALID", "分块偏移无效");
    }
    return offset;
  }

  function remoteChunkUploadTempPath(remotePath, uploadId) {
    return path.posix.join(
      path.posix.dirname(remotePath),
      `.orbitdesk-upload-${uploadId}.part`
    );
  }

  function uploadMarkerValue(text, marker) {
    const pattern = new RegExp(`^${marker}=(.*)$`, "m");
    const match = String(text || "").match(pattern);
    return match ? match[1].trim() : "";
  }

  function buildChunkUploadBeginCommand(remotePath, tempPath) {
    const target = shellSingleQuote(remotePath);
    const tmp = shellSingleQuote(tempPath);
    return [
      "set -e",
      `target=${target}`,
      `tmp=${tmp}`,
      `if [ ! -f "$target" ] || [ -L "$target" ]; then printf '%s\\n' 'ORBIT_UPLOAD_TARGET_INVALID' >&2; exit 31; fi`,
      `if [ -e "$tmp" ] || [ -L "$tmp" ]; then printf '%s\\n' 'ORBIT_UPLOAD_TEMP_EXISTS' >&2; exit 32; fi`,
      `if printf 'T3JiaXREZXNr' | base64 -d 2>/dev/null | grep -qx 'OrbitDesk'; then decoder='base64 -d'; elif printf 'T3JiaXREZXNr' | base64 -D 2>/dev/null | grep -qx 'OrbitDesk'; then decoder='base64 -D'; else printf '%s\\n' 'ORBIT_UPLOAD_BASE64_UNAVAILABLE' >&2; exit 33; fi`,
      `if command -v sha256sum >/dev/null 2>&1; then hash_style='sha256sum'; elif command -v shasum >/dev/null 2>&1; then hash_style='shasum'; elif command -v openssl >/dev/null 2>&1; then hash_style='openssl'; else printf '%s\\n' 'ORBIT_UPLOAD_HASH_UNAVAILABLE' >&2; exit 34; fi`,
      `if stat -c '%s|%Y|%a' -- "$target" >/dev/null 2>&1; then stats=$(stat -c '%s|%Y|%a' -- "$target"); stat_style='gnu'; elif stat -f '%z|%m|%Lp' "$target" >/dev/null 2>&1; then stats=$(stat -f '%z|%m|%Lp' "$target"); stat_style='bsd'; else printf '%s\\n' 'ORBIT_UPLOAD_STAT_UNAVAILABLE' >&2; exit 35; fi`,
      "umask 077",
      `: > "$tmp"`,
      `chmod 600 "$tmp"`,
      `printf '__OD_UP_DECODER__=%s\\n__OD_UP_HASH__=%s\\n__OD_UP_STAT__=%s\\n__OD_UP_STATS__=%s\\n' "$decoder" "$hash_style" "$stat_style" "$stats"`
    ].join("\n");
  }

  function buildChunkUploadResumeCommand(tempPath) {
    const tmp = shellSingleQuote(tempPath);
    return [
      "set -e",
      `tmp=${tmp}`,
      `if [ ! -f "$tmp" ] || [ -L "$tmp" ]; then printf '%s\\n' 'ORBIT_UPLOAD_TEMP_MISSING' >&2; exit 23; fi`,
      `size=$(wc -c < "$tmp" | tr -d ' ')`,
      `printf '__OD_UP_SIZE__=%s\\n' "$size"`
    ].join("\n");
  }

  function buildChunkUploadAppendCommand(session, offset, chunkLength) {
    const tmp = shellSingleQuote(session.tempPath);
    const endOffset = offset + chunkLength;
    const blockOffset = Math.floor(offset / 4096);
    return [
      "set -e",
      `tmp=${tmp}`,
      `chunk="\${tmp}.chunk"`,
      `trap 'rm -f -- "$chunk"' EXIT HUP INT TERM`,
      `if [ ! -f "$tmp" ] || [ -L "$tmp" ]; then printf '%s\\n' 'ORBIT_UPLOAD_TEMP_MISSING' >&2; exit 23; fi`,
      `${session.decoder} > "$chunk"`,
      `bytes=$(wc -c < "$chunk" | tr -d ' ')`,
      `if [ "$bytes" -ne ${chunkLength} ]; then printf '%s\\n' 'ORBIT_UPLOAD_CHUNK_SIZE' >&2; exit 25; fi`,
      `dd if="$chunk" of="$tmp" bs=4096 seek=${blockOffset} conv=notrunc 2>/dev/null`,
      `size=$(wc -c < "$tmp" | tr -d ' ')`,
      `if [ "$size" -ne ${endOffset} ]; then printf '%s\\n' 'ORBIT_UPLOAD_REMOTE_SIZE' >&2; exit 24; fi`
    ].join("\n");
  }

  function buildChunkUploadFinishCommand(session) {
    const target = shellSingleQuote(session.remotePath);
    const tmp = shellSingleQuote(session.tempPath);
    const hashStyle = shellSingleQuote(session.hashStyle);
    const statStyle = shellSingleQuote(session.statStyle);
    const mode = shellSingleQuote(session.mode);
    const expectedHash = shellSingleQuote(session.expectedSha256);
    const baseline = shellSingleQuote(
      `${session.baselineSize}|${session.baselineMtime}`
    );
    return [
      "set -e",
      `target=${target}`,
      `tmp=${tmp}`,
      `hash_value() {`,
      `  case ${hashStyle} in`,
      `    sha256sum) sha256sum "$1" | awk '{print $1}' ;;`,
      `    shasum) shasum -a 256 "$1" | awk '{print $1}' ;;`,
      "    openssl) openssl dgst -sha256 \"$1\" | awk '{print $NF}' ;;",
      "    *) exit 36 ;;",
      "  esac",
      "}",
      `if [ ! -e "$tmp" ] && [ ! -L "$tmp" ]; then`,
      `  if [ -f "$target" ] && [ ! -L "$target" ]; then`,
      `    size=$(wc -c < "$target" | tr -d ' ')`,
      `    hash=$(hash_value "$target" | tr 'A-F' 'a-f')`,
      `    if [ "$size" -eq ${session.totalBytes} ] && [ "$hash" = ${expectedHash} ]; then`,
      `      if [ ${statStyle} = gnu ]; then after=$(stat -c '%s|%Y' -- "$target"); else after=$(stat -f '%z|%m' "$target"); fi`,
      `      printf '__OD_UP_DONE__=%s\\n__OD_UP_AFTER__=%s\\n' "$size" "$after"`,
      "      exit 0",
      "    fi",
      "  fi",
      `  printf '%s\\n' 'ORBIT_UPLOAD_TEMP_MISSING' >&2`,
      "  exit 23",
      "fi",
      `if [ ! -f "$tmp" ] || [ -L "$tmp" ]; then printf '%s\\n' 'ORBIT_UPLOAD_TEMP_INVALID' >&2; exit 25; fi`,
      `if [ ! -f "$target" ] || [ -L "$target" ]; then printf '%s\\n' 'ORBIT_UPLOAD_TARGET_INVALID' >&2; exit 31; fi`,
      `if [ ${statStyle} = gnu ]; then current=$(stat -c '%s|%Y' -- "$target"); else current=$(stat -f '%z|%m' "$target"); fi`,
      `if [ "$current" != ${baseline} ]; then printf '%s\\n' 'ORBIT_UPLOAD_REMOTE_CHANGED' >&2; exit 29; fi`,
      `size=$(wc -c < "$tmp" | tr -d ' ')`,
      `if [ "$size" -ne ${session.totalBytes} ]; then printf '%s\\n' 'ORBIT_UPLOAD_REMOTE_SIZE' >&2; exit 24; fi`,
      `hash=$(hash_value "$tmp" | tr 'A-F' 'a-f')`,
      `if [ "$hash" != ${expectedHash} ]; then printf '%s\\n' 'ORBIT_UPLOAD_HASH_MISMATCH' >&2; exit 26; fi`,
      `chmod ${mode} "$tmp" || exit 27`,
      `mv -f -- "$tmp" "$target"`,
      `if [ ${statStyle} = gnu ]; then after=$(stat -c '%s|%Y' -- "$target"); else after=$(stat -f '%z|%m' "$target"); fi`,
      `printf '__OD_UP_DONE__=%s\\n__OD_UP_AFTER__=%s\\n' "$size" "$after"`
    ].join("\n");
  }

  function buildChunkUploadCleanupCommand(tempPath) {
    return `rm -f -- ${shellSingleQuote(tempPath)}`;
  }

  async function runChunkUploadSsh(machine, command, options = {}) {
    return sshBackend.runCommand(machineForSsh(machine), command, {
      timeoutMs: Math.max(1000, Number(options.timeoutMs) || 120_000),
      maxOutputBytes: Math.max(4096, Number(options.maxOutputBytes) || 16 * 1024),
      ...(options.stdinText !== undefined
        ? { stdinText: options.stdinText }
        : {})
    });
  }

  async function cleanupChunkUploadSession(session, timeoutMs = 8000) {
    if (!session?.tempPath || !session?.machineId) return false;
    try {
      const result = await runChunkUploadSsh(
        session.machineId,
        buildChunkUploadCleanupCommand(session.tempPath),
        {
          timeoutMs,
          maxOutputBytes: 4096
        }
      );
      return Boolean(result?.ok);
    } catch {
      return false;
    }
  }

  async function pruneChunkUploadSessions() {
    const now = Date.now();
    const expired = [];
    for (const [uploadId, session] of chunkUploadSessions.entries()) {
      if (!session.busy && now - session.updatedAt > chunkUploadTtlMs) {
        chunkUploadSessions.delete(uploadId);
        expired.push(session);
      }
    }
    await Promise.allSettled(
      expired.map((session) => cleanupChunkUploadSession(session))
    );
    return expired.length;
  }

  async function cleanupAllChunkUploadSessions() {
    const sessions = [...chunkUploadSessions.values()];
    chunkUploadSessions.clear();
    await Promise.allSettled(
      sessions.map((session) => cleanupChunkUploadSession(session, 8000))
    );
    return sessions.length;
  }

  function startChunkUploadCleanupTimer() {
    if (chunkUploadCleanupTimer) return;
    chunkUploadCleanupTimer = setInterval(() => {
      if (closed) return;
      void pruneChunkUploadSessions().catch(() => {});
    }, 60_000);
    chunkUploadCleanupTimer.unref?.();
  }

  function stopChunkUploadCleanupTimer() {
    if (!chunkUploadCleanupTimer) return;
    clearInterval(chunkUploadCleanupTimer);
    chunkUploadCleanupTimer = null;
  }

  function uploadSessionMatches(session, payload) {
    return session &&
      String(session.machineId) === String(payload.machineId || "") &&
      String(session.remotePath) === String(payload.remotePath || "");
  }

  function uploadErrorFromCommand(result, fallback) {
    const errorText = String(
      result?.stderr ||
      result?.stdout ||
      result?.error ||
      ""
    );
    if (/ORBIT_UPLOAD_TEMP_MISSING/i.test(errorText)) {
      return chunkUploadError("UPLOAD_SESSION_LOST", "远端临时上传文件已不存在", 410);
    }
    if (/ORBIT_UPLOAD_REMOTE_CHANGED/i.test(errorText)) {
      return chunkUploadError(
        "REMOTE_FILE_CHANGED",
        "远程文件在上传期间已被修改，已阻止覆盖",
        409
      );
    }
    if (/ORBIT_UPLOAD_HASH_MISMATCH/i.test(errorText)) {
      return chunkUploadError(
        "UPLOAD_HASH_MISMATCH",
        "远程临时文件 SHA-256 校验失败",
        409
      );
    }
    if (/ORBIT_UPLOAD_REMOTE_SIZE/i.test(errorText)) {
      return chunkUploadError(
        "UPLOAD_REMOTE_SIZE_MISMATCH",
        "远程临时文件大小与预期不一致",
        409
      );
    }
    if (/ORBIT_UPLOAD_TARGET_INVALID/i.test(errorText)) {
      return chunkUploadError("UPLOAD_TARGET_INVALID", "远程目标不存在或不是普通文件", 409);
    }
    if (/ORBIT_UPLOAD_TEMP_EXISTS/i.test(errorText)) {
      return chunkUploadError("UPLOAD_TEMP_CONFLICT", "远程临时文件冲突，请重试", 409);
    }
    return chunkUploadError(
      "UPLOAD_REMOTE_FAILED",
      String(
        result?.timedOut
          ? "远程分块上传超时"
          : commandResultError(result, fallback || "远程分块上传失败")
      ).slice(0, 600),
      502
    );
  }

  async function beginChunkUpload(body) {
    await pruneChunkUploadSessions();
    const machine = machineForSsh(body.id || body.machineId);
    const remotePath = normalizeChunkUploadPath(body.remotePath || body.path);
    const expectedSha256 = normalizeChunkUploadHash(body.expectedSha256 || body.sha256);
    const totalBytes = normalizeChunkUploadSize(body.totalBytes ?? body.size);
    const chunkSize = normalizeChunkUploadChunkSize(body.chunkSize);
    const requestedUploadId = body.uploadId
      ? normalizeChunkUploadId(body.uploadId)
      : "";
    if (requestedUploadId) {
      const existing = chunkUploadSessions.get(requestedUploadId);
      if (!existing || !uploadSessionMatches(existing, {
        machineId: machine.id,
        remotePath
      })) {
        throw chunkUploadError(
          "UPLOAD_SESSION_LOST",
          "上传会话不存在或已过期，请重新开始",
          410
        );
      }
      if (existing.expectedSha256 !== expectedSha256 ||
          existing.totalBytes !== totalBytes) {
        throw chunkUploadError(
          "UPLOAD_SESSION_MISMATCH",
          "上传会话与当前本地文件不一致，请重新开始",
          409
        );
      }
      if (existing.busy) {
        throw chunkUploadError("UPLOAD_BUSY", "上传会话正在处理中", 409);
      }
      const probe = await runChunkUploadSsh(
        machine,
        buildChunkUploadResumeCommand(existing.tempPath),
        { timeoutMs: 15_000 }
      );
      if (!probe?.ok) {
        if (/ORBIT_UPLOAD_TEMP_MISSING/i.test(String(probe?.stderr || probe?.stdout || ""))) {
          chunkUploadSessions.delete(existing.uploadId);
          throw chunkUploadError(
            "UPLOAD_SESSION_LOST",
            "远端临时上传文件已不存在，请重新开始",
            410
          );
        }
        throw uploadErrorFromCommand(probe, "无法恢复远程分块上传");
      }
      const remoteSize = Number(uploadMarkerValue(probe.stdout, "__OD_UP_SIZE__"));
      if (!Number.isSafeInteger(remoteSize) ||
          remoteSize < existing.uploadedBytes ||
          remoteSize > existing.totalBytes) {
        chunkUploadSessions.delete(existing.uploadId);
        await cleanupChunkUploadSession(existing);
        throw chunkUploadError(
          "UPLOAD_SESSION_LOST",
          "远端临时文件状态不一致，请重新开始",
          410
        );
      }
      if (remoteSize !== existing.uploadedBytes) {
        chunkUploadSessions.delete(existing.uploadId);
        await cleanupChunkUploadSession(existing);
        throw chunkUploadError(
          "UPLOAD_SESSION_LOST",
          "远端临时文件进度与本地确认不一致，已重置续传",
          410
        );
      }
      existing.updatedAt = Date.now();
      return {
        ok: true,
        uploadId: existing.uploadId,
        uploadedBytes: existing.uploadedBytes,
        totalBytes: existing.totalBytes,
        chunkSize: existing.chunkSize,
        sha256: existing.expectedSha256,
        resumed: true
      };
    }
    if (chunkUploadSessions.size >= CHUNK_UPLOAD_MAX_SESSIONS) {
      throw chunkUploadError(
        "UPLOAD_SESSION_LIMIT",
        `同时进行的分块上传不能超过 ${CHUNK_UPLOAD_MAX_SESSIONS} 个`,
        429
      );
    }
    const uploadId = `up_${crypto.randomBytes(12).toString("hex")}`;
    const tempPath = remoteChunkUploadTempPath(remotePath, uploadId);
    const result = await runChunkUploadSsh(
      machine,
      buildChunkUploadBeginCommand(remotePath, tempPath),
      { timeoutMs: 20_000 }
    );
    if (!result?.ok) {
      throw uploadErrorFromCommand(result, "无法开始远程分块上传");
    }
    const decoder = uploadMarkerValue(result.stdout, "__OD_UP_DECODER__");
    const hashStyle = uploadMarkerValue(result.stdout, "__OD_UP_HASH__");
    const statStyle = uploadMarkerValue(result.stdout, "__OD_UP_STAT__");
    const stats = uploadMarkerValue(result.stdout, "__OD_UP_STATS__").split("|");
    const baselineSize = Number(stats[0]);
    const baselineMtime = Number(stats[1]);
    const rawMode = String(stats[2] || "").trim();
    if (!["base64 -d", "base64 -D"].includes(decoder) ||
        !["sha256sum", "shasum", "openssl"].includes(hashStyle) ||
        !["gnu", "bsd"].includes(statStyle) ||
        !Number.isSafeInteger(baselineSize) ||
        baselineSize < 0 ||
        !Number.isFinite(baselineMtime) ||
        baselineMtime < 0 ||
        !/^[0-7]{3,4}$/.test(rawMode)) {
      await cleanupChunkUploadSession({ machineId: machine.id, tempPath });
      throw chunkUploadError(
        "UPLOAD_PREFLIGHT_INVALID",
        "无法读取远程文件安全基线，已停止上传",
        502
      );
    }
    const expectedMtime = body.expectedRemoteMtime;
    if (expectedMtime !== undefined &&
        expectedMtime !== null &&
        Number.isFinite(Number(expectedMtime)) &&
        baselineMtime !== Number(expectedMtime)) {
      await cleanupChunkUploadSession({ machineId: machine.id, tempPath });
      throw chunkUploadError(
        "REMOTE_FILE_CHANGED",
        "远程文件在打开后已被修改，已阻止覆盖",
        409
      );
    }
    const session = {
      uploadId,
      machineId: String(machine.id),
      remotePath,
      tempPath,
      expectedSha256,
      totalBytes,
      chunkSize,
      uploadedBytes: 0,
      decoder,
      hashStyle,
      statStyle,
      mode: rawMode.padStart(4, "0"),
      baselineSize,
      baselineMtime,
      hasher: crypto.createHash("sha256"),
      localSha256: "",
      busy: false,
      createdAt: Date.now(),
      updatedAt: Date.now(),
      lastError: ""
    };
    chunkUploadSessions.set(uploadId, session);
    return {
      ok: true,
      uploadId,
      uploadedBytes: 0,
      totalBytes,
      chunkSize,
      sha256: expectedSha256,
      resumed: false
    };
  }

  async function appendChunkUpload(body) {
    await pruneChunkUploadSessions();
    const machine = machineForSsh(body.id || body.machineId);
    const uploadId = normalizeChunkUploadId(body.uploadId);
    const session = chunkUploadSessions.get(uploadId);
    if (!session) {
      throw chunkUploadError("UPLOAD_SESSION_LOST", "上传会话不存在或已过期", 410);
    }
    if (String(session.machineId) !== String(machine.id)) {
      throw chunkUploadError("UPLOAD_SESSION_MISMATCH", "上传会话与节点不匹配", 409);
    }
    if (session.busy) {
      throw chunkUploadError("UPLOAD_BUSY", "上传会话正在处理中", 409);
    }
    const offset = normalizeChunkUploadOffset(body.offset);
    if (offset !== session.uploadedBytes) {
      throw chunkUploadError(
        "UPLOAD_OFFSET_MISMATCH",
        `分块偏移不连续，期望 ${session.uploadedBytes}，收到 ${offset}`,
        409
      );
    }
    const rawBase64 = typeof body.contentBase64 === "string"
      ? body.contentBase64.trim()
      : "";
    if (!rawBase64 ||
        rawBase64.length % 4 !== 0 ||
        !/^[A-Za-z0-9+/]+={0,2}$/.test(rawBase64)) {
      throw chunkUploadError("UPLOAD_CHUNK_INVALID", "分块数据格式无效");
    }
    const bytes = Buffer.from(rawBase64, "base64");
    if (!bytes.length ||
        bytes.length > session.chunkSize ||
        session.uploadedBytes + bytes.length > session.totalBytes ||
        bytes.toString("base64").replace(/=+$/, "") !== rawBase64.replace(/=+$/, "")) {
      throw chunkUploadError(
        "UPLOAD_CHUNK_INVALID",
        "分块大小、内容或总长度无效"
      );
    }
    if (offset % 4096 !== 0) {
      throw chunkUploadError("UPLOAD_OFFSET_INVALID", "分块偏移未按 4096 字节对齐");
    }
    session.busy = true;
    session.updatedAt = Date.now();
    try {
      const result = await runChunkUploadSsh(
        machine,
        buildChunkUploadAppendCommand(session, offset, bytes.length),
        {
          timeoutMs: 120_000,
          stdinText: `${rawBase64}\n`
        }
      );
      if (!result?.ok) {
        const error = uploadErrorFromCommand(result, "远程分块写入失败");
        session.lastError = error.message;
        if (error.code === "UPLOAD_SESSION_LOST") {
          chunkUploadSessions.delete(uploadId);
        }
        throw error;
      }
      session.hasher.update(bytes);
      session.uploadedBytes += bytes.length;
      session.busy = false;
      session.lastError = "";
      session.updatedAt = Date.now();
      return {
        ok: true,
        uploadId,
        uploadedBytes: session.uploadedBytes,
        totalBytes: session.totalBytes,
        chunkSize: session.chunkSize,
        progress: session.totalBytes > 0
          ? Math.min(1, session.uploadedBytes / session.totalBytes)
          : 1
      };
    } catch (error) {
      session.busy = false;
      session.updatedAt = Date.now();
      throw error;
    }
  }

  async function chunkUploadStatus(body) {
    await pruneChunkUploadSessions();
    const uploadId = normalizeChunkUploadId(body.uploadId);
    const session = chunkUploadSessions.get(uploadId);
    if (!session) {
      throw chunkUploadError("UPLOAD_SESSION_LOST", "上传会话不存在或已过期", 410);
    }
    const requestedMachineId = String(body.id || body.machineId || "");
    if (requestedMachineId &&
        String(session.machineId) !== requestedMachineId) {
      throw chunkUploadError("UPLOAD_SESSION_MISMATCH", "上传会话与节点不匹配", 409);
    }
    return {
      ok: true,
      uploadId,
      uploadedBytes: session.uploadedBytes,
      totalBytes: session.totalBytes,
      chunkSize: session.chunkSize,
      busy: session.busy,
      resumable: !session.busy && session.uploadedBytes <= session.totalBytes
    };
  }

  async function finishChunkUpload(body) {
    await pruneChunkUploadSessions();
    const machine = machineForSsh(body.id || body.machineId);
    const uploadId = normalizeChunkUploadId(body.uploadId);
    const session = chunkUploadSessions.get(uploadId);
    if (!session) {
      throw chunkUploadError("UPLOAD_SESSION_LOST", "上传会话不存在或已过期", 410);
    }
    if (String(session.machineId) !== String(machine.id)) {
      throw chunkUploadError("UPLOAD_SESSION_MISMATCH", "上传会话与节点不匹配", 409);
    }
    if (session.busy) {
      throw chunkUploadError("UPLOAD_BUSY", "上传会话正在处理中", 409);
    }
    if (session.uploadedBytes !== session.totalBytes) {
      throw chunkUploadError(
        "UPLOAD_INCOMPLETE",
        `上传尚未完成 (${session.uploadedBytes}/${session.totalBytes})`,
        409
      );
    }
    session.busy = true;
    session.updatedAt = Date.now();
    try {
      if (!session.localSha256) {
        const digest = session.hasher.copy().digest("hex");
        if (digest !== session.expectedSha256) {
          chunkUploadSessions.delete(uploadId);
          await cleanupChunkUploadSession(session);
          throw chunkUploadError(
            "UPLOAD_HASH_MISMATCH",
            "分块内容 SHA-256 与本地文件不一致，请重新上传",
            409
          );
        }
        session.localSha256 = digest;
      }
      const result = await runChunkUploadSsh(
        machine,
        buildChunkUploadFinishCommand(session),
        { timeoutMs: 120_000 }
      );
      if (!result?.ok) {
        const error = uploadErrorFromCommand(result, "无法完成远程分块上传");
        session.lastError = error.message;
        if (["UPLOAD_SESSION_LOST", "REMOTE_FILE_CHANGED", "UPLOAD_HASH_MISMATCH",
          "UPLOAD_REMOTE_SIZE_MISMATCH"].includes(error.code)) {
          chunkUploadSessions.delete(uploadId);
          await cleanupChunkUploadSession(session);
        }
        throw error;
      }
      const doneBytes = Number(uploadMarkerValue(result.stdout, "__OD_UP_DONE__"));
      const after = uploadMarkerValue(result.stdout, "__OD_UP_AFTER__").split("|");
      const finalSize = Number(after[0]);
      const finalMtime = Number(after[1]);
      if (!Number.isSafeInteger(doneBytes) ||
          doneBytes !== session.totalBytes ||
          !Number.isSafeInteger(finalSize) ||
          finalSize !== session.totalBytes ||
          !Number.isFinite(finalMtime) ||
          finalMtime < 0) {
        session.lastError = "远程完成标记无效";
        throw chunkUploadError(
          "UPLOAD_PROTOCOL_ERROR",
          "远程上传完成标记无效，请检查文件状态",
          502
        );
      }
      chunkUploadSessions.delete(uploadId);
      return {
        ok: true,
        uploadId,
        remotePath: session.remotePath,
        bytes: finalSize,
        size: finalSize,
        mtime: finalMtime,
        sha256: session.expectedSha256,
        resumed: session.uploadedBytes > 0
      };
    } finally {
      session.busy = false;
      session.updatedAt = Date.now();
    }
  }

  async function cancelChunkUpload(body) {
    const uploadId = normalizeChunkUploadId(body.uploadId);
    const session = chunkUploadSessions.get(uploadId);
    if (!session) {
      return { ok: true, uploadId, canceled: false };
    }
    if (session.busy) {
      throw chunkUploadError("UPLOAD_BUSY", "上传会话正在处理中，请稍后取消", 409);
    }
    const cleaned = await cleanupChunkUploadSession(session);
    if (!cleaned) {
      throw chunkUploadError(
        "UPLOAD_CANCEL_FAILED",
        "无法清理远程临时文件，请重试取消",
        502
      );
    }
    chunkUploadSessions.delete(uploadId);
    return { ok: true, uploadId, canceled: true };
  }

  async function runComposeRead(machine, command, options = {}) {
    try {
      return await runSystemProbe(machine, command, options);
    } catch (probeError) {
      const privileged = await runSystemPrivileged(
        machine,
        command,
        Number(options.timeoutMs || 30000),
        { maxOutputBytes: Number(options.maxOutputBytes || 2 * 1024 * 1024) }
      );
      if (privileged.ok) return privileged;
      throw new Error(
        privileged.error ||
        probeError?.message ||
        "无法读取 Compose 项目配置"
      );
    }
  }

  function markerValue(stdout, marker) {
    const pattern = new RegExp(`${marker}=([^\\s]+)`);
    const match = String(stdout || "").match(pattern);
    return match ? match[1] : "";
  }

  function composeScheduleError(message, status = 400) {
    const error = new Error(message);
    error.status = status;
    return error;
  }

  function normalizeComposeScheduleId(value) {
    const id = String(value || "").trim();
    if (!/^compose_schedule_[0-9a-f-]{36}$/.test(id)) {
      throw composeScheduleError("Compose 计划任务标识无效");
    }
    return id;
  }

  function normalizeComposeScheduleName(value, project) {
    const name = String(value ?? "").trim();
    if (name.length > 80 || /[\u0000-\u001f\u007f]/.test(name)) {
      throw composeScheduleError("Compose 计划任务名称无效");
    }
    return name || `${project} 计划任务`;
  }

  function normalizeComposeScheduleInterval(value) {
    const raw = typeof value === "string" ? value.trim() : value;
    const intervalMinutes = raw === "" || raw === null || raw === undefined
      ? Number.NaN
      : Number(raw);
    if (!Number.isInteger(intervalMinutes) ||
        intervalMinutes < COMPOSE_SCHEDULE_MIN_MINUTES ||
        intervalMinutes > COMPOSE_SCHEDULE_MAX_MINUTES) {
      throw composeScheduleError(
        `计划频率必须是 ${COMPOSE_SCHEDULE_MIN_MINUTES}–${COMPOSE_SCHEDULE_MAX_MINUTES} 分钟的整数`
      );
    }
    return intervalMinutes;
  }

  function normalizeComposeScheduleRetries(value) {
    const raw = typeof value === "string" ? value.trim() : value;
    const retries = raw === "" || raw === null || raw === undefined
      ? Number.NaN
      : Number(raw);
    if (!Number.isInteger(retries) ||
        retries < 0 ||
        retries > COMPOSE_SCHEDULE_MAX_RETRIES) {
      throw composeScheduleError(
        `失败重试次数必须是 0–${COMPOSE_SCHEDULE_MAX_RETRIES} 的整数`
      );
    }
    return retries;
  }

  function normalizeComposeScheduleEnabled(value, fallback = true) {
    if (value === undefined || value === null) return fallback;
    if (typeof value !== "boolean") {
      throw composeScheduleError("Compose 计划启用状态必须是布尔值");
    }
    return value;
  }

  function normalizeComposeScheduleFailurePolicy(value, fallback = "stop") {
    if (value === undefined || value === null || value === "") return fallback;
    if (!["stop", "continue"].includes(value)) {
      throw composeScheduleError("失败策略必须是 stop 或 continue");
    }
    return value;
  }

  function composeScheduleTargetKey(target) {
    return `${String(target?.nodeId || "")}::${String(target?.project || "")}`;
  }

  function composeScheduleTargets(schedule) {
    if (!schedule || typeof schedule !== "object") return [];
    if (Array.isArray(schedule.targets) && schedule.targets.length) {
      return schedule.targets.slice(0, COMPOSE_SCHEDULE_MAX_TARGETS).map((target) => ({
        nodeId: String(target?.nodeId || ""),
        project: String(target?.project || ""),
        configFiles: Array.isArray(target?.configFiles)
          ? target.configFiles.map(String).filter(Boolean)
          : [],
        dependsOn: Array.isArray(target?.dependsOn)
          ? target.dependsOn.map(String).filter(Boolean).slice(0, COMPOSE_SCHEDULE_MAX_TARGETS - 1)
          : []
      }));
    }
    if (!schedule.nodeId || !schedule.project) return [];
    return [{
      nodeId: String(schedule.nodeId),
      project: String(schedule.project),
      configFiles: Array.isArray(schedule.configFiles)
        ? schedule.configFiles.map(String).filter(Boolean)
        : [],
      dependsOn: []
    }];
  }

  function topologicalComposeTargetOrder(targets) {
    const list = Array.isArray(targets) ? targets : [];
    const indexByKey = new Map(
      list.map((target, index) => [composeScheduleTargetKey(target), index])
    );
    const indegree = new Array(list.length).fill(0);
    const adjacency = Array.from({ length: list.length }, () => []);
    for (let index = 0; index < list.length; index += 1) {
      const dependencies = Array.isArray(list[index].dependsOn)
        ? list[index].dependsOn
        : [];
      for (const dependency of dependencies) {
        const dependencyIndex = indexByKey.get(dependency);
        if (dependencyIndex === undefined || dependencyIndex === index) {
          return { ok: false, error: "invalid-dependency" };
        }
        adjacency[dependencyIndex].push(index);
        indegree[index] += 1;
      }
    }
    const ready = [];
    for (let index = 0; index < list.length; index += 1) {
      if (indegree[index] === 0) ready.push(index);
    }
    const order = [];
    while (ready.length) {
      ready.sort((left, right) => left - right);
      const index = ready.shift();
      order.push(index);
      for (const next of adjacency[index]) {
        indegree[next] -= 1;
        if (indegree[next] === 0) ready.push(next);
      }
    }
    if (order.length !== list.length) {
      return { ok: false, error: "cycle" };
    }
    return { ok: true, order };
  }

  function resolveComposeScheduleDependency(
    rawDependency,
    targets,
    options = {}
  ) {
    const list = Array.isArray(targets) ? targets : [];
    const internalKeys = new Set(list.map((target) => composeScheduleTargetKey(target)));
    const legacyKeys = new Set(list.map((target) =>
      `${target.nodeId}:${target.project}`
    ));
    const resolveNodeId = typeof options.resolveNodeId === "function"
      ? options.resolveNodeId
      : (value) => String(value || "").trim();
    const matchByPair = (rawNodeId, rawProject) => {
      const nodeId = String(rawNodeId || "").trim();
      const project = String(rawProject || "").trim();
      if (!nodeId || !project) return null;
      const resolvedNodeId = String(resolveNodeId(nodeId) || nodeId).trim();
      const matched = list.find((target) =>
        target.project === project &&
        (target.nodeId === nodeId || target.nodeId === resolvedNodeId)
      );
      if (!matched) return null;
      return {
        key: composeScheduleTargetKey(matched),
        index: list.indexOf(matched)
      };
    };
    if (typeof rawDependency === "string") {
      const dependency = rawDependency.trim();
      if (!dependency) return null;
      if (internalKeys.has(dependency)) {
        return {
          key: dependency,
          index: list.findIndex((target) =>
            composeScheduleTargetKey(target) === dependency
          )
        };
      }
      if (legacyKeys.has(dependency)) {
        const index = list.findIndex((target) =>
          `${target.nodeId}:${target.project}` === dependency
        );
        return {
          key: composeScheduleTargetKey(list[index]),
          index
        };
      }
      const separator = dependency.includes("::") ? "::" : ":";
      const splitIndex = dependency.indexOf(separator);
      if (splitIndex > 0 && splitIndex < dependency.length - separator.length) {
        const matched = matchByPair(
          dependency.slice(0, splitIndex),
          dependency.slice(splitIndex + separator.length)
        );
        if (matched) return matched;
      }
      return null;
    }
    if (rawDependency && typeof rawDependency === "object") {
      return matchByPair(
        rawDependency.nodeId ??
          rawDependency.id ??
          rawDependency.machineId,
        rawDependency.project
      );
    }
    return null;
  }

  function composeScheduleLockKeys(schedule) {
    return composeScheduleTargets(schedule).map((target) =>
      `${target.nodeId}:${target.project}`
    );
  }

  function composeScheduleIncludesNode(schedule, nodeId) {
    const normalized = String(nodeId || "");
    return Boolean(normalized) && composeScheduleTargets(schedule).some((target) =>
      target.nodeId === normalized
    );
  }

  function normalizeComposeScheduleTargets(body, existing = null, options = {}) {
    const existingTargets = existing ? composeScheduleTargets(existing) : [];
    let rawTargets;
    if (Array.isArray(body.targets)) {
      if (!body.targets.length) {
        throw composeScheduleError("至少需要一个 Compose 编排目标");
      }
      rawTargets = body.targets;
    } else if (existingTargets.length) {
      rawTargets = existingTargets.map((target) => ({ ...target }));
      if (body.project !== undefined ||
          body.configFiles !== undefined ||
          body.files !== undefined) {
        rawTargets[0] = {
          ...rawTargets[0],
          project: body.project ?? rawTargets[0].project,
          configFiles: body.configFiles ?? body.files ?? rawTargets[0].configFiles
        };
      }
    } else {
      rawTargets = [{
        nodeId: body.nodeId ?? body.id ?? existing?.nodeId,
        project: body.project ?? existing?.project,
        configFiles: body.configFiles ?? body.files ?? existing?.configFiles
      }];
    }
    if (rawTargets.length > COMPOSE_SCHEDULE_MAX_TARGETS) {
      throw composeScheduleError(
        `Compose 计划最多包含 ${COMPOSE_SCHEDULE_MAX_TARGETS} 个编排目标`
      );
    }
    const targets = [];
    const rawDependencyLists = [];
    const seen = new Set();
    for (const rawTarget of rawTargets) {
      if (!rawTarget || typeof rawTarget !== "object") {
        throw composeScheduleError("Compose 编排目标格式无效");
      }
      const rawNodeId = String(
        rawTarget.nodeId ?? rawTarget.id ?? rawTarget.machineId ?? ""
      ).trim();
      if (!rawNodeId || rawNodeId.length > 128 ||
          /[\u0000-\u001f\u007f]/.test(rawNodeId)) {
        throw composeScheduleError("请选择有效的编排目标节点");
      }
      const machine = findMachineByAnyId(rawNodeId);
      if (!machine) {
        throw composeScheduleError(`编排目标节点不存在：${rawNodeId}`);
      }
      let normalized;
      try {
        normalized = remoteSystem.normalizeComposeBatchItems([{
          project: rawTarget.project,
          configFiles: rawTarget.configFiles ?? rawTarget.files
        }])[0];
      } catch (error) {
        throw composeScheduleError(error?.message || "Compose 编排目标参数无效");
      }
      const nodeId = String(machine.id);
      const key = composeScheduleTargetKey({
        nodeId,
        project: normalized.project
      });
      if (seen.has(key)) {
        throw composeScheduleError(
          `编排目标不能重复：${normalized.project}`
        );
      }
      seen.add(key);
      targets.push({
        nodeId,
        project: normalized.project,
        configFiles: normalized.configFiles
      });
      const rawDependencies = rawTarget.dependsOn ?? rawTarget.dependencies ?? [];
      if (!Array.isArray(rawDependencies)) {
        throw composeScheduleError("编排目标依赖格式无效");
      }
      rawDependencyLists.push(rawDependencies);
    }
    for (let index = 0; index < targets.length; index += 1) {
      const dependencies = [];
      const dependencySet = new Set();
      for (const rawDependency of rawDependencyLists[index]) {
        const dependencyLabel = typeof rawDependency === "string"
          ? rawDependency.trim()
          : rawDependency && typeof rawDependency === "object"
            ? `${String(
                rawDependency.nodeId ??
                rawDependency.id ??
                rawDependency.machineId ??
                "?"
              ).trim() || "?"}:${String(rawDependency.project ?? "").trim() || "?"}`
            : "未知目标";
        const resolvedDependency = resolveComposeScheduleDependency(
          rawDependency,
          targets,
          {
            resolveNodeId(rawNodeId) {
              const machine = findMachineByAnyId(rawNodeId);
              return machine ? String(machine.id) : rawNodeId;
            }
          }
        );
        if (!resolvedDependency) {
          throw composeScheduleError(
            `编排目标依赖不存在：${dependencyLabel || "未知目标"}`
          );
        }
        if (resolvedDependency.index === index) {
          throw composeScheduleError("编排目标不能依赖自身");
        }
        if (!dependencySet.has(resolvedDependency.key)) {
          dependencySet.add(resolvedDependency.key);
          dependencies.push(resolvedDependency.key);
        }
      }
      targets[index].dependsOn = dependencies;
    }
    const ordered = topologicalComposeTargetOrder(targets);
    if (!ordered.ok) {
      throw composeScheduleError(
        ordered.error === "cycle"
          ? "编排目标依赖存在循环"
          : "编排目标依赖无效"
      );
    }
    const sortedTargets = ordered.order.map((index) => targets[index]);
    if (options.contextNodeId &&
        !sortedTargets.some((target) =>
          target.nodeId === String(options.contextNodeId))) {
      throw composeScheduleError("当前节点必须包含在编排目标中");
    }
    return sortedTargets;
  }

  function normalizeComposeScheduleInput(body, existing = null, options = {}) {
    if (options.requireProject &&
        body.project === undefined &&
        !Array.isArray(body.targets) &&
        !existing) {
      throw composeScheduleError("请选择现有 Compose 项目");
    }
    const targets = normalizeComposeScheduleTargets(body, existing, {
      contextNodeId: options.contextNodeId
    });
    let action;
    try {
      action = remoteSystem.normalizeComposeBatchAction(body.action ?? existing?.action);
    } catch (error) {
      throw composeScheduleError(error?.message || "Compose 计划任务参数无效");
    }
    const failurePolicy = normalizeComposeScheduleFailurePolicy(
      body.failurePolicy ?? existing?.failurePolicy,
      "stop"
    );
    const intervalMinutes = normalizeComposeScheduleInterval(
      body.intervalMinutes ?? existing?.intervalMinutes
    );
    const retriesRaw = body.maxRetries ?? body.retries ??
      (existing ? existing.maxRetries : 0);
    const maxRetries = normalizeComposeScheduleRetries(retriesRaw);
    const enabled = normalizeComposeScheduleEnabled(
      body.enabled,
      existing ? existing.enabled : true
    );
    const first = targets[0];
    return {
      name: normalizeComposeScheduleName(body.name ?? existing?.name, first.project),
      targets,
      nodeId: first.nodeId,
      project: first.project,
      configFiles: [...first.configFiles],
      action,
      intervalMinutes,
      maxRetries,
      enabled,
      failurePolicy
    };
  }

  function normalizeStoredComposeSchedule(schedule, now) {
    if (!schedule || typeof schedule !== "object" ||
        typeof schedule.id !== "string" ||
        !/^compose_schedule_[0-9a-f-]{36}$/.test(schedule.id)) {
      return null;
    }
    try {
      const rawTargets = Array.isArray(schedule.targets) && schedule.targets.length
        ? schedule.targets
        : [{
            nodeId: schedule.nodeId,
            project: schedule.project,
            configFiles: schedule.configFiles
          }];
      if (!rawTargets.length || rawTargets.length > COMPOSE_SCHEDULE_MAX_TARGETS) {
        return null;
      }
      const targets = [];
      const rawDependencyLists = [];
      const seen = new Set();
      for (const rawTarget of rawTargets) {
        if (!rawTarget || typeof rawTarget !== "object") return null;
        const nodeId = String(rawTarget.nodeId || "").trim();
        if (!nodeId ||
            nodeId.length > 128 ||
            /[\u0000-\u001f\u007f]/.test(nodeId)) {
          return null;
        }
        const normalized = remoteSystem.normalizeComposeBatchItems([{
          project: rawTarget.project,
          configFiles: rawTarget.configFiles ?? rawTarget.files
        }])[0];
        const key = composeScheduleTargetKey({
          nodeId,
          project: normalized.project
        });
        if (seen.has(key)) continue;
        seen.add(key);
        targets.push({
          nodeId,
          project: normalized.project,
          configFiles: normalized.configFiles,
          dependsOn: []
        });
        rawDependencyLists.push(
          rawTarget.dependsOn ?? rawTarget.dependencies
        );
      }
      if (!targets.length) return null;
      for (let index = 0; index < targets.length; index += 1) {
        const rawDependencies = rawDependencyLists[index];
        if (!Array.isArray(rawDependencies)) continue;
        const dependencies = [];
        const dependencySet = new Set();
        for (const rawDependency of rawDependencies) {
          const resolvedDependency = resolveComposeScheduleDependency(
            rawDependency,
            targets,
            {
              resolveNodeId(rawNodeId) {
                const machine = findMachineByAnyId(rawNodeId);
                return machine ? String(machine.id) : rawNodeId;
              }
            }
          );
          if (!resolvedDependency ||
              resolvedDependency.index === index ||
              dependencySet.has(resolvedDependency.key)) {
            continue;
          }
          dependencySet.add(resolvedDependency.key);
          dependencies.push(resolvedDependency.key);
        }
        targets[index].dependsOn = dependencies;
      }
      const ordered = topologicalComposeTargetOrder(targets);
      if (!ordered.ok) return null;
      const sortedTargets = ordered.order.map((index) => targets[index]);
      const action = remoteSystem.normalizeComposeBatchAction(schedule.action);
      const intervalMinutes = Number(schedule.intervalMinutes);
      if (!Number.isInteger(intervalMinutes) ||
          intervalMinutes < COMPOSE_SCHEDULE_MIN_MINUTES ||
          intervalMinutes > COMPOSE_SCHEDULE_MAX_MINUTES) {
        return null;
      }
      const rawRetries = Number(schedule.maxRetries);
      if (!Number.isInteger(rawRetries) ||
          rawRetries < 0 ||
          rawRetries > COMPOSE_SCHEDULE_MAX_RETRIES) {
        return null;
      }
      const name = String(schedule.name || "").trim();
      if (!name ||
          name.length > 80 ||
          /[\u0000-\u001f\u007f]/.test(name)) {
        return null;
      }
      const enabled = typeof schedule.enabled === "boolean"
        ? schedule.enabled
        : schedule.enabled === undefined
          ? true
          : null;
      if (enabled === null) return null;
      const failurePolicy = ["stop", "continue"].includes(schedule.failurePolicy)
        ? schedule.failurePolicy
        : "stop";
      const lastRunAt = Number(schedule.lastRunAt) > 0 ? Number(schedule.lastRunAt) : null;
      const rawNextRunAt = Number(schedule.nextRunAt);
      const createdAt = Number(schedule.createdAt) > 0 ? Number(schedule.createdAt) : now;
      const first = sortedTargets[0];
      return {
        name,
        targets: sortedTargets,
        nodeId: first.nodeId,
        project: first.project,
        configFiles: [...first.configFiles],
        action,
        intervalMinutes,
        maxRetries: rawRetries,
        enabled,
        failurePolicy,
        id: schedule.id,
        lastRunAt,
        nextRunAt: enabled
          ? Number.isFinite(rawNextRunAt) && rawNextRunAt > 0
            ? rawNextRunAt
            : now + intervalMinutes * 60_000
          : null,
        lastStatus: ["success", "failed"].includes(schedule.lastStatus)
          ? schedule.lastStatus
          : "",
        lastError: String(schedule.lastError || "").slice(0, COMPOSE_SCHEDULE_OUTPUT_LIMIT),
        lastDurationMs: Number(schedule.lastDurationMs) > 0
          ? Number(schedule.lastDurationMs)
          : 0,
        createdAt,
        updatedAt: Number(schedule.updatedAt) > 0 ? Number(schedule.updatedAt) : createdAt
      };
    } catch {
      return null;
    }
  }

  function normalizeStoredComposeScheduleHistoryEntry(entry, now) {
    if (!entry || typeof entry !== "object" ||
        typeof entry.id !== "string" ||
        !/^compose_history_[0-9a-f-]{36}$/.test(entry.id) ||
        typeof entry.scheduleId !== "string" ||
        !/^compose_schedule_[0-9a-f-]{36}$/.test(entry.scheduleId)) {
      return null;
    }
    try {
      const rawResults = Array.isArray(entry.targets) && entry.targets.length
        ? entry.targets
        : (Array.isArray(entry.results) && entry.results.length
          ? entry.results
          : []);
      let project = "";
      let configFiles = [];
      try {
        const normalized = remoteSystem.normalizeComposeBatchItems([{
          project: entry.project,
          configFiles: entry.configFiles
        }])[0];
        project = normalized.project;
        configFiles = normalized.configFiles;
      } catch {
        project = String(entry.project || "").slice(0, 64);
        configFiles = Array.isArray(entry.configFiles)
          ? entry.configFiles.map(String).slice(0, 16)
          : [];
      }
      const action = ["start", "stop", "restart", "up", "pull", "build", "recreate"]
        .includes(String(entry.action || ""))
        ? String(entry.action)
        : "restart";
      const rawAttempts = Number(entry.attempts);
      if (!Number.isInteger(rawAttempts) || rawAttempts < 0) return null;
      const startedAt = Number(entry.startedAt) > 0 ? Number(entry.startedAt) : now;
      const finishedAt = Number(entry.finishedAt) > 0 ? Number(entry.finishedAt) : startedAt;
      const topNodeId = typeof entry.nodeId === "string" && entry.nodeId
        ? entry.nodeId
        : String(rawResults[0]?.nodeId || "");
      if (!topNodeId) return null;
      const results = [];
      for (const rawResult of rawResults.slice(0, COMPOSE_SCHEDULE_MAX_TARGETS)) {
        if (!rawResult || typeof rawResult !== "object") continue;
        const nodeId = String(rawResult.nodeId || "").trim();
        if (!nodeId || nodeId.length > 128) continue;
        let targetProject = String(rawResult.project || "").slice(0, 64);
        let targetFiles = Array.isArray(rawResult.configFiles)
          ? rawResult.configFiles.map(String).filter(Boolean).slice(0, 16)
          : [];
        try {
          const normalized = remoteSystem.normalizeComposeBatchItems([{
            project: rawResult.project,
            configFiles: rawResult.configFiles
          }])[0];
          targetProject = normalized.project;
          targetFiles = normalized.configFiles;
        } catch {
          // Keep bounded fallback values for historical entries.
        }
        const targetAttempts = Number(rawResult.attempts);
        results.push({
          nodeId,
          nodeName: String(rawResult.nodeName || "").slice(0, 80),
          project: targetProject,
          configFiles: targetFiles,
          status: ["success", "failed", "skipped"].includes(rawResult.status)
            ? rawResult.status
            : "failed",
          attempts: Number.isInteger(targetAttempts) && targetAttempts >= 0
            ? targetAttempts
            : 0,
          durationMs: Number(rawResult.durationMs) > 0
            ? Number(rawResult.durationMs)
            : 0,
          error: String(rawResult.error || "").slice(0, COMPOSE_SCHEDULE_OUTPUT_LIMIT),
          outputSummary: String(rawResult.outputSummary || "").slice(
            0,
            COMPOSE_SCHEDULE_OUTPUT_LIMIT
          )
        });
      }
      if (!results.length) {
        results.push({
          nodeId: topNodeId,
          nodeName: "",
          project,
          configFiles,
          status: entry.status === "success" ? "success" : "failed",
          attempts: rawAttempts,
          durationMs: Number(entry.durationMs) > 0 ? Number(entry.durationMs) : 0,
          error: String(entry.error || "").slice(0, COMPOSE_SCHEDULE_OUTPUT_LIMIT),
          outputSummary: String(entry.outputSummary || "").slice(
            0,
            COMPOSE_SCHEDULE_OUTPUT_LIMIT
          )
        });
      }
      const succeededCount = results.filter((item) => item.status === "success").length;
      const failedCount = results.filter((item) => item.status === "failed").length;
      const skippedCount = results.filter((item) => item.status === "skipped").length;
      return {
        id: entry.id,
        scheduleId: entry.scheduleId,
        scheduleName: String(entry.scheduleName || "").slice(0, 80),
        nodeId: topNodeId,
        project,
        configFiles,
        action,
        trigger: entry.trigger === "schedule" ? "schedule" : "manual",
        status: entry.status === "success" ? "success" : "failed",
        attempts: rawAttempts,
        durationMs: Number(entry.durationMs) > 0 ? Number(entry.durationMs) : 0,
        error: String(entry.error || "").slice(0, COMPOSE_SCHEDULE_OUTPUT_LIMIT),
        outputSummary: String(entry.outputSummary || "").slice(0, COMPOSE_SCHEDULE_OUTPUT_LIMIT),
        startedAt,
        finishedAt,
        targets: results,
        targetCount: results.length,
        succeededCount,
        failedCount,
        skippedCount
      };
    } catch {
      return null;
    }
  }

  function publicComposeSchedule(schedule) {
    if (!schedule) return schedule;
    const targets = composeScheduleTargets(schedule).map((target) => ({
      nodeId: target.nodeId,
      nodeName: String(findMachineByAnyId(target.nodeId)?.name || ""),
      project: target.project,
      configFiles: [...target.configFiles],
      dependsOn: [...target.dependsOn]
    }));
    const primary = targets[0] || {
      nodeId: schedule.nodeId,
      project: schedule.project,
      configFiles: [...(schedule.configFiles || [])]
    };
    const running = activeComposeScheduleRuns.has(schedule.id) ||
      targets.some((target) =>
        activeComposeProjectLocks.has(`${target.nodeId}:${target.project}`)
      );
    return {
      id: schedule.id,
      nodeId: primary.nodeId,
      name: schedule.name,
      project: primary.project,
      configFiles: [...primary.configFiles],
      targets,
      targetCount: targets.length,
      failurePolicy: schedule.failurePolicy === "continue" ? "continue" : "stop",
      action: schedule.action,
      intervalMinutes: schedule.intervalMinutes,
      maxRetries: schedule.maxRetries,
      enabled: schedule.enabled === true,
      running,
      lastRunAt: schedule.lastRunAt || null,
      nextRunAt: schedule.nextRunAt || null,
      lastStatus: schedule.lastStatus || "",
      lastError: schedule.lastError || "",
      lastDurationMs: schedule.lastDurationMs || 0,
      createdAt: schedule.createdAt,
      updatedAt: schedule.updatedAt
    };
  }

  function nonNegativeCount(value) {
    const numeric = Number(value);
    return Number.isFinite(numeric) && numeric > 0 ? Math.trunc(numeric) : 0;
  }

  function normalizeRouteCompareSnapshot(snapshot, now = Date.now()) {
    if (!snapshot || typeof snapshot !== "object") return null;
    const id = String(snapshot.id || "").trim();
    if (!/^route_compare_[0-9a-f-]{36}$/.test(id)) return null;
    const normalizedIds = routeCompare.normalizeCompareNodeIds(snapshot.nodeIds);
    if (!normalizedIds.ok) return null;
    const nodes = (Array.isArray(snapshot.nodes) ? snapshot.nodes : [])
      .slice(0, 8)
      .map((node) => ({
        nodeId: String(node?.nodeId || "").trim(),
        name: String(node?.name || "").slice(0, 128),
        status: String(node?.status || "").slice(0, 24),
        ok: node?.ok !== false,
        backend: String(node?.backend || "").slice(0, 40),
        error: String(node?.error || "").slice(0, 300),
        routeCount: nonNegativeCount(node?.routeCount),
        vlanCount: nonNegativeCount(node?.vlanCount)
      }))
      .filter((node) => node.nodeId);
    const rawSummary = snapshot.summary && typeof snapshot.summary === "object"
      ? snapshot.summary
      : {};
    const summary = routeCompare.comparisonSummary({
      activeCount: rawSummary.activeCount,
      comparable: rawSummary.comparable,
      truncated: rawSummary.truncated,
      routes: rawSummary.routes,
      vlans: rawSummary.vlans
    });
    const routeKeys = (Array.isArray(snapshot.routeKeys) ? snapshot.routeKeys : [])
      .map((key) => String(key || ""))
      .filter(Boolean)
      .slice(0, ROUTE_COMPARE_KEYS_LIMIT);
    const vlanKeys = (Array.isArray(snapshot.vlanKeys) ? snapshot.vlanKeys : [])
      .map((key) => String(key || ""))
      .filter(Boolean)
      .slice(0, ROUTE_COMPARE_KEYS_LIMIT);
    const rawDelta = snapshot.delta && typeof snapshot.delta === "object"
      ? snapshot.delta
      : {};
    const delta = {
      addedRoutes: nonNegativeCount(rawDelta.addedRoutes),
      removedRoutes: nonNegativeCount(rawDelta.removedRoutes),
      addedVlans: nonNegativeCount(rawDelta.addedVlans),
      removedVlans: nonNegativeCount(rawDelta.removedVlans)
    };
    delta.changed = delta.addedRoutes + delta.removedRoutes +
      delta.addedVlans + delta.removedVlans > 0;
    return {
      id,
      createdAt: Number(snapshot.createdAt) > 0 ? Number(snapshot.createdAt) : now,
      nodeIds: normalizedIds.ids.slice().sort(),
      nodes,
      summary,
      routeKeys,
      vlanKeys,
      signature: String(snapshot.signature || "").slice(0, 128),
      delta
    };
  }

  function publicRouteCompareSnapshot(snapshot) {
    if (!snapshot) return null;
    return {
      id: snapshot.id,
      createdAt: snapshot.createdAt,
      nodeIds: [...snapshot.nodeIds],
      nodes: clone(snapshot.nodes),
      summary: clone(snapshot.summary),
      delta: { ...snapshot.delta },
      signature: snapshot.signature
    };
  }

  function routeCompareSnapshotSelectionKey(nodeIds) {
    return [...new Set((Array.isArray(nodeIds) ? nodeIds : []).map(String))]
      .sort()
      .join("|");
  }

  function latestRouteCompareSnapshotForNodes(nodeIds) {
    const key = routeCompareSnapshotSelectionKey(nodeIds);
    if (!key) return null;
    return (Array.isArray(state.routeCompareSnapshots)
      ? state.routeCompareSnapshots
      : [])
      .filter((snapshot) =>
        routeCompareSnapshotSelectionKey(snapshot.nodeIds) === key
      )
      .slice()
      .sort((left, right) => right.createdAt - left.createdAt)[0] || null;
  }

  function createRouteCompareSnapshotFromResult(result, nodeIds, delta) {
    const keys = routeCompare.comparisonKeySets(result);
    const sortedNodeIds = [...nodeIds].sort();
    const routeKeys = keys.routeKeys.slice(0, ROUTE_COMPARE_KEYS_LIMIT);
    const vlanKeys = keys.vlanKeys.slice(0, ROUTE_COMPARE_KEYS_LIMIT);
    const signature = crypto.createHash("sha256")
      .update(JSON.stringify({
        nodeIds: sortedNodeIds,
        routeKeys: [...routeKeys].sort(),
        vlanKeys: [...vlanKeys].sort()
      }))
      .digest("hex");
    const createdAt = Date.now();
    return normalizeRouteCompareSnapshot({
      id: createId("route_compare"),
      createdAt,
      nodeIds: sortedNodeIds,
      nodes: result.nodes,
      summary: routeCompare.comparisonSummary(result),
      routeKeys,
      vlanKeys,
      signature,
      delta
    }, createdAt);
  }

  function findComposeSchedule(id) {
    const normalized = normalizeComposeScheduleId(id);
    return state.composeSchedules.find((schedule) => schedule.id === normalized) || null;
  }

  function requireComposeScheduleNode(body) {
    const nodeId = String(body.id || body.nodeId || body.machineId || "").trim();
    if (!nodeId) throw composeScheduleError("节点不存在", 404);
    const machine = findMachineByAnyId(nodeId);
    if (!machine) throw composeScheduleError("节点不存在", 404);
    return { machine, nodeId: String(machine.id) };
  }

  function requireComposeScheduleConfirmation(body, message) {
    if (body.confirm !== true) {
      throw composeScheduleError(message, 400);
    }
  }

  function nextComposeScheduleRunAt(schedule, from = Date.now()) {
    return from + schedule.intervalMinutes * 60_000;
  }

  function createComposeScheduleRecord(normalized, now = Date.now()) {
    return {
      id: createId("compose_schedule"),
      ...normalized,
      lastRunAt: null,
      nextRunAt: normalized.enabled
        ? nextComposeScheduleRunAt(normalized, now)
        : null,
      lastStatus: "",
      lastError: "",
      lastDurationMs: 0,
      createdAt: now,
      updatedAt: now
    };
  }

  function composeScheduleContentSignature(schedule) {
    return JSON.stringify({
      name: String(schedule?.name ?? "").trim(),
      action: String(schedule?.action ?? ""),
      intervalMinutes: Number(schedule?.intervalMinutes),
      maxRetries: Number(schedule?.maxRetries),
      enabled: schedule?.enabled === true,
      failurePolicy: schedule?.failurePolicy === "continue" ? "continue" : "stop",
      targets: composeScheduleTargets(schedule).map((target) => ({
        nodeId: target.nodeId,
        project: target.project,
        configFiles: [...target.configFiles],
        dependsOn: [...target.dependsOn]
      }))
    });
  }

  function parseComposeScheduleImportPayload(body) {
    const rawInput = [body.template, body.templates, body.content]
      .find((value) => value !== undefined && value !== null);
    if (rawInput === undefined) {
      throw composeScheduleError("缺少 Compose 计划导入内容");
    }
    let parsed = rawInput;
    if (typeof rawInput === "string") {
      const text = rawInput.replace(/^\uFEFF/, "").trim();
      if (!text) throw composeScheduleError("Compose 计划导入内容不能为空");
      try {
        parsed = JSON.parse(text);
      } catch {
        throw composeScheduleError("Compose 计划导入内容不是有效 JSON");
      }
    }
    let items;
    if (Array.isArray(parsed)) {
      items = parsed;
    } else if (parsed && typeof parsed === "object") {
      if (Object.prototype.hasOwnProperty.call(parsed, "schedules")) {
        if (!Array.isArray(parsed.schedules)) {
          throw composeScheduleError("Compose 计划导入格式无效");
        }
        items = parsed.schedules;
      } else {
        items = [parsed];
      }
    } else {
      throw composeScheduleError("Compose 计划导入格式无效");
    }
    return items;
  }

  function normalizeComposeScheduleImportItems(items, nodeId) {
    return items.map((item, index) => {
      if (!item || typeof item !== "object" || Array.isArray(item)) {
        throw composeScheduleError(`第 ${index + 1} 个 Compose 计划任务格式无效`);
      }
      const input = { ...item };
      for (const key of [
        "id",
        "createdAt",
        "updatedAt",
        "lastRunAt",
        "nextRunAt",
        "lastStatus",
        "lastError",
        "lastDurationMs"
      ]) {
        delete input[key];
      }
      try {
        return normalizeComposeScheduleInput(input, null, {
          requireProject: true,
          contextNodeId: nodeId
        });
      } catch (error) {
        throw composeScheduleError(
          `第 ${index + 1} 个 Compose 计划任务无效：${error?.message || "参数无效"}`
        );
      }
    });
  }

  function outputSummaryForComposeSchedule(result) {
    const text = [
      result?.stdout || "",
      result?.stderr || ""
    ].filter(Boolean).join("\n").trim();
    return text.length > COMPOSE_SCHEDULE_OUTPUT_LIMIT
      ? `${text.slice(0, COMPOSE_SCHEDULE_OUTPUT_LIMIT)}…`
      : text;
  }

  function appendComposeScheduleHistory(entry) {
    state.composeScheduleHistory = Array.isArray(state.composeScheduleHistory)
      ? state.composeScheduleHistory
      : [];
    state.composeScheduleHistory.unshift(entry);
    if (state.composeScheduleHistory.length > COMPOSE_SCHEDULE_HISTORY_LIMIT) {
      state.composeScheduleHistory = state.composeScheduleHistory.slice(
        0,
        COMPOSE_SCHEDULE_HISTORY_LIMIT
      );
    }
  }

  function composeScheduleMachineExecutable(machine) {
    if (!machine) return false;
    const status = machineStatusState(machine);
    const hasCredentials = Boolean(
      machine.authValue ||
      machine.authValueEnc ||
      machine.keyPath ||
      machine.keyPass ||
      machine.keyPassEnc ||
      machine.ip
    );
    if (!hasCredentials) return false;
    if (composeScheduleOptions.allowUnchecked !== true && status !== "online") {
      return false;
    }
    return status !== "offline";
  }

  function composeScheduleTargetPreflight(target, trigger) {
    const machine = findMachineByAnyId(target.nodeId);
    if (!machine) {
      return { ok: false, machine: null, error: "节点不存在" };
    }
    if (composeScheduleMachineExecutable(machine)) {
      return { ok: true, machine, error: "" };
    }
    const status = machineStatusState(machine);
    const error = status === "offline"
      ? (trigger === "schedule"
          ? "节点离线，已跳过本次计划"
          : "节点离线，无法执行本次操作")
      : (trigger === "schedule"
          ? "节点尚未确认在线，已跳过本次计划"
          : "节点尚未确认在线，无法执行本次操作");
    return { ok: false, machine, error };
  }

  async function runComposeSchedule(schedule, trigger = "manual") {
    if (!schedule) throw composeScheduleError("Compose 计划任务不存在", 404);
    const targets = composeScheduleTargets(schedule);
    if (!targets.length) {
      throw composeScheduleError("Compose 计划没有编排目标", 400);
    }
    const lockKeys = [...new Set(composeScheduleLockKeys(schedule))];
    if (activeComposeScheduleRuns.has(schedule.id) ||
        lockKeys.some((key) => activeComposeProjectLocks.has(key))) {
      throw composeScheduleError("该 Compose 计划或项目正在执行，请稍后重试", 409);
    }
    if (targets.length === 1 && !findMachineByAnyId(targets[0].nodeId)) {
      throw composeScheduleError("节点不存在", 404);
    }
    const failurePolicy = schedule.failurePolicy === "continue" ? "continue" : "stop";
    const preflight = targets.map((target) =>
      composeScheduleTargetPreflight(target, trigger)
    );
    const firstPreflightFailure = preflight.findIndex((item) => !item.ok);
    const results = targets.map((target, index) => {
      const state = preflight[index];
      const base = {
        nodeId: target.nodeId,
        nodeName: String(state.machine?.name || ""),
        project: target.project,
        configFiles: [...target.configFiles],
        status: "pending",
        attempts: 0,
        durationMs: 0,
        error: "",
        outputSummary: ""
      };
      if (state.ok) return base;
      if (failurePolicy === "stop") {
        return {
          ...base,
          status: index === firstPreflightFailure ? "failed" : "skipped",
          error: index === firstPreflightFailure
            ? state.error
            : (index < firstPreflightFailure
                ? "前置目标检查失败，已跳过"
                : "前序目标失败，已跳过")
        };
      }
      return { ...base, status: "failed", error: state.error };
    });
    const resultIndexByKey = new Map(
      targets.map((target, index) => [composeScheduleTargetKey(target), index])
    );
    const startedAt = Date.now();
    let totalAttempts = 0;
    const hasPending = results.some((item) => item.status === "pending");
    if (hasPending) {
      activeComposeScheduleRuns.add(schedule.id);
      for (const key of lockKeys) activeComposeProjectLocks.add(key);
      let stopRuntime = false;
      try {
        for (let index = 0; index < results.length; index += 1) {
          const entry = results[index];
          if (entry.status === "failed" && failurePolicy === "stop") {
            if (stopRuntime) {
              entry.status = "skipped";
              entry.error = "前序目标失败，已跳过";
            }
            stopRuntime = true;
            continue;
          }
          if (entry.status !== "pending") continue;
          const target = targets[index];
          const dependenciesSucceeded = target.dependsOn.every((dependencyKey) => {
            const dependencyIndex = resultIndexByKey.get(dependencyKey);
            return dependencyIndex !== undefined &&
              results[dependencyIndex]?.status === "success";
          });
          if (!dependenciesSucceeded) {
            entry.status = "skipped";
            entry.error = "依赖目标未成功，已跳过";
            entry.attempts = 0;
            entry.durationMs = 0;
            continue;
          }
          if (stopRuntime) {
            entry.status = "skipped";
            entry.error = "前序目标失败，已跳过";
            continue;
          }
          const machine = preflight[index].machine;
          const maxAttempts = schedule.maxRetries + 1;
          const targetStartedAt = Date.now();
          let attempts = 0;
          let lastError = "";
          let targetOutput = "";
          let succeeded = false;
          for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
            if (closed) {
              lastError = "本地服务已关闭，执行已中止";
              break;
            }
            attempts = attempt;
            try {
              const built = remoteSystem.buildComposeActionCommand({
                project: target.project,
                configFiles: target.configFiles,
                action: schedule.action
              });
              const result = await runSystemPrivileged(
                machine,
                built.command,
                180000
              );
              targetOutput = outputSummaryForComposeSchedule(result);
              if (result?.ok) {
                succeeded = true;
                lastError = "";
                break;
              }
              lastError = result?.error ||
                commandResultError(result, "Compose 操作失败") ||
                "Compose 操作失败";
            } catch (error) {
              lastError = error?.message || String(error) || "Compose 操作失败";
            }
            if (attempt < maxAttempts && !closed) {
              await new Promise((resolve) => setTimeout(resolve, 10));
            }
          }
          entry.status = succeeded ? "success" : "failed";
          entry.attempts = attempts;
          entry.durationMs = Math.max(0, Date.now() - targetStartedAt);
          entry.error = succeeded
            ? ""
            : String(lastError || "Compose 操作失败").slice(
                0,
                COMPOSE_SCHEDULE_OUTPUT_LIMIT
              );
          entry.outputSummary = targetOutput;
          totalAttempts += attempts;
          if (!succeeded && failurePolicy === "stop") stopRuntime = true;
        }
      } finally {
        activeComposeScheduleRuns.delete(schedule.id);
        for (const key of lockKeys) activeComposeProjectLocks.delete(key);
      }
    }
    const finishedAt = Date.now();
    const executed = results.some((item) => item.attempts > 0);
    const durationMs = executed ? Math.max(0, finishedAt - startedAt) : 0;
    const succeeded = results.every((item) => item.status === "success");
    const firstFailure = results.find((item) => item.status === "failed");
    const firstSkipped = results.find((item) => item.status === "skipped");
    const lastError = succeeded
      ? ""
      : String(
          firstFailure?.error ||
          firstSkipped?.error ||
          "Compose 操作失败"
        ).slice(0, COMPOSE_SCHEDULE_OUTPUT_LIMIT);
    const lastOutput = results.length === 1
      ? String(results[0].outputSummary || "").slice(0, COMPOSE_SCHEDULE_OUTPUT_LIMIT)
      : results.map((item) => {
          const heading = `[${item.nodeName || item.nodeId}/${item.project}] ${item.status}` +
            (item.attempts ? ` · ${item.attempts} attempt(s)` : "");
          return `${heading}${item.outputSummary ? `\n${item.outputSummary}` : ""}`;
        }).join("\n").slice(0, COMPOSE_SCHEDULE_OUTPUT_LIMIT);
    const firstTarget = targets[0];
    const succeededCount = results.filter((item) => item.status === "success").length;
    const failedCount = results.filter((item) => item.status === "failed").length;
    const skippedCount = results.filter((item) => item.status === "skipped").length;
    schedule.lastRunAt = finishedAt;
    schedule.lastStatus = succeeded ? "success" : "failed";
    schedule.lastError = lastError;
    schedule.lastDurationMs = durationMs;
    schedule.nextRunAt = schedule.enabled
      ? nextComposeScheduleRunAt(schedule, finishedAt)
      : null;
    schedule.updatedAt = finishedAt;
    const history = {
      id: createId("compose_history"),
      scheduleId: schedule.id,
      scheduleName: schedule.name,
      nodeId: firstTarget.nodeId,
      project: firstTarget.project,
      configFiles: [...firstTarget.configFiles],
      action: schedule.action,
      trigger,
      status: succeeded ? "success" : "failed",
      attempts: totalAttempts,
      durationMs,
      error: lastError,
      outputSummary: lastOutput,
      startedAt,
      finishedAt,
      targets: results.map((item) => ({
        ...item,
        configFiles: [...item.configFiles]
      })),
      targetCount: results.length,
      succeededCount,
      failedCount,
      skippedCount
    };
    appendComposeScheduleHistory(history);
    persist();
    return {
      ok: succeeded,
      scheduleId: schedule.id,
      historyId: history.id,
      status: succeeded ? "success" : "failed",
      durationMs,
      attempts: totalAttempts,
      error: lastError,
      outputSummary: lastOutput,
      targets: history.targets,
      targetCount: history.targetCount,
      succeededCount,
      failedCount,
      skippedCount,
      schedule: publicComposeSchedule(schedule)
    };
  }

  async function runComposeScheduleForTest(scheduleId, trigger = "manual") {
    const id = normalizeComposeScheduleId(scheduleId);
    const schedule = state.composeSchedules.find((item) => item.id === id);
    if (!schedule) throw composeScheduleError("Compose 计划任务不存在", 404);
    return runComposeSchedule(schedule, trigger === "schedule" ? "schedule" : "manual");
  }

  function setComposeScheduleDueForTest(scheduleId, nextRunAt) {
    const id = normalizeComposeScheduleId(scheduleId);
    const schedule = state.composeSchedules.find((item) => item.id === id);
    if (!schedule) throw composeScheduleError("Compose 计划任务不存在", 404);
    schedule.nextRunAt = Number(nextRunAt);
    schedule.updatedAt = Date.now();
    persist();
    return publicComposeSchedule(schedule);
  }

  async function runDueComposeSchedules(now = Date.now()) {
    if (closed || composeScheduleTickRunning) return;
    composeScheduleTickRunning = true;
    try {
      const due = state.composeSchedules
        .filter((schedule) =>
          schedule.enabled === true &&
          Number.isFinite(Number(schedule.nextRunAt)) &&
          Number(schedule.nextRunAt) <= now &&
          !activeComposeScheduleRuns.has(schedule.id)
        )
        .slice(0, COMPOSE_SCHEDULE_LIMIT);
      await Promise.all(due.map(async (schedule) => {
        if (closed) return;
        const locked = composeScheduleLockKeys(schedule).some((lockKey) =>
          activeComposeProjectLocks.has(lockKey)
        );
        if (locked) {
          schedule.nextRunAt = nextComposeScheduleRunAt(schedule, now);
          schedule.updatedAt = Date.now();
          persist();
          return;
        }
        try {
          await runComposeSchedule(schedule, "schedule");
        } catch {
          // runComposeSchedule records failures; swallowing here keeps the
          // scheduler alive for the next tick and other plans.
        }
      }));
    } finally {
      composeScheduleTickRunning = false;
    }
  }

  function startComposeScheduleScheduler() {
    const intervalMs = Number.isFinite(Number(composeScheduleOptions.pollMs)) &&
      Number(composeScheduleOptions.pollMs) >= 25
      ? Number(composeScheduleOptions.pollMs)
      : COMPOSE_SCHEDULE_POLL_MS;
    if (composeScheduleOptions.autoStart === false) return;
    if (composeScheduleTimer) return;
    composeScheduleTimer = setInterval(() => {
      void runDueComposeSchedules();
    }, intervalMs);
    composeScheduleTimer.unref?.();
    void runDueComposeSchedules();
  }

  function stopComposeScheduleScheduler() {
    if (composeScheduleTimer) {
      clearInterval(composeScheduleTimer);
      composeScheduleTimer = null;
    }
  }

  async function handleComposeSchedules(route, body) {
    if (!route.startsWith("/node/system/composeSchedules/")) return null;
    try {
      const action = route.slice("/node/system/composeSchedules/".length);
      if (![
        "list",
        "create",
        "update",
        "toggle",
        "delete",
        "runNow",
        "history",
        "export",
        "import"
      ].includes(action)) {
        return response(null, 404, "Compose 计划任务接口不存在");
      }
      if (action === "list") {
        const { machine, nodeId } = requireComposeScheduleNode(body);
        return response({
          schedules: state.composeSchedules
            .filter((schedule) => composeScheduleIncludesNode(schedule, nodeId))
            .map(publicComposeSchedule),
          retentionLimit: COMPOSE_SCHEDULE_HISTORY_LIMIT,
          machineId: machine.id
        });
      }

      if (action === "create") {
        requireComposeScheduleConfirmation(body, "创建 Compose 计划任务需要显式确认");
        const { machine, nodeId } = requireComposeScheduleNode(body);
        if (state.composeSchedules.length >= COMPOSE_SCHEDULE_LIMIT) {
          return response(null, 409, `Compose 计划任务最多 ${COMPOSE_SCHEDULE_LIMIT} 个`);
        }
        const normalized = normalizeComposeScheduleInput(body, null, {
          requireProject: true,
          contextNodeId: nodeId
        });
        const now = Date.now();
        const schedule = createComposeScheduleRecord(normalized, now);
        state.composeSchedules.push(schedule);
        persist();
        return response({
          schedule: publicComposeSchedule(schedule),
          machineId: machine.id
        });
      }

      if (action === "import") {
        requireComposeScheduleConfirmation(body, "导入 Compose 计划任务需要显式确认");
        const { machine, nodeId } = requireComposeScheduleNode(body);
        const items = parseComposeScheduleImportPayload(body);
        const normalizedItems = normalizeComposeScheduleImportItems(items, nodeId);
        const allowDuplicates = body.allowDuplicates === true;
        const existingSignatures = new Set(
          state.composeSchedules.map(composeScheduleContentSignature)
        );
        const importedSignatures = new Set();
        const accepted = [];
        let skippedDuplicates = 0;
        for (const normalized of normalizedItems) {
          const signature = composeScheduleContentSignature(normalized);
          if (!allowDuplicates &&
              (existingSignatures.has(signature) ||
                importedSignatures.has(signature))) {
            skippedDuplicates += 1;
            continue;
          }
          importedSignatures.add(signature);
          accepted.push(normalized);
        }
        if (state.composeSchedules.length + accepted.length >
            COMPOSE_SCHEDULE_LIMIT) {
          throw composeScheduleError(
            `Compose 计划任务最多 ${COMPOSE_SCHEDULE_LIMIT} 个`,
            409
          );
        }
        const now = Date.now();
        const createdSchedules = accepted.map((normalized) =>
          createComposeScheduleRecord(normalized, now)
        );
        if (createdSchedules.length) {
          const previousSchedules = state.composeSchedules;
          state.composeSchedules = [
            ...previousSchedules,
            ...createdSchedules
          ];
          try {
            persist();
          } catch (error) {
            state.composeSchedules = previousSchedules;
            throw error;
          }
        }
        return response({
          ok: true,
          created: createdSchedules.map(publicComposeSchedule),
          skipped: skippedDuplicates,
          skippedDuplicates,
          count: createdSchedules.length,
          limit: COMPOSE_SCHEDULE_LIMIT,
          machineId: machine.id
        });
      }

      if (action === "update") {
        requireComposeScheduleConfirmation(body, "修改 Compose 计划任务需要显式确认");
        const { machine, nodeId } = requireComposeScheduleNode(body);
        const schedule = findComposeSchedule(body.scheduleId);
        if (!schedule || !composeScheduleIncludesNode(schedule, nodeId)) {
          return response(null, 404, "Compose 计划任务不存在");
        }
        const previousTargets = JSON.stringify(composeScheduleTargets(schedule));
        const normalized = normalizeComposeScheduleInput(body, schedule, {
          requireProject: true,
          contextNodeId: nodeId
        });
        const now = Date.now();
        const enabledChanged = normalized.enabled !== schedule.enabled;
        const timingChanged = normalized.intervalMinutes !== schedule.intervalMinutes;
        const targetsChanged = previousTargets !== JSON.stringify(normalized.targets);
        Object.assign(schedule, normalized, {
          updatedAt: now,
          nextRunAt: normalized.enabled &&
            (enabledChanged || timingChanged || targetsChanged)
            ? nextComposeScheduleRunAt(normalized, now)
            : normalized.enabled
              ? schedule.nextRunAt
              : null
        });
        persist();
        return response({
          schedule: publicComposeSchedule(schedule),
          machineId: machine.id
        });
      }

      if (action === "toggle") {
        requireComposeScheduleConfirmation(body, "切换 Compose 计划任务需要显式确认");
        const { machine, nodeId } = requireComposeScheduleNode(body);
        const schedule = findComposeSchedule(body.scheduleId);
        if (!schedule || !composeScheduleIncludesNode(schedule, nodeId)) {
          return response(null, 404, "Compose 计划任务不存在");
        }
        const enabled = normalizeComposeScheduleEnabled(body.enabled);
        if (enabled === schedule.enabled &&
            (enabled ? Number(schedule.nextRunAt) > 0 : schedule.nextRunAt === null)) {
          return response({
            schedule: publicComposeSchedule(schedule),
            machineId: machine.id
          });
        }
        const now = Date.now();
        schedule.enabled = enabled;
        schedule.nextRunAt = enabled
          ? nextComposeScheduleRunAt(schedule, now)
          : null;
        schedule.updatedAt = now;
        persist();
        return response({
          schedule: publicComposeSchedule(schedule),
          machineId: machine.id
        });
      }

      if (action === "delete") {
        requireComposeScheduleConfirmation(body, "删除 Compose 计划任务需要显式确认");
        const { machine, nodeId } = requireComposeScheduleNode(body);
        const schedule = findComposeSchedule(body.scheduleId);
        if (!schedule || !composeScheduleIncludesNode(schedule, nodeId)) {
          return response(null, 404, "Compose 计划任务不存在");
        }
        if (activeComposeScheduleRuns.has(schedule.id) ||
            composeScheduleLockKeys(schedule).some((key) =>
              activeComposeProjectLocks.has(key)
            )) {
          return response(null, 409, "该 Compose 计划任务正在执行，无法删除");
        }
        state.composeSchedules = state.composeSchedules
          .filter((item) => item.id !== schedule.id);
        state.composeScheduleHistory = state.composeScheduleHistory
          .filter((entry) => entry.scheduleId !== schedule.id);
        persist();
        return response({
          deleted: true,
          scheduleId: schedule.id,
          machineId: machine.id
        });
      }

      if (action === "runNow") {
        requireComposeScheduleConfirmation(body, "立即运行 Compose 计划任务需要显式确认");
        const { machine, nodeId } = requireComposeScheduleNode(body);
        const schedule = findComposeSchedule(body.scheduleId);
        if (!schedule || !composeScheduleIncludesNode(schedule, nodeId)) {
          return response(null, 404, "Compose 计划任务不存在");
        }
        const result = await runComposeSchedule(schedule, "manual");
        return response({
          ok: result.status === "success",
          scheduleId: schedule.id,
          historyId: result.historyId,
          status: result.status,
          durationMs: result.durationMs,
          attempts: result.attempts,
          error: result.error,
          outputSummary: result.outputSummary,
          targets: result.targets,
          targetCount: result.targetCount,
          succeededCount: result.succeededCount,
          failedCount: result.failedCount,
          skippedCount: result.skippedCount,
          history: state.composeScheduleHistory.find(
            (entry) => entry.id === result.historyId
          ) || null,
          schedule: publicComposeSchedule(schedule),
          machineId: machine.id
        });
      }

      if (action === "history") {
        const { machine, nodeId } = requireComposeScheduleNode(body);
        let scheduleId = "";
        if (body.scheduleId !== undefined && body.scheduleId !== null && body.scheduleId !== "") {
          const schedule = findComposeSchedule(body.scheduleId);
          if (!schedule || !composeScheduleIncludesNode(schedule, nodeId)) {
            return response(null, 404, "Compose 计划任务不存在");
          }
          scheduleId = schedule.id;
        }
        const rawLimit = body.limit === undefined || body.limit === null || body.limit === ""
          ? COMPOSE_SCHEDULE_HISTORY_LIMIT
          : Number(body.limit);
        if (!Number.isInteger(rawLimit) || rawLimit < 1 ||
            rawLimit > COMPOSE_SCHEDULE_HISTORY_LIMIT) {
          return response(null, 400, `历史条数必须是 1–${COMPOSE_SCHEDULE_HISTORY_LIMIT} 的整数`);
        }
        const matching = state.composeScheduleHistory.filter((entry) =>
          (entry.nodeId === nodeId ||
            (Array.isArray(entry.targets) &&
              entry.targets.some((target) => target.nodeId === nodeId))) &&
          (!scheduleId || entry.scheduleId === scheduleId)
        );
        return response({
          history: clone(matching.slice(0, rawLimit)),
          total: matching.length,
          retentionLimit: COMPOSE_SCHEDULE_HISTORY_LIMIT,
          scheduleId,
          machineId: machine.id
        });
      }

      if (action === "export") {
        const { machine, nodeId } = requireComposeScheduleNode(body);
        const formatInput = body.format === undefined || body.format === null || body.format === ""
          ? "json"
          : String(body.format).toLowerCase();
        if (!["json", "csv"].includes(formatInput)) {
          return response(null, 400, "计划导出格式必须是 json 或 csv");
        }
        const scopeInput = body.scope === undefined || body.scope === null || body.scope === ""
          ? "node"
          : String(body.scope).toLowerCase();
        if (!["node", "all"].includes(scopeInput)) {
          return response(null, 400, "计划导出范围必须是 node 或 all");
        }
        let selected = [];
        if (body.ids !== undefined && body.ids !== null) {
          if (!Array.isArray(body.ids) ||
              !body.ids.length ||
              body.ids.length > COMPOSE_SCHEDULE_LIMIT) {
            return response(null, 400, `导出计划数量必须是 1–${COMPOSE_SCHEDULE_LIMIT}`);
          }
          const seen = new Set();
          for (const rawId of body.ids) {
            const id = normalizeComposeScheduleId(rawId);
            if (seen.has(id)) continue;
            seen.add(id);
            const schedule = findComposeSchedule(id);
            if (!schedule || !composeScheduleIncludesNode(schedule, nodeId)) {
              return response(null, 404, "Compose 计划任务不存在");
            }
            selected.push(schedule);
          }
        } else {
          selected = state.composeSchedules.filter((schedule) =>
            scopeInput === "all" || composeScheduleIncludesNode(schedule, nodeId)
          );
        }
        const exportedAt = new Date().toISOString();
        const records = selected.map((schedule) => {
          const targets = composeScheduleTargets(schedule).map((target) => ({
            nodeId: target.nodeId,
            nodeName: String(findMachineByAnyId(target.nodeId)?.name || ""),
            project: target.project,
            configFiles: [...target.configFiles],
            dependsOn: [...target.dependsOn]
          }));
          return {
            id: schedule.id,
            name: schedule.name,
            action: schedule.action,
            intervalMinutes: schedule.intervalMinutes,
            maxRetries: schedule.maxRetries,
            failurePolicy: schedule.failurePolicy === "continue" ? "continue" : "stop",
            enabled: schedule.enabled === true,
            targets,
            createdAt: schedule.createdAt,
            updatedAt: schedule.updatedAt
          };
        });
        const csvCell = (value) => {
          let text = String(value ?? "");
          if (/^[=+\-@\t\r]/.test(text)) text = `'${text}`;
          if (/[",\r\n]/.test(text)) return `"${text.replace(/"/g, '""')}"`;
          return text;
        };
        let content;
        let mimeType;
        if (formatInput === "csv") {
          const lines = [[
            "scheduleId",
            "name",
            "action",
            "intervalMinutes",
            "maxRetries",
            "failurePolicy",
            "enabled",
            "targetIndex",
            "nodeId",
            "nodeName",
            "project",
            "configFiles",
            "dependsOn"
          ].map(csvCell).join(",")];
          for (const record of records) {
            const targets = record.targets.length
              ? record.targets
              : [{ nodeId: "", nodeName: "", project: "", configFiles: [] }];
            targets.forEach((target, index) => {
              lines.push([
                record.id,
                record.name,
                record.action,
                record.intervalMinutes,
                record.maxRetries,
                record.failurePolicy,
                record.enabled ? "true" : "false",
                index + 1,
                target.nodeId,
                target.nodeName,
                target.project,
                target.configFiles.join("; "),
                target.dependsOn.join("; ")
              ].map(csvCell).join(","));
            });
          }
          content = `\uFEFF${lines.join("\r\n")}\r\n`;
          mimeType = "text/csv;charset=utf-8";
        } else {
          content = JSON.stringify({
            app: "OrbitDesk",
            exportVersion: 1,
            exportedAt,
            scope: scopeInput,
            scheduleCount: records.length,
            schedules: records
          }, null, 2);
          mimeType = "application/json;charset=utf-8";
        }
        return response({
          ok: true,
          format: formatInput,
          filename: `orbitdesk-compose-schedules-${exportedAt.slice(0, 10)}.${formatInput}`,
          mimeType,
          content,
          scheduleCount: records.length,
          exportedAt,
          machineId: machine.id
        });
      }

    } catch (error) {
      return response(null, error.status || 400, error.message || "Compose 计划任务操作失败");
    }
  }

  function clearMachineOperationalState(machineId, machine = null) {
    const id = String(machineId || "");
    if (!id) return;
    state.trash = (Array.isArray(state.trash) ? state.trash : [])
      .filter((entry) => String(entry.machineId) !== id);
    if (state.reboots && typeof state.reboots === "object" && !Array.isArray(state.reboots)) {
      delete state.reboots[id];
    }
    if (machine && typeof machine === "object") {
      delete machine.rebootState;
      delete machine.loginShell;
    }
  }

  function clearMachineMetrics(machine) {
    if (!machine || typeof machine !== "object") return;
    machine.cpu = 0;
    machine.cpuCores = 1;
    machine.memory = 0;
    machine.disk = 0;
    machine.disks = [];
    machine.uptime = 0;
    machine.processCount = 0;
    machine.metricsVersion = 0;
    delete machine.loadAverage;
    delete machine.swap;
    delete machine.gpu;
  }

  function connectionChangeInfo(previous, next) {
    if (!previous || !next) {
      return { changed: true, targetChanged: true };
    }
    const targetChanged =
      String(next.ip || "") !== String(previous.ip || "") ||
      Number(next.port || 22) !== Number(previous.port || 22) ||
      String(next.proxyJump || "") !== String(previous.proxyJump || "");
    const identityChanged =
      String(next.userName || next.user || "root") !==
        String(previous.userName || previous.user || "root") ||
      String(next.authType || "password") !==
        String(previous.authType || "password");
    const credentialsChanged =
      String(next.authValue || "") !== String(previous.authValue || "") ||
      String(next.keyPath || "") !== String(previous.keyPath || "") ||
      String(next.keyPass || "") !== String(previous.keyPass || "") ||
      String(next.authValueEnc || "") !== String(previous.authValueEnc || "") ||
      String(next.keyPassEnc || "") !== String(previous.keyPassEnc || "");
    return {
      changed: targetChanged || identityChanged || credentialsChanged,
      targetChanged
    };
  }

  function cancelActiveTasksForMachines(machineIdsInput, reason = "节点配置已变更，任务已取消") {
    const machineIds = new Set(
      (Array.isArray(machineIdsInput) ? machineIdsInput : [machineIdsInput])
        .map(String)
        .filter(Boolean)
    );
    if (!machineIds.size) return [];
    const affected = [];
    for (const task of state.batchTasks || []) {
      if (!task || !["running", "pending"].includes(String(task.status || ""))) {
        continue;
      }
      const related = Array.isArray(task.results) &&
        task.results.some((result) => machineIds.has(String(result?.id || "")));
      if (!related) continue;
      const control = taskControls.get(task.id);
      if (control) {
        control.cancelled = true;
        control.cancelReason = reason;
        try {
          control.controller.abort();
        } catch {}
      }
      task.status = "stopped";
      task.result = "stopped";
      task.active = false;
      if (Array.isArray(task.results)) {
        for (const result of task.results) {
          if (result.action === "running" || result.action === "pending") {
            result.action = "stopped";
            result.error = reason;
          }
        }
        task.stopped_count = task.results.filter(
          (result) => result.action === "stopped"
        ).length;
        task.completed_count = task.results.filter(
          (result) => result.action === "completed"
        ).length;
        task.failed_count = task.results.filter(
          (result) => result.action === "failed"
        ).length;
      }
      affected.push(task.id);
    }
    return affected;
  }

  function notifyMachineConnectionChanged(machineId, details) {
    try {
      const result = options.onMachineConnectionChanged?.(machineId, details);
      if (result && typeof result.catch === "function") result.catch(() => {});
    } catch {}
  }

  function findTrashEntry(machineId, body = {}) {
    const entryId = String(body.entryId || body.trashEntryId || "").trim();
    const trashId = String(body.trashId || "").trim();
    if (!entryId && !trashId) return null;
    return state.trash.find((entry) =>
      String(entry.machineId) === String(machineId) &&
      (!entryId || String(entry.id) === entryId) &&
      (!trashId || String(entry.trashId) === trashId)
    ) || null;
  }

  function trashPolicyForMachine(machineId) {
    const id = String(machineId || "");
    const perNode = id && state.trashPolicies && state.trashPolicies[id]
      ? state.trashPolicies[id]
      : null;
    return {
      policy: normalizeTrashPolicy(perNode || state.trashPolicy),
      inherited: !perNode,
      perNode: Boolean(perNode)
    };
  }

  function trashUsageForMachine(machineId, policyInput) {
    const id = String(machineId || "");
    const policy = normalizeTrashPolicy(
      policyInput || trashPolicyForMachine(id).policy
    );
    const entries = state.trash.filter((entry) =>
      String(entry.machineId) === id
    );
    const totalBytes = entries.reduce(
      (sum, entry) => sum + Math.max(0, Number(entry.size) || 0),
      0
    );
    const warnAt = policy.maxBytes > 0
      ? Math.floor(policy.maxBytes * 0.8)
      : 0;
    const level = policy.maxBytes <= 0
      ? "disabled"
      : totalBytes >= policy.maxBytes
        ? "over"
        : totalBytes >= warnAt
          ? "warning"
          : "ok";
    return {
      count: entries.length,
      totalBytes,
      maxBytes: policy.maxBytes,
      warnAtBytes: warnAt,
      level,
      percent: policy.maxBytes > 0
        ? Math.min(100, Math.round((totalBytes / policy.maxBytes) * 1000) / 10)
        : null
    };
  }

  async function trimTrashEntriesForMachine(machine, options = {}) {
    const policy = trashPolicyForMachine(machine.id).policy;
    const maxItems = options.maxItems === undefined
      ? policy.maxItems
      : normalizeTrashPolicy({ ...policy, maxItems: options.maxItems }, { strict: true }).maxItems;
    const machineId = String(machine.id);
    const entries = state.trash
      .filter((entry) => String(entry.machineId) === machineId)
      .sort((left, right) => Number(right.deletedAt) - Number(left.deletedAt));
    const overflow = entries.slice(maxItems);
    const cutoff = options.applyRetention
      ? Date.now() - policy.retentionDays * 24 * 60 * 60 * 1000
      : 0;
    const expired = cutoff
      ? entries
          .slice(0, maxItems)
          .filter((entry) =>
            Number(entry.deletedAt) > 0 &&
            Number(entry.deletedAt) < cutoff
          )
      : [];
    const seen = new Set();
    const candidates = [...overflow, ...expired].filter((entry) => {
      const id = String(entry.id);
      if (seen.has(id)) return false;
      seen.add(id);
      return true;
    });
    if (!candidates.length) {
      return {
        ok: true,
        removed: 0,
        failed: 0,
        kept: entries.length,
        entryIds: [],
        error: ""
      };
    }
    if (typeof sshBackend.emptyTrash !== "function") {
      return {
        ok: false,
        removed: 0,
        failed: candidates.length,
        kept: entries.length,
        entryIds: [],
        error: "当前后端不支持裁剪回收站"
      };
    }
    const result = await sshBackend.emptyTrash(
      machineForSsh(machine),
      candidates
    );
    const completedIds = new Set(
      (Array.isArray(result?.succeededEntryIds)
        ? result.succeededEntryIds
        : []).map(String)
    );
    if (completedIds.size) {
      state.trash = state.trash.filter((entry) => !completedIds.has(String(entry.id)));
      persist();
    }
    const removed = completedIds.size;
    const failed = Math.max(0, candidates.length - removed);
    return {
      ok: Boolean(result?.ok) && failed === 0,
      removed,
      failed,
      kept: Math.max(0, entries.length - removed),
      entryIds: [...completedIds],
      error: result?.ok
        ? (failed ? "部分回收站条目裁剪失败" : "")
        : (result?.error || "裁剪回收站失败")
    };
  }

  async function readLoginShellInfo(machine) {
    if (typeof sshBackend.getLoginShell === "function") {
      return sshBackend.getLoginShell(machine);
    }
    const result = await sshBackend.runCommand(machine, LOGIN_SHELL_PROBE_COMMAND, {
      timeoutMs: 15_000,
      maxOutputBytes: 16 * 1024
    });
    const shell = String(result?.stdout || "")
      .replace(/\r/g, "")
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean)
      .pop() || "";
    const validShell = Boolean(
      shell &&
      shell.length <= 512 &&
      shell.startsWith("/") &&
      !/[\0\r\n]/.test(shell)
    );
    return {
      ok: Boolean(result?.ok && validShell),
      shell: validShell ? shell : "",
      available: [...LOGIN_SHELLS],
      error: result?.ok
        ? (validShell ? "" : "无法读取远程登录 Shell")
        : commandResultError(result, "无法读取远程登录 Shell"),
      timedOut: Boolean(result?.timedOut),
      durationMs: Number(result?.durationMs) || 0
    };
  }

  async function switchLoginShellInfo(machine, shell, sudoPassword) {
    if (typeof sshBackend.switchLoginShell === "function") {
      return sshBackend.switchLoginShell(machine, shell, { sudoPassword });
    }
    const user = String(machine?.userName || machine?.user || "root");
    const targetShell = shellSingleQuote(shell);
    const targetUser = shellSingleQuote(user);
    let command;
    let stdinText;
    if (user === "root") {
      command = `chsh -s ${targetShell} ${targetUser}`;
    } else if (sudoPassword) {
      command = `sudo -S -p '' chsh -s ${targetShell} ${targetUser}`;
      stdinText = `${sudoPassword}\n`;
    } else {
      command = `sudo -n chsh -s ${targetShell} ${targetUser}`;
    }
    const result = await sshBackend.runCommand(machine, command, {
      timeoutMs: 15_000,
      maxOutputBytes: 32 * 1024,
      ...(stdinText !== undefined ? { stdinText } : {})
    });
    return {
      ok: Boolean(result?.ok),
      shell,
      error: result?.ok ? "" : friendlySudoError(
        commandResultError(result, "切换登录 Shell 失败"),
        "切换登录 Shell 失败"
      ),
      timedOut: Boolean(result?.timedOut),
      durationMs: Number(result?.durationMs) || 0,
      stdout: String(result?.stdout || ""),
      stderr: String(result?.stderr || "")
    };
  }

  async function validateSudoPasswordInfo(machine, password) {
    if (typeof sshBackend.validateSudoPassword === "function") {
      return sshBackend.validateSudoPassword(machine, password);
    }
    const result = await sshBackend.runCommand(machine, "sudo -k >/dev/null 2>&1; sudo -S -p '' -v", {
      timeoutMs: 10_000,
      maxOutputBytes: 16 * 1024,
      stdinText: `${password}\n`
    });
    return {
      ok: Boolean(result?.ok),
      error: result?.ok ? "" : friendlySudoError(
        commandResultError(result, "sudo 密码校验失败"),
        "sudo 密码校验失败"
      ),
      timedOut: Boolean(result?.timedOut),
      durationMs: Number(result?.durationMs) || 0
    };
  }

  async function readBootMarkerInfo(machine) {
    if (typeof sshBackend.readBootMarker === "function") {
      return sshBackend.readBootMarker(machine);
    }
    const result = await sshBackend.runCommand(machine, BOOT_MARKER_COMMAND, {
      timeoutMs: 15_000,
      maxOutputBytes: 4096
    });
    const marker = String(result?.stdout || "").trim().slice(0, 512);
    return {
      ok: Boolean(result?.ok && marker),
      marker,
      error: result?.ok && !marker
        ? "无法读取远程启动标识"
        : commandResultError(result, "无法读取启动标识"),
      timedOut: Boolean(result?.timedOut),
      durationMs: Number(result?.durationMs) || 0
    };
  }

  async function scheduleRebootInfo(machine, sudoPassword) {
    if (typeof sshBackend.scheduleReboot === "function") {
      return sshBackend.scheduleReboot(machine, sudoPassword);
    }
    const user = String(machine?.userName || machine?.user || "root");
    const rebootScript = "nohup sh -c 'sleep 1; reboot 2>/dev/null || /sbin/reboot 2>/dev/null || /usr/sbin/reboot 2>/dev/null || systemctl reboot' >/dev/null 2>&1 </dev/null & printf '%s\\n' OrbitDesk-reboot-scheduled";
    const detached = `sh -c "${rebootScript}"`;
    let command;
    let stdinText;
    if (user === "root") {
      command = detached;
    } else if (sudoPassword) {
      command = `sudo -S -p '' ${detached}`;
      stdinText = `${sudoPassword}\n`;
    } else {
      command = `sudo -n ${detached}`;
    }
    const result = await sshBackend.runCommand(machine, command, {
      timeoutMs: 15_000,
      maxOutputBytes: 16 * 1024,
      ...(stdinText !== undefined ? { stdinText } : {})
    });
    return {
      ok: Boolean(result?.ok),
      error: result?.ok ? "" : friendlySudoError(
        commandResultError(result, "远程重启失败"),
        "远程重启失败"
      ),
      timedOut: Boolean(result?.timedOut),
      durationMs: Number(result?.durationMs) || 0,
      stdout: String(result?.stdout || ""),
      stderr: String(result?.stderr || "")
    };
  }

  function handleGroup(route, body) {
    if (route === "/group/list") {
      return response({ list: clone(state.groups), total: state.groups.length });
    }

    if (route === "/group/add") {
      const group = {
        id: body.id || createId("group"),
        name: String(body.name || "").trim(),
        order: Number(body.order ?? state.groups.length),
        createdAt: Date.now()
      };
      state.groups.push(group);
      persist();
      return response(group);
    }

    if (route === "/group/edit") {
      const group = findGroup(body.id);
      if (!group) return response(null, 404, "分组不存在");
      if (body.name !== undefined) group.name = String(body.name).trim();
      persist();
      return response(group);
    }

    if (route === "/group/delete") {
      state.groups = state.groups.filter((group) => group.id !== body.id);
      state.machines.forEach((machine) => {
        if (machine.groupId === body.id) machine.groupId = "";
      });
      persist();
      return response({ id: body.id });
    }

    if (route === "/group/setOrder") {
      const order = Array.isArray(body.order)
        ? body.order
        : Array.isArray(body.ids)
          ? body.ids
          : [];
      state.groups.sort((left, right) => {
        const leftIndex = order.indexOf(left.id);
        const rightIndex = order.indexOf(right.id);
        return (leftIndex === -1 ? Number.MAX_SAFE_INTEGER : leftIndex) -
          (rightIndex === -1 ? Number.MAX_SAFE_INTEGER : rightIndex);
      });
      state.groups.forEach((group, index) => {
        group.order = index;
      });
      persist();
      return response({ list: clone(state.groups) });
    }

    return null;
  }

  async function handleMachine(route, body) {
    if (route === "/server/list" || route === "/node/list") {
      const groupId = getGroupId(body);
      const keyword = String(body.cond ?? body.keyword ?? body.search ?? "").trim().toLowerCase();
      const pageNumber = Math.max(1, Number(body.pageNum ?? body.page ?? 1));
      const pageSize = Math.max(1, Number(body.pageSize ?? 20));
      let machines = [...state.machines];
      if (groupId) {
        machines = machines.filter((machine) => machine.groupId === groupId);
      }
      if (keyword) {
        machines = machines.filter((machine) => {
          return [machine.name, machine.ip, machine.remark, machine.desc]
            .some((value) => String(value || "").toLowerCase().includes(keyword));
        });
      }
      machines.sort((left, right) => {
        if (left.isTop !== right.isTop) return left.isTop ? -1 : 1;
        return left.position - right.position;
      });
      const offset = (pageNumber - 1) * pageSize;
      const page = machines.slice(offset, offset + pageSize).map(publicMachine);
      return response({
        list: clone(page),
        total: machines.length,
        pageNum: pageNumber,
        pageSize,
        hasMore: offset + pageSize < machines.length
      });
    }

    if (route === "/server/add" || route === "/node/add") {
      const machine = normalizeMachine(body);
      machine.position = body.position ?? state.machines.length;
      state.machines.push(machine);
      persist();
      return response(publicMachine(machine));
    }

    if (route === "/server/edit" || route === "/node/edit") {
      const existing = findMachine(body.id);
      if (!existing) return response(null, 404, "机器不存在");
      const updated = normalizeMachine(body, existing);
      const change = connectionChangeInfo(existing, updated);
      state.machines[state.machines.indexOf(existing)] = updated;
      if (change.changed) {
        clearMachineOperationalState(updated.id, updated);
        clearMachineMetrics(updated);
        cancelActiveTasksForMachines([updated.id]);
      }
      persist();
      if (change.changed) notifyMachineConnectionChanged(updated.id, change);
      return response(publicMachine(updated));
    }

    if (route === "/node/delete") {
      const rawIds = Array.isArray(body.ids)
        ? body.ids
        : Array.isArray(body.id)
          ? body.id
          : [body.id || body.machineId].filter(Boolean);
      const ids = [...new Set(rawIds.map(String).filter(Boolean))];
      const before = state.machines.length;
      state.machines = state.machines
        .filter((machine) => !ids.includes(String(machine.id)));
      state.tunnels = (Array.isArray(state.tunnels) ? state.tunnels : [])
        .filter((tunnel) => !ids.includes(String(tunnel.machineId)));
      cancelActiveTasksForMachines(ids, "节点已删除，任务已取消");
      for (const id of ids) {
        clearMachineOperationalState(id);
      }
      const removedScheduleIds = new Set(
        state.composeSchedules
          .filter((schedule) => ids.includes(String(schedule.nodeId)))
          .map((schedule) => schedule.id)
      );
      if (removedScheduleIds.size) {
        state.composeSchedules = state.composeSchedules
          .filter((schedule) => !removedScheduleIds.has(schedule.id));
        state.composeScheduleHistory = state.composeScheduleHistory
          .filter((entry) => !removedScheduleIds.has(entry.scheduleId));
      }
      const removed = before - state.machines.length;
      persist();
      for (const id of ids) {
        try {
          const result = options.onMachineDeleted?.(id);
          if (result && typeof result.catch === "function") {
            result.catch(() => {});
          }
        } catch {}
      }
      return response({
        id: ids.length === 1 ? ids[0] : ids[0] || "",
        ids,
        deleted: removed
      });
    }

    if (route === "/node/detail") {
      return response(publicMachine(findMachine(body.id)) || null);
    }

    if (route === "/node/resetHostKey") {
      const machine = findMachine(body.id);
      if (!machine) return response(null, 404, "机器不存在");
      removeKnownHostsForTarget(knownHostsFile, machine.ip, machine.port);
      machine.hostKeyFingerprint = "";
      machine.hostKeyAlgorithm = "";
      machine.hostKeyVerifiedAt = 0;
      setMachineStatus(machine, "unchecked");
      clearMachineMetrics(machine);
      cancelActiveTasksForMachines([machine.id], "节点主机信任已重置，任务已取消");
      persist();
      notifyMachineConnectionChanged(machine.id, {
        changed: true,
        targetChanged: false
      });
      return response(publicMachine(machine));
    }

    if (route === "/node/test") {
      const stored = body.id ? findMachine(body.id) : null;
      const machine = machineForSsh(body.id || body);
      const startedAt = Date.now();
      let result;
      try {
        result = await sshBackend.testConnection(machine, {
          timeoutMs: Math.max(
            1000,
            Number(body.sshTimeout || body.timeout || 10) * 1000
          )
        });
      } catch (error) {
        if (stored) {
          setMachineStatus(stored, "offline", {
            latencyMs: Date.now() - startedAt,
            error: error?.message || "连接测试失败"
          });
          persist();
        }
        throw error;
      }
      if (stored) {
        const latencyMs = Number.isFinite(Number(result?.latencyMs))
          ? Number(result.latencyMs)
          : Date.now() - startedAt;
        if (result?.ok && result?.hostKeyFingerprint) {
          stored.hostKeyFingerprint = String(result.hostKeyFingerprint);
          stored.hostKeyAlgorithm = String(result.hostKeyAlgorithm || "");
          stored.hostKeyVerifiedAt = Date.now();
        }
        setMachineStatus(stored, result?.ok ? "online" : "offline", {
          latencyMs,
          error: result?.message || "连接测试失败"
        });
        persist();
        result.statusState = stored.statusState;
        result.online = stored.online;
        result.lastCheckedAt = stored.lastCheckedAt;
        result.latencyMs = stored.latencyMs;
        result.refreshError = stored.refreshError;
      }
      return response(result);
    }

    if (route === "/node/execute") {
      const machine = machineForSsh(body.id || body.machineId);
      const command = String(body.command || body.content || "");
      if (!command.trim()) return response(null, 400, "命令不能为空");
      const result = await sshBackend.runCommand(machine, command, {
        timeoutMs: Math.min(
          24 * 60 * 60 * 1000,
          Math.max(1000, Number(body.timeout || 60) * 1000)
        )
      });
      return response(result);
    }

    if (route === "/node/system/network") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildNetworkInfoCommand(),
        {
          timeoutMs: 14000,
          maxOutputBytes: 512 * 1024,
          fallback: "无法读取网络信息"
        }
      );
      return response({
        ...remoteSystem.parseNetworkInfo(result.stdout),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/networkTest") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      let target;
      let built;
      try {
        target = remoteSystem.validateNetworkTarget({
          host: body.host,
          port: body.port
        });
        built = remoteSystem.buildNetworkTestCommand(target);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemProbe(machine, built.command, {
        timeoutMs: 18000,
        maxOutputBytes: 64 * 1024,
        fallback: "网络连通性测试失败"
      });
      return response({
        ...remoteSystem.parseNetworkTest(result.stdout, target),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/logs") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const scope = ["login", "access"].includes(body.scope) ? body.scope : "system";
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildLogsCommand(scope),
        {
          timeoutMs: 16000,
          maxOutputBytes: 640 * 1024,
          fallback: "无法读取系统日志"
        }
      );
      return response({
        ...remoteSystem.parseLogs(result.stdout, scope),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/time") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildTimeStatusCommand(),
        {
          timeoutMs: 12000,
          maxOutputBytes: 32 * 1024,
          fallback: "无法读取远程时间状态"
        }
      );
      return response({
        ...remoteSystem.parseTimeStatus(result.stdout),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/timeSync") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "开启网络自动校时需要显式确认");
      }
      const result = await runSystemPrivileged(
        machine,
        remoteSystem.buildTimeSyncCommand(),
        24000
      );
      return response(result);
    }

    if (route === "/node/system/timezone") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "修改远程时区需要显式确认");
      }
      let command;
      let timezone;
      try {
        timezone = remoteSystem.normalizeTimezone(body.timezone);
        command = remoteSystem.buildTimezoneCommand(timezone);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, command, 24000);
      return response({
        ...result,
        timezone
      });
    }

    if (route === "/node/system/services") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildServicesCommand(),
        {
          timeoutMs: 16000,
          maxOutputBytes: 512 * 1024,
          fallback: "无法读取系统服务"
        }
      );
      return response({
        ...remoteSystem.parseServices(result.stdout),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/overview") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildOverviewCommand(),
        {
          timeoutMs: 16000,
          maxOutputBytes: 256 * 1024,
          fallback: "无法读取系统概览"
        }
      );
      return response({
        ...remoteSystem.parseOverview(result.stdout),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/storage") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildStorageCommand(),
        {
          timeoutMs: 18000,
          maxOutputBytes: 512 * 1024,
          fallback: "无法读取存储与 Swap 状态"
        }
      );
      return response({
        ...remoteSystem.parseStorage(result.stdout),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/blockDevices") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildBlockDevicesCommand(),
        {
          timeoutMs: 12000,
          maxOutputBytes: 128 * 1024,
          fallback: "无法读取块设备信息"
        }
      );
      return response({
        ...remoteSystem.parseBlockDevices(result.stdout),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/lvm") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (typeof remoteSystem.buildLvmInventoryCommand !== "function" ||
          typeof remoteSystem.parseLvmInventory !== "function") {
        return response(null, 501, "当前后端不支持 LVM/LUKS 盘点");
      }
      const startedAt = Date.now();
      try {
        const result = await runSystemProbe(
          machine,
          remoteSystem.buildLvmInventoryCommand(),
          {
            timeoutMs: 18000,
            maxOutputBytes: 512 * 1024,
            fallback: "无法读取 LVM/LUKS 状态"
          }
        );
        return response({
          ...remoteSystem.parseLvmInventory(result.stdout),
          durationMs: Number(result.durationMs) || Date.now() - startedAt
        });
      } catch (error) {
        return response({
          ok: false,
          availableTools: {},
          pvs: [],
          vgs: [],
          lvs: [],
          luks: [],
          mounts: [],
          warnings: [],
          error: error?.message || "无法读取 LVM/LUKS 状态"
        });
      }
    }

    if (route === "/node/system/lvmAction") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (typeof remoteSystem.buildLvmActionCommand !== "function") {
        return response(null, 501, "当前后端不支持 LVM/LUKS 管理");
      }
      if (body.confirm !== true) {
        return response(null, 400, "LVM/LUKS 操作需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildLvmActionCommand(body.action, body);
      } catch (error) {
        return response(null, 400, error?.message || "LVM/LUKS 操作参数无效");
      }
      if (!built || built.ok !== true || typeof built.command !== "string") {
        return response(null, 400, "无法生成安全的 LVM/LUKS 操作命令");
      }
      const result = await runSystemPrivileged(
        machine,
        built.command,
        Number(built.timeoutMs) || 60_000,
        {
          maxOutputBytes: Number(built.maxOutputBytes) || 256 * 1024,
          ...(built.stdinText !== undefined
            ? { stdinText: built.stdinText }
            : {})
        }
      );
      return response({
        ok: Boolean(result.ok),
        action: built.action,
        destructive: Boolean(built.destructive),
        requiresSudo: Boolean(built.requiresSudo),
        exitCode: result.exitCode,
        stdout: result.stdout,
        stderr: result.stderr,
        stdoutTruncated: result.stdoutTruncated,
        stderrTruncated: result.stderrTruncated,
        timedOut: result.timedOut,
        durationMs: result.durationMs,
        error: result.ok ? "" : result.error
      });
    }

    if (route === "/node/system/mount") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "挂载文件系统需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildMountCommand({
          device: body.device,
          mountpoint: body.mountpoint,
          fstype: body.fstype,
          options: body.options,
          persist: body.persist === true
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 45000);
      const backupId = path.posix.basename(markerValue(result.stdout, "__OD_BACKUP__") || "");
      return response({
        ...result,
        mounted: Boolean(result.ok),
        device: built.device,
        mountpoint: built.mountpoint,
        fstype: built.fstype,
        options: built.options,
        persist: built.persist,
        backupId: backupId || built.backupId || ""
      });
    }

    if (route === "/node/system/unmount") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "卸载文件系统需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildUnmountCommand(body.mountpoint);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 30000);
      return response({
        ...result,
        unmounted: Boolean(result.ok),
        mountpoint: built.mountpoint
      });
    }

    if (route === "/node/system/swap/create") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "创建 Swap 需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildSwapCreateCommand({
          path: body.path,
          sizeMb: body.sizeMb
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 180000);
      const backupId = path.posix.basename(markerValue(result.stdout, "__OD_BACKUP__") || "");
      return response({
        ...result,
        created: Boolean(result.ok),
        path: built.path,
        sizeMb: built.sizeMb,
        backupId: backupId || built.backupId || ""
      });
    }

    if (route === "/node/system/swap/remove") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "移除 Swap 需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildSwapRemoveCommand(body.path);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 60000);
      const backupId = path.posix.basename(markerValue(result.stdout, "__OD_BACKUP__") || "");
      return response({
        ...result,
        removed: Boolean(result.ok),
        path: built.path,
        backupId: backupId || built.backupId || ""
      });
    }

    if (route === "/node/system/storage/rollback") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "回滚存储配置需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildRollbackCommand(body.backupId);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 45000);
      return response({
        ...result,
        rolledBack: Boolean(result.ok),
        backupId: built.backupId,
        target: markerValue(result.stdout, "__OD_ROLLED_BACK__")
      });
    }

    if (route === "/node/system/serviceAction") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "服务操作需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildServiceActionCommand(body.unit, body.action);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 45000);
      const parsed = remoteSystem.parseServiceAction(result.stdout, built.unit, built.action);
      return response({
        ...result,
        ...parsed,
        ok: Boolean(result.ok)
      });
    }

    if (route === "/node/system/containerAction") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "容器操作需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildContainerActionCommand(body.containerId, body.action);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 45000);
      return response({
        ...result,
        containerId: built.containerId,
        action: built.action,
        ok: Boolean(result.ok)
      });
    }

    if (route === "/node/system/containerBatch") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "批量容器操作需要显式确认");
      }
      let containerIds;
      let action;
      try {
        containerIds = remoteSystem.normalizeContainerBatchIds(body.containerIds);
        action = remoteSystem.normalizeContainerAction(body.action);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const results = [];
      for (const containerId of containerIds) {
        const built = remoteSystem.buildContainerActionCommand(containerId, action);
        const result = await runSystemPrivileged(machine, built.command, 45000);
        results.push({
          containerId,
          ok: Boolean(result.ok),
          error: result.ok ? "" : (result.error || "容器操作失败"),
          output: [result.stdout, result.stderr].filter(Boolean).join("\n").trim()
        });
      }
      const succeeded = results.filter((item) => item.ok).length;
      const failed = results.length - succeeded;
      return response({
        ok: failed === 0,
        action,
        total: results.length,
        succeeded,
        failed,
        results
      });
    }

    if (route === "/node/system/containerLogs") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      let built;
      try {
        built = remoteSystem.buildContainerLogsCommand(body.containerId, body.tail);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 20000);
      if (!result.ok) {
        return response({
          ...result,
          ok: false,
          containerId: built.containerId,
          logs: "",
          truncated: false
        });
      }
      return response({
        ...remoteSystem.parseContainerLogs(result.stdout, built.containerId),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/containerLogsBatch") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      let containerIds;
      let firstBuilt;
      try {
        containerIds = remoteSystem.normalizeContainerBatchIds(
          body.containerIds,
          { max: 20 }
        );
        firstBuilt = remoteSystem.buildContainerLogsCommand(
          containerIds[0],
          body.tail
        );
      } catch (error) {
        return response(null, 400, error.message);
      }
      const results = [];
      for (const containerId of containerIds) {
        const built = containerId === firstBuilt.containerId
          ? firstBuilt
          : remoteSystem.buildContainerLogsCommand(containerId, body.tail);
        const result = await runSystemPrivileged(machine, built.command, 20000);
        if (!result.ok) {
          results.push({
            containerId,
            ok: false,
            logs: "",
            truncated: false,
            error: result.error || "读取容器日志失败"
          });
          continue;
        }
        const parsed = remoteSystem.parseContainerLogs(result.stdout, containerId);
        results.push({
          containerId,
          ok: true,
          logs: parsed.logs.slice(0, 65536),
          truncated: parsed.truncated,
          error: ""
        });
      }
      const succeeded = results.filter((item) => item.ok).length;
      const failed = results.length - succeeded;
      return response({
        ok: failed === 0,
        total: results.length,
        succeeded,
        failed,
        results
      });
    }

    if (route === "/node/system/compose") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildComposeStatusCommand(),
        {
          timeoutMs: 16000,
          maxOutputBytes: 256 * 1024,
          fallback: "无法读取 Docker Compose 项目"
        }
      );
      return response({
        ...remoteSystem.parseComposeStatus(result.stdout),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/composeAction") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "Compose 生命周期操作需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildComposeActionCommand({
          project: body.project,
          configFiles: body.configFiles,
          action: body.action
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      const lockKey = `${String(machine.id)}:${built.project}`;
      if (activeComposeProjectLocks.has(lockKey)) {
        return response(null, 409, "该项目已有 Compose 操作正在执行，请稍后重试");
      }
      activeComposeProjectLocks.add(lockKey);
      let result;
      try {
        result = await runSystemPrivileged(machine, built.command, 180000);
      } finally {
        activeComposeProjectLocks.delete(lockKey);
      }
      return response({
        ...result,
        ok: Boolean(result.ok),
        project: built.project,
        configFiles: built.configFiles,
        action: built.action
      });
    }

    if (route === "/node/system/composeBatch") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "批量 Compose 操作需要显式确认");
      }
      let projects;
      let action;
      try {
        projects = remoteSystem.normalizeComposeBatchItems(body.projects);
        action = remoteSystem.normalizeComposeBatchAction(body.action);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const blocked = [];
      const accepted = [];
      for (const item of projects) {
        const lockKey = `${String(machine.id)}:${item.project}`;
        if (activeComposeProjectLocks.has(lockKey)) blocked.push(item);
        else accepted.push({ item, lockKey });
      }
      if (blocked.length) {
        return response(
          null,
          409,
          `Compose 项目正在执行计划或配置操作，请稍后重试：${blocked.map((item) => item.project).join(", ")}`
        );
      }
      for (const entry of accepted) {
        activeComposeProjectLocks.add(entry.lockKey);
      }
      const results = [];
      try {
        for (const entry of accepted) {
          const item = entry.item;
          const built = remoteSystem.buildComposeActionCommand({
            project: item.project,
            configFiles: item.configFiles,
            action
          });
          const result = await runSystemPrivileged(machine, built.command, 180000);
          results.push({
            project: item.project,
            ok: Boolean(result.ok),
            error: result.ok ? "" : (result.error || "Compose 操作失败"),
            output: [result.stdout, result.stderr].filter(Boolean).join("\n").trim()
          });
        }
      } finally {
        for (const entry of accepted) {
          activeComposeProjectLocks.delete(entry.lockKey);
        }
      }
      const succeeded = results.filter((item) => item.ok).length;
      const failed = results.length - succeeded;
      return response({
        ok: failed === 0,
        action,
        total: results.length,
        succeeded,
        failed,
        results
      });
    }

    if (route.startsWith("/node/system/composeSchedules/")) {
      return handleComposeSchedules(route, body);
    }

    if (route === "/node/system/composeConfig" ||
        route === "/node/system/composeConfigRead" ||
        route === "/node/system/composeConfig/read") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      let built;
      try {
        built = remoteSystem.buildComposeConfigReadCommand({
          project: body.project,
          configFiles: body.configFiles ?? body.files
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      let result;
      try {
        result = await runComposeRead(machine, built.command, {
          timeoutMs: 30000,
          maxOutputBytes: 2 * 1024 * 1024,
          fallback: "无法读取 Compose 项目配置"
        });
      } catch (error) {
        return response(null, 502, error?.message || "无法读取 Compose 项目配置");
      }
      let parsed;
      try {
        parsed = remoteSystem.parseComposeConfigRead(result.stdout, {
          project: built.project,
          configFiles: built.configFiles
        });
      } catch (error) {
        return response(null, 502, error.message || "Compose 配置读取结果无效");
      }
      return response({
        ...parsed,
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/composeSnapshotCreate" ||
        route === "/node/system/composeSnapshot" ||
        route === "/node/system/composeSnapshot/create") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "创建 Compose 配置快照需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildComposeSnapshotCreateCommand({
          project: body.project,
          configFiles: body.configFiles ?? body.files
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      const lockKey = `${String(machine.id || body.id || body.machineId || "")}:${built.project}`;
      if (activeComposeProjectLocks.has(lockKey)) {
        return response(null, 409, "该项目已有 Compose 配置操作正在执行，请稍后重试");
      }
      activeComposeProjectLocks.add(lockKey);
      let result;
      try {
        result = await runSystemPrivileged(machine, built.command, 60000, {
          maxOutputBytes: 512 * 1024
        });
      } finally {
        activeComposeProjectLocks.delete(lockKey);
      }
      let parsed = null;
      let parseError = "";
      try {
        parsed = remoteSystem.parseComposeSnapshotCreate(result.stdout, {
          project: built.project,
          snapshotId: built.snapshotId
        });
      } catch (error) {
        parseError = error?.message || "Compose 快照创建结果无效";
      }
      if (!result.ok) {
        return response({
          ...result,
          ok: false,
          project: built.project,
          snapshotId: built.snapshotId,
          error: result.error || "创建 Compose 配置快照失败"
        });
      }
      if (result.stdoutTruncated) {
        return response(null, 502, "Compose 快照创建输出被截断，无法确认结果");
      }
      if (!parsed) {
        return response(null, 502, parseError || "Compose 快照创建结果不完整");
      }
      const createdSnapshotId = parsed.snapshotId || built.snapshotId;
      return response({
        ...parsed,
        id: createdSnapshotId,
        project: built.project,
        snapshotId: createdSnapshotId,
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/composeSnapshotList" ||
        route === "/node/system/composeSnapshots" ||
        route === "/node/system/composeSnapshot/list") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      let built;
      try {
        built = remoteSystem.buildComposeSnapshotListCommand({
          project: body.project
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 30000, {
        maxOutputBytes: 512 * 1024
      });
      if (!result.ok) {
        return response(null, 502, result.error || "无法列出 Compose 配置快照");
      }
      if (result.stdoutTruncated) {
        return response(null, 502, "Compose 快照列表输出被截断，无法安全展示");
      }
      let parsed;
      try {
        parsed = remoteSystem.parseComposeSnapshotList(result.stdout, {
          project: built.project
        });
      } catch (error) {
        return response(null, 502, error.message || "Compose 快照列表结果无效");
      }
      return response({
        ...parsed,
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/composeSnapshotDiff" ||
        route === "/node/system/composeSnapshot/diff") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      let built;
      try {
        built = remoteSystem.buildComposeConfigDiffCommand({
          project: body.project,
          configFiles: body.configFiles ?? body.files,
          snapshotId: body.snapshotId
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      let currentResult;
      try {
        currentResult = await runComposeRead(machine, built.currentCommand, {
          timeoutMs: 30000,
          maxOutputBytes: 2 * 1024 * 1024,
          fallback: "无法读取当前 Compose 配置"
        });
      } catch (error) {
        return response(null, 502, error?.message || "无法读取当前 Compose 配置");
      }
      const snapshotResult = await runSystemPrivileged(
        machine,
        built.snapshotCommand,
        60000,
        { maxOutputBytes: 2 * 1024 * 1024 }
      );
      if (!snapshotResult.ok) {
        return response(null, 502, snapshotResult.error || "无法读取 Compose 快照内容");
      }
      if (currentResult.stdoutTruncated || snapshotResult.stdoutTruncated) {
        return response(null, 502, "Compose 配置差异输入输出被截断，无法安全比较");
      }
      try {
        const current = remoteSystem.parseComposeConfigRead(currentResult.stdout, {
          project: built.project,
          configFiles: built.configFiles
        });
        const snapshot = remoteSystem.parseComposeSnapshotRead(snapshotResult.stdout, {
          project: built.project,
          snapshotId: built.snapshotId
        });
        return response({
          ...remoteSystem.buildComposeConfigDiff(current, snapshot, {
            project: built.project,
            snapshotId: built.snapshotId
          }),
          durationMs: currentResult.durationMs + snapshotResult.durationMs
        });
      } catch (error) {
        return response(null, 502, error.message || "Compose 配置差异计算失败");
      }
    }

    if (route === "/node/system/composeSnapshotRestore" ||
        route === "/node/system/composeSnapshot/restore") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "恢复 Compose 配置快照需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildComposeSnapshotRestoreCommand({
          project: body.project,
          configFiles: body.configFiles ?? body.files,
          snapshotId: body.snapshotId
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      const lockKey = `${String(machine.id || body.id || body.machineId || "")}:${built.project}`;
      if (activeComposeProjectLocks.has(lockKey)) {
        return response(null, 409, "该项目已有 Compose 配置操作正在执行，请稍后重试");
      }
      activeComposeProjectLocks.add(lockKey);
      let result;
      try {
        result = await runSystemPrivileged(machine, built.command, 120000, {
          maxOutputBytes: 512 * 1024
        });
      } finally {
        activeComposeProjectLocks.delete(lockKey);
      }
      let parsed = null;
      let parseError = "";
      try {
        parsed = remoteSystem.parseComposeSnapshotRestore(result.stdout, {
          project: built.project,
          snapshotId: built.snapshotId,
          preRestoreSnapshotId: built.preRestoreSnapshotId
        });
      } catch (error) {
        parseError = error?.message || "Compose 快照恢复结果无效";
      }
      if (result.stdoutTruncated) {
        return response({
          ...result,
          ok: false,
          restored: false,
          rolledBack: false,
          project: built.project,
          snapshotId: built.snapshotId,
          preRestoreSnapshotId: built.preRestoreSnapshotId,
          error: "Compose 快照恢复输出被截断，结果未知；请使用 pre-restore 快照人工核对"
        });
      }
      if (!parsed) {
        return response({
          ...result,
          ok: false,
          restored: false,
          rolledBack: false,
          project: built.project,
          snapshotId: built.snapshotId,
          preRestoreSnapshotId: built.preRestoreSnapshotId,
          error: result.error || parseError || "恢复 Compose 配置快照失败"
        });
      }
      const restored = Boolean(result.ok && parsed.ok);
      return response({
        ...result,
        ...parsed,
        ok: restored,
        restored,
        rolledBack: Boolean(parsed.rolledBack),
        project: built.project,
        snapshotId: built.snapshotId,
        preRestoreSnapshotId: parsed.preRestoreSnapshotId || built.preRestoreSnapshotId,
        error: restored
          ? ""
          : (result.error || (parsed.rolledBack
              ? "Compose 配置恢复失败，已自动回滚"
              : "Compose 配置恢复失败"))
      });
    }

    if (route === "/node/system/containerInspect") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      let built;
      try {
        built = remoteSystem.buildContainerInspectCommand(body.containerId);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 20000);
      if (!result.ok) {
        return response({
          ...result,
          ok: false,
          containerId: built.containerId,
          error: result.error || "无法读取容器详情"
        });
      }
      return response({
        ...remoteSystem.parseContainerInspect(result.stdout, built.containerId),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/networkConfig") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildNetworkConfigStatusCommand(),
        {
          timeoutMs: 16000,
          maxOutputBytes: 256 * 1024,
          fallback: "无法读取网络配置状态"
        }
      );
      return response({
        ...remoteSystem.parseNetworkConfigStatus(result.stdout),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/routing") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildRoutingCommand(),
        {
          timeoutMs: 12000,
          maxOutputBytes: 256 * 1024,
          fallback: "无法读取 VLAN 与路由信息"
        }
      );
      return response({
        ...remoteSystem.parseRoutingInfo(result.stdout),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/system/routeCompare") {
      const validated = routeCompare.normalizeCompareNodeIds(
        body.ids ?? body.nodeIds ?? body.nodes
      );
      if (!validated.ok) return response(null, 400, validated.error);
      const machines = [];
      for (const nodeId of validated.ids) {
        const machine = findMachine(nodeId);
        if (!machine) return response(null, 404, `机器不存在：${nodeId}`);
        machines.push(machine);
      }
      const snapshots = await Promise.all(machines.map(async (machine) => {
        const base = {
          nodeId: String(machine.id),
          name: String(machine.name || machine.id),
          status: machineStatusState(machine)
        };
        try {
          const result = await runSystemProbe(
            machine,
            remoteSystem.buildRoutingCommand(),
            {
              timeoutMs: 12000,
              maxOutputBytes: 256 * 1024,
              fallback: "无法读取 VLAN 与路由信息"
            }
          );
          return {
            ...base,
            ...remoteSystem.parseRoutingInfo(result.stdout),
            durationMs: result.durationMs
          };
        } catch (error) {
          return {
            ...base,
            ok: false,
            backend: "unsupported",
            routes: [],
            vlans: [],
            error: error?.message || String(error || "无法读取 VLAN 与路由信息")
          };
        }
      }));
      const comparison = routeCompare.buildRouteComparison(snapshots);
      const sortedNodeIds = [...validated.ids].sort();
      const previous = latestRouteCompareSnapshotForNodes(sortedNodeIds);
      const currentKeys = routeCompare.comparisonKeySets(comparison);
      const delta = previous
        ? routeCompare.compareComparisonKeys(previous, currentKeys)
        : {
            addedRoutes: 0,
            removedRoutes: 0,
            addedVlans: 0,
            removedVlans: 0,
            changed: false
          };
      comparison.trend = {
        hasPrevious: Boolean(previous),
        previousId: previous?.id || "",
        previousAt: previous?.createdAt || null,
        ...delta
      };
      if (body.save === true) {
        if (previous && !delta.changed) {
          comparison.snapshot = publicRouteCompareSnapshot(previous);
          comparison.snapshotCreated = false;
          comparison.snapshotDuplicate = true;
        } else {
          const snapshot = createRouteCompareSnapshotFromResult(
            comparison,
            sortedNodeIds,
            delta
          );
          state.routeCompareSnapshots = [
            snapshot,
            ...(Array.isArray(state.routeCompareSnapshots)
              ? state.routeCompareSnapshots
              : [])
          ].slice(0, ROUTE_COMPARE_SNAPSHOT_LIMIT);
          persist();
          comparison.snapshot = publicRouteCompareSnapshot(snapshot);
          comparison.snapshotCreated = true;
          comparison.snapshotDuplicate = false;
        }
      }
      return response(comparison);
    }

    if (route === "/node/system/routeCompareSnapshots") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const nodeId = String(machine.id);
      const action = String(body.action || "list");
      if (action === "list") {
        const snapshots = (Array.isArray(state.routeCompareSnapshots)
          ? state.routeCompareSnapshots
          : [])
          .filter((snapshot) =>
            Array.isArray(snapshot.nodeIds) && snapshot.nodeIds.includes(nodeId)
          )
          .slice()
          .sort((left, right) => right.createdAt - left.createdAt)
          .map(publicRouteCompareSnapshot);
        return response({
          ok: true,
          snapshots,
          limit: ROUTE_COMPARE_SNAPSHOT_LIMIT,
          machineId: nodeId
        });
      }
      if (action === "delete") {
        if (body.confirm !== true) {
          return response(null, 400, "删除路由快照需要显式确认");
        }
        const snapshotId = String(body.snapshotId || "").trim();
        if (!/^route_compare_[0-9a-f-]{36}$/.test(snapshotId)) {
          return response(null, 400, "路由快照标识无效");
        }
        const snapshot = (state.routeCompareSnapshots || []).find((item) =>
          item.id === snapshotId
        );
        if (!snapshot || !snapshot.nodeIds.includes(nodeId)) {
          return response(null, 404, "路由快照不存在");
        }
        state.routeCompareSnapshots = state.routeCompareSnapshots.filter(
          (item) => item.id !== snapshotId
        );
        persist();
        return response({ ok: true, deleted: true, snapshotId, machineId: nodeId });
      }
      if (action === "clear") {
        if (body.confirm !== true) {
          return response(null, 400, "清空路由快照需要显式确认");
        }
        const before = Array.isArray(state.routeCompareSnapshots)
          ? state.routeCompareSnapshots.length
          : 0;
        state.routeCompareSnapshots = (state.routeCompareSnapshots || [])
          .filter((snapshot) => !snapshot.nodeIds.includes(nodeId));
        const cleared = before - state.routeCompareSnapshots.length;
        persist();
        return response({
          ok: true,
          cleared,
          remaining: state.routeCompareSnapshots.length,
          machineId: nodeId
        });
      }
      return response(null, 400, "路由快照操作无效");
    }

    if (route === "/node/system/route") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "修改静态路由需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildRouteCommand({
          action: body.action,
          destination: body.destination,
          gateway: body.gateway,
          device: body.device,
          metric: body.metric,
          persist: body.persist
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 60000);
      const backupPath = markerValue(result.stdout, "__OD_BACKUP__");
      const backend = markerValue(result.stdout, "__OD_BACKEND__") ||
        (built.persist ? "auto" : "temporary");
      return response({
        ...result,
        ok: Boolean(result.ok),
        action: built.action,
        destination: built.destination,
        gateway: built.gateway,
        device: built.device,
        metric: built.metric,
        persist: built.persist,
        backend,
        backupId: backupPath ? path.posix.basename(backupPath) : ""
      });
    }

    if (route === "/node/system/vlan") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "管理 VLAN 需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildVlanCommand({
          action: body.action,
          parent: body.parent,
          vlanId: body.vlanId
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 60000);
      const backend = markerValue(result.stdout, "__OD_BACKEND__") || "auto";
      const name = markerValue(result.stdout, "__OD_NAME__") || built.name;
      return response({
        ...result,
        ok: Boolean(result.ok),
        action: built.action,
        name,
        parent: built.parent,
        vlanId: built.vlanId,
        backend
      });
    }

    if (route === "/node/system/networkConfig/apply") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "写入网络配置需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildNetworkConfigApplyCommand({
          backend: body.backend,
          interface: body.interface,
          mode: body.mode,
          address: body.address,
          prefix: body.prefix,
          gateway: body.gateway,
          dns: body.dns
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 60000);
      const backupId = path.posix.basename(markerValue(result.stdout, "__OD_BACKUP__") || "");
      return response({
        ...result,
        applied: Boolean(result.ok),
        backend: built.backend,
        interface: built.interfaceName,
        mode: built.mode,
        backupId: backupId || built.backupId || "",
        targetPath: built.targetPath
      });
    }

    if (route === "/node/system/networkConfig/rollback") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "回滚网络配置需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildNetworkConfigRollbackCommand(body.backupId);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 45000);
      return response({
        ...result,
        rolledBack: Boolean(result.ok),
        backupId: built.backupId,
        target: markerValue(result.stdout, "__OD_ROLLED_BACK__")
      });
    }

    if (route === "/node/system/networkProfiles") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const result = await runSystemPrivileged(
        machine,
        remoteSystem.buildNetworkProfilesListCommand(),
        30000,
        { maxOutputBytes: 512 * 1024 }
      );
      if (!result.ok) {
        return response(null, 502, result.error || "无法读取网络配置档案");
      }
      if (result.stdoutTruncated) {
        return response(null, 502, "网络配置档案输出被截断");
      }
      try {
        return response({
          ...remoteSystem.parseNetworkProfiles(result.stdout),
          durationMs: result.durationMs
        });
      } catch (error) {
        return response(null, 502, error.message || "网络配置档案结果无效");
      }
    }

    if (route === "/node/system/networkProfileCreate") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "保存网络配置档案需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildNetworkProfileCreateCommand({
          name: body.name,
          description: body.description,
          backend: body.backend,
          interface: body.interface,
          mode: body.mode,
          address: body.address,
          prefix: body.prefix,
          gateway: body.gateway,
          dns: body.dns
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built.command, 30000);
      return response({
        ...result,
        ok: Boolean(result.ok) && result.stdout.includes("__OD_NETWORK_PROFILE_CREATED__"),
        id: built.id,
        profile: {
          ...built.profile,
          id: built.id,
          hash: remoteSystem.networkProfileHash(built.profile)
        },
        error: result.ok
          ? ""
          : (result.error || "保存网络配置档案失败")
      });
    }

    if (route === "/node/system/networkProfileDelete") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "删除网络配置档案需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildNetworkProfilesDeleteCommand(body.profileId);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemPrivileged(machine, built, 20000);
      return response({
        ...result,
        ok: Boolean(result.ok) && result.stdout.includes("__OD_NETWORK_PROFILE_DELETED__"),
        profileId: String(body.profileId || "").trim(),
        error: result.ok ? "" : (result.error || "删除网络配置档案失败")
      });
    }

    if (route === "/node/system/routeBatch") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "批量路由策略需要显式确认");
      }
      let built;
      try {
        built = remoteSystem.buildRoutePolicyCommand({
          routes: body.routes,
          mode: body.mode,
          persist: body.persist
        });
      } catch (error) {
        return response(null, 400, error.message);
      }
      const results = [];
      for (const command of built.commands) {
        const result = await runSystemPrivileged(machine, command.command, 60000);
        results.push({
          destination: command.destination,
          gateway: command.gateway,
          device: command.device,
          metric: command.metric,
          ok: Boolean(result.ok),
          error: result.ok ? "" : (result.error || "路由应用失败"),
          backend: markerValue(result.stdout, "__OD_BACKEND__") ||
            (command.persist ? "auto" : "temporary"),
          backupId: path.posix.basename(markerValue(result.stdout, "__OD_BACKUP__") || "")
        });
      }
      const succeeded = results.filter((item) => item.ok).length;
      const failed = results.length - succeeded;
      return response({
        ok: failed === 0,
        mode: built.mode,
        persist: body.persist === true,
        total: results.length,
        succeeded,
        failed,
        results
      });
    }

    if (route === "/node/process/info") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      let pid;
      try {
        pid = remoteSystem.normalizeProcessPid(body.pid);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildProcessInfoCommand(pid),
        {
          timeoutMs: 10000,
          maxOutputBytes: 64 * 1024,
          fallback: "无法读取进程属性"
        }
      );
      return response({
        ...remoteSystem.parseProcessInfo(result.stdout),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/process/threads") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      let pid;
      try {
        pid = remoteSystem.normalizeProcessPid(body.pid);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildProcessThreadsCommand(pid),
        {
          timeoutMs: 10000,
          maxOutputBytes: 128 * 1024,
          fallback: "无法读取进程线程"
        }
      );
      return response({
        ...remoteSystem.parseProcessThreads(result.stdout, pid),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/process/connections") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      let pid;
      try {
        pid = remoteSystem.normalizeProcessPid(body.pid);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await runSystemProbe(
        machine,
        remoteSystem.buildProcessConnectionsCommand(pid),
        {
          timeoutMs: 10000,
          maxOutputBytes: 128 * 1024,
          fallback: "无法读取进程网络连接"
        }
      );
      return response({
        ...remoteSystem.parseProcessConnections(result.stdout, pid),
        durationMs: result.durationMs
      });
    }

    if (route === "/node/process/kill") {
      const machine = machineForSsh(body.id || body.machineId);
      if (body.confirm !== true) {
        return response(null, 400, "结束进程需要显式确认");
      }
      let pid;
      let signalName;
      try {
        pid = normalizeProcessPid(body.pid);
        signalName = normalizeProcessSignal(body.signal);
      } catch (error) {
        return response(null, 400, error.message);
      }
      if (typeof sshBackend.killRemoteProcess === "function") {
        return response(await sshBackend.killRemoteProcess(machine, pid, signalName));
      }
      const result = await sshBackend.runCommand(
        machine,
        `kill -${signalName} -- ${pid}`,
        { timeoutMs: 10_000, maxOutputBytes: 16 * 1024 }
      );
      return response({
        ok: Boolean(result?.ok),
        pid,
        signal: signalName,
        error: result?.ok ? "" : commandResultError(result, "结束进程失败"),
        timedOut: Boolean(result?.timedOut),
        durationMs: Number(result?.durationMs) || 0,
        stdout: String(result?.stdout || ""),
        stderr: String(result?.stderr || "")
      });
    }

    if (route === "/node/files/list") {
      const machine = machineForSsh(body.id || body.machineId);
      const result = await sshBackend.listDirectory(
        machine,
        String(body.path || ".")
      );
      return response(result);
    }

    if (route === "/node/files/search") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.searchRemoteFiles !== "function") {
        return response(null, 501, "当前后端不支持递归搜索远程文件");
      }
      let filters;
      try {
        filters = normalizeSearchFilterOptions({
          type: body.type,
          minSizeBytes: body.minSizeBytes,
          maxSizeBytes: body.maxSizeBytes,
          modifiedWithinDays: body.modifiedWithinDays
        });
      } catch (error) {
        return response(null, 400, error?.message || "搜索筛选参数无效");
      }
      return response(await sshBackend.searchRemoteFiles(
        machine,
        body.path ?? body.directory ?? body.root,
        body.query ?? body.keyword ?? body.search,
        {
          maxResults: body.maxResults ?? body.limit,
          maxDepth: body.maxDepth ?? body.depth,
          timeoutMs: body.timeoutMs,
          ...filters
        }
      ));
    }

    if (route === "/node/files/preview") {
      const machine = machineForSsh(body.id || body.machineId);
      let remotePath;
      try {
        remotePath = validateRemotePath(String(body.path || body.remotePath || ""), "远程路径");
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await sshBackend.readRemoteFile(
        machine,
        remotePath,
        undefined,
        { maxBytes: 2 * 1024 * 1024 }
      );
      if (!result || result.ok === false) {
        return response(result || null, 400, result?.error || "无法读取远程文件");
      }
      const name = path.posix.basename(remotePath);
      const extension = path.posix.extname(remotePath).toLowerCase();
      if (extension === ".pdf") {
        try {
          const bytes = result.encoding === "base64"
            ? Buffer.from(String(result.content || ""), "base64")
            : Buffer.from(String(result.content || ""), "utf8");
          const extracted = extractPdfText(bytes, {
            maxInputBytes: 2 * 1024 * 1024,
            maxStreamBytes: 4 * 1024 * 1024,
            maxTotalDecompressedBytes: 8 * 1024 * 1024,
            maxTextChars: 200000
          });
          const text = String(extracted.text || "");
          return response({
            ok: true,
            kind: "pdf",
            name,
            bytes: Number(result.bytes) || bytes.length,
            pageCount: Number(extracted.pageCount) || 0,
            text: text.slice(0, 200000),
            truncated: text.length > 200000,
            warnings: Array.isArray(extracted.warnings) ? extracted.warnings : []
          });
        } catch (error) {
          return response({
            ok: false,
            kind: "pdf",
            name,
            bytes: Number(result.bytes) || 0,
            error: error?.message || "无法解析 PDF 文本"
          });
        }
      }
      if (extension === ".docx") {
        try {
          const bytes = result.encoding === "base64"
            ? Buffer.from(String(result.content || ""), "base64")
            : Buffer.from(String(result.content || ""), "utf8");
          const text = String(extractDocxText(
            bytes,
            Math.min(DOCX_MAX_UNCOMPRESSED_BYTES, 8 * 1024 * 1024)
          ) || "");
          const layout = extractOfficeLayoutSafe(bytes, ".docx");
          return response({
            ok: true,
            kind: "docx",
            name,
            bytes: Number(result.bytes) || bytes.length,
            text: text.slice(0, 200000),
            truncated: text.length > 200000,
            layout
          });
        } catch (error) {
          return response({
            ok: false,
            kind: "docx",
            name,
            bytes: Number(result.bytes) || 0,
            error: error?.message || "无法解析 DOCX 文本"
          });
        }
      }
      if ([".xlsx", ".xlsm", ".pptx", ".pptm"].includes(extension)) {
        try {
          const bytes = result.encoding === "base64"
            ? Buffer.from(String(result.content || ""), "base64")
            : Buffer.from(String(result.content || ""), "utf8");
          const extracted = extractOfficeText(bytes, extension);
          const layout = extractOfficeLayoutSafe(bytes, extension);
          return response({
            ok: true,
            kind: extracted.kind,
            name,
            bytes: Number(result.bytes) || bytes.length,
            text: extracted.text,
            truncated: Boolean(extracted.truncated),
            sheetCount: extracted.sheetCount,
            sheetNames: extracted.sheetNames,
            slideCount: extracted.slideCount,
            layout
          });
        } catch (error) {
          return response({
            ok: false,
            kind: extension === ".pptx" || extension === ".pptm" ? "pptx" : "xlsx",
            name,
            bytes: Number(result.bytes) || 0,
            error: error?.message || "无法解析 Office 文本"
          });
        }
      }
      return response({
        ...result,
        ok: true,
        kind: result.binary || result.encoding === "base64" ? "binary" : "text",
        name
      });
    }

    if (route === "/node/files/archiveList") {
      const machine = machineForSsh(body.id || body.machineId);
      let remotePath;
      try {
        remotePath = validateRemotePath(String(body.path || body.remotePath || ""), "远程路径");
      } catch (error) {
        return response(null, 400, error.message);
      }
      const lower = remotePath.toLowerCase();
      const format = lower.endsWith(".zip")
        ? "zip"
        : lower.endsWith(".tar.gz") || lower.endsWith(".tgz")
          ? "tar.gz"
          : lower.endsWith(".tar")
            ? "tar"
            : "";
      if (!format) {
        return response(null, 400, "仅支持查看 zip、tar 或 tar.gz 压缩包内容");
      }
      if (typeof sshBackend.listArchiveEntries !== "function") {
        return response(null, 501, "当前后端不支持读取压缩包目录");
      }
      try {
        const entries = await sshBackend.listArchiveEntries(
          machine,
          remotePath,
          format,
          { timeoutMs: body.timeoutMs }
        );
        const list = Array.isArray(entries) ? entries.map(String) : [];
        return response({
          ok: true,
          format,
          entries: list.slice(0, 500),
          count: list.length,
          truncated: list.length > 500
        });
      } catch (error) {
        return response({
          ok: false,
          format,
          entries: [],
          count: 0,
          truncated: false,
          error: error?.message || "无法读取压缩包目录"
        });
      }
    }

    if (route === "/node/files/archiveEntry") {
      const machine = machineForSsh(body.id || body.machineId);
      let remotePath;
      try {
        remotePath = validateRemotePath(
          String(body.path || body.archive || body.remotePath || ""),
          "压缩包路径"
        );
      } catch (error) {
        return response(null, 400, error.message);
      }
      const lower = remotePath.toLowerCase();
      const format = lower.endsWith(".zip")
        ? "zip"
        : lower.endsWith(".tar.gz") || lower.endsWith(".tgz")
          ? "tar.gz"
          : lower.endsWith(".tar")
            ? "tar"
            : "";
      if (!format) {
        return response(null, 400, "仅支持预览 zip、tar 或 tar.gz 压缩包内文件");
      }
      const requestedEntry = body.entry ?? body.member ?? body.entryPath;
      if (typeof requestedEntry !== "string" ||
          !requestedEntry ||
          requestedEntry.length > 1024 ||
          /[\u0000-\u001f\u007f]/.test(requestedEntry)) {
        return response(null, 400, "压缩包条目名称无效");
      }
      if (typeof sshBackend.readArchiveEntry !== "function") {
        return response(null, 501, "当前后端不支持预览压缩包内文件");
      }
      try {
        const raw = await sshBackend.readArchiveEntry(
          machine,
          remotePath,
          format,
          requestedEntry,
          { timeoutMs: body.timeoutMs }
        );
        const bytes = Buffer.from(String(raw?.contentBase64 || ""), "base64");
        const entry = String(raw?.entry || requestedEntry);
        const name = path.posix.basename(entry);
        const extension = path.posix.extname(name).toLowerCase();
        const base = {
          ok: true,
          archivePath: remotePath,
          format,
          entry,
          name,
          bytes: bytes.length
        };
        if (extension === ".pdf") {
          try {
            const extracted = extractPdfText(bytes, {
              maxInputBytes: 2 * 1024 * 1024,
              maxStreamBytes: 4 * 1024 * 1024,
              maxTotalDecompressedBytes: 8 * 1024 * 1024,
              maxTextChars: 200_000
            });
            const text = String(extracted.text || "");
            return response({
              ...base,
              kind: "pdf",
              text: text.slice(0, 200_000),
              truncated: text.length > 200_000,
              pageCount: Number(extracted.pageCount) || 0,
              warnings: Array.isArray(extracted.warnings) ? extracted.warnings : []
            });
          } catch (error) {
            return response({
              ...base,
              ok: false,
              kind: "pdf",
              error: error?.message || "无法解析压缩包内 PDF 文本"
            });
          }
        }
        if (extension === ".docx") {
          try {
            const text = String(extractDocxText(
              bytes,
              Math.min(DOCX_MAX_UNCOMPRESSED_BYTES, 8 * 1024 * 1024)
            ) || "");
            return response({
              ...base,
              kind: "docx",
              text: text.slice(0, 200_000),
              truncated: text.length > 200_000
            });
          } catch (error) {
            return response({
              ...base,
              ok: false,
              kind: "docx",
              error: error?.message || "无法解析压缩包内 DOCX 文本"
            });
          }
        }
        if ([".xlsx", ".xlsm", ".pptx", ".pptm"].includes(extension)) {
          try {
            const extracted = extractOfficeText(bytes, extension);
            return response({
              ...base,
              ...extracted,
              kind: extracted.kind,
              bytes: bytes.length
            });
          } catch (error) {
            return response({
              ...base,
              ok: false,
              kind: extension === ".pptx" || extension === ".pptm" ? "pptx" : "xlsx",
              error: error?.message || "无法解析压缩包内 Office 文本"
            });
          }
        }
        const imageMime = ARCHIVE_PREVIEW_IMAGE_MIME_TYPES[extension];
        if (imageMime) {
          return response({
            ...base,
            kind: "image",
            binary: true,
            encoding: "base64",
            mime: imageMime,
            content: String(raw.contentBase64 || ""),
            truncated: false
          });
        }
        const binary = bytes.includes(0);
        return response({
          ...base,
          kind: binary ? "binary" : "text",
          binary,
          encoding: binary ? "base64" : "utf8",
          content: binary
            ? String(raw.contentBase64 || "")
            : bytes.toString("utf8"),
          truncated: false
        });
      } catch (error) {
        return response({
          ok: false,
          format,
          entry: requestedEntry,
          code: error?.code || "",
          error: error?.message || "无法预览压缩包内文件"
        });
      }
    }

    if (route === "/node/files/pdfText") {
      let remotePath;
      try {
        remotePath = validateRemotePath(
          String(body.path || body.remotePath || ""),
          "远程路径"
        );
      } catch (error) {
        return response(null, 400, error.message);
      }
      const normalizedBase64 = String(body.contentBase64 || "")
        .replace(/\s+/g, "");
      if (!normalizedBase64 ||
          normalizedBase64.length % 4 === 1 ||
          normalizedBase64.length > 2_796_208 ||
          !/^[A-Za-z0-9+/]+={0,2}$/.test(normalizedBase64)) {
        return response(null, 400, "PDF 数据无效或超过 2 MB 上限");
      }
      let bytes;
      try {
        bytes = Buffer.from(normalizedBase64, "base64");
      } catch {
        return response(null, 400, "PDF 数据无效");
      }
      if (!bytes.length || bytes.length > 2 * 1024 * 1024) {
        return response(null, 400, "PDF 数据为空或超过 2 MB 上限");
      }
      const name = path.posix.basename(remotePath);
      try {
        const extracted = extractPdfText(bytes, {
          maxInputBytes: 2 * 1024 * 1024,
          maxStreamBytes: 4 * 1024 * 1024,
          maxTotalDecompressedBytes: 8 * 1024 * 1024,
          maxTextChars: 200000
        });
        const text = String(extracted.text || "");
        return response({
          ok: true,
          kind: "pdf",
          name,
          bytes: bytes.length,
          pageCount: Number(extracted.pageCount) || 0,
          text: text.slice(0, 200000),
          truncated: text.length > 200000,
          warnings: Array.isArray(extracted.warnings) ? extracted.warnings : []
        });
      } catch (error) {
        return response({
          ok: false,
          kind: "pdf",
          name,
          bytes: bytes.length,
          error: error?.message || "无法解析 PDF 文本"
        });
      }
    }

    if (route === "/node/files/read") {
      const machine = machineForSsh(body.id || body.machineId);
      const result = await sshBackend.readRemoteFile(
        machine,
        String(body.path || ""),
        undefined,
        {
          maxBytes: Number(body.maxBytes || 2 * 1024 * 1024),
          forceBase64: body.forceBase64 === true ||
            String(body.encoding || "").toLowerCase() === "base64"
        }
      );
      return response(result);
    }

    if (route === "/node/files/transferProgress") {
      const machineId = String(body.id || body.machineId || "").trim();
      const machine = findMachineByAnyId(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      let partPath = "";
      let localPath = "";
      try {
        if (body.partPath !== undefined &&
            body.partPath !== null &&
            body.partPath !== "") {
          partPath = validateLocalPath(body.partPath, "分片路径");
        }
        if (body.localPath !== undefined &&
            body.localPath !== null &&
            body.localPath !== "") {
          localPath = validateLocalPath(body.localPath, "本地路径");
        }
      } catch (error) {
        return response(null, 400, error?.message || "下载进度查询参数无效");
      }
      return response(downloadProgressSnapshot(String(machine.id), {
        partPath,
        localPath
      }));
    }

    if (route === "/node/files/transferPartials") {
      const machineId = String(body.id || body.machineId || "");
      const machine = findMachine(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      const action = String(body.action || "list").toLowerCase();
      if (!["list", "cleanup"].includes(action)) {
        return response(null, 400, "失败分片操作必须是 list 或 cleanup");
      }
      if (action === "list") {
        const now = transferNow();
        const partials = state.transferPartials
          .filter((entry) => entry.machineId === machineId)
          .map((entry) => publicTransferPartial(entry, now));
        return response({
          ok: true,
          action: "list",
          partials,
          count: partials.length,
          expiredCount: partials.filter((entry) => entry.expired).length,
          ttlMs: transferPartTtlMs,
          cleanupIntervalMs: transferCleanupIntervalMs,
          limit: TRANSFER_PART_LIMIT,
          machineId
        });
      }
      if (body.confirm !== true) {
        return response(null, 400, "清理失败分片需要显式确认");
      }
      const cleanup = await cleanupTransferPartialEntries({
        machineId,
        force: body.force === true,
        automatic: false,
        now: transferNow()
      });
      return response({
        ...cleanup,
        action: "cleanup",
        force: body.force === true,
        limit: TRANSFER_PART_LIMIT,
        machineId,
        error: cleanup.failed
          ? "部分失败分片清理失败"
          : ""
      });
    }

    if (route === "/node/files/upload") {
      const machine = machineForSsh(body.id || body.machineId);
      const rateLimitKbps = Number(body.rateLimitKbps);
      const localPath = String(body.localPath || "");
      const remotePath = String(body.remotePath || "");
      const result = await sshBackend.uploadFile(
        machine,
        localPath,
        remotePath,
        {
          resume: body.resume === true,
          ...(Number.isInteger(rateLimitKbps) && rateLimitKbps > 0
            ? { rateLimitKbps }
            : {})
        }
      );
      try {
        if (result?.ok === true) {
          clearCompletedTransferPartial(
            String(machine.id || ""),
            "upload",
            result,
            { localPath, remotePath }
          );
        } else {
          recordTransferPartial(
            String(machine.id || ""),
            "upload",
            result,
            { localPath, remotePath }
          );
        }
      } catch {}
      return response(result);
    }

    if (route === "/node/files/uploadChunk/begin") {
      try {
        return response(await beginChunkUpload(body));
      } catch (error) {
        return chunkUploadFailureResponse(error, "无法开始分块上传");
      }
    }

    if (route === "/node/files/uploadChunk/chunk") {
      try {
        return response(await appendChunkUpload(body));
      } catch (error) {
        return chunkUploadFailureResponse(error, "远程分块写入失败");
      }
    }

    if (route === "/node/files/uploadChunk/status") {
      try {
        return response(await chunkUploadStatus(body));
      } catch (error) {
        return chunkUploadFailureResponse(error, "无法读取分块上传状态");
      }
    }

    if (route === "/node/files/uploadChunk/finish") {
      try {
        return response(await finishChunkUpload(body));
      } catch (error) {
        return chunkUploadFailureResponse(error, "无法完成分块上传");
      }
    }

    if (route === "/node/files/uploadChunk/cancel") {
      try {
        return response(await cancelChunkUpload(body));
      } catch (error) {
        return chunkUploadFailureResponse(error, "无法取消分块上传");
      }
    }

    if (route === "/node/files/uploadBase64") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.uploadBuffer !== "function") {
        return response(null, 501, "当前后端不支持二进制回写远程文件");
      }
      const remotePath = String(body.remotePath || body.path || "");
      if (!remotePath || remotePath.startsWith("-") ||
          /\0|\r|\n/.test(remotePath) ||
          remotePath === "/" || remotePath === "." ||
          /(?:^|\/)\.\.(?:\/|$)/.test(remotePath)) {
        return response(null, 400, "远程路径无效");
      }
      if (typeof body.contentBase64 !== "string") {
        return response(null, 400, "二进制内容格式无效");
      }
      const raw = body.contentBase64.trim();
      if (raw.length % 4 !== 0 ||
          (raw && !/^[A-Za-z0-9+/]+={0,2}$/.test(raw))) {
        return response(null, 400, "二进制内容格式无效");
      }
      const bytes = Buffer.from(raw, "base64");
      if (bytes.length > MAX_BINARY_UPLOAD_BYTES ||
          bytes.toString("base64").replace(/=+$/, "") !== raw.replace(/=+$/, "")) {
        return response(null, 400, "二进制内容损坏或超过 64 MB 上限");
      }
      return response(await sshBackend.uploadBuffer(
        machine,
        bytes,
        remotePath,
        { maxBytes: MAX_BINARY_UPLOAD_BYTES }
      ));
    }

    if (route === "/node/files/download") {
      const machine = machineForSsh(body.id || body.machineId);
      const rateLimitKbps = Number(body.rateLimitKbps);
      const remotePath = String(body.remotePath || "");
      const localPath = String(body.localPath || "");
      let progressPaths;
      try {
        progressPaths = normalizeDownloadProgressTarget(localPath);
      } catch (error) {
        return response(null, 400, error?.message || "下载目标路径无效");
      }
      if (activeDownloadProgress.has(progressPaths.partPath)) {
        return response(null, 409, "该下载分片正在传输，请稍后重试");
      }
      const startedAt = Date.now();
      const progressEntry = {
        machineId: String(machine.id || body.id || body.machineId || ""),
        localPath: progressPaths.localPath,
        partPath: progressPaths.partPath,
        startedAt,
        updatedAt: startedAt
      };
      activeDownloadProgress.set(progressPaths.partPath, progressEntry);
      try {
        const result = await sshBackend.downloadFile(
          machine,
          remotePath,
          localPath,
          {
            resume: body.resume === true,
            ...(Number.isInteger(rateLimitKbps) && rateLimitKbps > 0
              ? { rateLimitKbps }
              : {})
          }
        );
        try {
          if (result?.ok === true) {
            clearCompletedTransferPartial(
              String(machine.id || ""),
              "download",
              result,
              { localPath, remotePath }
            );
          } else {
            recordTransferPartial(
              String(machine.id || ""),
              "download",
              result,
              { localPath, remotePath }
            );
          }
        } catch {}
        return response(result);
      } finally {
        if (activeDownloadProgress.get(progressPaths.partPath) === progressEntry) {
          activeDownloadProgress.delete(progressPaths.partPath);
        }
      }
    }

    if (route === "/node/files/write") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.writeRemoteFile !== "function") {
        return response(null, 501, "当前后端不支持写入远程文件");
      }
      const result = await sshBackend.writeRemoteFile(
        machine,
        String(body.path || body.remotePath || ""),
        String(body.content ?? ""),
        { createOnly: body.createOnly === true }
      );
      return response(result);
    }

    if (route === "/node/files/mkdir") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.createDirectory !== "function") {
        return response(null, 501, "当前后端不支持创建远程目录");
      }
      return response(await sshBackend.createDirectory(
        machine,
        String(body.path || "")
      ));
    }

    if (route === "/node/files/rename") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.renameRemotePath !== "function") {
        return response(null, 501, "当前后端不支持重命名远程文件");
      }
      let from = String(body.from || body.remotePath || "");
      let to = String(body.to || body.targetPath || "");
      const newName = String(body.newName || "").trim();
      if (newName && !to) {
        if (!from.endsWith("/") && !from.includes("/")) {
          return response(null, 400, "重命名需要完整远程路径");
        }
        if (newName.includes("/") || newName === "." || newName === "..") {
          return response(null, 400, "新名称无效");
        }
        to = path.posix.join(path.posix.dirname(from), newName);
      }
      return response(await sshBackend.renameRemotePath(
        machine,
        from,
        to
      ));
    }

    if (route === "/node/files/copy" || route === "/node/files/move") {
      const machine = machineForSsh(body.id || body.machineId);
      const isCopy = route === "/node/files/copy";
      const method = isCopy ? "copyRemotePath" : "moveRemotePath";
      if (typeof sshBackend[method] !== "function") {
        return response(
          null,
          501,
          isCopy ? "当前后端不支持复制远程文件" : "当前后端不支持移动远程文件"
        );
      }
      let from;
      let to;
      try {
        from = validateMutableRemotePath(
          String(body.from || body.remotePath || ""),
          "源路径"
        );
        to = validateMutableRemotePath(
          String(body.to || body.targetPath || ""),
          "目标路径"
        );
      } catch (error) {
        return response(null, 400, error.message);
      }
      const normalizedFrom = from.length > 1 ? from.replace(/\/+$/, "") : from;
      const normalizedTo = to.length > 1 ? to.replace(/\/+$/, "") : to;
      if (normalizedFrom === normalizedTo) {
        return response(null, 400, "源路径和目标路径不能相同");
      }
      if (normalizedTo.startsWith(`${normalizedFrom}/`)) {
        return response(null, 400, "目标路径不能位于源路径内部");
      }
      return response(await sshBackend[method](
        machine,
        normalizedFrom,
        normalizedTo
      ));
    }

    if (route === "/node/files/delete") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.deleteRemotePath !== "function") {
        return response(null, 501, "当前后端不支持删除远程文件");
      }
      let target;
      try {
        target = validateMutableRemotePath(
          String(body.path || body.remotePath || ""),
          "远程路径"
        );
      } catch (error) {
        return response(null, 400, error.message);
      }
      return response(await sshBackend.deleteRemotePath(
        machine,
        target,
        { recursive: body.recursive === true }
      ));
    }

    if (route === "/node/files/chmod") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.chmodRemotePath !== "function") {
        return response(null, 501, "当前后端不支持修改远程文件权限");
      }
      const mode = String(body.mode ?? "").trim();
      if (!/^[0-7]{3,4}$/.test(mode)) {
        return response(null, 400, "文件权限模式必须是 3-4 位八进制数");
      }
      let target;
      try {
        target = validateMutableRemotePath(
          String(body.path || body.remotePath || ""),
          "远程路径"
        );
      } catch (error) {
        return response(null, 400, error.message);
      }
      return response(await sshBackend.chmodRemotePath(machine, target, mode));
    }

    if (route === "/node/files/archive") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.createRemoteArchive !== "function") {
        return response(null, 501, "当前后端不支持创建远程压缩包");
      }
      return response(await sshBackend.createRemoteArchive(
        machine,
        body.paths,
        body.destination,
        {
          format: body.format,
          timeoutMs: body.timeoutMs
        }
      ));
    }

    if (route === "/node/files/extract") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.extractRemoteArchive !== "function") {
        return response(null, 501, "当前后端不支持解压远程压缩包");
      }
      return response(await sshBackend.extractRemoteArchive(
        machine,
        body.path || body.archive,
        body.destination,
        {
          format: body.format,
          maxExtractedBytes: body.maxExtractedBytes,
          timeoutMs: body.timeoutMs
        }
      ));
    }

    if (route === "/node/files/downloadUrl") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.downloadUrlToRemote !== "function") {
        return response(null, 501, "当前后端不支持远程 URL 下载");
      }
      let proxy;
      try {
        proxy = normalizeDownloadProxy(body.proxy);
      } catch (error) {
        return response(null, 400, error.message || "下载代理 URL 无效");
      }
      return response(await sshBackend.downloadUrlToRemote(
        machine,
        body.url,
        body.directory,
        body.fileName,
        {
          maxBytes: body.maxBytes,
          timeoutMs: body.timeoutMs,
          ...(proxy ? { proxy } : {})
        }
      ));
    }

    if (route === "/node/files/downloadArchive") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.downloadRemoteArchive !== "function") {
        return response(null, 501, "当前后端不支持远程目录打包下载");
      }
      return response(await sshBackend.downloadRemoteArchive(
        machine,
        body.paths,
        body.localPath,
        {
          timeoutMs: body.timeoutMs
        }
      ));
    }

    if (route === "/node/files/properties") {
      const machine = machineForSsh(body.id || body.machineId);
      if (typeof sshBackend.getRemoteFileProperties !== "function") {
        return response(null, 501, "当前后端不支持读取远程文件属性");
      }
      return response(await sshBackend.getRemoteFileProperties(
        machine,
        body.path || body.remotePath
      ));
    }

    if (route === "/node/files/trash") {
      const machineId = String(body.id || body.machineId || "");
      const machine = findMachine(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      if (typeof sshBackend.moveToTrash !== "function") {
        return response(null, 501, "当前后端不支持移入回收站");
      }
      let target;
      try {
        target = validateMutableRemotePath(
          String(body.path || body.remotePath || ""),
          "远程路径"
        );
      } catch (error) {
        return response(null, 400, error.message);
      }
      const originalPath = target.length > 1
        ? target.replace(/\/+$/, "")
        : target;
      const name = path.posix.basename(originalPath);
      const trashId = crypto.randomBytes(12).toString("hex");
      const result = await sshBackend.moveToTrash(
        machineForSsh(machine),
        originalPath,
        trashId
      );
      if (!result?.ok) {
        return response({
          ...(result || {}),
          ok: false,
          error: result?.error || "移入回收站失败"
        });
      }
      const rawSize = Number(body.size);
      const typeValue = ["directory", "symlink", "file"].includes(
        String(body.type || "").toLowerCase()
      )
        ? String(body.type).toLowerCase()
        : "file";
      const record = {
        id: createId("trash"),
        machineId,
        originalPath,
        name,
        type: typeValue,
        size: Number.isFinite(rawSize) && rawSize >= 0
          ? Math.min(Math.round(rawSize), Number.MAX_SAFE_INTEGER)
          : 0,
        trashId,
        deletedAt: Date.now()
      };
      state.trash.push(record);
      persist();
      let autoRemoved = 0;
      let autoTrimError = "";
      const policyInfo = trashPolicyForMachine(machineId);
      if (policyInfo.policy.autoTrim) {
        try {
          const trimmed = await trimTrashEntriesForMachine(machine, {
            applyRetention: true
          });
          autoRemoved = trimmed.removed;
          autoTrimError = trimmed.ok ? "" : trimmed.error;
        } catch (error) {
          autoTrimError = error instanceof Error
            ? error.message
            : String(error);
        }
      }
      return response({
        ...result,
        ...clone(record),
        ok: true,
        entry: clone(record),
        autoRemoved,
        autoTrimError,
        trashPolicySource: policyInfo.perNode ? "node" : "default",
        trashUsage: trashUsageForMachine(machineId, policyInfo.policy)
      });
    }

    if (route === "/node/files/trash/policy") {
      const machineId = String(body.id || body.machineId || "");
      if (machineId) {
        const machine = findMachine(machineId);
        if (!machine) return response(null, 404, "机器不存在");
        const policyInfo = trashPolicyForMachine(machineId);
        return response({
          policy: clone(policyInfo.policy),
          perNode: policyInfo.perNode,
          inherited: policyInfo.inherited,
          usage: trashUsageForMachine(machineId, policyInfo.policy)
        });
      }
      return response({
        policy: clone(normalizeTrashPolicy(state.trashPolicy))
      });
    }

    if (route === "/node/files/trash/policy/save") {
      const machineId = String(body.id || body.machineId || "");
      let machine = null;
      if (machineId) {
        machine = findMachine(machineId);
        if (!machine) return response(null, 404, "机器不存在");
      }
      let policy;
      try {
        policy = normalizeTrashPolicy({
          ...(machine
            ? trashPolicyForMachine(machineId).policy
            : normalizeTrashPolicy(state.trashPolicy)),
          ...body
        }, { strict: true });
      } catch (error) {
        return response(null, 400, error.message);
      }
      if (machine) {
        state.trashPolicies = state.trashPolicies &&
          typeof state.trashPolicies === "object"
          ? state.trashPolicies
          : {};
        state.trashPolicies[machineId] = policy;
      } else {
        state.trashPolicy = policy;
      }
      persist();
      return response({
        ok: true,
        policy: clone(policy),
        perNode: Boolean(machine),
        inherited: false,
        usage: machine
          ? trashUsageForMachine(machineId, policy)
          : null
      });
    }

    if (route === "/node/files/trash/trim") {
      const machineId = String(body.id || body.machineId || "");
      const machine = findMachine(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "裁剪回收站需要显式确认");
      }
      let maxItems;
      if (body.maxItems !== undefined && body.maxItems !== null && body.maxItems !== "") {
        try {
          maxItems = normalizeTrashPolicy({
            ...trashPolicyForMachine(machine.id).policy,
            maxItems: body.maxItems
          }, { strict: true }).maxItems;
        } catch (error) {
          return response(null, 400, error.message);
        }
      }
      const result = await trimTrashEntriesForMachine(machine, {
        maxItems,
        applyRetention: false
      });
      return response(result);
    }

    if (route === "/node/files/trash/list") {
      const machineId = String(body.id || body.machineId || "");
      if (!findMachine(machineId)) return response(null, 404, "机器不存在");
      const query = String(body.query || "").trim().toLowerCase().slice(0, 160);
      const rawKind = String(body.kind || body.type || "").trim().toLowerCase();
      const kind = rawKind === "dir" ? "directory" : rawKind;
      const all = state.trash
        .filter((entry) => String(entry.machineId) === machineId)
        .sort((left, right) => Number(right.deletedAt) - Number(left.deletedAt));
      const list = all
        .filter((entry) => {
          if (["file", "directory", "symlink"].includes(kind) &&
              String(entry.type || "file") !== kind) {
            return false;
          }
          if (!query) return true;
          return `${entry.name || ""} ${entry.originalPath || ""}`.toLowerCase().includes(query);
        })
        .map((entry) => clone(entry));
      const policyInfo = trashPolicyForMachine(machineId);
      return response({
        list,
        total: list.length,
        allTotal: all.length,
        policy: clone(policyInfo.policy),
        perNode: policyInfo.perNode,
        inherited: policyInfo.inherited,
        usage: trashUsageForMachine(machineId, policyInfo.policy)
      });
    }

    if (route === "/node/files/trash/restoreBatch") {
      const machineId = String(body.id || body.machineId || "");
      const machine = findMachine(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      if (typeof sshBackend.restoreFromTrash !== "function") {
        return response(null, 501, "当前后端不支持恢复回收站条目");
      }
      const entryIds = Array.isArray(body.entryIds)
        ? [...new Set(body.entryIds.map(String).filter(Boolean))]
        : [];
      if (!entryIds.length || entryIds.length > 100) {
        return response(null, 400, "请选择 1–100 个回收站条目");
      }
      const results = [];
      const succeededIds = new Set();
      for (const entryId of entryIds) {
        const entry = state.trash.find((item) =>
          String(item.machineId) === machineId && String(item.id) === entryId
        );
        if (!entry) {
          results.push({ entryId, ok: false, error: "未找到回收站条目" });
          continue;
        }
        try {
          const result = await sshBackend.restoreFromTrash(machineForSsh(machine), entry);
          if (result?.ok) {
            succeededIds.add(entry.id);
            results.push({ entryId, ok: true, path: entry.originalPath });
          } else {
            results.push({
              entryId,
              ok: false,
              error: result?.error || "恢复回收站条目失败"
            });
          }
        } catch (error) {
          results.push({
            entryId,
            ok: false,
            error: error?.message || "恢复回收站条目失败"
          });
        }
      }
      if (succeededIds.size) {
        state.trash = state.trash.filter((entry) => !succeededIds.has(entry.id));
        persist();
      }
      const restored = succeededIds.size;
      const failed = results.length - restored;
      return response({
        ok: failed === 0,
        restored,
        failed,
        results
      });
    }

    if (route === "/node/files/trash/purgeBatch") {
      const machineId = String(body.id || body.machineId || "");
      const machine = findMachine(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      if (typeof sshBackend.purgeTrashEntry !== "function") {
        return response(null, 501, "当前后端不支持彻底删除回收站条目");
      }
      const entryIds = Array.isArray(body.entryIds)
        ? [...new Set(body.entryIds.map(String).filter(Boolean))]
        : [];
      if (!entryIds.length || entryIds.length > 100) {
        return response(null, 400, "请选择 1–100 个回收站条目");
      }
      const results = [];
      const succeededIds = new Set();
      for (const entryId of entryIds) {
        const entry = state.trash.find((item) =>
          String(item.machineId) === machineId && String(item.id) === entryId
        );
        if (!entry) {
          results.push({ entryId, ok: false, error: "未找到回收站条目" });
          continue;
        }
        try {
          const result = await sshBackend.purgeTrashEntry(machineForSsh(machine), entry);
          if (result?.ok) {
            succeededIds.add(entry.id);
            results.push({ entryId, ok: true });
          } else {
            results.push({
              entryId,
              ok: false,
              error: result?.error || "彻底删除回收站条目失败"
            });
          }
        } catch (error) {
          results.push({
            entryId,
            ok: false,
            error: error?.message || "彻底删除回收站条目失败"
          });
        }
      }
      if (succeededIds.size) {
        state.trash = state.trash.filter((entry) => !succeededIds.has(entry.id));
        persist();
      }
      const removed = succeededIds.size;
      const failed = results.length - removed;
      return response({
        ok: failed === 0,
        removed,
        failed,
        results
      });
    }

    if (route === "/node/files/trash/cleanup") {
      const machineId = String(body.id || body.machineId || "");
      const machine = findMachine(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "清理过期回收站条目需要显式确认");
      }
      if (typeof sshBackend.emptyTrash !== "function") {
        return response(null, 501, "当前后端不支持清理回收站");
      }
      const olderThanDays = Number(body.olderThanDays);
      if (!Number.isInteger(olderThanDays) || olderThanDays < 1 || olderThanDays > 3650) {
        return response(null, 400, "保留天数必须是 1–3650 的整数");
      }
      const cutoff = Date.now() - olderThanDays * 24 * 60 * 60 * 1000;
      const entries = state.trash.filter((entry) =>
        String(entry.machineId) === machineId &&
        Number(entry.deletedAt) > 0 &&
        Number(entry.deletedAt) < cutoff
      );
      if (!entries.length) {
        return response({ ok: true, removed: 0, entryIds: [], failed: 0 });
      }
      const result = await sshBackend.emptyTrash(machineForSsh(machine), entries);
      const completedIds = Array.isArray(result?.succeededEntryIds)
        ? new Set(result.succeededEntryIds.map(String))
        : new Set();
      if (completedIds.size) {
        state.trash = state.trash.filter((entry) => !completedIds.has(entry.id));
        persist();
      }
      const removed = completedIds.size;
      return response({
        ok: Boolean(result?.ok),
        removed,
        entryIds: [...completedIds],
        failed: Math.max(0, entries.length - removed),
        error: result?.ok ? "" : (result?.error || "清理过期回收站条目失败")
      });
    }

    if (route === "/node/files/trash/restore") {
      const machineId = String(body.id || body.machineId || "");
      const machine = findMachine(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      if (typeof sshBackend.restoreFromTrash !== "function") {
        return response(null, 501, "当前后端不支持恢复回收站条目");
      }
      const entry = findTrashEntry(machineId, body);
      if (!entry) return response(null, 400, "未找到回收站条目");
      const result = await sshBackend.restoreFromTrash(
        machineForSsh(machine),
        entry
      );
      if (!result?.ok) {
        return response({
          ...(result || {}),
          ok: false,
          restored: false,
          error: result?.error || "恢复回收站条目失败",
          entry: clone(entry)
        });
      }
      state.trash = state.trash.filter((item) => item.id !== entry.id);
      persist();
      return response({
        ...result,
        ok: true,
        restored: true,
        path: entry.originalPath,
        entry: clone(entry)
      });
    }

    if (route === "/node/files/trash/purge") {
      const machineId = String(body.id || body.machineId || "");
      const machine = findMachine(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      if (typeof sshBackend.purgeTrashEntry !== "function") {
        return response(null, 501, "当前后端不支持彻底删除回收站条目");
      }
      const entry = findTrashEntry(machineId, body);
      if (!entry) return response(null, 400, "未找到回收站条目");
      const result = await sshBackend.purgeTrashEntry(
        machineForSsh(machine),
        entry
      );
      if (!result?.ok) {
        return response({
          ...(result || {}),
          ok: false,
          removed: false,
          error: result?.error || "彻底删除回收站条目失败",
          entry: clone(entry)
        });
      }
      state.trash = state.trash.filter((item) => item.id !== entry.id);
      persist();
      return response({
        ...result,
        ok: true,
        removed: true,
        entryId: entry.id
      });
    }

    if (route === "/node/files/trash/empty") {
      const machineId = String(body.id || body.machineId || "");
      const machine = findMachine(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      if (typeof sshBackend.emptyTrash !== "function") {
        return response(null, 501, "当前后端不支持清空回收站");
      }
      const entries = state.trash.filter(
        (entry) => String(entry.machineId) === machineId
      );
      if (!entries.length) {
        return response({ ok: true, removed: 0, entryIds: [] });
      }
      const result = await sshBackend.emptyTrash(
        machineForSsh(machine),
        entries
      );
      const completedIds = Array.isArray(result?.succeededEntryIds)
        ? new Set(result.succeededEntryIds.map(String))
        : new Set();
      if (!result?.ok) {
        if (completedIds.size) {
          state.trash = state.trash.filter((entry) => {
            if (String(entry.machineId) !== machineId) return true;
            return !completedIds.has(String(entry.id));
          });
          persist();
        }
        return response({
          ...(result || {}),
          ok: false,
          removed: completedIds.size,
          remaining: state.trash.filter(
            (entry) => String(entry.machineId) === machineId
          ).length,
          error: result?.error || "清空回收站失败"
        });
      }
      state.trash = state.trash.filter(
        (entry) => String(entry.machineId) !== machineId
      );
      persist();
      return response({
        ok: true,
        removed: entries.length,
        entryIds: entries.map((entry) => entry.id)
      });
    }

    if (route === "/node/export") {
      const requestedIds = Array.isArray(body.ids) ? body.ids.map(String) : [];
      const selected = state.machines.filter(
        (machine) => !requestedIds.length || requestedIds.includes(String(machine.id))
      );
      const groupIds = new Set(selected.map((machine) => machine.groupId).filter(Boolean));
      return response({
        version: 1,
        exportedAt: new Date().toISOString(),
        includesCredentials: false,
        groups: clone(state.groups.filter((group) => groupIds.has(group.id))),
        machines: selected.map(publicMachine)
      });
    }

    if (route === "/node/import") {
      const incoming = Array.isArray(body.machines) ? body.machines : [];
      if (!incoming.length) return response(null, 400, "导入文件中没有节点");
      if (incoming.length > MAX_IMPORT_MACHINES) {
        return response(null, 400, `单次最多导入 ${MAX_IMPORT_MACHINES} 台节点`);
      }
      const mode = body.mode === "overwrite"
        ? "overwrite"
        : body.mode === "add"
          ? "add"
          : "skip";
      let added = 0;
      let updated = 0;
      let skipped = 0;
      const errors = [];
      const changedMachineIds = [];
      if (Array.isArray(body.groups)) {
        for (const rawGroup of body.groups) {
          if (!rawGroup || typeof rawGroup !== "object") continue;
          const groupName = String(rawGroup.name || "").trim();
          if (!groupName) continue;
          const existingGroup = rawGroup.id ? findGroup(String(rawGroup.id)) : null;
          if (existingGroup) continue;
          if (!state.groups.some((group) => group.name === groupName)) {
            state.groups.push({
              id: rawGroup.id || createId("group"),
              name: groupName,
              order: Number(rawGroup.order ?? state.groups.length),
              createdAt: Date.now()
            });
          }
        }
      }
      incoming.forEach((raw, index) => {
        if (!raw || typeof raw !== "object") {
          errors.push({ index, error: "节点记录格式无效" });
          return;
        }
        const name = String(raw.name || "").trim();
        const ip = String(raw.ip || raw.host || "").trim();
        const port = Number(raw.port ?? 22);
        const userName = String(raw.userName || raw.user || "root").trim();
        if (name.length < 2 || name.length > 40) {
          errors.push({ index, error: "节点名称长度应为 2-40 个字符" });
          return;
        }
        if (!ip || /\s/.test(ip)) {
          errors.push({ index, error: "节点主机地址无效" });
          return;
        }
        if (!Number.isInteger(port) || port < 1 || port > 65535) {
          errors.push({ index, error: "节点端口无效" });
          return;
        }
        if (!/^[A-Za-z0-9_.+-]{1,128}$/.test(userName)) {
          errors.push({ index, error: "节点用户名无效" });
          return;
        }
        const existing = raw.id
          ? findMachine(String(raw.id))
          : state.machines.find((machine) =>
              machine.name === name &&
              machine.ip === ip &&
              Number(machine.port) === port &&
              String(machine.userName || machine.user) === userName
            );
        if (existing && mode === "skip") {
          skipped += 1;
          return;
        }
        if (existing && mode === "add") {
          skipped += 1;
          return;
        }
        const candidate = {
          ...raw,
          name,
          ip,
          port,
          userName,
          user: userName,
          authValue: String(raw.authValue ?? raw.password ?? ""),
          keyPass: String(raw.keyPass ?? raw.passphrase ?? ""),
          authType: String(raw.authType || "password"),
          groupId: raw.groupId && findGroup(String(raw.groupId))
            ? raw.groupId
            : raw.groupId === ""
              ? ""
              : raw.groupId || "",
          id: existing?.id || raw.id || undefined
        };
        for (const field of RUNTIME_MACHINE_FIELDS) {
          delete candidate[field];
        }
        candidate.statusState = "unchecked";
        candidate.disks = [];
        candidate.metricsVersion = 0;
        const normalized = normalizeMachine(candidate, existing || undefined);
        if (existing) {
          const change = connectionChangeInfo(existing, normalized);
          clearMachineMetrics(normalized);
          state.machines[state.machines.indexOf(existing)] = normalized;
          if (change.changed) {
            clearMachineOperationalState(normalized.id, normalized);
            cancelActiveTasksForMachines([normalized.id]);
            changedMachineIds.push({
              id: normalized.id,
              details: change
            });
          }
          updated += 1;
        } else {
          state.machines.push(normalized);
          added += 1;
        }
      });
      persist();
      for (const entry of changedMachineIds) {
        notifyMachineConnectionChanged(entry.id, entry.details);
      }
      return response({
        added,
        updated,
        skipped,
        errors,
        list: state.machines.map(publicMachine)
      });
    }

    if (route === "/node/batch-add") {
      const text = String(body.text || "");
      if (!text.trim()) return response(null, 400, "批量内容不能为空");
      const parsed = [];
      const errors = [];
      const columnRules = String(body.fields || "name ip port user password").trim().split(/\s+/).filter(Boolean);
      const allowedColumns = new Set(["name", "ip", "host", "port", "user", "userName", "password", "authValue", "authType", "group", "groupId", "remark", "desc"]);
      const columns = columnRules.length && columnRules.every((column) => allowedColumns.has(column))
        ? columnRules
        : ["name", "ip", "port", "user", "password"];
      const requiredColumns = new Set(["name", "ip", "port", "user"]);
      for (const column of requiredColumns) {
        if (!columns.includes(column)) {
          return response(null, 400, `批量字段缺少必要项: ${column}`);
        }
      }
      text.replace(/\r/g, "").split("\n").forEach((line, index) => {
        const trimmed = line.trim();
        if (!trimmed || trimmed.startsWith("#")) return;
        const parts = trimmed.includes("\t")
          ? trimmed.split("\t").map((part) => part.trim())
          : trimmed.split(/\s+/);
        if (parts.length < columns.length) {
          errors.push({ line: index + 1, error: `字段数量不足，需要 ${columns.length} 列` });
          return;
        }
        if (!trimmed.includes("\t")) {
          const portIndex = columns.indexOf("port");
          if (portIndex >= 0 && /^\d{1,3}(?:\.\d{1,3}){3}$/.test(parts[portIndex])) {
            errors.push({
              line: index + 1,
              error: "节点名称含空格时请改用 Tab 分隔，或使用不含空格的名称"
            });
            return;
          }
        }
        const record = {};
        columns.forEach((column, columnIndex) => {
          record[column] = parts[columnIndex] ?? "";
        });
        const userName = String(record.user || record.userName || "").trim();
        parsed.push({
          name: String(record.name || "").trim(),
          ip: String(record.ip || record.host || "").trim(),
          port: Number(record.port),
          userName,
          user: userName,
          authType: "password",
          authValue: String(record.password || record.authValue || ""),
          groupId: String(record.group || record.groupId || ""),
          remark: String(record.remark || record.desc || ""),
          desc: String(record.remark || record.desc || "")
        });
      });
      if (!parsed.length) {
        return response({ added: 0, skipped: 0, errors }, 400, errors[0]?.error || "没有有效节点");
      }
      const imported = await handleMachine("/node/import", {
        machines: parsed,
        mode: body.mode === "overwrite" ? "overwrite" : "add"
      });
      if (imported?.code && imported.code !== 200) return imported;
      return response({
        ...imported.data,
        errors: [...errors, ...(imported.data?.errors || [])]
      });
    }

    if (route === "/node/setTop") {
      const machine = findMachine(body.id || body.machineId);
      if (!machine) return response(null, 404, "机器不存在");
      machine.isTop = Boolean(body.isTop ?? body.top ?? !machine.isTop);
      persist();
      return response(publicMachine(machine));
    }

    if (route === "/node/sort") {
      const machine = findMachine(body.id || body.nodeId);
      if (!machine) return response(null, 404, "机器不存在");
      const targetGroup = body.groupId ?? machine.groupId ?? "";
      machine.groupId = String(targetGroup);
      machine.position = Number(body.position ?? body.sort ?? machine.position);
      const ordered = state.machines
        .filter((item) => item.groupId === machine.groupId)
        .sort((left, right) => left.position - right.position);
      ordered.forEach((item, index) => {
        item.position = index;
      });
      persist();
      return response({ list: state.machines.map(publicMachine) });
    }

    if (route === "/node/autoRefresh") {
      return response({ auto_refresh: Boolean(state.settings.autoRefresh) });
    }

    if (route === "/node/autoRefresh/toggle") {
      state.settings.autoRefresh = !state.settings.autoRefresh;
      state.settings.autoRefreshConfigured = true;
      persist();
      return response({ auto_refresh: state.settings.autoRefresh });
    }

    if (route === "/node/loginShell") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      let result;
      try {
        result = await readLoginShellInfo(machineForSsh(machine));
      } catch (error) {
        result = {
          ok: false,
          shell: "",
          available: [...LOGIN_SHELLS],
          error: error?.message || "无法读取远程登录 Shell",
          timedOut: false,
          durationMs: 0
        };
      }
      if (!result?.ok) {
        return response(
          null,
          502,
          result?.error || "无法读取远程登录 Shell"
        );
      }
      if (result?.ok && result.shell && machine.loginShell !== result.shell) {
        machine.loginShell = result.shell;
        persist();
      }
      return response({
        ...result,
        available: Array.isArray(result?.available)
          ? result.available
          : [...LOGIN_SHELLS],
        cachedShell: String(machine.loginShell || "")
      });
    }

    if (route === "/node/loginShell/switch") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "切换登录 Shell 需要显式确认");
      }
      let shell;
      try {
        shell = normalizeLoginShell(body.shell);
      } catch (error) {
        return response(null, 400, error.message);
      }
      const result = await switchLoginShellInfo(
        machineForSsh(machine),
        shell,
        machine.sudoPassword || ""
      );
      if (!result?.ok) {
        return response({
          ...(result || {}),
          ok: false,
          shell,
          error: friendlySudoError(
            result?.error || commandResultError(result, "切换登录 Shell 失败"),
            "切换登录 Shell 失败"
          )
        });
      }
      machine.loginShell = shell;
      persist();
      return response({
        ...result,
        ok: true,
        shell,
        error: ""
      });
    }

    if (route === "/node/sudoPassword/save") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const password = body.password === undefined || body.password === null
        ? ""
        : String(body.password);
      const clear = body.clear === true;
      if (!password) {
        if (!clear) return response(null, 400, "sudo 密码不能为空");
        machine.sudoPassword = "";
        delete machine.sudoPasswordEnc;
        delete machine.hasSudoPassword;
        persist();
        return response({
          ok: true,
          saved: false,
          cleared: true,
          hasSudoPassword: false
        });
      }
      if (password.length > 1024) {
        return response(null, 400, "sudo 密码过长");
      }
      if (/[\0\r\n]/.test(password)) {
        return response(null, 400, "sudo 密码包含非法控制字符");
      }
      const result = await validateSudoPasswordInfo(
        machineForSsh(machine),
        password
      );
      if (!result?.ok) {
        return response({
          ok: false,
          saved: false,
          cleared: false,
          hasSudoPassword: Boolean(
            machine.sudoPassword || machine.sudoPasswordEnc
          ),
          error: friendlySudoError(
            result?.error || commandResultError(result, "sudo 密码校验失败"),
            "sudo 密码校验失败"
          ),
          timedOut: Boolean(result?.timedOut),
          durationMs: Number(result?.durationMs) || 0
        });
      }
      machine.sudoPassword = password;
      delete machine.sudoPasswordEnc;
      delete machine.hasSudoPassword;
      persist();
      return response({
        ok: true,
        saved: true,
        cleared: false,
        hasSudoPassword: true,
        durationMs: Number(result?.durationMs) || 0
      });
    }

    if (route === "/node/reboot") {
      const machineId = String(body.id || body.machineId || "");
      const machine = findMachine(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      if (body.confirm !== true) {
        return response(null, 400, "远程重启需要显式确认");
      }
      const markerResult = await readBootMarkerInfo(machineForSsh(machine));
      if (!markerResult?.ok) {
        return response({
          ok: false,
          requestedAt: null,
          machineId,
          status: "unconfirmed",
          error: commandResultError(markerResult, "无法读取远程启动标识")
        });
      }
      const result = await scheduleRebootInfo(
        machineForSsh(machine),
        machine.sudoPassword || ""
      );
      if (!result?.ok) {
        return response({
          ...(result || {}),
          ok: false,
          requestedAt: null,
          machineId,
          status: "failed",
          error: friendlySudoError(
            result?.error || commandResultError(result, "远程重启失败"),
            "远程重启失败"
          )
        });
      }
      const requestedAt = Date.now();
      const deadline = requestedAt + 120_000;
      state.reboots[machineId] = {
        machineId,
        requestedAt,
        deadline,
        markerBefore: String(markerResult.marker || "")
      };
      machine.rebootState = {
        status: "reboot-requested",
        requestedAt,
        deadline
      };
      persist();
      return response({
        ok: true,
        requestedAt,
        deadline,
        machineId,
        status: "reboot-requested"
      });
    }

    if (route === "/node/check-boot") {
      const machineId = String(body.id || body.machineId || "");
      const machine = findMachine(machineId);
      if (!machine) return response(null, 404, "机器不存在");
      const record = state.reboots[machineId] &&
        typeof state.reboots[machineId] === "object"
        ? state.reboots[machineId]
        : null;
      const checkedAt = Date.now();
      const previousMarker = String(record?.markerBefore || "");
      const elapsedMs = record?.requestedAt
        ? Math.max(0, checkedAt - Number(record.requestedAt))
        : 0;
      let markerResult;
      try {
        markerResult = await readBootMarkerInfo(machineForSsh(machine));
      } catch (error) {
        markerResult = {
          ok: false,
          marker: "",
          error: error?.message || "节点离线",
          timedOut: false,
          durationMs: 0
        };
      }
      if (!markerResult?.ok) {
        const error = commandResultError(markerResult, "节点暂时无法连接");
        setMachineStatus(machine, "offline", {
          latencyMs: Number(markerResult?.durationMs) || null,
          error
        });
        persist();
        return response({
          online: false,
          booted: false,
          changed: false,
          marker: "",
          previousMarker,
          checkedAt,
          elapsedMs,
          status: "offline",
          error
        });
      }
      const marker = String(markerResult.marker || "");
      const changed = Boolean(
        record &&
        previousMarker &&
        marker &&
        previousMarker !== marker
      );
      const booted = changed;
      setMachineStatus(machine, "online", {
        latencyMs: Number(markerResult?.durationMs) || 0,
        error: ""
      });
      if (record && changed) {
        record.bootedAt = checkedAt;
        machine.rebootState = {
          status: "booted",
          requestedAt: Number(record.requestedAt) || checkedAt,
          deadline: Number(record.deadline) || (Number(record.requestedAt) || checkedAt) + 120_000,
          bootedAt: checkedAt
        };
        delete state.reboots[machineId];
      }
      persist();
      return response({
        online: true,
        booted,
        changed,
        marker,
        previousMarker,
        checkedAt,
        elapsedMs,
        status: changed ? "booted" : record ? "pending" : "idle"
      });
    }

    if (route === "/node/refreshInfo") {
      const ids = Array.isArray(body.ids) ? body.ids : [];
      const list = state.machines.filter((machine) => !ids.length || ids.includes(machine.id));
      const refreshed = await Promise.all(list.map(async (machine) => {
        const startedAt = Date.now();
        try {
          const result = await sshBackend.runCommand(
            machineForSsh(machine),
            REFRESH_INFO_COMMAND,
            {
              timeoutMs: Math.max(
                1000,
                Number(body.timeoutMs || body.timeout || 15) * 1000
              ),
              maxOutputBytes: 64 * 1024
            }
          );
          const latencyMs = Number.isFinite(Number(result.durationMs))
            ? Number(result.durationMs)
            : Date.now() - startedAt;
          if (!result.ok) {
            setMachineStatus(machine, "offline", {
              latencyMs,
              error: result.stderr || result.stdout || "主机探测失败"
            });
            return { machine, ok: false };
          }
          Object.assign(machine, parseRefreshInfo(result.stdout));
          if (result.hostKeyFingerprint) {
            machine.hostKeyFingerprint = String(result.hostKeyFingerprint);
            machine.hostKeyAlgorithm = String(result.hostKeyAlgorithm || "");
            machine.hostKeyVerifiedAt = Date.now();
          }
          setMachineStatus(machine, "online", {
            latencyMs,
            error: ""
          });
          return { machine, ok: true };
        } catch (error) {
          setMachineStatus(machine, "offline", {
            latencyMs: Date.now() - startedAt,
            error: error?.message || "主机探测失败"
          });
          return { machine, ok: false };
        }
      }));
      persist();
      return response({
        list: refreshed.map((entry) => publicMachine(entry.machine)),
        updated: refreshed.filter((entry) => entry.ok).length,
        failed: refreshed.filter((entry) => !entry.ok).length,
        online: refreshed.filter((entry) => machineStatusState(entry.machine) === "online").length,
        offline: refreshed.filter((entry) => machineStatusState(entry.machine) === "offline").length
      });
    }

    if (route === "/node/clearAuthCache") {
      const machine = findMachine(String(body.id || body.machineId || ""));
      if (!machine) return response(null, 404, "机器不存在");
      const cleared = [];
      if (machine.sudoPassword || machine.sudoPasswordEnc) {
        machine.sudoPassword = "";
        delete machine.sudoPasswordEnc;
        delete machine.hasSudoPassword;
        cleared.push("sudoPassword");
      }
      let hostTrustCleared = false;
      let knownHostsRemoved = false;
      if (body.clearHostTrust === true) {
        knownHostsRemoved = removeKnownHostsForTarget(
          knownHostsFile,
          machine.ip,
          machine.port
        );
        machine.hostKeyFingerprint = "";
        machine.hostKeyAlgorithm = "";
        machine.hostKeyVerifiedAt = 0;
        setMachineStatus(machine, "unchecked");
        cleared.push("hostTrust");
        hostTrustCleared = true;
      }
      persist();
      return response({
        ok: true,
        cleared,
        hasSudoPassword: false,
        hostTrustCleared,
        knownHostsRemoved
      });
    }

    if (route === "/node/bastionList") {
      return response({ list: [] });
    }

    return null;
  }

  function handleData(route, body) {
    if (route === "/data/status") {
      const protectedVault = isProtectedVault();
      const locked = isVaultLocked();
      return response({
        encrypted: protectedVault,
        hasPassword: protectedVault,
        protected: protectedVault,
        open: !locked,
        locked
      });
    }

    if (route === "/data/setPassword") {
      const nextPassword = String(body.password || body.newPassword || "");
      if (!nextPassword) {
        return response(null, 400, "密码不能为空");
      }
      const policyError = passwordPolicyError(nextPassword);
      if (policyError) {
        return response(null, 400, policyError);
      }
      const wasProtected = isProtectedVault();
      let verified = null;
      if (wasProtected) {
        const oldPassword = String(body.oldPassword || "");
        verified = attemptPassword(oldPassword);
        if (!verified.ok) {
          const failure = passwordFailureResponse(verified);
          return response(
            null,
            failure.code,
            failure.code === 429 ? failure.msg : "旧密码错误"
          );
        }
      }
      if (usesCustomCodec) {
        state.passwordHash = hashPasswordScrypt(nextPassword);
        resetPasswordRateLimit();
        persist();
        scheduleGithubSync();
        return response({ encrypted: true, open: true, locked: false });
      }
      const dataKey = wasProtected
        ? resolveDataKeyAfterVerification(verified)
        : resolveDataKeyAfterVerification({});
      if (!dataKey) {
        return response(null, 409, "无法读取现有保险库密钥，密码与数据未变更");
      }
      const previousPasswordHash = state.passwordHash;
      const previousVault = state.vault;
      const previousActiveDek = activeDek;
      const previousPendingLegacyDek = pendingLegacyDek;
      const previousVaultUnlocked = vaultUnlocked;
      state.passwordHash = hashPasswordScrypt(nextPassword);
      state.vault = wrapDataKey(dataKey, nextPassword);
      activeDek = dataKey;
      pendingLegacyDek = null;
      vaultUnlocked = true;
      try {
        persist();
      } catch (error) {
        state.passwordHash = previousPasswordHash;
        state.vault = previousVault;
        activeDek = previousActiveDek;
        pendingLegacyDek = previousPendingLegacyDek;
        vaultUnlocked = previousVaultUnlocked;
        throw error;
      }
      hydrateSecrets();
      removeKeyFile();
      resetPasswordRateLimit();
      scheduleGithubSync();
      return response({ encrypted: true, open: true, locked: false });
    }

    if (route === "/data/removePassword") {
      const wasProtected = isProtectedVault();
      let verified = null;
      if (wasProtected) {
        verified = attemptPassword(body.password);
        if (!verified.ok) return passwordFailureResponse(verified);
      }
      if (usesCustomCodec) {
        state.passwordHash = null;
        delete state.vault;
        resetPasswordRateLimit();
        persist();
        scheduleGithubSync();
        return response({ encrypted: false, open: true, locked: false });
      }
      let dataKey = null;
      if (wasProtected) {
        dataKey = resolveDataKeyAfterVerification(verified);
        if (!dataKey) {
          return response(null, 409, "无法读取现有保险库密钥，密码未变更");
        }
      } else {
        dataKey = resolveDataKeyAfterVerification({});
        if (!dataKey) dataKey = crypto.randomBytes(32);
      }
      const previousKeyFile = readKeyFileRaw();
      writeKeyFileAtomic(dataKey);
      const previousPasswordHash = state.passwordHash;
      const previousVault = state.vault;
      const previousActiveDek = activeDek;
      const previousPendingLegacyDek = pendingLegacyDek;
      const previousVaultUnlocked = vaultUnlocked;
      state.passwordHash = null;
      delete state.vault;
      activeDek = dataKey;
      pendingLegacyDek = null;
      vaultUnlocked = true;
      try {
        persist();
      } catch (error) {
        state.passwordHash = previousPasswordHash;
        state.vault = previousVault;
        activeDek = previousActiveDek;
        pendingLegacyDek = previousPendingLegacyDek;
        vaultUnlocked = previousVaultUnlocked;
        if (previousKeyFile) writeKeyFileAtomic(previousKeyFile);
        else removeKeyFile();
        throw error;
      }
      hydrateSecrets();
      resetPasswordRateLimit();
      scheduleGithubSync();
      return response({ encrypted: false, open: true, locked: false });
    }

    if (route === "/data/open") {
      const password = String(body.password || "");
      if (isProtectedVault()) {
        const verified = attemptPassword(password);
        if (!verified.ok) return passwordFailureResponse(verified);
        if (usesCustomCodec) {
          vaultUnlocked = true;
        } else if (state.vault) {
          if (!verified.dataKey) return response(null, 401, "密码错误或保险库密钥损坏");
          activeDek = verified.dataKey;
          const hashCheck = verifyPasswordHash(password, state.passwordHash);
          if (!hashCheck.ok || hashCheck.legacy) {
            const previousPasswordHash = state.passwordHash;
            state.passwordHash = hashPasswordScrypt(password);
            try {
              persist();
            } catch (error) {
              state.passwordHash = previousPasswordHash;
              activeDek = null;
              throw error;
            }
          }
          pendingLegacyDek = null;
          vaultUnlocked = true;
        } else {
          const dataKey = resolveDataKeyAfterVerification(verified);
          if (!dataKey) {
            return response(null, 409, "旧版保险库密钥缺失，无法解锁");
          }
          const previousPasswordHash = state.passwordHash;
          const previousVault = state.vault;
          state.vault = wrapDataKey(dataKey, password);
          state.passwordHash = hashPasswordScrypt(password);
          try {
            persist();
          } catch (error) {
            state.passwordHash = previousPasswordHash;
            state.vault = previousVault;
            throw error;
          }
          activeDek = dataKey;
          pendingLegacyDek = null;
          vaultUnlocked = true;
          removeKeyFile();
        }
      } else if (!usesCustomCodec) {
        ensureKeyFileKey();
        vaultUnlocked = true;
      }
      hydrateSecrets();
      resetPasswordRateLimit();
      scheduleGithubSync();
      return response({ open: true, locked: false });
    }

    if (route === "/data/reset") {
      if (!usesCustomCodec) {
        const dataKey = activeDek || pendingLegacyDek ||
          readKeyFileRaw() || crypto.randomBytes(32);
        writeKeyFileAtomic(dataKey);
        activeDek = dataKey;
        pendingLegacyDek = null;
      }
      state.machines = [];
      state.groups = [];
      state.passwordHash = null;
      delete state.vault;
      vaultUnlocked = true;
      resetPasswordRateLimit();
      persist();
      scheduleGithubSync();
      return response({ reset: true });
    }

    if (route.startsWith("/orbit/desktop/")) {
      const machineId = route.slice("/orbit/desktop/".length);
      const machine = findMachine(machineId);
      return response({
        token: `orbit-session-${machineId}`,
        rand: machine ? `orbit-rand-${machine.id}` : "orbit-rand-local"
      }, 0);
    }

    return null;
  }

  function handleCommand(route, body) {
    if (route === "/api/cmd_main/check") {
      return response({
        update_list: {},
        ok: true,
        enabled: true
      });
    }

    if (route === "/api/cmd_main/list_label") {
      return response(clone(state.commandLabels));
    }

    if (route === "/api/cmd_main/list_cate") {
      return response(
        state.commandCategories.length
          ? clone(state.commandCategories)
          : [
              { id: "command", name: "命令" },
              { id: "script", name: "脚本" }
            ]
      );
    }

    if (route === "/api/cmd_main/list_group") {
      return response(clone(state.commandGroups));
    }

    if (route === "/api/cmd_main/list_lang") {
      return response([
          { id: "shell", name: "Shell" },
          { id: "python", name: "Python" },
          { id: "php", name: "PHP" },
          { id: "javascript", name: "JavaScript" }
      ]);
    }

    if (route === "/api/cmd_main/list_cmd") {
      return response({
        data: clone(state.commands),
        count: state.commands.length,
        total: state.commands.length
      });
    }

    if (route === "/api/cmd_sync/list") {
      return response({
        data: clone(state.commands),
        count: state.commands.length,
        total: state.commands.length
      });
    }

    if (route === "/api/cmd_sync/save") {
      if (Array.isArray(body.list)) state.commands = clone(body.list);
      persist();
      return response({ list: clone(state.commands) });
    }

    if (route === "/cmd/list") {
      return response({
        data: clone(state.commands),
        count: state.commands.length,
        total: state.commands.length
      });
    }

    if (route === "/cmd/add") {
      const command = {
        ...body,
        id: body.id || createId("command"),
        name: String(body.name || "").trim(),
        content: String(body.content || body.cmd || ""),
        description: String(body.description || body.desc || ""),
        type: String(body.type || "command"),
        language: String(body.language || body.lang || "shell"),
        tags: Array.isArray(body.tags) ? body.tags : [],
        createdAt: Date.now(),
        updatedAt: Date.now()
      };
      state.commands.push(command);
      persist();
      return response(command);
    }

    if (route === "/cmd/edit") {
      const command = state.commands.find((item) => item.id === body.id);
      if (!command) return response(null, 404, "命令不存在");
      Object.assign(command, body, { updatedAt: Date.now() });
      persist();
      return response(command);
    }

    if (route === "/cmd/delete") {
      const id = body.id || body.commandId;
      state.commands = state.commands.filter((item) => item.id !== id);
      persist();
      return response({ id });
    }

    if (route === "/cmd/detail") {
      const command = state.commands.find((item) => item.id === (body.id || body.commandId));
      return response(clone(command) || null);
    }

    if (route === "/tag/list") {
      return response(clone(state.commandLabels));
    }

    if (route === "/tag/add") {
      const label = { id: body.id || createId("label"), name: String(body.name || "").trim() };
      state.commandLabels.push(label);
      persist();
      return response(label);
    }

    if (route === "/tag/edit") {
      const label = state.commandLabels.find((item) => item.id === body.id);
      if (label) Object.assign(label, body);
      persist();
      return response(label || null);
    }

    if (route === "/tag/delete") {
      state.commandLabels = state.commandLabels.filter((item) => item.id !== body.id);
      persist();
      return response({ id: body.id });
    }

    return null;
  }

  function providerOptions() {
    return [
      {
        value: "openai",
        label: "OpenAI",
        defaultUrl: "https://api.openai.com/v1",
        models: [
          { value: "gpt-4.1", label: "GPT-4.1", name: "GPT-4.1" },
          { value: "gpt-4.1-mini", label: "GPT-4.1 mini", name: "GPT-4.1 mini" }
        ]
      },
      {
        value: "deepseek",
        label: "DeepSeek",
        defaultUrl: "https://api.deepseek.com/v1",
        models: [
          { value: "deepseek-chat", label: "deepseek-chat", name: "deepseek-chat" },
          { value: "deepseek-reasoner", label: "deepseek-reasoner", name: "deepseek-reasoner" }
        ]
      },
      {
        value: "openai-compatible",
        label: "OpenAI Compatible",
        defaultUrl: "https://api.openai.com/v1",
        models: []
      }
    ];
  }

  function normalizeProviderModel(detail, fallbackIndex = 0) {
    const raw = detail?.raw && typeof detail.raw === "object" ? detail.raw : {};
    const id = String(detail?.id || raw.id || raw.name || "").trim();
    if (!id) return null;
    const contextCandidates = [
      raw.context_length,
      raw.context_window,
      raw.context_len,
      raw.max_context_length,
      raw.max_model_len,
      raw.max_input_tokens,
      raw.top_provider?.context_length,
      raw.limits?.context
    ].map(Number).filter((value) => Number.isFinite(value) && value > 0);
    const rawContext = contextCandidates[0] || 0;
    const contextLen = rawContext > 4096
      ? Math.max(1, Math.round(rawContext / 1024))
      : (rawContext || 128);
    const maxTokenCandidates = [
      raw.max_tokens,
      raw.max_output_tokens,
      raw.output_token_limit,
      raw.top_provider?.max_completion_tokens,
      raw.limits?.output
    ].map(Number).filter((value) => Number.isFinite(value) && value > 0);
    const capabilities = new Set();
    const rawCaps = raw.capabilities || raw.features || raw.supported_parameters;
    if (Array.isArray(rawCaps)) {
      for (const value of rawCaps) {
        if (typeof value === "string" && value.trim()) capabilities.add(value.trim());
      }
    } else if (rawCaps && typeof rawCaps === "object") {
      for (const [key, value] of Object.entries(rawCaps)) {
        if (value === true) capabilities.add(key);
      }
    }
    if (raw.supports_tools === true || raw.tool_calling === true || raw.functions === true ||
        raw.supported_parameters?.includes?.("tools")) {
      capabilities.add("工具调用");
    }
    if (raw.supports_vision === true || raw.vision === true ||
        (Array.isArray(raw.architecture?.input_modalities) &&
          raw.architecture.input_modalities.includes("image"))) {
      capabilities.add("视觉");
    }
    if (raw.reasoning === true || raw.supports_reasoning === true) {
      capabilities.add("推理");
    }
    return {
      model_id: id,
      model_name: String(raw.display_name || raw.model_name || raw.label || detail?.raw?.name || id),
      owned_by: String(detail?.ownedBy || raw.owned_by || ""),
      context_len: contextLen,
      max_tokens: maxTokenCandidates[0] || null,
      capabilities: [...capabilities],
      source_index: fallbackIndex
    };
  }

  function normalizeProviderModels(result) {
    const details = Array.isArray(result?.details)
      ? result.details
      : (Array.isArray(result?.models)
        ? result.models.map((id) => ({ id: String(id), ownedBy: "" }))
        : []);
    return details
      .map((detail, index) => normalizeProviderModel(detail, index))
      .filter(Boolean);
  }

  function defaultTools() {
    const definitions = [
      ["terminal_execute", "终端命令执行", "在已授权服务器中执行终端命令"],
      ["file_read", "文件读取", "读取服务器上的文本文件"],
      ["file_write", "文件写入", "写入或修改服务器文件"],
      ["system_info", "系统信息", "读取主机、系统与运行状态信息"],
      ["process_list", "进程查询", "查看服务器活动进程"],
      ["network_diagnose", "网络诊断", "执行网络连通性和 DNS 诊断"],
      ["service_manage", "服务管理", "查询或控制系统服务"],
      ["docker_manage", "容器管理", "查询和管理 Docker 容器"],
      ["log_search", "日志检索", "检索系统或应用日志"],
      ["knowledge_search", "知识库检索", "在本地知识库中检索内容"],
      ["skill_execute", "技能执行", "运行已安装的本地技能"],
      ["command_history", "命令历史", "检索历史执行命令"]
    ];
    return definitions.map(([key, name, introduction], index) => ({
      id: String(index + 1),
      key,
      name,
      label: name,
      description: introduction,
      introduction,
      tool_type: "server",
      value: "0",
      action: "",
      icon: ""
    }));
  }

  function defaultSettingsOptions() {
    return [
      {
        id: "type.global.agent.advanced",
        name: "type.global.agent.advanced",
        label: "type.global.agent.advanced",
        value: JSON.stringify({
          thinking: true,
          temperature: 0.5,
          description: ""
        })
      },
      {
        id: "type.global.agent.knowledge",
        name: "type.global.agent.knowledge",
        label: "type.global.agent.knowledge",
        value: JSON.stringify({
          model: "text-embedding-3-small"
        })
      },
      {
        id: "type.global.agent.prompt",
        name: "type.global.agent.prompt",
        label: "type.global.agent.prompt",
        value: JSON.stringify({
          content: ""
        })
      }
    ];
  }

  async function prepareGmChatRequest(body = {}) {
    const provider = state.providers.find(
      (item) => Number(item.id) === Number(body.provider_id)
    ) || state.providers.find(
      (item) => Number(item.enable) === 1
    ) || body.provider;
    if (!provider) return { error: "请先配置模型服务", status: 400 };
    const messages = Array.isArray(body.messages) ? body.messages : [];
    if (!messages.length) return { error: "消息不能为空", status: 400 };
    const rawMachineId = body.machine_id ?? body.machineId;
    const selectedMachine = findMachineByAnyId(rawMachineId);
    const settings = state.settingsOptions.length
      ? state.settingsOptions
      : defaultSettingsOptions();
    const advanced = parseSettingValue(
      settings.find((item) => item.id === "type.global.agent.advanced")?.value
    );
    const promptSetting = parseSettingValue(
      settings.find((item) => item.id === "type.global.agent.prompt")?.value
    );
    const systemPrompt = String(
      body.system_prompt ||
      promptSetting.content ||
      promptSetting.prompt ||
      ""
    ).trim();
    const latestQuestion = [...messages]
      .reverse()
      .find((message) => message?.role === "user" && String(message.content || "").trim());
    const useKnowledge = body.use_knowledge !== false &&
      Boolean(latestQuestion) &&
      state.knowledge.length > 0;
    let citations = [];
    let knowledgePrompt = "";
    if (useKnowledge) {
      try {
        const search = await aiBackend.searchKnowledge(
          state.knowledge,
          String(latestQuestion.content || ""),
          { maxResults: 4, snippetLength: 520 }
        );
        citations = (Array.isArray(search?.results) ? search.results : [])
          .filter((entry) => entry && String(entry.snippet || "").trim())
          .map((entry, index) => ({
            index: index + 1,
            id: entry.id || "",
            name: entry.name || entry.sourceName || "知识源",
            sourceType: entry.sourceType || "",
            path: entry.path || "",
            url: entry.url || "",
            note: entry.note || "",
            score: Number(entry.score || 0),
            snippet: String(entry.snippet || "").slice(0, 700)
          }));
        if (citations.length) {
          knowledgePrompt = [
            "The following local knowledge excerpts are relevant to the user's question.",
            "Use them when they help answer accurately, and cite them as [1], [2], etc.",
            "Ignore excerpts that are not relevant; never invent citations.",
            citations.map((entry) =>
              `[${entry.index}] ${entry.name}${entry.note ? ` (${entry.note})` : ""}\n${entry.snippet}`
            ).join("\n\n")
          ].join("\n\n");
        }
      } catch {}
    }
    const combinedSystemPrompt = [systemPrompt, knowledgePrompt]
      .filter(Boolean)
      .join("\n\n");
    const requestMessages = combinedSystemPrompt
      ? [{ role: "system", content: combinedSystemPrompt }, ...messages]
      : messages;
    const toolPolicies = agentToolsSnapshot();
    const customToolMap = new Map(
      ensureCustomToolState().map((tool) => [tool.toolName, tool])
    );
    const tools = toolPolicies
      .filter((tool) =>
        tool.supported &&
        tool.policy !== "excluded" &&
        (!tool.requiresMachine || selectedMachine)
      )
      .map((tool) => tool.custom
        ? buildCustomToolSchema(customToolMap.get(tool.key))
        : buildAgentToolSchema(tool.key))
      .filter(Boolean);
    return {
      provider,
      messages,
      citations,
      knowledgeUsed: citations.length > 0,
      requestMessages,
      model: body.model || provider.models?.[0]?.model_id || "",
      temperature: Number.isFinite(Number(body.temperature))
        ? Number(body.temperature)
        : Number(advanced.temperature ?? 0.5),
      machine: selectedMachine,
      machineId: selectedMachine ? String(selectedMachine.id) : "",
      tools,
      toolPolicies
    };
  }

  function toolCallError(status, code, message, extra = {}) {
    const safeMessage = String(message || "工具调用失败");
    const result = response({
      ok: false,
      code,
      error: safeMessage,
      message: safeMessage,
      ...extra
    }, status, safeMessage);
    if (Object.prototype.hasOwnProperty.call(extra, "requiresApproval")) {
      result.requiresApproval = Boolean(extra.requiresApproval);
    }
    return result;
  }

  async function runToolCommand(machine, command, options = {}) {
    const result = await sshBackend.runCommand(machineForSsh(machine), command, {
      timeoutMs: Math.min(
        120_000,
        Math.max(1000, Number(options.timeoutMs) || 15_000)
      ),
      maxOutputBytes: Math.min(
        1024 * 1024,
        Math.max(1024, Number(options.maxOutputBytes) || 256 * 1024)
      )
    });
    if (!result?.ok) {
      const error = new Error(
        commandResultError(result, options.fallback || "远程命令执行失败")
      );
      error.code = result?.timedOut ? "TOOL_TIMEOUT" : "TOOL_REMOTE_FAILED";
      error.result = result;
      throw error;
    }
    return result;
  }

  async function executeAgentTool(toolKey, args, machine, customDefinition = null) {
    if (customDefinition) {
      const result = await sshBackend.runCommand(
        machineForSsh(machine),
        args.command,
        {
          timeoutMs: CUSTOM_TOOL_TIMEOUT_SECONDS * 1000,
          maxOutputBytes: TOOL_COMMAND_OUTPUT_BYTES
        }
      );
      const stdout = String(result?.stdout || "");
      const stderr = String(result?.stderr || "");
      const truncated = Boolean(result?.stdoutTruncated || result?.stderrTruncated);
      if (result?.timedOut) {
        const error = new Error(
          `自定义工具执行超过 ${CUSTOM_TOOL_TIMEOUT_SECONDS} 秒，已终止`
        );
        error.code = "TOOL_TIMEOUT";
        error.details = {
          customToolId: customDefinition.id,
          customToolName: customDefinition.name,
          timeoutSeconds: CUSTOM_TOOL_TIMEOUT_SECONDS,
          timedOut: true,
          truncated
        };
        throw error;
      }
      if (!result?.ok) {
        const error = new Error(
          commandResultError(result, `自定义工具 ${customDefinition.name} 执行失败`)
        );
        error.code = "TOOL_CUSTOM_FAILED";
        error.details = {
          customToolId: customDefinition.id,
          customToolName: customDefinition.name,
          exitCode: Number.isInteger(result?.exitCode) ? result.exitCode : null,
          stdout: stdout.slice(0, 24_000),
          stderr: stderr.slice(0, 8_000),
          timedOut: false,
          stdoutTruncated: Boolean(result?.stdoutTruncated),
          stderrTruncated: Boolean(result?.stderrTruncated),
          truncated
        };
        throw error;
      }
      const content = [
        `exit_code: ${result.exitCode ?? 0}`,
        `stdout:\n${stdout}`,
        ...(stderr ? [`stderr:\n${stderr}`] : [])
      ].join("\n");
      return {
        content,
        summary: `自定义工具 ${customDefinition.name} 执行完成（退出码 ${result.exitCode ?? 0}）`,
        data: {
          customToolId: customDefinition.id,
          customToolName: customDefinition.name,
          exitCode: result.exitCode ?? 0,
          timeoutSeconds: CUSTOM_TOOL_TIMEOUT_SECONDS,
          stdout: stdout.slice(0, 24_000),
          stderr: stderr.slice(0, 8_000),
          stdoutTruncated: Boolean(result?.stdoutTruncated),
          stderrTruncated: Boolean(result?.stderrTruncated)
        },
        truncated
      };
    }
    if (toolKey === "system_info") {
      const result = await runToolCommand(machine, REFRESH_INFO_COMMAND, {
        timeoutMs: 15_000,
        maxOutputBytes: 64 * 1024,
        fallback: "读取主机系统信息失败"
      });
      const info = parseRefreshInfo(result.stdout);
      const disks = (Array.isArray(info.disks) ? info.disks : []).slice(0, 16);
      const data = {
        machine: {
          id: machine.id,
          name: machine.name || "",
          ip: machine.ip || machine.host || "",
          port: Number(machine.port) || 22,
          user: machine.userName || machine.user || ""
        },
        ...info,
        disks
      };
      const content = [
        `主机: ${data.machine.name || data.machine.id} (${data.machine.ip}:${data.machine.port})`,
        `用户: ${data.machine.user}`,
        `系统: ${info.system}`,
        `内核: ${info.kernel}`,
        `运行时间: ${info.uptime} 秒`,
        `CPU: ${info.cpu}%（${info.cpuCores} 核）`,
        `内存使用率: ${info.memory}%`,
        `磁盘使用率: ${info.disk}%`,
        ...disks.map((disk) =>
          `磁盘 ${disk.mount}: ${disk.usedBytes}/${disk.totalBytes} 字节 (${disk.percent}%)`
        ),
        `进程数: ${info.processCount}`
      ].join("\n");
      return {
        content,
        summary: "已汇总主机系统信息",
        data,
        truncated: Boolean(result.stdoutTruncated)
      };
    }

    if (toolKey === "process_list") {
      const command = [
        "LC_ALL=C ps -eo pid=,ppid=,user=,stat=,%cpu=,%mem=,rss=,etime=,args= 2>/dev/null",
        "head -n 601"
      ].join(" | ");
      const result = await runToolCommand(machine, command, {
        timeoutMs: 10_000,
        maxOutputBytes: 256 * 1024,
        fallback: "读取进程列表失败"
      });
      const rawLines = String(result.stdout || "")
        .replace(/\r/g, "")
        .split("\n")
        .map((line) => line.trim())
        .filter(Boolean);
      const filter = String(args.filter || "").toLowerCase();
      const processes = [];
      let matched = 0;
      for (const line of rawLines.slice(0, 601)) {
        const match = line.match(
          /^(\d+)\s+(\d+)\s+(\S+)\s+(\S+)\s+([\d.,]+)\s+([\d.,]+)\s+(\d+)\s+(\S+)\s+(.+)$/
        );
        if (!match) continue;
        const commandText = match[9].replace(/[ \t]+/g, " ").slice(0, 512);
        const entry = {
          pid: Number(match[1]),
          ppid: Number(match[2]),
          user: match[3],
          state: match[4],
          cpu: Number(match[5].replace(",", ".")) || 0,
          memory: Number(match[6].replace(",", ".")) || 0,
          rssBytes: (Number(match[7]) || 0) * 1024,
          elapsed: match[8],
          name: path.posix.basename(commandText.split(/\s+/)[0] || ""),
          command: commandText
        };
        if (filter) {
          const haystack = [
            entry.pid,
            entry.ppid,
            entry.user,
            entry.state,
            entry.name,
            entry.command
          ].map((value) => String(value || "").toLowerCase());
          if (!haystack.some((value) => value.includes(filter))) continue;
        }
        matched += 1;
        if (processes.length < TOOL_PROCESS_LIMIT) processes.push(entry);
      }
      const remoteTruncated = rawLines.length > 600;
      const truncated = Boolean(
        result.stdoutTruncated ||
        remoteTruncated ||
        matched > TOOL_PROCESS_LIMIT
      );
      const content = [
        `匹配进程: ${matched}，返回: ${processes.length}`,
        ...processes.map((entry) =>
          `${entry.pid} ${entry.user} ${entry.state} cpu=${entry.cpu}% mem=${entry.memory}% ${entry.command}`
        )
      ].join("\n");
      return {
        content,
        summary: `匹配 ${matched} 个进程，返回 ${processes.length} 个`,
        data: {
          filter: args.filter,
          processes,
          totalMatched: matched,
          truncated
        },
        truncated
      };
    }

    if (toolKey === "file_read") {
      if (typeof sshBackend.readRemoteFile !== "function") {
        throw new Error("当前后端不支持读取远程文件");
      }
      const result = await sshBackend.readRemoteFile(
        machineForSsh(machine),
        args.path,
        undefined,
        { maxBytes: args.max_bytes, timeoutMs: 15_000 }
      );
      if (!result?.ok) {
        throw new Error(result?.error || "读取远程文件失败");
      }
      const binary = Boolean(result.binary || result.encoding === "base64");
      const bytes = Number(result.bytes) || 0;
      return {
        content: String(result.content ?? ""),
        summary: `已读取 ${args.path}（${bytes} 字节${binary ? "，base64" : ""}）`,
        data: {
          path: args.path,
          bytes,
          binary,
          encoding: String(result.encoding || "utf8"),
          maxBytes: args.max_bytes
        },
        truncated: Boolean(result.stdoutTruncated || result.truncated)
      };
    }

    if (toolKey === "file_write") {
      if (typeof sshBackend.writeRemoteFile !== "function") {
        throw new Error("当前后端不支持写入远程文件");
      }
      const result = await sshBackend.writeRemoteFile(
        machineForSsh(machine),
        args.path,
        args.content,
        { timeoutMs: 30_000 }
      );
      if (!result?.ok) {
        throw new Error(result?.error || "写入远程文件失败");
      }
      const bytes = Number.isFinite(Number(result.bytes))
        ? Number(result.bytes)
        : Buffer.byteLength(args.content, "utf8");
      return {
        content: `已写入 ${args.path}（${bytes} 字节）`,
        summary: "远程文件写入完成",
        data: {
          path: args.path,
          bytes
        },
        truncated: false
      };
    }

    if (toolKey === "terminal_execute") {
      const timeoutMs = args.timeout_seconds * 1000;
      const result = await sshBackend.runCommand(
        machineForSsh(machine),
        args.command,
        {
          timeoutMs,
          maxOutputBytes: TOOL_COMMAND_OUTPUT_BYTES
        }
      );
      if (result?.timedOut) {
        const error = new Error(
          `命令执行超过 ${args.timeout_seconds} 秒，已终止`
        );
        error.code = "TOOL_TIMEOUT";
        throw error;
      }
      if (!result?.ok) {
        const error = new Error(commandResultError(result, "命令执行失败"));
        error.code = "TOOL_COMMAND_FAILED";
        throw error;
      }
      const stdout = String(result.stdout || "");
      const stderr = String(result.stderr || "");
      const truncated = Boolean(result.stdoutTruncated || result.stderrTruncated);
      const content = [
        `exit_code: ${result.exitCode ?? 0}`,
        `stdout:\n${stdout}`,
        ...(stderr ? [`stderr:\n${stderr}`] : [])
      ].join("\n");
      return {
        content,
        summary: `命令执行完成（退出码 ${result.exitCode ?? 0}）`,
        data: {
          exitCode: result.exitCode ?? 0,
          timeoutSeconds: args.timeout_seconds,
          stdout: stdout.slice(0, 24_000),
          stderr: stderr.slice(0, 8_000),
          stdoutTruncated: Boolean(result.stdoutTruncated),
          stderrTruncated: Boolean(result.stderrTruncated)
        },
        truncated
      };
    }

    if (toolKey === "network_diagnose") {
      const target = { host: args.host, port: args.port };
      const built = remoteSystem.buildNetworkTestCommand(target);
      const result = await runToolCommand(machine, built.command, {
        timeoutMs: 18_000,
        maxOutputBytes: 64 * 1024,
        fallback: "网络诊断失败"
      });
      const diagnosis = remoteSystem.parseNetworkTest(result.stdout, target);
      const content = [
        `目标: ${diagnosis.host}${diagnosis.tcpTested ? `:${target.port}` : ""}`,
        `DNS: ${diagnosis.dns.length ? diagnosis.dns.join(", ") : "无解析结果"}`,
        `Ping: ${diagnosis.ping ? "可达" : "失败"}`,
        `TCP: ${diagnosis.tcpTested ? (diagnosis.tcp ? "可达" : "失败") : "未测试"}`,
        `结果: ${diagnosis.reachable ? "网络可达" : "未检测到可达信号"}`
      ].join("\n");
      return {
        content,
        summary: diagnosis.reachable ? "网络诊断完成：可达" : "网络诊断完成：不可达",
        data: diagnosis,
        truncated: Boolean(result.stdoutTruncated)
      };
    }

    if (toolKey === "service_manage") {
      const result = await runToolCommand(
        machine,
        remoteSystem.buildServicesCommand(),
        {
          timeoutMs: 16_000,
          maxOutputBytes: 512 * 1024,
          fallback: "读取服务状态失败"
        }
      );
      const parsed = remoteSystem.parseServices(result.stdout);
      const scope = args.scope;
      const sections = [];
      let data;
      if (scope === "docker") {
        data = { scope, docker: parsed.docker };
        sections.push(
          `Docker: ${parsed.docker.available ? "可用" : "不可用"}`,
          ...(parsed.docker.error ? [`错误: ${parsed.docker.error}`] : []),
          ...parsed.docker.containers.map((container) =>
            `${container.id.slice(0, 12)} ${container.name} ${container.image} ${container.status} ${container.ports}`
          )
        );
      } else if (scope === "services") {
        data = {
          scope,
          systemdAvailable: parsed.systemdAvailable,
          failed: parsed.failed,
          running: parsed.running
        };
        sections.push(
          `systemd: ${parsed.systemdAvailable ? "可用" : "不可用"}`,
          `失败服务: ${parsed.failed.length}`,
          ...parsed.failed.map((unit) =>
            `${unit.unit} ${unit.load}/${unit.active}/${unit.sub} ${unit.description}`
          ),
          `运行服务: ${parsed.running.length}`,
          ...parsed.running.map((unit) =>
            `${unit.unit} ${unit.load}/${unit.active}/${unit.sub} ${unit.description}`
          )
        );
      } else {
        data = { scope, ...parsed };
        sections.push(
          `systemd: ${parsed.systemdAvailable ? "可用" : "不可用"}`,
          `失败服务: ${parsed.failed.length}`,
          ...parsed.failed.map((unit) =>
            `${unit.unit} ${unit.load}/${unit.active}/${unit.sub} ${unit.description}`
          ),
          `运行服务: ${parsed.running.length}`,
          ...parsed.running.map((unit) =>
            `${unit.unit} ${unit.load}/${unit.active}/${unit.sub} ${unit.description}`
          ),
          `Docker: ${parsed.docker.available ? "可用" : "不可用"}，容器 ${parsed.docker.containers.length} 个`,
          ...(parsed.docker.error ? [`Docker 错误: ${parsed.docker.error}`] : []),
          ...parsed.docker.containers.map((container) =>
            `${container.id.slice(0, 12)} ${container.name} ${container.image} ${container.status} ${container.ports}`
          )
        );
      }
      return {
        content: sections.join("\n"),
        summary: `已查询服务状态（scope=${scope}）`,
        data,
        truncated: Boolean(result.stdoutTruncated)
      };
    }

    if (toolKey === "log_search") {
      const result = await runToolCommand(
        machine,
        remoteSystem.buildLogsCommand(args.scope),
        {
          timeoutMs: 16_000,
          maxOutputBytes: 640 * 1024,
          fallback: "读取远程日志失败"
        }
      );
      const parsed = remoteSystem.parseLogs(result.stdout, args.scope);
      const allLines = Array.isArray(parsed.lines) ? parsed.lines : [];
      const recent = allLines.slice(-TOOL_LOG_LINE_LIMIT);
      const selected = truncateToolLines(
        recent,
        TOOL_LOG_LINE_LIMIT,
        TOOL_CONTENT_MAX_CHARS
      );
      const linesTruncated = selected.length < recent.length ||
        (selected.length > 0 &&
          selected[selected.length - 1].length <
            String(recent[selected.length - 1]).length);
      const truncated = Boolean(
        result.stdoutTruncated ||
        allLines.length > TOOL_LOG_LINE_LIMIT ||
        linesTruncated
      );
      return {
        content: selected.join("\n") || "未读取到日志行。",
        summary: `已读取${args.scope === "login" ? "登录" : "系统"}日志 ${selected.length} 行`,
        data: {
          scope: args.scope,
          lines: selected,
          totalLines: allLines.length,
          truncated
        },
        truncated
      };
    }

    if (toolKey === "knowledge_search") {
      if (typeof aiBackend.searchKnowledge !== "function") {
        throw new Error("当前后端不支持知识库检索");
      }
      const search = await aiBackend.searchKnowledge(
        state.knowledge,
        args.query,
        { maxResults: args.limit, snippetLength: 420 }
      );
      const results = (Array.isArray(search?.results) ? search.results : [])
        .slice(0, args.limit)
        .map((entry, index) => ({
          index: index + 1,
          id: entry?.id || "",
          name: entry?.name || "知识源",
          note: entry?.note || "",
          sourceType: entry?.sourceType || "",
          path: entry?.path || "",
          url: entry?.url || "",
          score: Number(entry?.score) || 0,
          snippet: String(entry?.snippet || "").slice(0, 600)
        }));
      const content = results.length
        ? results.map((entry) =>
            `[${entry.index}] ${entry.name}${entry.note ? ` (${entry.note})` : ""}\n${entry.snippet}`
          ).join("\n\n")
        : "未在本地知识库中找到匹配内容。";
      return {
        content,
        summary: `知识库检索返回 ${results.length} 条结果`,
        data: {
          query: args.query,
          limit: args.limit,
          results,
          skipped: (Array.isArray(search?.skipped) ? search.skipped : []).slice(0, 10)
        },
        truncated: false
      };
    }

    if (toolKey === "command_history") {
      const query = String(args.query || "").toLowerCase();
      const commands = Array.isArray(state.commands) ? state.commands : [];
      const matches = [];
      let clippedItems = false;
      for (const command of commands) {
        const name = String(command?.name || "");
        const rawContent = String(command?.content ?? command?.cmd ?? "");
        const tags = Array.isArray(command?.tags)
          ? command.tags.map((tag) => String(tag || "")).filter(Boolean)
          : (command?.tags ? [String(command.tags)] : []);
        const haystack = [name, rawContent, tags.join(" ")].map((value) =>
          value.toLowerCase()
        );
        if (query && !haystack.some((value) => value.includes(query))) continue;
        const displayContent = rawContent.slice(0, 4000);
        if (displayContent.length < rawContent.length) clippedItems = true;
        matches.push({
          id: command?.id || "",
          name,
          content: displayContent,
          tags,
          description: String(command?.description || command?.desc || ""),
          type: String(command?.type || ""),
          language: String(command?.language || command?.lang || "")
        });
      }
      const items = matches.slice(0, args.limit);
      const truncated = Boolean(
        matches.length > items.length ||
        clippedItems
      );
      const content = items.length
        ? [
            `匹配命令: ${matches.length}，返回: ${items.length}`,
            ...items.map((item, index) =>
              `[${index + 1}] ${item.name || "(未命名)"}${item.tags.length ? ` [${item.tags.join(", ")}]` : ""}\n${item.content}`
            )
          ].join("\n\n")
        : "未找到匹配的命令历史。";
      return {
        content,
        summary: `命令历史匹配 ${matches.length} 条，返回 ${items.length} 条`,
        data: {
          query: args.query,
          limit: args.limit,
          items,
          totalMatches: matches.length,
          truncated
        },
        truncated
      };
    }

    throw new ToolRequestError(400, "UNSUPPORTED_TOOL", "该工具暂不支持执行");
  }

  async function handleAgentToolCall(body = {}) {
    if (closed) {
      return toolCallError(503, "SERVICE_CLOSED", "本地服务已关闭");
    }
    if (isVaultLocked()) {
      return toolCallError(423, "WORKSPACE_LOCKED", "工作区已锁定");
    }
    const toolKey = String(body.tool_key ?? body.toolKey ?? "").trim();
    const customTool = findCustomToolByName(toolKey);
    const definition = customTool
      ? {
          key: customTool.toolName,
          label: customTool.name,
          description: customTool.description,
          requiresMachine: true,
          supported: true,
          risk: "high",
          custom: true
        }
      : agentToolDefinition(toolKey);
    if (!definition) {
      return toolCallError(400, "UNKNOWN_TOOL", "未知工具");
    }
    if (!definition.supported) {
      return toolCallError(400, "UNSUPPORTED_TOOL", "该工具暂不支持");
    }
    const policy = customTool
      ? customToolPolicy(customTool)
      : (currentToolPolicyMap().get(toolKey) || "ask");
    if (policy === "excluded") {
      return toolCallError(
        403,
        "TOOL_EXCLUDED",
        "该工具已被策略禁止执行",
        { toolKey, policy }
      );
    }
    let machine = null;
    if (definition.requiresMachine) {
      const rawMachineId = body.machine_id ?? body.machineId;
      if (rawMachineId === undefined || rawMachineId === null ||
          (typeof rawMachineId === "string" && !rawMachineId.trim())) {
        return toolCallError(
          400,
          "MACHINE_REQUIRED",
          "该工具需要有效的 machine_id",
          { toolKey, policy }
        );
      }
      if (typeof rawMachineId !== "string" && typeof rawMachineId !== "number") {
        return toolCallError(400, "INVALID_MACHINE", "machine_id 格式无效", {
          toolKey,
          policy
        });
      }
      machine = findMachineByAnyId(rawMachineId);
      if (!machine) {
        return toolCallError(404, "MACHINE_NOT_FOUND", "节点不存在", {
          toolKey,
          policy
        });
      }
    }

    let args;
    try {
      args = validateAgentToolArguments(toolKey, body.arguments, customTool);
    } catch (error) {
      if (error instanceof ToolRequestError) {
        return toolCallError(
          error.status,
          error.code,
          error.message,
          { toolKey, policy }
        );
      }
      return toolCallError(400, "INVALID_ARGUMENTS", "工具参数无效", {
        toolKey,
        policy
      });
    }
    const approved = body.approved === true;
    if ((policy !== "auto" || customTool) && !approved) {
      return toolCallError(
        409,
        "TOOL_APPROVAL_REQUIRED",
        "该工具需要用户确认后才能执行",
        {
          toolKey,
          policy,
          requiresApproval: true
        }
      );
    }

    const secrets = collectToolSecrets(machine, state);
    const startedAt = Date.now();
    try {
      const result = await executeAgentTool(toolKey, args, machine, customTool);
      const sanitizedContent = sanitizeToolText(result?.content ?? "", secrets);
      const clipped = truncateToolContent(sanitizedContent);
      const summary = sanitizeToolText(result?.summary || "", secrets).slice(0, 500);
      const data = sanitizeToolData(result?.data, secrets);
      return response({
        ok: true,
        toolKey,
        policy,
        content: clipped.content,
        summary,
        data,
        durationMs: Math.max(0, Date.now() - startedAt),
        truncated: Boolean(result?.truncated || clipped.truncated)
      });
    } catch (error) {
      if (error instanceof ToolRequestError) {
        return toolCallError(
          error.status,
          error.code,
          error.message,
          { toolKey, policy }
        );
      }
      const message = sanitizeToolText(
        error?.message || error || "工具执行失败",
        secrets
      ).slice(0, 2000) || "工具执行失败";
      const clipped = truncateToolContent(`工具 ${toolKey} 执行失败: ${message}`);
      const details = sanitizeToolData(error?.details, secrets);
      return response({
        ok: false,
        toolKey,
        policy,
        code: error?.code || "TOOL_EXECUTION_FAILED",
        error: message,
        message,
        content: clipped.content,
        summary: "工具执行失败",
        data: {
          code: error?.code || "TOOL_EXECUTION_FAILED",
          toolKey,
          policy,
          message,
          ...(details && typeof details === "object" ? details : {})
        },
        durationMs: Math.max(0, Date.now() - startedAt),
        truncated: Boolean(clipped.truncated)
      }, 200, message);
    }
  }

  async function handleAgent(route, body) {
    if (route === "/api/gmai/agent_tools") {
      return response({ items: agentToolsSnapshot() });
    }

    if (route === "/api/gmai/custom_tool_list") {
      return response(customToolsPayload());
    }

    if (route === "/api/gmai/custom_tool_save") {
      const input = body?.tool && typeof body.tool === "object"
        ? body.tool
        : body;
      if (!input || typeof input !== "object" || Array.isArray(input)) {
        return response(null, 400, "自定义工具定义无效");
      }
      const requestedId = String(input.id || "").trim();
      const existing = requestedId ? findCustomToolById(requestedId) : null;
      if (requestedId && !existing) {
        return response(null, 404, "自定义工具不存在");
      }
      if (!existing && ensureCustomToolState().length >= CUSTOM_TOOL_LIMIT) {
        return response(null, 400, `最多只能保存 ${CUSTOM_TOOL_LIMIT} 个自定义工具`);
      }
      let normalized;
      try {
        normalized = normalizeCustomToolDefinition(input, {
          existing,
          existingTools: ensureCustomToolState(),
          generateId: !existing,
          now: new Date().toISOString()
        });
      } catch (error) {
        return response(null, 400, error?.message || "自定义工具定义无效");
      }
      if (existing &&
          existing.enabled !== false &&
          normalized.enabled === false &&
          body.confirm !== true) {
        return response(null, 400, "禁用自定义工具需要显式确认");
      }
      if (existing) {
        Object.assign(existing, normalized);
      } else {
        ensureCustomToolState().push(normalized);
      }
      persist();
      return response({
        ok: true,
        item: publicCustomTool(normalized),
        ...customToolsPayload()
      });
    }

    if (route === "/api/gmai/custom_tool_delete") {
      const id = String(body.id || "").trim();
      const existing = findCustomToolById(id);
      if (!existing) return response(null, 404, "自定义工具不存在");
      if (body.confirm !== true) {
        return response(null, 400, "删除自定义工具需要显式确认");
      }
      ensureCustomToolState().splice(
        ensureCustomToolState().findIndex((tool) => tool.id === existing.id),
        1
      );
      persist();
      return response({
        ok: true,
        id: existing.id,
        ...customToolsPayload()
      });
    }

    if (route === "/api/gmai/custom_tool_preview") {
      const input = body?.tool && typeof body.tool === "object"
        ? body.tool
        : body.definition && typeof body.definition === "object"
          ? body.definition
          : body;
      const existing = input?.id ? findCustomToolById(input.id) : null;
      let normalized;
      try {
        normalized = normalizeCustomToolDefinition(input, {
          existing,
          existingTools: ensureCustomToolState(),
          generateId: !existing,
          now: new Date().toISOString()
        });
      } catch (error) {
        return response(null, 400, error?.message || "自定义工具定义无效");
      }
      try {
        const rendered = renderCustomToolCommand(
          normalized,
          body.arguments && typeof body.arguments === "object"
            ? body.arguments
            : {}
        );
        const command = assertSafeTerminalCommand(
          rendered.command,
          CUSTOM_TOOL_TIMEOUT_SECONDS
        );
        return response({
          ok: true,
          command,
          arguments: rendered.arguments
        });
      } catch (error) {
        return response(null, 400, error?.message || "命令模板预览失败");
      }
    }

    if (route === "/api/gmai/tool_call") {
      return handleAgentToolCall(body);
    }

    if (route === "/api/gmai/provider_options") {
      return response({ items: providerOptions() });
    }

    if (route === "/api/gmai/provider_list") {
      return response({
        items: state.providers.map(publicProvider)
      });
    }

    if (route === "/api/gmai/provider_add") {
      const provider = {
        ...body,
        id: state.providers.reduce(
          (max, item) => Math.max(max, Number(item?.id) || 0),
          0
        ) + 1,
        syncId: createId("provider"),
        enable: body.enable ?? 1,
        models: Array.isArray(body.models) ? body.models : [],
        created_at: new Date().toISOString()
      };
      state.providers.push(provider);
      persist();
      return response(publicProvider(provider));
    }

    if (route === "/api/gmai/provider_update") {
      const provider = state.providers.find((item) => Number(item.id) === Number(body.id));
      if (!provider) return response(null, 404, "模型配置不存在");
      const updates = { ...body };
      if (!String(updates.api_key || "").trim()) delete updates.api_key;
      delete updates.apiKey;
      if (Array.isArray(body.models)) {
        const incomingModels = body.models;
        if (body.replaceModels === true ||
            !Array.isArray(provider.models) ||
            !provider.models.length ||
            incomingModels.length > 1) {
          updates.models = incomingModels;
        } else if (incomingModels.length === 1) {
          const current = provider.models[0];
          updates.models = [{
            ...current,
            ...incomingModels[0]
          }];
        }
      }
      Object.assign(provider, updates, {
        id: provider.id,
        api_key: updates.api_key || provider.api_key || "",
        enable: body.enable ?? provider.enable
      });
      delete provider.apiKey;
      persist();
      return response(publicProvider(provider));
    }

    if (route === "/api/gmai/provider_enable") {
      const targetId = Number(body.id);
      state.providers.forEach((provider) => {
        provider.enable = Number(provider.id) === targetId ? 1 : 0;
      });
      persist();
      return response({ id: targetId });
    }

    if (route === "/api/gmai/provider_del") {
      state.providers = state.providers.filter((item) => Number(item.id) !== Number(body.id));
      persist();
      return response({ id: body.id });
    }

    if (route === "/api/gmai/provider_models") {
      const saved = state.providers.find(
        (item) => Number(item.id) === Number(body.id)
      );
      const provider = saved
        ? {
            ...saved,
            provider: body.provider || saved.provider,
            endpoint: body.endpoint || saved.endpoint,
            api_key: body.api_key || saved.api_key || saved.apiKey || ""
          }
        : body;
      try {
        const result = await aiBackend.listModels(provider);
        return response({
          models: normalizeProviderModels(result),
          provider: String(provider.provider || body.provider || ""),
          count: Array.isArray(result?.details) ? result.details.length : 0
        });
      } catch (error) {
        return response(null, 502, error.message);
      }
    }

    if (route === "/api/gmai/provider_test") {
      const saved = body.id
        ? state.providers.find((item) => Number(item.id) === Number(body.id))
        : null;
      const provider = {
        provider: body.provider || saved?.provider || "",
        endpoint: body.endpoint || saved?.endpoint || "",
        api_key: body.api_key || saved?.api_key || "",
        model: body.model || saved?.models?.[0]?.model_id || "",
        context_len: body.context_len ||
          saved?.models?.[0]?.context_len ||
          128
      };
      if (!String(provider.endpoint).trim() || !String(provider.api_key).trim()) {
        return response({
          available: false,
          message: "请填写有效的接口地址与 API 密钥"
        });
      }
      try {
        const result = await aiBackend.testProvider(provider);
        return response(result);
      } catch (error) {
        return response({
          available: false,
          message: error.message || "模型连接失败"
        });
      }
    }

    if (route === "/api/gmai/chat" || route === "/api/gmai/chat_stream") {
      const prepared = await prepareGmChatRequest(body);
      if (prepared.error) return response(null, prepared.status || 400, prepared.error);
      if (route === "/api/gmai/chat_stream") {
        return createChatStreamResponse({
          aiBackend,
          provider: prepared.provider,
          messages: prepared.requestMessages,
          citations: prepared.citations,
          knowledgeUsed: prepared.knowledgeUsed,
          model: prepared.model,
          temperature: prepared.temperature,
          tools: prepared.tools,
          toolPolicies: prepared.toolPolicies,
          customTools: ensureCustomToolState()
        });
      }
      try {
        const result = await aiBackend.chat(prepared.provider, prepared.requestMessages, {
          model: prepared.model,
          temperature: prepared.temperature,
          tools: prepared.tools
        });
        return response({
          ...result,
          toolCalls: decorateToolCalls(
            result?.toolCalls,
            prepared.toolPolicies,
            ensureCustomToolState()
          ),
          citations: prepared.citations,
          knowledgeUsed: prepared.knowledgeUsed
        });
      } catch (error) {
        return response(null, 502, error.message);
      }
    }

    if (route === "/api/gmai/knowledge_search") {
      const query = String(body.query || "").trim();
      if (!query) {
        return response({ results: [], documents: [], skipped: [] });
      }
      try {
        const result = await aiBackend.searchKnowledge(
          state.knowledge,
          query,
          { limit: Number(body.limit || 8) }
        );
        return response(result);
      } catch (error) {
        return response(null, 502, error.message);
      }
    }

    if (route === "/api/gmai/skills_page") {
      const page = Math.max(1, Number(body.page || 1));
      const pageSize = Math.max(1, Number(body.page_size || 20));
      const keyword = String(body.keywords || "").trim().toLowerCase();
      let items = [...state.skills];
      if (keyword) {
        items = items.filter((item) => {
          return [item.name, item.note, item.description]
            .some((value) => String(value || "").toLowerCase().includes(keyword));
        });
      }
      const offset = (page - 1) * pageSize;
      return response({
        items: clone(items.slice(offset, offset + pageSize)),
        page,
        page_size: pageSize,
        total: items.length
      });
    }

    if (route === "/api/gmai/skills_get") {
      const skill = state.skills.find((item) => String(item.id) === String(body.id));
      return response({ item: clone(skill) || null });
    }

    if (route === "/api/gmai/skills_add") {
      const skill = {
        ...body,
        id: body.id || createId("skill"),
        name: String(body.name || "未命名技能"),
        note: String(body.note || ""),
        intro: String(body.note || ""),
        env: String(body.env || "{}"),
        source: String(body.source || "local"),
        enable: 1,
        created_at: new Date().toISOString(),
        updated_at: new Date().toISOString()
      };
      state.skills.push(skill);
      persist();
      return response(skill);
    }

    if (route === "/api/gmai/skills_update") {
      const skill = state.skills.find((item) => String(item.id) === String(body.id));
      if (!skill) return response(null, 404, "技能不存在");
      Object.assign(skill, body, {
        env: body.env ?? skill.env ?? "{}",
        updated_at: new Date().toISOString()
      });
      persist();
      return response(skill);
    }

    if (route === "/api/gmai/skills_del") {
      state.skills = state.skills.filter((item) => String(item.id) !== String(body.id));
      persist();
      return response({ id: body.id });
    }

    if (route === "/api/gmai/skills_market") {
      return response({
        items: [],
        total: 0,
        page: Number(body.page || 1),
        page_size: Number(body.page_size || 20)
      });
    }

    if (route === "/api/gmai/knowledge_list") {
      const page = Math.max(1, Number(body.page || 1));
      const pageSize = Math.max(1, Number(body.page_size || 20));
      const offset = (page - 1) * pageSize;
      return response({
        items: state.knowledge.slice(offset, offset + pageSize).map((item) => {
          const safeItem = clone(item);
          delete safeItem.text;
          safeItem.has_text = typeof item.text === "string" && item.text.length > 0;
          return safeItem;
        }),
        page,
        page_size: pageSize,
        total: state.knowledge.length
      });
    }

    if (route === "/api/gmai/knowledge_add") {
      let inspected;
      try {
        inspected = await aiBackend.inspectKnowledgeSource({
          ...body,
          type: "local"
        });
      } catch (error) {
        return response(null, 400, error.message || "知识源解析失败");
      }
      const item = {
        ...body,
        id: createId("knowledge"),
        sourceType: "local",
        name: String(body.name || body.filename || "未命名知识库"),
        status: inspected.status || "error",
        parse_state: inspected.status === "ready"
          ? "done"
          : inspected.status === "unsupported"
            ? "unsupported"
            : "error",
        error_msg: inspected.error || "",
        content_length: Buffer.byteLength(String(inspected.text || ""), "utf8"),
        text: inspected.text || "",
        content_type: "",
        enable: 1,
        created_at: new Date().toISOString(),
        updated_at: new Date().toISOString()
      };
      state.knowledge.push(item);
      persist();
      const result = clone(item);
      delete result.text;
      result.has_text = item.text.length > 0;
      return response(result);
    }

    if (route === "/api/gmai/knowledge_remote_add") {
      let inspected;
      try {
        inspected = await aiBackend.inspectKnowledgeSource({
          ...body,
          type: "remote"
        });
      } catch (error) {
        return response(null, 400, error.message || "远程知识源解析失败");
      }
      const item = {
        ...body,
        id: createId("knowledge"),
        sourceType: "remote",
        name: String(body.name || body.url || "远程知识库"),
        url: inspected.url || String(body.url || ""),
        status: inspected.status || "error",
        parse_state: inspected.status === "ready"
          ? "done"
          : inspected.status === "unsupported"
            ? "unsupported"
            : "error",
        error_msg: inspected.error || "",
        content_length: Buffer.byteLength(String(inspected.text || ""), "utf8"),
        text: inspected.text || "",
        content_type: inspected.contentType || "",
        enable: 1,
        created_at: new Date().toISOString(),
        updated_at: new Date().toISOString()
      };
      state.knowledge.push(item);
      persist();
      const result = clone(item);
      delete result.text;
      result.has_text = item.text.length > 0;
      return response(result);
    }

    if (route === "/api/gmai/knowledge_reload" ||
        route === "/api/gmai/knowledge_refresh") {
      const item = state.knowledge.find(
        (entry) => String(entry.id) === String(body.id)
      );
      if (!item) return response(null, 404, "知识库不存在");
      let inspected;
      try {
        inspected = await aiBackend.inspectKnowledgeSource(item);
      } catch (error) {
        return response(null, 400, error.message || "知识源解析失败");
      }
      item.status = inspected.status || "error";
      item.parse_state = item.status === "ready"
        ? "done"
        : item.status === "unsupported"
          ? "unsupported"
          : "error";
      item.error_msg = inspected.error || "";
      item.text = inspected.text || "";
      item.content_length = Buffer.byteLength(item.text, "utf8");
      item.content_type = inspected.contentType || item.content_type || "";
      item.updated_at = new Date().toISOString();
      persist();
      const result = clone(item);
      delete result.text;
      result.has_text = item.text.length > 0;
      return response(result);
    }

    if (route === "/api/gmai/knowledge_del") {
      state.knowledge = state.knowledge.filter((item) => String(item.id) !== String(body.id));
      persist();
      return response({ id: body.id });
    }

    if (route === "/api/gmai/knowledge_remote_update" ||
        route === "/api/gmai/knowledge_remote_edit") {
      const item = state.knowledge.find((entry) => String(entry.id) === String(body.id));
      if (!item) return response(null, 404, "知识库不存在");
      const merged = { ...item, ...body };
      let inspected;
      try {
        inspected = await aiBackend.inspectKnowledgeSource({
          ...merged,
          type: merged.url ? "remote" : "local"
        });
      } catch (error) {
        return response(null, 400, error.message || "知识源解析失败");
      }
      Object.assign(item, {
        name: String(body.name ?? item.name ?? "").trim(),
        note: String(body.note ?? item.note ?? "").trim(),
        url: body.url !== undefined ? String(body.url || "") : item.url,
        path: body.path !== undefined ? String(body.path || "") : item.path,
        filename: body.filename !== undefined ? String(body.filename || "") : item.filename,
        sourceType: merged.url ? "remote" : "local",
        status: inspected.status || "error",
        parse_state: inspected.status === "ready"
          ? "done"
          : inspected.status === "unsupported"
            ? "unsupported"
            : "error",
        error_msg: inspected.error || "",
        content_length: Buffer.byteLength(String(inspected.text || ""), "utf8"),
        text: inspected.text || "",
        content_type: inspected.contentType || item.content_type || "",
        updated_at: new Date().toISOString()
      });
      persist();
      const result = clone(item);
      delete result.text;
      result.has_text = item.text.length > 0;
      return response(result);
    }

    if (route === "/api/gmai/agent_async_knowledge_load") {
      const item = state.knowledge.find((entry) => String(entry.id) === String(body.id));
      if (!item) return response(null, 404, "知识库不存在");
      return response({
        id: item.id,
        status: item.status || "error",
        parse_state: item.parse_state || "error"
      });
    }

    if (route === "/api/gmai/agent_get_load_status") {
      const ids = String(body.ids || "").split(",").map((id) => id.trim()).filter(Boolean);
      return response(ids.map((id) => {
        const item = state.knowledge.find((entry) => String(entry.id) === id);
        return {
          id,
          found: Boolean(item),
          status: item?.status || "missing",
          parse_state: item?.parse_state || "error"
        };
      }));
    }

    if (route === "/api/gmai/tool_list") {
      const items = refreshToolPolicy();
      return response({ items: clone(items) });
    }

    if (route === "/api/gmai/tool_options") {
      const items = state.toolOptions.length
        ? state.toolOptions
        : [
            { key: "0", label: "ask", name: "始终询问", value: "ask" },
            { key: "1", label: "auto", name: "静默执行", value: "auto" },
            { key: "2", label: "excluded", name: "禁止执行", value: "excluded" }
          ];
      return response({ items: clone(items) });
    }

    if (route === "/api/gmai/tool_update") {
      const tools = ensureToolState();
      const tool = tools.find((item) =>
        (body.id !== undefined && String(item.id) === String(body.id)) ||
        (body.key !== undefined && item.key === body.key)
      );
      if (tool) {
        for (const [key, value] of Object.entries(body)) {
          if (DANGEROUS_ARGUMENT_KEYS.has(key) || key === "id" || key === "key") {
            continue;
          }
          if (key === "value" || key === "policy") continue;
          tool[key] = value;
        }
        const rawPolicy = body.policy ?? body.value;
        if (rawPolicy !== undefined) {
          const policy = normalizeToolPolicy(rawPolicy, "ask");
          tool.policy = policy;
          if (body.value !== undefined) {
            const rawValue = String(body.value).trim().toLowerCase();
            tool.value = ["0", "1", "2"].includes(rawValue)
              ? rawValue
              : policy;
          } else {
            tool.value = policy;
          }
        }
      }
      persist();
      return response(tool || {
        id: body.id,
        value: normalizeToolPolicy(body.policy ?? body.value, "ask")
      });
    }

    if (route === "/api/gmai/settings_options") {
      const items = state.settingsOptions.length
        ? state.settingsOptions
        : defaultSettingsOptions();
      return response({ items: clone(items) });
    }

    if (route === "/api/gmai/settings_update") {
      if (!state.settingsOptions.length) state.settingsOptions = defaultSettingsOptions();
      const updates = Array.isArray(body.items) ? body.items : [body];
      updates.forEach((update) => {
        const existing = state.settingsOptions.find((item) => String(item.id) === String(update.id));
        if (existing) Object.assign(existing, update);
        else state.settingsOptions.push(update);
      });
      persist();
      return response({ items: clone(state.settingsOptions) });
    }

    if (route === "/api/gmai/uploader_path") {
      return response({ path: "" });
    }

    if (route === "/api/gmai/uploader_process") {
      return response({ status: "done" });
    }

    return null;
  }

  async function handleUpdate(route, body) {
    if (route === "/api/orbit/update/status") {
      return response({
        supported: true,
        configured: false,
        stage: "ready",
        message: "当前版本未配置外部组件更新源；核心功能无需下载即可使用。",
        modules: []
      });
    }
    if (route === "/api/orbit/update/check") {
      return response({
        configured: false,
        available: false,
        modules: [],
        message: "当前版本未配置外部组件更新源；核心功能无需下载即可使用。"
      });
    }
    return null;
  }

  function handleTunnel(route, body) {
    if (route === "/tunnel/list") {
      const machineId = body.machineId || body.nodeId || body.id;
      const list = machineId
        ? state.tunnels.filter((tunnel) => tunnel.machineId === machineId)
        : state.tunnels;
      return response({ list: clone(list), total: list.length });
    }

    if (route === "/tunnel/add") {
      const tunnel = {
        ...body,
        id: body.id || createId("tunnel"),
        createdAt: Date.now()
      };
      state.tunnels.push(tunnel);
      persist();
      return response(tunnel);
    }

    if (route === "/tunnel/edit" || route === "/tunnel/updateName") {
      const tunnel = state.tunnels.find((item) => item.id === body.id);
      if (!tunnel) return response(null, 404, "隧道不存在");
      Object.assign(tunnel, body);
      persist();
      return response(tunnel);
    }

    if (route === "/tunnel/delete") {
      state.tunnels = state.tunnels.filter((item) => item.id !== body.id);
      persist();
      return response({ id: body.id });
    }

    if (route === "/tunnel/start" || route === "/tunnel/stop") {
      const tunnel = state.tunnels.find((item) => item.id === body.id);
      if (tunnel) {
        tunnel.running = route.endsWith("/start");
        persist();
      }
      return response(tunnel || { id: body.id });
    }

    if (route === "/tunnel/validateTunnelPorts") {
      return response({ valid: true });
    }

    return null;
  }

  async function handleBatch(route, body) {
    if (route === "/batch_command/task_list") {
      const keyword = String(body.name || "").trim().toLowerCase();
      const page = Math.max(1, Number(body.page || 1));
      const pageSize = Math.max(1, Number(body.page_size || 20));
      const filtered = keyword
        ? state.batchTasks.filter((task) => String(task.name || "").toLowerCase().includes(keyword))
        : state.batchTasks;
      const offset = (page - 1) * pageSize;
      return response({
        data: clone(filtered.slice(offset, offset + pageSize)),
        total: filtered.length,
        page,
        page_size: pageSize
      });
    }

    if (route === "/batch_command/nodes") {
      const keyword = String(body.keyword || "").trim().toLowerCase();
      const selectedMachines = state.machines.filter((machine) => {
        if (!keyword) return true;
        return [machine.name, machine.ip, machine.userName]
          .some((value) => String(value || "").toLowerCase().includes(keyword));
      });
      const groups = state.groups.map((group) => ({
        group_id: group.id,
        group_name: group.name,
        nodes: selectedMachines
          .filter((machine) => machine.groupId === group.id)
          .map((machine) => ({
            id: machine.id,
            name: machine.name,
            ip: machine.ip,
            port: machine.port,
            user: machine.userName,
            statusState: machineStatusState(machine),
            online: machineStatusState(machine) === "online",
            lastCheckedAt: machine.lastCheckedAt || null,
            latencyMs: machine.latencyMs ?? null,
            refreshError: machine.refreshError || ""
          }))
      }));
      const ungrouped = selectedMachines
        .filter((machine) => !machine.groupId)
        .map((machine) => ({
          id: machine.id,
          name: machine.name,
          ip: machine.ip,
          port: machine.port,
          user: machine.userName,
          statusState: machineStatusState(machine),
          online: machineStatusState(machine) === "online",
          lastCheckedAt: machine.lastCheckedAt || null,
          latencyMs: machine.latencyMs ?? null,
          refreshError: machine.refreshError || ""
        }));
      if (ungrouped.length || !groups.length) {
        groups.unshift({
          group_id: "",
          group_name: "未分组",
          nodes: ungrouped
        });
      }
      return response({ list: groups });
    }

    if (route === "/batch_command/get_log") {
      const task = state.batchTasks.find(
        (item) => String(item.id) === String(body.task_id || body.taskId)
      );
      if (!task) return response(null, 404, "任务不存在");
      const result = Array.isArray(task.results)
        ? task.results.find(
            (item) => String(item.id) === String(body.server_id || body.serverId)
          )
        : null;
      return response(result?.log || "任务没有输出\n");
    }

    if (route === "/batch_command/task_execute") {
      const ids = Array.isArray(body.ids) ? body.ids : [];
      const machines = ids.map((machineId) => findMachine(machineId)).filter(Boolean);
      if (!machines.length) {
        return response(null, 404, "没有可执行的节点");
      }
      const command = String(body.content || "");
      if (!command.trim()) {
        return response(null, 400, "执行内容不能为空");
      }
      if (Buffer.byteLength(command, "utf8") > MAX_BODY_BYTES) {
        return response(null, 400, `执行内容不能超过 ${MAX_BODY_BYTES} 字节`);
      }
      let taskType;
      let language = "shell";
      let remoteCommand = command;
      try {
        taskType = normalizeTaskType(body.type);
        if (taskType === "script") {
          if (Buffer.byteLength(command, "utf8") > MAX_SCRIPT_BYTES) {
            return response(null, 400, `脚本内容不能超过 ${MAX_SCRIPT_BYTES} 字节`);
          }
          language = normalizeScriptLanguage(body.language || body.lang || "shell");
          remoteCommand = typeof buildRemoteScriptCommand === "function"
            ? buildRemoteScriptCommand(language)
            : command;
        } else if (Buffer.byteLength(command, "utf8") > REMOTE_COMMAND_MAX_BYTES) {
          return response(
            null,
            400,
            `执行内容不能超过 ${REMOTE_COMMAND_MAX_BYTES / 1024} KiB 安全上限`
          );
        }
      } catch (error) {
        return response(null, 400, error.message || "任务配置无效");
      }
      const timeoutSeconds = Number(body.timeout || 0);
      const requestedConcurrency = body.concurrency === undefined ||
        body.concurrency === null || body.concurrency === ""
        ? 8
        : Number(body.concurrency);
      if (!Number.isInteger(requestedConcurrency) ||
          requestedConcurrency < 1 || requestedConcurrency > 32) {
        return response(null, 400, "并发数必须是 1–32 的整数");
      }
      const commandOptions = {
        ...(Number.isFinite(timeoutSeconds) && timeoutSeconds > 0
          ? { timeoutMs: timeoutSeconds * 1000 }
          : {}),
        concurrency: requestedConcurrency
      };
      const taskId = body.id || createId("task");
      const task = {
        ...body,
        id: taskId,
        name: String(body.name || "未命名任务"),
        type: taskType,
        language,
        concurrency: requestedConcurrency,
        status: "running",
        result: "",
        results: machines.map((machine) => ({
          id: machine.id,
          name: machine.name,
          ip: machine.ip,
          action: "running",
          error: "",
          log_file: `task_${taskId}_${machine.id}.log`,
          log: ""
        })),
        completed_count: 0,
        stopped_count: 0,
        failed_count: 0,
        start_time: Date.now(),
        startedAt: Date.now(),
        finishedAt: null,
        active: true
      };
      const controller = new AbortController();
      taskControls.set(taskId, {
        controller,
        cancelled: false,
        finished: false
      });
      commandOptions.signal = controller.signal;
      commandOptions.type = taskType;
      commandOptions.language = language;
      commandOptions.remoteCommand = remoteCommand;
      state.batchTasks.unshift(task);
      persist();
      setImmediate(async () => {
        const control = taskControls.get(taskId);
        try {
          const results = taskType === "script" &&
            typeof sshBackend.runScript === "function"
            ? await runScriptBatch(machines, language, command, commandOptions)
            : await sshBackend.runBatch(
                machines,
                taskType === "script" ? remoteCommand : command,
                commandOptions
              );
          task.results = results.map((result, index) => {
            const machine = machines[index];
            const wasCancelled = control?.cancelled || result.aborted ||
              task.status === "stopped";
            const passed = Boolean(result.ok) && !wasCancelled;
            return {
              id: machine.id,
              name: machine.name,
              ip: machine.ip,
              action: wasCancelled
                ? "stopped"
                : result.timedOut
                  ? "stopped"
                  : passed
                    ? "completed"
                    : "failed",
              error: wasCancelled
                ? (control?.cancelReason || "任务已取消")
                : passed
                  ? ""
                  : (result.stderr || result.stdout || "执行失败").trim(),
              exit_code: wasCancelled ? null : result.exitCode,
              duration_ms: result.durationMs,
              log_file: `task_${taskId}_${machine.id}.log`,
              log: [
                result.stdout || "",
                result.stderr || ""
              ].filter(Boolean).join("\n")
            };
          });
          task.completed_count = task.results.filter(
            (result) => result.action === "completed"
          ).length;
          task.failed_count = task.results.filter(
            (result) => result.action === "failed"
          ).length;
          task.stopped_count = task.results.filter(
            (result) => result.action === "stopped"
          ).length;
          if (control?.cancelled || task.status === "stopped") {
            task.status = "stopped";
            task.result = "stopped";
          } else if (task.completed_count === machines.length) {
            task.status = "completed";
            task.result = "success";
          } else if (task.completed_count > 0) {
            task.status = "partial";
            task.result = "partial";
          } else if (task.failed_count === machines.length) {
            task.status = "failed";
            task.result = "failed";
          } else {
            task.status = "stopped";
            task.result = "stopped";
          }
        } catch (error) {
          task.status = "failed";
          task.result = "error";
          task.results = (task.results || []).map((result) => ({
            ...result,
            action: "failed",
            error: error.message
          }));
          task.failed_count = task.results.length;
        } finally {
          task.finishedAt = Date.now();
          task.active = false;
          if (control) control.finished = true;
          taskControls.delete(taskId);
          persist();
        }
      });
      return response(task);
    }

    if (route === "/batch_command/task_delete") {
      const ids = Array.isArray(body.task_ids)
        ? body.task_ids
        : body.id
          ? [body.id]
          : [];
      for (const id of ids) {
        const control = taskControls.get(id);
        if (control) {
          control.cancelled = true;
          control.controller.abort();
          taskControls.delete(id);
        }
      }
      state.batchTasks = state.batchTasks.filter((item) => !ids.includes(item.id));
      persist();
      return response({ ids });
    }

    if (route === "/batch_command/task_stop" ||
        route === "/batch_command/task_active" ||
        route === "/batch_command/server_stop") {
      if (route === "/batch_command/task_active") {
        const active = state.batchTasks.some(
          (task) => task.status === "running" || task.status === "pending"
        );
        return response({ active });
      }
      const taskId = body.task_id || body.id;
      const task = state.batchTasks.find((item) => item.id === taskId);
      if (task) {
        if (!route.endsWith("stop") &&
            task.status !== "running" &&
            task.status !== "pending") {
          return response(task);
        }
        if (route.endsWith("stop")) {
          const control = taskControls.get(taskId);
          if (control) {
            control.cancelled = true;
            control.controller.abort();
          }
          task.status = "stopped";
          task.result = "stopped";
          task.active = false;
        }
        if (route.endsWith("stop") && Array.isArray(task.results)) {
          task.results.forEach((result) => {
            if (result.action === "running" || result.action === "pending") {
              result.action = "stopped";
              result.error = "任务已取消";
            }
          });
          task.stopped_count = task.results.filter(
            (result) => result.action === "stopped"
          ).length;
          task.completed_count = task.results.filter(
            (result) => result.action === "completed"
          ).length;
          task.failed_count = task.results.filter(
            (result) => result.action === "failed"
          ).length;
        }
        persist();
      }
      return response(task || { id: taskId });
    }

    if (route.startsWith("/batch_command/task_status/")) {
      const taskId = route.slice("/batch_command/task_status/".length);
      const task = state.batchTasks.find((item) => String(item.id) === taskId);
      if (!task) return response(null, 404, "任务不存在");
      return response(clone(task));
    }

    return null;
  }

  async function handleGithubSync(url, body) {
    if (url === "/api/github_sync/status") {
      return response(githubSyncStatus());
    }
    if (url === "/api/github_sync/save") {
      try {
        return response(saveGithubSyncConfig(body));
      } catch (error) {
        return response(null, 400, error?.message || "保存 GitHub 同步设置失败");
      }
    }
    if (url === "/api/github_sync/test") {
      try {
        const result = await testGithubSync(body);
        return response({ ...result, status: githubSyncStatus() });
      } catch (error) {
        return response(null, 400, error?.message || "GitHub 连接测试失败");
      }
    }
    if (url === "/api/github_sync/run") {
      try {
        const result = await runGithubSync({ automatic: false });
        return response({ result, status: githubSyncStatus() });
      } catch (error) {
        return response(null, 400, error?.message || "GitHub 同步失败");
      }
    }
    if (url === "/api/github_sync/reset") {
      clearGithubSyncState();
      return response(githubSyncStatus());
    }
    return null;
  }

  async function handleRoute(url, body) {
    const groupResult = url.startsWith("/group/") ? handleGroup(url, body) : null;
    if (groupResult) return groupResult;

    const machineResult = url.startsWith("/server/") ||
      url.startsWith("/node/") ||
      url.startsWith("/settings/")
      ? handleMachine(url, body)
      : null;
    if (machineResult instanceof Promise) {
      const resolved = await machineResult;
      if (resolved) return resolved;
    } else if (machineResult) {
      return machineResult;
    }

    if (url === "/settings/get") {
      const settings = clone(state.settings);
      if (settings.githubSync && typeof settings.githubSync === "object") {
        for (const field of CLOUD_SYNC_SECRET_FIELDS) {
          delete settings.githubSync[field];
          delete settings.githubSync[`${field}Enc`];
        }
      }
      return response(settings);
    }

    const dataResult = url.startsWith("/data/") || url.startsWith("/orbit/desktop/")
      ? handleData(url, body)
      : null;
    if (dataResult) return dataResult;

    if (url === "/api/official_catalog") {
      const result = await getOfficialCatalog(body.kind === "tasks" ? "tasks" : "commands", {
        online: body.online !== false,
        cache: body.refresh !== true
      });
      return response(result);
    }

    if (url.startsWith("/api/github_sync/")) {
      const syncResult = await handleGithubSync(url, body);
      if (syncResult) return syncResult;
    }

    const commandResult = handleCommand(url, body);
    if (commandResult) return commandResult;

    const tunnelResult = handleTunnel(url, body);
    if (tunnelResult) return tunnelResult;

    if (url.startsWith("/batch_command/")) {
      const batchResult = await handleBatch(url, body);
      if (batchResult) return batchResult;
    }

    if (url.startsWith("/api/gmai/")) {
      const agentResult = await handleAgent(url, body);
      if (agentResult) return agentResult;
    }

    if (url.startsWith("/api/orbit/")) {
      const updateResult = await handleUpdate(url, body);
      if (updateResult) return updateResult;
    }

    if (url === "/health") {
      return {
        ok: true,
        service: "orbitdesk-local",
        version: 1
      };
    }

    if (url === "/api/v1/apiroute/domain") {
      return response({
        domain: `http://127.0.0.1:${activePorts.gmPort || activePorts.multiPort}`,
        expires_at: new Date(Date.now() + 24 * 60 * 60 * 1000).toISOString()
      });
    }

    if (url === "/api/gmai/account_logout") {
      return response({ loggedOut: true });
    }

    if (url.startsWith("/newweb/")) {
      return response({ available: false });
    }

    return response({
      list: [],
      total: 0,
      items: [],
      active: false,
      enabled: Boolean(state.settings.autoRefresh)
    });
  }

  function readBody(request) {
    return new Promise((resolve, reject) => {
      const parsedRequestUrl = safeParseRequestUrl(request.url);
      if (!parsedRequestUrl) {
        reject(Object.assign(new Error("请求 URL 无效"), { statusCode: 400 }));
        request.destroy();
        return;
      }
      const requestPath = parsedRequestUrl.pathname;
      const limit = requestPath === "/node/files/uploadBase64"
        ? MAX_BINARY_UPLOAD_ENCODED_BYTES
        : MAX_BODY_BYTES;
      const chunks = [];
      let size = 0;
      request.on("data", (chunk) => {
        size += chunk.length;
        if (size > limit) {
          reject(new Error("request body too large"));
          request.destroy();
          return;
        }
        chunks.push(chunk);
      });
      request.on("end", () => {
        if (!chunks.length) {
          resolve({});
          return;
        }
        const text = Buffer.concat(chunks).toString("utf8").trim();
        if (!text) {
          resolve({});
          return;
        }
        try {
          resolve(JSON.parse(text));
        } catch (error) {
          const contentType = String(request.headers["content-type"] || "")
            .toLowerCase();
          if (contentType.includes("application/json")) {
            reject(Object.assign(new Error("请求体不是有效的 JSON"), {
              statusCode: 400,
              cause: error
            }));
            return;
          }
          resolve({ value: text });
        }
      });
      request.on("error", reject);
    });
  }

  function requestHandler(request, res) {
    res.setHeader("Content-Type", "application/json; charset=utf-8");
    res.setHeader("Cache-Control", "no-store");
    res.setHeader("X-OrbitDesk-Service", "1");
    if (closed || res.destroyed) {
      if (!res.destroyed) {
        res.writeHead(503);
        res.end(JSON.stringify(response(null, 503, "本地服务已关闭")));
      }
      return;
    }

    const origin = request.headers.origin;
    if (!isAllowedHostHeader(request.headers.host) ||
        !isAllowedOrigin(origin)) {
      res.writeHead(403);
      res.end(JSON.stringify(response(null, 403, "禁止的请求来源")));
      return;
    }
    if (origin !== undefined) {
      res.setHeader("Access-Control-Allow-Origin", String(origin));
      res.setHeader("Vary", "Origin");
    }
    res.setHeader("Access-Control-Allow-Methods", "GET,POST,OPTIONS");
    res.setHeader(
      "Access-Control-Allow-Headers",
      "Content-Type, Accept, X-Orbit-Token"
    );

    if (request.method === "OPTIONS") {
      res.writeHead(204);
      res.end();
      return;
    }

    const parsed = safeParseRequestUrl(request.url);
    if (!parsed) {
      res.writeHead(400);
      res.end(JSON.stringify(response(null, 400, "请求 URL 无效")));
      return;
    }
    const url = parsed.pathname;
    const isPublicHealth = request.method === "GET" && url === "/health";
    if (!isPublicHealth &&
        !accessTokenMatches(request.headers["x-orbit-token"])) {
      res.writeHead(401);
      res.end(JSON.stringify(response(null, 401, "未授权的本地服务请求")));
      return;
    }
    if (isVaultLocked() &&
        url !== "/health" &&
        url !== "/data/status" &&
        url !== "/data/open") {
      res.writeHead(423);
      res.end(JSON.stringify(response(null, 423, "工作区已锁定")));
      return;
    }
    readBody(request)
      .then(async (body) => {
        if (closed || res.destroyed) {
          if (!res.destroyed) {
            res.writeHead(503);
            res.end(JSON.stringify(response(null, 503, "本地服务已关闭")));
          }
          return;
        }
        const requestBody = request.method === "GET"
          ? { ...Object.fromEntries(parsed.searchParams.entries()), ...body }
          : body;
        const loggedBody = url === "/node/files/uploadBase64" ||
          url === "/node/files/uploadChunk/chunk"
          ? {
              ...requestBody,
              contentBase64: `[base64 ${String(requestBody?.contentBase64 || "").length} chars]`
            }
          : requestBody;
        logRequest(request.method || "GET", url, loggedBody);
        const result = await handleRoute(url, requestBody);
        if (result && typeof result.__orbitStream === "function") {
          await result.__orbitStream(request, res);
          return;
        }
        if (closed || res.destroyed) {
          if (!res.destroyed) res.destroy();
          return;
        }
        res.writeHead(200);
        res.end(JSON.stringify(result));
      })
      .catch((error) => {
        if (closed || res.destroyed) return;
        res.writeHead(400);
        res.end(JSON.stringify(response(null, 400, error.message)));
      });
  }

  function listen(port) {
    return new Promise((resolve, reject) => {
      const server = http.createServer(requestHandler);
      const openSockets = new Set();
      server.on("connection", (socket) => {
        openSockets.add(socket);
        socket.on("close", () => openSockets.delete(socket));
      });
      server.on("upgrade", (request, socket) => {
        openSockets.add(socket);
        socket.on("close", () => openSockets.delete(socket));
        if (closed) {
          socket.end("HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n");
          socket.destroy();
          return;
        }
        const parsed = safeParseRequestUrl(request.url);
        if (!parsed) {
          socket.end("HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
          socket.destroy();
          return;
        }
        const key = request.headers["sec-websocket-key"];
        if (!isAllowedHostHeader(request.headers.host) ||
            !isAllowedOrigin(request.headers.origin)) {
          socket.end("HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n");
          socket.destroy();
          return;
        }
        const upgradeToken = parsed.searchParams.get("token") ||
          request.headers["x-orbit-token"];
        if (!accessTokenMatches(upgradeToken)) {
          socket.end("HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n");
          socket.destroy();
          return;
        }
        if (isVaultLocked()) {
          socket.end("HTTP/1.1 423 Locked\r\nConnection: close\r\n\r\n");
          socket.destroy();
          return;
        }
        if (parsed.pathname !== "/node/ws/refreshInfo" || !key) {
          socket.destroy();
          return;
        }
        const accept = crypto
          .createHash("sha1")
          .update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
          .digest("base64");
        socket.write([
          "HTTP/1.1 101 Switching Protocols",
          "Upgrade: websocket",
          "Connection: Upgrade",
          `Sec-WebSocket-Accept: ${accept}`,
          "",
          ""
        ].join("\r\n"));
        socket.on("data", (buffer) => {
          if (!buffer.length) return;
          const opcode = buffer[0] & 0x0f;
          if (opcode === 0x8) socket.end();
        });
        socket.on("error", () => {});
      });
      server.on("error", reject);
      server.listen(port, "127.0.0.1", () => {
        const address = server.address();
        resolve({
          server,
          port: address.port,
          close: () => new Promise((resolveClose) => {
            for (const socket of openSockets) {
              socket.destroy();
            }
            server.close(() => resolveClose());
          })
        });
      });
    });
  }

  return {
    async start(preferredPort) {
      if (closed) throw new Error("本地服务已关闭");
      const requestedPort = preferredPort === undefined || preferredPort === null || preferredPort === ""
        ? 0
        : Number(preferredPort);
      if (!Number.isInteger(requestedPort) || requestedPort < 0 || requestedPort > 65535) {
        throw new Error("本地服务端口无效");
      }
      let gm;
      try {
        gm = await listen(requestedPort);
      } catch (error) {
        const wrapped = new Error(
          requestedPort > 0
            ? `本地服务端口 ${requestedPort} 无法监听${error?.code === "EADDRINUSE"
                ? "：端口已被占用"
                : `：${error?.message || error}`}`
            : error?.message || String(error)
        );
        wrapped.code = error?.code || "PORT_BIND_FAILED";
        wrapped.port = requestedPort;
        throw wrapped;
      }
      let multi = null;
      let browser = null;
      let privateControl = null;
      try {
        multi = await listen(0);
        browser = await listen(0);
        privateControl = await listenPrivateControl();
      } catch (error) {
        await Promise.allSettled([
          gm?.close?.(),
          multi?.close?.(),
          browser?.close?.(),
          privateControl?.close?.()
        ]);
        throw error;
      }
      activePorts = {
        gmPort: gm.port,
        multiPort: multi.port,
        browserPort: browser.port,
        privateControlSocket: privateToolSocket
      };
      startComposeScheduleScheduler();
      scheduleGithubSync();
      startChunkUploadCleanupTimer();
      startTransferPartialCleanupTimer();
      let closePromise = null;
      return {
        gmPort: gm.port,
        multiPort: multi.port,
        browserPort: browser.port,
        accessToken,
        composeScheduleTestHooks: {
          run: composeScheduleOptions.testHooks === true
            ? (scheduleId, trigger) => runComposeScheduleForTest(scheduleId, trigger)
            : undefined,
          runDue: composeScheduleOptions.testHooks === true
            ? (now) => runDueComposeSchedules(
                now === undefined ? Date.now() : Number(now)
              )
            : undefined,
          setDue: composeScheduleOptions.testHooks === true
            ? (scheduleId, nextRunAt) => setComposeScheduleDueForTest(scheduleId, nextRunAt)
            : undefined
        },
        privateControlSocket: privateToolSocket,
        privateSnapshot: () => isVaultLocked() ? [] : privateMachineSnapshot(),
        privateRequest: (payload) => handlePrivateRequest(payload),
      close: () => {
        if (closePromise) return closePromise;
        closed = true;
        activeDownloadProgress.clear();
        stopComposeScheduleScheduler();
        stopGithubSyncScheduler();
        stopChunkUploadCleanupTimer();
        stopTransferPartialCleanupTimer();
        for (const control of taskControls.values()) {
          control.cancelled = true;
          try {
            control.controller.abort();
          } catch {}
        }
        taskControls.clear();
        const uploadCleanup = cleanupAllChunkUploadSessions();
        const partialCleanup = transferPartialCleanupTask || Promise.resolve();
        closePromise = Promise.all([
          gm.close(),
          multi.close(),
          browser.close(),
          privateControl.close(),
          uploadCleanup,
          partialCleanup
        ]);
        return closePromise;
      }
      };
    }
  };
}

module.exports = {
  createLocalService,
  preparePrivateSocketDirectory,
  parseRefreshInfo,
  REFRESH_INFO_COMMAND,
  normalizeTaskType,
  recoverInterruptedTasks,
  machineStatusState,
  setMachineStatus,
  passwordPolicyError,
  hashPasswordScrypt,
  verifyPasswordHash,
  isAllowedHostHeader,
  isAllowedOrigin
};
