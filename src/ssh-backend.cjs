const { spawn } = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const {
  normalizeFingerprint,
  readKnownHostsFingerprints,
  verifyTrustedHost
} = require("./host-trust.cjs");
const { resolveRuntimeTools } = require("./platform.cjs");

const DEFAULT_TIMEOUT_MS = 30_000;
const DEFAULT_MAX_OUTPUT_BYTES = 2 * 1024 * 1024;
const DEFAULT_CONNECT_TIMEOUT_SECONDS = 10;
const HOST_PATTERN = /^(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*|(?:\d{1,3}\.){3}\d{1,3}|\[?[0-9A-Fa-f:]+\]?)$/;
const USER_PATTERN = /^[A-Za-z0-9_.+-]{1,128}$/;
const PASSWORD_MAX_LENGTH = 4096;
const KEY_MAX_BYTES = 1024 * 1024;
const SCRIPT_MAX_BYTES = 256 * 1024;
const REMOTE_COMMAND_MAX_BYTES = 120 * 1024;
const ARCHIVE_MAX_SOURCES = 200;
const ARCHIVE_MAX_ENTRIES = 10_000;
const ARCHIVE_DEFAULT_MAX_BYTES = 2 * 1024 * 1024 * 1024;
const ARCHIVE_PREVIEW_MAX_BYTES = 2 * 1024 * 1024;
const ARCHIVE_PREVIEW_MAX_ARCHIVE_BYTES = 512 * 1024 * 1024;
const ARCHIVE_PREVIEW_MAX_NAME_CHARS = 1024;
const ARCHIVE_PREVIEW_TIMEOUT_MS = 30_000;
const URL_DOWNLOAD_DEFAULT_MAX_BYTES = 512 * 1024 * 1024;
const SEARCH_DEFAULT_MAX_RESULTS = 200;
const SEARCH_MAX_RESULTS_LIMIT = 200;
const SEARCH_DEFAULT_MAX_DEPTH = 6;
const SEARCH_MAX_DEPTH_LIMIT = 10;
const SEARCH_DEFAULT_TIMEOUT_MS = 15_000;
const SEARCH_MAX_TIMEOUT_MS = 30_000;
const SEARCH_MAX_OUTPUT_BYTES = 2 * 1024 * 1024;
const SEARCH_FILTER_TYPES = Object.freeze([
  "all",
  "file",
  "directory",
  "symlink"
]);
const SEARCH_MAX_FILTER_BYTES = 10 * 1024 * 1024 * 1024;
const SEARCH_MAX_MODIFIED_DAYS = 3650;
const SEARCH_DAY_MS = 24 * 60 * 60 * 1000;
const OUTPUT_ENCODING = "utf8";
const TUNNEL_DEFAULT_TIMEOUT_MS = 15_000;
const TUNNEL_STDERR_LIMIT = 8 * 1024;
const SCRIPT_LANGUAGES = Object.freeze({
  shell: { executable: "sh", invocation: "sh -s" },
  bash: { executable: "bash", invocation: "bash -s" },
  zsh: { executable: "zsh", invocation: "zsh -s" },
  python: { executable: "python3", invocation: "python3 -" },
  php: { executable: "php", invocation: "php" },
  javascript: { executable: "node", invocation: "node -" },
  "javascript-module": {
    executable: "node",
    invocation: "node --input-type=module -"
  }
});
const LOGIN_SHELLS = Object.freeze([
  "/bin/sh",
  "/bin/bash",
  "/usr/bin/bash",
  "/bin/zsh",
  "/usr/bin/zsh",
  "/usr/bin/dash",
  "/bin/dash"
]);
const PROCESS_SIGNALS = Object.freeze(["TERM", "KILL", "HUP", "INT"]);
const TRASH_ID_PATTERN = /^[A-Za-z0-9_-]{8,64}$/;
const SCRIPT_LANGUAGE_ALIASES = Object.freeze({
  sh: "shell",
  shell: "shell",
  bash: "bash",
  zsh: "zsh",
  py: "python",
  python: "python",
  python3: "python",
  php: "php",
  js: "javascript",
  node: "javascript",
  javascript: "javascript",
  mjs: "javascript-module",
  esm: "javascript-module",
  "javascript-module": "javascript-module"
});

function validationError(message) {
  const error = new Error(message);
  error.code = "INVALID_ARGUMENT";
  return error;
}

function normalizeHost(value) {
  const host = String(value ?? "").trim();
  if (!host || host.length > 255 || !HOST_PATTERN.test(host)) {
    throw validationError("主机地址格式无效");
  }
  if (/^\[.*\]$/.test(host)) return host.slice(1, -1);
  return host;
}

function normalizePort(value) {
  const port = Number(value ?? 22);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw validationError("端口必须是 1-65535 的整数");
  }
  return port;
}

function normalizeUser(value) {
  const user = String(value ?? "").trim();
  if (!USER_PATTERN.test(user)) {
    throw validationError("用户名格式无效");
  }
  return user;
}

function normalizePositiveInteger(value, fallback, min, max, label) {
  if (value === undefined || value === null || value === "") return fallback;
  const number = Number(value);
  if (!Number.isInteger(number) || number < min || number > max) {
    throw validationError(`${label}必须在 ${min}-${max} 之间`);
  }
  return number;
}

function normalizeSearchFilterOptions(options = {}) {
  const source = options && typeof options === "object" ? options : {};
  const rawType = source.type;
  let type = "all";
  if (rawType !== undefined && rawType !== null && rawType !== "") {
    if (typeof rawType !== "string") {
      throw validationError("搜索类型必须是 all、file、directory 或 symlink");
    }
    type = rawType.trim().toLowerCase();
    if (!SEARCH_FILTER_TYPES.includes(type)) {
      throw validationError("搜索类型必须是 all、file、directory 或 symlink");
    }
  }
  const readInteger = (value, label, min, max, allowUnset = true) => {
    if (value === undefined || value === null ||
        (typeof value === "string" && value.trim() === "")) {
      if (allowUnset) return null;
      throw validationError(`${label}不能为空`);
    }
    let number;
    if (typeof value === "number") {
      number = value;
    } else if (typeof value === "string" && /^\d+$/.test(value.trim())) {
      number = Number(value.trim());
    } else {
      throw validationError(`${label}必须是 ${min}-${max} 的整数`);
    }
    if (!Number.isInteger(number) || number < min || number > max) {
      throw validationError(`${label}必须是 ${min}-${max} 的整数`);
    }
    return number;
  };
  const minSizeBytes = readInteger(
    source.minSizeBytes,
    "最小大小",
    0,
    SEARCH_MAX_FILTER_BYTES
  );
  const maxSizeBytes = readInteger(
    source.maxSizeBytes,
    "最大大小",
    0,
    SEARCH_MAX_FILTER_BYTES
  );
  if (minSizeBytes !== null &&
      maxSizeBytes !== null &&
      minSizeBytes > maxSizeBytes) {
    throw validationError("最小大小不能大于最大大小");
  }
  const modifiedValue = readInteger(
    source.modifiedWithinDays,
    "修改时间范围",
    0,
    SEARCH_MAX_MODIFIED_DAYS
  );
  const modifiedWithinDays = modifiedValue || 0;
  return {
    type,
    minSizeBytes,
    maxSizeBytes,
    modifiedWithinDays
  };
}

function normalizeRateLimitKbps(value) {
  if (value === undefined) return undefined;
  if (typeof value !== "number" ||
      !Number.isInteger(value) ||
      value < 1 ||
      value > 1_000_000) {
    throw validationError("SFTP 限速必须是 1-1000000 的整数");
  }
  return value;
}

function normalizeResumeOption(value) {
  if (value === undefined || value === false) return false;
  if (value === true) return true;
  throw validationError("resume 必须是布尔值");
}

function redactMachineSecrets(value, machine) {
  let text = String(value ?? "");
  const secrets = [
    machine?.authValue,
    machine?.password,
    machine?.privateKey,
    machine?.passphrase,
    machine?.keyPass
  ].filter((secret) =>
    (typeof secret === "string" || typeof secret === "number") &&
    String(secret).length > 0
  ).map((secret) => String(secret));
  secrets.sort((left, right) => right.length - left.length);
  for (const secret of new Set(secrets)) {
    text = text.split(secret).join("[REDACTED]");
  }
  return text;
}

function validateRemotePath(value, label = "远程路径") {
  const remotePath = String(value ?? "");
  if (!remotePath || remotePath.length > 4096) {
    throw validationError(`${label}不能为空或过长`);
  }
  if (/[\0\r\n]/.test(remotePath)) {
    throw validationError(`${label}包含非法控制字符`);
  }
  if (/^-/.test(remotePath) ||
      /(?:^|\/)\.-/.test(remotePath) ||
      /(?:^|\/)\.\.(?:\/|$)/.test(remotePath)) {
    throw validationError(`${label}包含不安全的上级路径或选项形态`);
  }
  return remotePath;
}

function validateLocalPath(value, label = "本地路径") {
  const localPath = String(value ?? "");
  if (!localPath || localPath.length > 4096 || /[\0\r\n]/.test(localPath)) {
    throw validationError(`${label}无效`);
  }
  return path.resolve(localPath);
}

function validateMutableRemotePath(value, label = "远程路径") {
  const remotePath = validateRemotePath(value, label);
  if (remotePath === "/" || remotePath === ".") {
    throw validationError(`${label}不能是根目录`);
  }
  const base = path.posix.basename(remotePath.replace(/\/+$/, ""));
  if (!base || base === "." || base === "..") {
    throw validationError(`${label}无效`);
  }
  return remotePath;
}

function shellSingleQuote(value) {
  const text = String(value ?? "");
  if (/[\0\r\n]/.test(text)) {
    throw validationError("参数包含非法控制字符");
  }
  return `'${text.replace(/'/g, `'\\''`)}'`;
}

function normalizeTrashId(value) {
  const id = String(value ?? "").trim();
  if (!TRASH_ID_PATTERN.test(id)) {
    throw validationError("回收站标识格式无效");
  }
  return id;
}

function normalizeTrashLeaf(value, label = "回收站条目") {
  const name = String(value ?? "");
  if (!name || name.length > 1024 || name === "." || name === ".." ||
      name.includes("/") || /[\0\r\n]/.test(name)) {
    throw validationError(`${label}无效`);
  }
  return name;
}

function normalizeLoginShell(value) {
  const shell = String(value ?? "").trim();
  if (!LOGIN_SHELLS.includes(shell)) {
    throw validationError("不支持的登录 Shell");
  }
  return shell;
}

function normalizeProcessPid(value) {
  const raw = typeof value === "number" ? value : Number(String(value ?? "").trim());
  if (!Number.isInteger(raw) || raw < 2 || raw > 4_194_304) {
    throw validationError("进程 PID 必须在 2-4194304 之间");
  }
  return raw;
}

function normalizeProcessSignal(value) {
  const signal = String(value ?? "TERM").trim().toUpperCase();
  if (!PROCESS_SIGNALS.includes(signal)) {
    throw validationError("不支持的进程信号");
  }
  return signal;
}

function normalizeSudoPassword(value) {
  if (typeof value !== "string") {
    throw validationError("sudo 密码格式无效");
  }
  if (!value || value.length > 1024) {
    throw validationError("sudo 密码长度无效");
  }
  if (/[\0\r\n]/.test(value)) {
    throw validationError("sudo 密码包含非法控制字符");
  }
  return value;
}

function remoteTrashRootExpression() {
  return `"$HOME"/${shellSingleQuote(".orbitdesk-trash")}`;
}

function remoteTrashDirectoryExpression(trashId) {
  return `${remoteTrashRootExpression()}/${shellSingleQuote(normalizeTrashId(trashId))}`;
}

function remoteTrashItemExpression(trashId, name) {
  return `${remoteTrashDirectoryExpression(trashId)}/${shellSingleQuote(normalizeTrashLeaf(name))}`;
}

function remoteCommandError(result, fallback) {
  if (!result || result.ok) return "";
  const detail = String(result.stderr || result.stdout || "").trim();
  if (detail) return detail;
  if (result.timedOut) return "远程操作超时";
  return fallback || "远程操作失败";
}

function commandOptionsFromTransfer(transferOptions = {}) {
  return {
    timeoutMs: transferOptions.timeoutMs,
    maxOutputBytes: transferOptions.maxOutputBytes,
    signal: transferOptions.signal,
    connectTimeoutSeconds: transferOptions.connectTimeoutSeconds,
    hostTrustOptions: transferOptions.hostTrustOptions
  };
}

function normalizeForwardHost(value, label = "转发目标主机") {
  const host = normalizeHost(value);
  if (host.startsWith("-") || /[\0\r\n]/.test(host)) {
    throw validationError(`${label}格式无效`);
  }
  return host;
}

function normalizeProxyJump(value) {
  const raw = String(value ?? "").trim();
  if (!raw) return "";
  if (raw.length > 2048 || /[\u0000-\u0020\u007f]/.test(raw)) {
    throw validationError("跳板机地址包含非法空白或控制字符");
  }
  const hops = raw.split(",");
  if (hops.length > 5) {
    throw validationError("跳板机链最多支持 5 级");
  }
  return hops.map((rawHop) => {
    const hop = rawHop.trim();
    if (!hop || hop.startsWith("-")) {
      throw validationError("跳板机地址格式无效");
    }
    let userName = "";
    let target = hop;
    const atIndex = hop.indexOf("@");
    if (atIndex >= 0) {
      if (hop.indexOf("@", atIndex + 1) >= 0) {
        throw validationError("跳板机地址只能包含一个用户分隔符 @");
      }
      userName = normalizeUser(hop.slice(0, atIndex));
      target = hop.slice(atIndex + 1);
    }
    if (!target || target.startsWith("-")) {
      throw validationError("跳板机地址格式无效");
    }
    let host = "";
    let port = "";
    if (target.startsWith("[")) {
      const match = target.match(/^\[([^\]]+)\](?::(\d{1,5}))?$/);
      if (!match) throw validationError("跳板机 IPv6 地址格式无效");
      host = normalizeHost(match[1]);
      if (match[2]) port = String(normalizePort(match[2]));
    } else {
      const colonCount = (target.match(/:/g) || []).length;
      if (colonCount === 1) {
        const [hostPart, portPart] = target.split(":");
        host = normalizeHost(hostPart);
        port = String(normalizePort(portPart));
      } else {
        host = normalizeHost(target);
      }
    }
    const renderedHost = host.includes(":") ? `[${host}]` : host;
    return `${userName ? `${userName}@` : ""}${renderedHost}${port ? `:${port}` : ""}`;
  }).join(",");
}

function normalizeDownloadProxy(value) {
  if (value === undefined || value === null) return "";
  if (typeof value !== "string") {
    throw validationError("下载代理 URL 必须是字符串");
  }
  if (/[\u0000-\u001f\u007f]/.test(value)) {
    throw validationError("下载代理 URL 不能包含控制字符");
  }
  if (value.length > 512) {
    throw validationError("下载代理 URL 不能超过 512 个字符");
  }
  const raw = value.trim();
  if (!raw) return "";
  if (!/^[A-Za-z][A-Za-z0-9+.-]*:\/\//.test(raw)) {
    throw validationError("下载代理 URL 格式无效");
  }
  const authority = raw.slice(raw.indexOf("://") + 3).split(/[/?#]/, 1)[0];
  if (!authority || authority.includes("@")) {
    throw validationError("下载代理 URL 不允许包含用户名或密码");
  }
  if (raw.includes("?") || raw.includes("#")) {
    throw validationError("下载代理 URL 不能包含查询参数或片段");
  }
  let parsed;
  try {
    parsed = new URL(raw);
  } catch {
    throw validationError("下载代理 URL 格式无效");
  }
  const protocol = parsed.protocol.toLowerCase();
  if (!["http:", "https:", "socks5:", "socks5h:"].includes(protocol)) {
    throw validationError("下载代理仅支持 http、https、socks5 或 socks5h");
  }
  if (parsed.username || parsed.password) {
    throw validationError("下载代理 URL 不允许包含用户名或密码");
  }
  const authoritySlash = raw.indexOf("/", raw.indexOf("://") + 3);
  if (authoritySlash >= 0 && raw.slice(authoritySlash) !== "/") {
    throw validationError("下载代理 URL 不能包含路径");
  }
  if (parsed.pathname && parsed.pathname !== "/") {
    throw validationError("下载代理 URL 不能包含路径");
  }
  if (!parsed.hostname) {
    throw validationError("下载代理 URL 必须包含主机地址");
  }
  let host;
  let port = "";
  try {
    host = normalizeHost(parsed.hostname).toLowerCase();
    if (parsed.port) port = String(normalizePort(parsed.port));
  } catch {
    throw validationError("下载代理 URL 的主机或端口无效");
  }
  const renderedHost = host.includes(":") ? `[${host}]` : host;
  return `${protocol}//${renderedHost}${port ? `:${port}` : ""}`;
}

function normalizeLocalListenHost(value) {
  const host = String(value ?? "127.0.0.1").trim().toLowerCase();
  if (host === "localhost" || host === "127.0.0.1") return "127.0.0.1";
  if (host === "::1" || host === "[::1]") return "::1";
  throw validationError("本地转发仅允许绑定回环地址 127.0.0.1 或 ::1");
}

function normalizeForwardPort(value, label, allowZero = false) {
  if (allowZero &&
      (value === 0 || value === "0" ||
       value === undefined || value === null || value === "")) {
    return 0;
  }
  if (value === undefined || value === null || value === "") {
    throw validationError(`${label}不能为空`);
  }
  const port = Number(value);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw validationError(`${label}必须是 1-65535 的整数`);
  }
  return port;
}

function formatForwardHostForSpec(host) {
  return host.includes(":") ? `[${host}]` : host;
}

function normalizeScriptLanguage(value) {
  const language = String(value ?? "shell").trim().toLowerCase();
  const normalized = SCRIPT_LANGUAGE_ALIASES[language];
  if (!normalized || !Object.prototype.hasOwnProperty.call(SCRIPT_LANGUAGES, normalized)) {
    throw validationError(`不支持的脚本语言: ${language || "空"}`);
  }
  return normalized;
}

function buildRemoteScriptCommand(languageInput) {
  const language = normalizeScriptLanguage(languageInput);
  const definition = SCRIPT_LANGUAGES[language];
  return `if ! command -v ${definition.executable} >/dev/null 2>&1; then printf 'OrbitDesk: remote ${definition.executable} is unavailable\\n' >&2; exit 127; fi; exec ${definition.invocation}`;
}

function normalizeMachine(machine) {
  if (!machine || typeof machine !== "object") {
    throw validationError("缺少节点配置");
  }
  const host = normalizeHost(machine.ip ?? machine.host);
  const user = normalizeUser(machine.userName ?? machine.user);
  const port = normalizePort(machine.port);
  const authType = String(machine.authType || "password").toLowerCase();
  if (!["password", "key", "pass", "publickey", "private_key"].includes(authType)) {
    throw validationError("不支持的验证方式");
  }
  let hostKeyFingerprint = "";
  try {
    hostKeyFingerprint = normalizeFingerprint(
      machine.hostKeyFingerprint ??
      machine.hostKey?.fingerprint ??
      ""
    );
  } catch (error) {
    throw validationError(error?.message || "主机指纹格式无效");
  }
  const normalized = {
    host,
    user,
    port,
    authentication: ["key", "publickey", "private_key"].includes(authType)
      ? "key"
      : "password",
    identity: String(
      machine.authValue ?? machine.password ?? machine.privateKey ?? ""
    ),
    keyPath: String(machine.keyPath ?? machine.identityFile ?? "").trim(),
    passphrase: String(machine.passphrase ?? machine.keyPass ?? ""),
    proxyJump: normalizeProxyJump(machine.proxyJump ?? machine.jumpHost ?? ""),
    hostKeyFingerprint,
    hostKeyAlgorithm: String(
      machine.hostKeyAlgorithm ??
      machine.hostKey?.algorithm ??
      ""
    ).trim().toLowerCase(),
    hostKeyVerifiedAt: Number.isFinite(Number(machine.hostKeyVerifiedAt)) &&
      Number(machine.hostKeyVerifiedAt) > 0
      ? Number(machine.hostKeyVerifiedAt)
      : 0
  };
  if (normalized.authentication === "password") {
    if (!normalized.identity) throw validationError("缺少登录密码");
    if (normalized.identity.length > PASSWORD_MAX_LENGTH) {
      throw validationError("登录密码过长");
    }
  } else if (!normalized.identity && !normalized.keyPath) {
    throw validationError("缺少私钥内容或私钥文件路径");
  }
  return normalized;
}

function destinationFor(machine) {
  const normalized = normalizeMachine(machine);
  return {
    normalized,
    destination: `${normalized.user}@${normalized.host}`
  };
}

function shellQuoteForAskpassHelper(value) {
  return `'${String(value).replace(/'/g, `'\\''`)}'`;
}

function nodeRequireOption(file) {
  const value = String(file || "").replace(/"/g, '\\"');
  return `--require=${/\s/.test(value) ? `"${value}"` : value}`;
}

function windowsAskpassScript(markerFile, secretFile) {
  return [
    'const fs = require("node:fs");',
    `const marker = ${JSON.stringify(String(markerFile))};`,
    `const secret = ${JSON.stringify(String(secretFile))};`,
    "try {",
    "  if (fs.existsSync(marker)) process.exit(1);",
    "  fs.writeFileSync(marker, '1');",
    "  process.stdout.write(fs.readFileSync(secret));",
    "  process.exit(0);",
    "} catch {",
    "  process.exit(1);",
    "}"
  ].join("\n") + "\n";
}

function createOutputCollector(limit) {
  const chunks = [];
  let length = 0;
  let truncated = false;
  return {
    append(chunk) {
      if (!chunk || !chunk.length) return;
      const remaining = limit - length;
      if (remaining <= 0) {
        truncated = true;
        return;
      }
      if (chunk.length > remaining) {
        chunks.push(chunk.subarray(0, remaining));
        length += remaining;
        truncated = true;
        return;
      }
      chunks.push(chunk);
      length += chunk.length;
    },
    text() {
      const value = Buffer.concat(chunks, length).toString(OUTPUT_ENCODING);
      return truncated ? `${value}\n[输出已截断]\n` : value;
    },
    get truncated() {
      return truncated;
    }
  };
}

function createTempWorkspace(prefix = "orbitdesk-ssh-") {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  fs.chmodSync(root, 0o700);
  return root;
}

function writePrivateFile(file, content, mode = 0o600) {
  fs.writeFileSync(file, content, { mode });
  fs.chmodSync(file, mode);
  return file;
}

function createAskpassHelper(directory, password) {
  const secretFile = path.join(directory, "askpass.secret");
  const markerFile = path.join(directory, "askpass.marker");
  writePrivateFile(secretFile, password, 0o600);
  if (process.platform === "win32") {
    const helperScript = path.join(directory, "askpass-helper.cjs");
    writePrivateFile(
      helperScript,
      windowsAskpassScript(markerFile, secretFile),
      0o600
    );
    return {
      helperFile: process.execPath,
      secretFile,
      markerFile,
      env: {
        ELECTRON_RUN_AS_NODE: "1",
        NODE_OPTIONS: nodeRequireOption(helperScript)
      }
    };
  }
  const helperFile = path.join(directory, "askpass-helper");
  writePrivateFile(helperFile, [
    "#!/bin/sh",
    `if [ -f ${shellQuoteForAskpassHelper(markerFile)} ]; then exit 1; fi`,
    `: > ${shellQuoteForAskpassHelper(markerFile)}`,
    `exec /bin/cat ${shellQuoteForAskpassHelper(secretFile)}`
  ].join("\n") + "\n", 0o700);
  return {
    helperFile,
    secretFile,
    markerFile
  };
}

function writeIdentityFile(directory, identity) {
  const identityFile = path.join(directory, "identity");
  let content = String(identity ?? "");
  if (!content) {
    throw validationError("私钥内容为空");
  }
  if (Buffer.byteLength(content, "utf8") > KEY_MAX_BYTES) {
    throw validationError("私钥内容过大");
  }
  if (!content.endsWith("\n")) content += "\n";
  writePrivateFile(identityFile, content, 0o600);
  return identityFile;
}

function buildSshArguments(machine, knownHostsFile, options = {}) {
  const { normalized, destination } = destinationFor(machine);
  const identityFile = options.identityFile;
  const allowForwarding = Boolean(options.allowForwarding);
  const proxyJump = options.proxyJump !== undefined
    ? normalizeProxyJump(options.proxyJump)
    : normalized.proxyJump;
  const args = [
    "-T",
    "-a",
    "-x",
    "-o", `StrictHostKeyChecking=${options.strictHostKey === true ? "yes" : "accept-new"}`,
    "-o", `UserKnownHostsFile=${knownHostsFile}`,
    "-o", "GlobalKnownHostsFile=/dev/null",
    "-o", "HashKnownHosts=no",
    "-o", "ControlMaster=no",
    "-o", "ControlPath=none",
    "-o", "ControlPersist=no",
    "-o", "ForwardAgent=no",
    "-o", "ForwardX11=no",
    "-o", "PermitLocalCommand=no",
    "-o", `ClearAllForwardings=${allowForwarding ? "no" : "yes"}`,
    "-o", "RequestTTY=no",
    "-o", "LogLevel=ERROR",
    "-o", `ConnectTimeout=${options.connectTimeoutSeconds ?? DEFAULT_CONNECT_TIMEOUT_SECONDS}`,
    "-o", "ServerAliveInterval=15",
    "-o", "ServerAliveCountMax=3",
    "-p", String(normalized.port),
    "-l", normalized.user
  ];
  if (allowForwarding) {
    args.push("-o", "ExitOnForwardFailure=yes");
  }
  if (normalized.authentication === "key") {
    const usePassphrase = Boolean(options.usePassphrase);
    args.push(
      "-o", `BatchMode=${usePassphrase ? "no" : "yes"}`,
      "-o", "PasswordAuthentication=no",
      "-o", "KbdInteractiveAuthentication=no",
      "-i", identityFile
    );
  } else {
    args.push(
      "-o", "BatchMode=no",
      "-o", "PasswordAuthentication=yes",
      "-o", "KbdInteractiveAuthentication=no",
      "-o", "PreferredAuthentications=password",
      "-o", "PubkeyAuthentication=no"
    );
  }
  if (proxyJump) {
    args.push("-J", proxyJump);
  }
  args.push("--", destination);
  return { args, normalized };
}

function buildSftpArguments(machine, knownHostsFile, batchFile, options = {}) {
  const { normalized, destination } = destinationFor(machine);
  const identityFile = options.identityFile;
  const rateLimitKbps = normalizeRateLimitKbps(options.rateLimitKbps);
  const proxyJump = options.proxyJump !== undefined
    ? normalizeProxyJump(options.proxyJump)
    : normalized.proxyJump;
  const args = [
    "-q",
    "-b", batchFile,
    "-P", String(normalized.port),
    "-o", `UserKnownHostsFile=${knownHostsFile}`,
    "-o", "GlobalKnownHostsFile=/dev/null",
    "-o", `StrictHostKeyChecking=${options.strictHostKey === true ? "yes" : "accept-new"}`,
    "-o", "HashKnownHosts=no",
    "-o", "ControlMaster=no",
    "-o", "ControlPath=none",
    "-o", "ControlPersist=no",
    "-o", "ForwardAgent=no",
    "-o", "ClearAllForwardings=yes",
    "-o", "LogLevel=ERROR",
    "-o", `ConnectTimeout=${options.connectTimeoutSeconds ?? DEFAULT_CONNECT_TIMEOUT_SECONDS}`
  ];
  if (rateLimitKbps !== undefined) {
    args.push("-l", String(rateLimitKbps));
  }
  if (normalized.authentication === "key") {
    const usePassphrase = Boolean(options.usePassphrase);
    args.push(
      "-o", `BatchMode=${usePassphrase ? "no" : "yes"}`,
      "-o", "PasswordAuthentication=no",
      "-o", "KbdInteractiveAuthentication=no",
      "-i", identityFile
    );
  } else {
    args.push(
      "-o", "BatchMode=no",
      "-o", "PasswordAuthentication=yes",
      "-o", "KbdInteractiveAuthentication=no",
      "-o", "PreferredAuthentications=password",
      "-o", "PubkeyAuthentication=no"
    );
  }
  if (proxyJump) {
    args.push("-J", proxyJump);
  }
  args.push(destination);
  return { args, normalized };
}

function escapeSftpToken(value) {
  const token = String(value);
  if (/[\0\r\n]/.test(token)) throw validationError("路径包含非法控制字符");
  return `"${token.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"`;
}

function isIgnorableSftpListLine(line) {
  return !line ||
    line.startsWith("sftp>") ||
    /^(?:Connected to|Connection closed|Warning: Permanently added|Authenticated to|Are you sure you want to continue connecting)/i.test(line) ||
    /^total\s+\d+$/i.test(line);
}

function parseSftpListOutput(raw) {
  const entries = [];
  let malformed = 0;
  const lines = String(raw).replace(/\u0008+/g, "").replace(/\r/g, "").split("\n");
  const datePattern = "(?:(?:[A-Z][a-z]{2}\\s+\\d{1,2}\\s+(?:\\d{1,2}:\\d{2}(?::\\d{2})?|\\d{4}))|(?:\\d{4}-\\d{2}-\\d{2}\\s+\\d{1,2}:\\d{2}(?::\\d{2})?))";
  const linePattern = new RegExp(
    `^([bcdlps-][rwxstST-]{9}(?:[+@.])?)\\s+(?:\\d+|\\?)\\s+\\S+\\s+\\S+\\s+(\\d+)\\s+(${datePattern})\\s+(.+)$`
  );
  for (const line of lines) {
    const trimmed = line.trim();
    if (isIgnorableSftpListLine(trimmed)) {
      continue;
    }
    const match = trimmed.match(linePattern);
    if (!match) {
      malformed += 1;
      continue;
    }
    const type = match[1][0] === "d"
      ? "directory"
      : match[1][0] === "l"
        ? "symlink"
        : match[1][0] === "-"
          ? "file"
          : "other";
    let fullPath = match[4];
    if (type === "symlink") {
      const linkMarker = fullPath.lastIndexOf(" -> ");
      if (linkMarker >= 0) fullPath = fullPath.slice(0, linkMarker);
    }
    const name = path.posix.basename(fullPath);
    if (name === "." || name === "..") continue;
    entries.push({
      type,
      permissions: match[1].slice(0, 10),
      size: Number(match[2]),
      modified: match[3],
      name,
      path: null
    });
  }
  return { entries, malformed };
}

function formatSftpListOutput(raw) {
  return parseSftpListOutput(raw).entries;
}

function transferErrorMessage(result, machine, fallback) {
  const detail = remoteCommandError(result, fallback);
  return redactMachineSecrets(detail, machine);
}

function lstatOrNull(filePath) {
  return fs.lstatSync(filePath, { throwIfNoEntry: false }) || null;
}

function removeLocalResumeArtifact(filePath) {
  const stats = lstatOrNull(filePath);
  if (!stats) return false;
  if (stats.isDirectory()) {
    const error = new Error("临时文件路径不是普通文件");
    error.code = "EISDIR";
    throw error;
  }
  fs.unlinkSync(filePath);
  return true;
}

function writeSecureLocalJson(filePath, value) {
  const noFollow = fs.constants.O_NOFOLLOW || 0;
  const flags = fs.constants.O_WRONLY |
    fs.constants.O_CREAT |
    fs.constants.O_TRUNC |
    noFollow;
  const fileDescriptor = fs.openSync(filePath, flags, 0o600);
  try {
    fs.writeFileSync(fileDescriptor, `${JSON.stringify(value)}\n`, "utf8");
    if (typeof fs.fchmodSync === "function") {
      fs.fchmodSync(fileDescriptor, 0o600);
    }
  } finally {
    fs.closeSync(fileDescriptor);
  }
}

function createSecureLocalFile(filePath) {
  const fileDescriptor = fs.openSync(filePath, "wx", 0o600);
  try {
    if (typeof fs.fchmodSync === "function") {
      fs.fchmodSync(fileDescriptor, 0o600);
    }
  } finally {
    fs.closeSync(fileDescriptor);
  }
}

function readSecureLocalJson(filePath, maxBytes = 64 * 1024) {
  const noFollow = fs.constants.O_NOFOLLOW || 0;
  const fileDescriptor = fs.openSync(
    filePath,
    fs.constants.O_RDONLY | noFollow
  );
  try {
    const stats = fs.fstatSync(fileDescriptor);
    if (!stats.isFile() || stats.size > maxBytes) return null;
    return JSON.parse(fs.readFileSync(fileDescriptor, "utf8"));
  } finally {
    fs.closeSync(fileDescriptor);
  }
}

function replaceLocalFile(partPath, targetPath) {
  const partStats = lstatOrNull(partPath);
  if (!partStats || partStats.isSymbolicLink() || !partStats.isFile()) {
    throw validationError("下载临时文件不是普通文件");
  }
  const removeTarget = () => {
    const targetStats = lstatOrNull(targetPath);
    if (!targetStats) return false;
    if (!targetStats.isFile() && !targetStats.isSymbolicLink()) {
      const error = new Error("下载目标路径不是普通文件");
      error.code = "EISDIR";
      throw error;
    }
    fs.unlinkSync(targetPath);
    return true;
  };
  removeTarget();
  try {
    fs.renameSync(partPath, targetPath);
  } catch (error) {
    if (!["EEXIST", "EPERM", "EACCES"].includes(error?.code)) throw error;
    removeTarget();
    fs.renameSync(partPath, targetPath);
  }
}

function sftpOutputIndicatesFailure(result) {
  if (!result || result.ok !== true) return true;
  const output = `${result.stdout || ""}\n${result.stderr || ""}`
    .replace(/\r/g, "");
  const remoteError = /^(?!sftp>)[ \t]*(?:(?:remote|local|dest|source)\s+)?(?:rename|rm|get|reget|put|reput|ls|stat|open|read|write)\b[^\n]*:\s*(?:Failure|No such file(?: or directory)?|Permission denied|File exists|Is a directory|Directory not empty|Not a directory|Read-only file system)\b/im;
  const commandError = /^[ \t]*Couldn't\s+(?:rename|remove|read|write|open|stat|get|put|reget|reput)\b/im;
  return remoteError.test(output) || commandError.test(output);
}

function normalizeSftpResult(result) {
  if (!sftpOutputIndicatesFailure(result)) return result;
  if (!result || result.ok !== true) return result;
  return { ...result, ok: false };
}

function machineResumeIdentity(machine) {
  const explicit = machine?.id ?? machine?.machineId ?? machine?.name;
  if (explicit !== undefined && explicit !== null && String(explicit).trim()) {
    return String(explicit).trim();
  }
  const normalized = normalizeMachine(machine);
  return `${normalized.user}@${normalized.host}:${normalized.port}`;
}

function buildUploadResumeId(machine, remotePath, resolvedLocalPath, stats) {
  const identity = machineResumeIdentity(machine);
  return crypto
    .createHash("sha256")
    .update(JSON.stringify([
      identity,
      remotePath,
      resolvedLocalPath,
      stats.size,
      stats.mtimeMs
    ]))
    .digest("hex")
    .slice(0, 16);
}

function spawnProcess(command, args, options, runtime = {}) {
  if (typeof runtime.commandRunner === "function") {
    return runtime.commandRunner(command, args, options);
  }
  const spawnImplementation = runtime.spawn || spawn;
  return spawnImplementation(command, args, options);
}

function runSubprocess(params, runtime = {}) {
  const {
    command,
    args,
    env,
    cwd,
    timeoutMs,
    maxOutputBytes,
    signal,
    stdinText
  } = params;
  const startedAt = Date.now();
  const stdoutCollector = createOutputCollector(maxOutputBytes);
  const stderrCollector = createOutputCollector(maxOutputBytes);
  return new Promise((resolve) => {
    let settled = false;
    let timedOut = false;
    let aborted = false;
    let abortHandler = null;
    let child;
    try {
      child = spawnProcess(command, args, {
        env,
        cwd,
        stdio: [
          stdinText === undefined || stdinText === null ? "ignore" : "pipe",
          "pipe",
          "pipe"
        ],
        shell: false,
        detached: process.platform !== "win32",
        stdinText
      }, runtime);
    } catch (error) {
      resolve({
        ok: false,
        exitCode: null,
        signal: null,
        stdout: "",
        stderr: error instanceof Error ? error.message : String(error),
        stdoutTruncated: false,
        stderrTruncated: false,
        timedOut: false,
        durationMs: Date.now() - startedAt
      });
      return;
    }
    const finish = (result) => {
      if (settled) return;
      settled = true;
      clearTimeout(timeoutHandle);
      if (signal && abortHandler) {
        signal.removeEventListener("abort", abortHandler);
      }
      resolve({
        ...result,
        stdoutTruncated: stdoutCollector.truncated,
        stderrTruncated: stderrCollector.truncated,
        durationMs: Date.now() - startedAt
      });
    };
    const terminateChild = () => {
      if (!child || typeof child.kill !== "function") return;
      if (child.pid && process.platform !== "win32") {
        try {
          process.kill(-child.pid, "SIGTERM");
          setTimeout(() => {
            try {
              process.kill(-child.pid, "SIGKILL");
            } catch {}
          }, 500).unref?.();
          return;
        } catch {}
      }
      try {
        child.kill("SIGTERM");
      } catch {}
      setTimeout(() => {
        try {
          child.kill("SIGKILL");
        } catch {}
      }, 500).unref?.();
    };
    const timeoutHandle = setTimeout(() => {
      timedOut = true;
      terminateChild();
      if (typeof runtime.onTimeout === "function") runtime.onTimeout(child);
      setTimeout(() => {
        finish({
          ok: false,
          exitCode: null,
          signal: null,
          stdout: stdoutCollector.text(),
          stderr: stderrCollector.text(),
          timedOut: true
        });
      }, 750);
    }, timeoutMs);
    if (signal) {
      abortHandler = () => {
        if (settled || aborted) return;
        aborted = true;
        terminateChild();
        if (typeof runtime.onAbort === "function") runtime.onAbort(child);
        setTimeout(() => {
          finish({
            ok: false,
            exitCode: null,
            signal: null,
            stdout: stdoutCollector.text(),
            stderr: stderrCollector.text(),
            timedOut: false,
            aborted: true
          });
        }, 750);
      };
      if (signal.aborted) {
        abortHandler();
      } else {
        signal.addEventListener("abort", abortHandler, { once: true });
      }
    }

    if (child.stdout?.on) {
      child.stdout.on("data", (chunk) => stdoutCollector.append(chunk));
    }
    if (child.stderr?.on) {
      child.stderr.on("data", (chunk) => stderrCollector.append(chunk));
    }
    if (stdinText !== undefined && stdinText !== null && child.stdin?.on) {
      child.stdin.on("error", () => {});
      child.stdin.end(stdinText);
    }
    if (child.on) {
      child.on("error", (error) => finish({
        ok: false,
        exitCode: null,
        signal: null,
        stdout: stdoutCollector.text(),
        stderr: error instanceof Error ? error.message : String(error),
        timedOut: false,
        aborted
      }));
      child.on("close", (exitCode, signal) => finish({
        ok: !timedOut && !aborted && exitCode === 0,
        exitCode,
        signal: signal || null,
        stdout: stdoutCollector.text(),
        stderr: stderrCollector.text(),
        timedOut,
        aborted
      }));
    } else if (typeof child.then === "function") {
      child.then((result) => finish(result), (error) => finish({
        ok: false,
        exitCode: null,
        signal: null,
        stdout: stdoutCollector.text(),
        stderr: error instanceof Error ? error.message : String(error),
        timedOut: false,
        aborted
      }));
    }
  });
}

function tunnelError(code, message, details = {}) {
  const error = new Error(message);
  error.code = code;
  Object.assign(error, details);
  return error;
}

function delay(milliseconds, signal) {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(tunnelError("TUNNEL_ABORTED", "隧道启动已取消"));
      return;
    }
    const timer = setTimeout(() => {
      signal?.removeEventListener?.("abort", onAbort);
      resolve();
    }, milliseconds);
    const onAbort = () => {
      clearTimeout(timer);
      reject(tunnelError("TUNNEL_ABORTED", "隧道启动已取消"));
    };
    signal?.addEventListener?.("abort", onAbort, { once: true });
  });
}

function findAvailablePort(bindHost, preferredPort = 0) {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    let settled = false;
    const finish = (error, port) => {
      if (settled) return;
      settled = true;
      if (error) reject(error);
      else resolve(port);
    };
    server.once("error", (error) => {
      if (error?.code === "EADDRINUSE") {
        finish(tunnelError(
          "TUNNEL_PORT_IN_USE",
          `本地端口 ${preferredPort} 已被占用`,
          { port: preferredPort }
        ));
      } else {
        finish(tunnelError(
          "TUNNEL_PORT_UNAVAILABLE",
          `无法分配本地转发端口：${error?.message || error}`
        ));
      }
    });
    server.listen({
      host: bindHost,
      port: preferredPort || 0,
      exclusive: true
    }, () => {
      const address = server.address();
      const port = typeof address === "object" && address ? address.port : 0;
      server.close((error) => {
        if (error) {
          finish(tunnelError(
            "TUNNEL_PORT_UNAVAILABLE",
            `无法释放探测端口：${error.message}`
          ));
          return;
        }
        finish(null, port);
      });
    });
  });
}

function probeTcpPort(host, port, timeoutMs = 250) {
  return new Promise((resolve) => {
    const socket = net.createConnection({ host, port });
    let settled = false;
    const finish = (ready) => {
      if (settled) return;
      settled = true;
      socket.destroy();
      resolve(ready);
    };
    socket.setTimeout(timeoutMs);
    socket.once("connect", () => finish(true));
    socket.once("timeout", () => finish(false));
    socket.once("error", () => finish(false));
  });
}

async function waitForTunnelReady(options) {
  const {
    host,
    port,
    timeoutMs,
    signal,
    isExited,
    getExitError,
    probe
  } = options;
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (signal?.aborted) {
      throw tunnelError("TUNNEL_ABORTED", "隧道启动已取消");
    }
    if (isExited?.()) {
      throw getExitError?.() || tunnelError("TUNNEL_EXITED", "SSH 转发进程提前退出");
    }
    const ready = await probe(host, port);
    if (ready) {
      if (isExited?.()) {
        throw getExitError?.() || tunnelError("TUNNEL_EXITED", "SSH 转发进程提前退出");
      }
      return true;
    }
    await delay(60, signal);
  }
  throw tunnelError(
    "TUNNEL_TIMEOUT",
    `SSH 转发在 ${timeoutMs} ms 内未就绪`,
    { port }
  );
}

function signalTunnelChild(child, signal, exitNotified, allowProcessGroup = true) {
  if (!child || exitNotified?.()) return;
  if (allowProcessGroup && child.pid && process.platform !== "win32") {
    try {
      process.kill(-child.pid, signal);
      return;
    } catch {}
  }
  try {
    child.kill?.(signal);
  } catch {}
}

function terminateTunnelChild(child, exitNotified, allowProcessGroup = true) {
  if (!child || exitNotified?.()) return;
  signalTunnelChild(child, "SIGTERM", exitNotified, allowProcessGroup);
  const timer = setTimeout(() => {
    signalTunnelChild(child, "SIGKILL", exitNotified, allowProcessGroup);
  }, 600);
  timer.unref?.();
}

function encodeReadBuffer(bufferInput, options = {}) {
  const buffer = Buffer.isBuffer(bufferInput)
    ? bufferInput
    : Buffer.from(bufferInput || []);
  const binary = options.forceBase64 === true || buffer.includes(0);
  return {
    binary,
    encoding: binary ? "base64" : "utf8",
    content: buffer.toString(binary ? "base64" : "utf8")
  };
}

function createSshBackend(options = {}) {
  const uid = typeof process.getuid === "function" ? process.getuid() : "user";
  const knownHostsFile = options.knownHostsFile ||
    path.join(os.tmpdir(), `orbitdesk-${uid}-known-hosts`);
  const baseEnv = options.env || {};
  const runtimeTools = resolveRuntimeTools({
    env: { ...process.env, ...baseEnv }
  });
  const sshCommand = options.sshCommand || runtimeTools.ssh;
  const sftpCommand = options.sftpCommand || runtimeTools.sftp;
  const pythonCommand = options.pythonCommand || runtimeTools.python;
  const pythonArgs = Array.isArray(options.pythonArgs)
    ? options.pythonArgs
    : runtimeTools.pythonArgs;
  const sftpHelperSource = fs.readFileSync(
    path.join(__dirname, "sftp-host.py"),
    "utf8"
  );
  const defaultHostTrustOptions = {
    sshKeyscanCommand: options.sshKeyscanCommand || runtimeTools.sshKeyscan,
    trustCacheMs: options.hostKeyTrustCacheMs,
    allowKnownHostsFallback: Boolean(options.hostKeyAllowKnownHostsFallback),
    ...(options.hostTrustOptions || {})
  };

  function buildEnvironment(askpass) {
    const env = {
      ...process.env,
      ...baseEnv,
      LC_ALL: "C"
    };
    if (askpass) {
      env.SSH_ASKPASS = askpass.helperFile;
      env.SSH_ASKPASS_REQUIRE = "force";
      env.DISPLAY = env.DISPLAY || "orbitdesk:0";
      if (askpass.env) Object.assign(env, askpass.env);
    } else {
      delete env.SSH_ASKPASS;
      delete env.SSH_ASKPASS_REQUIRE;
    }
    return env;
  }

  function prepareKnownHosts() {
    const parent = path.dirname(knownHostsFile);
    fs.mkdirSync(parent, { recursive: true, mode: 0o700 });
    try {
      const stats = fs.lstatSync(knownHostsFile);
      if (stats.isSymbolicLink()) {
        throw validationError("已知主机文件不能是符号链接");
      }
      if (!stats.isFile()) {
        throw validationError("已知主机路径不是普通文件");
      }
      fs.chmodSync(knownHostsFile, 0o600);
    } catch (error) {
      if (error?.code === "ENOENT") {
        writePrivateFile(knownHostsFile, "", 0o600);
      } else {
        throw error;
      }
    }
  }

  async function verifyHostTrust(normalized, contextOptions = {}) {
    const result = await verifyTrustedHost(
      {
        ip: normalized.host,
        port: normalized.port,
        hostKeyFingerprint: normalized.hostKeyFingerprint,
        hostKeyVerifiedAt: normalized.hostKeyVerifiedAt,
        hostKeyAlgorithm: normalized.hostKeyAlgorithm,
        proxyJump: normalized.proxyJump
      },
      {
        ...defaultHostTrustOptions,
        ...(contextOptions.hostTrustOptions || {}),
        expectedFingerprint: normalized.hostKeyFingerprint,
        hostKeyVerifiedAt: normalized.hostKeyVerifiedAt,
        algorithm: normalized.hostKeyAlgorithm,
        proxyJump: normalized.proxyJump,
        knownHostsFile,
        signal: contextOptions.signal
      }
    );
    if (!result.ok) {
      const error = new Error(result.error || "主机密钥校验失败");
      error.code = result.code || "HOST_KEY_PROBE_FAILED";
      Object.assign(error, result);
      throw error;
    }
    return {
      ...result,
      pinned: pinVerifiedHostKey(normalized, result)
    };
  }

  function knownHostToken(host, port) {
    return Number(port) === 22 ? host : `[${host}]:${port}`;
  }

  function pinVerifiedHostKey(normalized, trust) {
    if (!trust?.ok) return false;
    const expected = trust.fingerprint || normalized.hostKeyFingerprint || "";
    const keys = Array.isArray(trust.keys) ? trust.keys : [];
    const matched = keys.find((entry) => entry.fingerprint === expected) ||
      keys[0] || null;
    const token = knownHostToken(normalized.host, normalized.port);
    if (matched?.publicKey) {
      try {
        prepareKnownHosts();
        const existing = fs.readFileSync(knownHostsFile, "utf8");
        const kept = existing
          .split("\n")
          .filter((line) => {
            const trimmed = line.trim();
            if (!trimmed) return false;
            return !trimmed.startsWith(`${token} `);
          });
        kept.push(`${token} ${matched.publicKey}`);
        writePrivateFile(knownHostsFile, `${kept.join("\n")}\n`, 0o600);
      } catch {}
    }
    try {
      const known = readKnownHostsFingerprints(
        knownHostsFile,
        normalized.host,
        normalized.port
      );
      return Boolean(
        known?.fingerprint && (!expected || known.fingerprint === expected)
      );
    } catch {
      return false;
    }
  }

  function attachHostFingerprint(result, normalized, trust = null) {
    if (!result || typeof result !== "object") return result;
    let known = null;
    try {
      known = readKnownHostsFingerprints(
        knownHostsFile,
        normalized.host,
        normalized.port
      );
    } catch {}
    const hostKeyFingerprint = result.hostKeyFingerprint ||
      known?.fingerprint ||
      normalized.hostKeyFingerprint ||
      trust?.fingerprint ||
      "";
    const hostKeyAlgorithm = result.hostKeyAlgorithm ||
      known?.algorithm ||
      normalized.hostKeyAlgorithm ||
      trust?.algorithm ||
      "";
    if (Object.prototype.hasOwnProperty.call(result, "exited")) {
      result.hostKeyFingerprint = hostKeyFingerprint;
      result.hostKeyAlgorithm = hostKeyAlgorithm;
      return result;
    }
    return {
      ...result,
      hostKeyFingerprint,
      hostKeyAlgorithm
    };
  }

  async function withMachineContext(machine, callback, contextOptions = {}) {
    const normalized = normalizeMachine(machine);
    const directory = createTempWorkspace();
    let askpass = null;
    let identityFile = null;
    try {
      prepareKnownHosts();
      const trust = await verifyHostTrust(normalized, contextOptions);
      const needsAskpass = normalized.authentication === "password"
        ? Boolean(normalized.identity)
        : Boolean(normalized.passphrase);
      if (needsAskpass) {
        askpass = createAskpassHelper(
          directory,
          normalized.authentication === "password"
            ? normalized.identity
            : normalized.passphrase
        );
      }
      if (normalized.authentication === "key") {
        if (normalized.identity) {
          identityFile = writeIdentityFile(directory, normalized.identity);
        } else {
          const keyPath = validateLocalPath(normalized.keyPath, "私钥路径");
          const stats = fs.statSync(keyPath);
          if (!stats.isFile()) throw validationError("私钥路径不是普通文件");
          if (stats.size > KEY_MAX_BYTES) throw validationError("私钥文件过大");
          identityFile = keyPath;
        }
      }
      const result = await callback({
        normalized,
        directory,
        askpass,
        identityFile,
        usePassphrase: Boolean(askpass && normalized.authentication === "key"),
        env: buildEnvironment(askpass),
        hostTrust: trust
      });
      return attachHostFingerprint(result, normalized, trust);
    } finally {
      try {
        fs.rmSync(directory, { recursive: true, force: true });
      } catch {}
    }
  }

  async function launchTunnel(machine, spec, tunnelOptions = {}) {
    const timeoutMs = normalizePositiveInteger(
      tunnelOptions.timeoutMs ?? tunnelOptions.timeout,
      TUNNEL_DEFAULT_TIMEOUT_MS,
      50,
      120_000,
      "隧道启动超时"
    );
    const connectTimeoutSeconds = normalizePositiveInteger(
      tunnelOptions.connectTimeoutSeconds,
      DEFAULT_CONNECT_TIMEOUT_SECONDS,
      1,
      300,
      "连接超时"
    );
    const bindHost = spec.bindHost;
    const localPort = await findAvailablePort(
      bindHost,
      spec.requestedLocalPort || 0
    );
    const forwardSpec = spec.type === "socks"
      ? `${formatForwardHostForSpec(bindHost)}:${localPort}`
      : `${formatForwardHostForSpec(bindHost)}:${localPort}:${formatForwardHostForSpec(spec.remoteHost)}:${spec.remotePort}`;
    const id = String(tunnelOptions.id || `tunnel_${crypto.randomUUID()}`);
    const signal = tunnelOptions.signal;
    return withMachineContext(machine, async ({
      identityFile,
      usePassphrase,
      env,
      hostTrust
    }) => {
      const { args } = buildSshArguments(machine, knownHostsFile, {
        identityFile,
        usePassphrase,
        connectTimeoutSeconds,
        allowForwarding: true,
        strictHostKey: hostTrust?.pinned === true
      });
      const forwardArgs = [
        "-N",
        spec.type === "socks" ? "-D" : "-L",
        forwardSpec
      ];
      const separatorIndex = args.lastIndexOf("--");
      if (separatorIndex >= 0) {
        args.splice(separatorIndex, 0, ...forwardArgs);
      } else {
        args.push(...forwardArgs);
      }

      const runtime = options.runtime || {};
      const spawnTunnel = runtime.spawn || spawn;
      const allowProcessGroup = spawnTunnel === spawn;
      let child;
      try {
        child = spawnTunnel(sshCommand, args, {
          env,
          cwd: options.cwd || os.homedir(),
          stdio: ["ignore", "ignore", "pipe"],
          shell: false,
          detached: process.platform !== "win32"
        });
      } catch (error) {
        throw tunnelError(
          "TUNNEL_SPAWN_FAILED",
          `无法启动 SSH 转发进程：${error?.message || error}`
        );
      }
      if (!child || typeof child.on !== "function") {
        throw tunnelError("TUNNEL_SPAWN_FAILED", "SSH 转发进程未返回可监听句柄");
      }

      let stderr = "";
      if (child.stderr?.on) {
        child.stderr.on("data", (chunk) => {
          stderr = `${stderr}${Buffer.from(chunk).toString("utf8")}`.slice(
            -TUNNEL_STDERR_LIMIT
          );
        });
      }

      let exited = false;
      let exitInfo = null;
      let spawnError = null;
      let resolveExit;
      const exitPromise = new Promise((resolve) => {
        resolveExit = resolve;
      });
      const markExit = (exitCode, signalName) => {
        if (exited) return;
        exited = true;
        exitInfo = {
          exitCode: Number.isInteger(exitCode) ? exitCode : null,
          signal: signalName || null
        };
        resolveExit(exitInfo);
      };
      child.on("error", (error) => {
        spawnError = error;
        markExit(null, null);
      });
      child.on("exit", markExit);
      child.on("close", markExit);

      const getExitError = () => {
        if (spawnError) {
          return tunnelError(
            "TUNNEL_SPAWN_FAILED",
            `SSH 转发进程失败：${spawnError.message || spawnError}`,
            { stderr: stderr.trim(), cause: spawnError }
          );
        }
        const detail = stderr.trim() ||
          `SSH 转发进程已退出（退出码 ${exitInfo?.exitCode ?? "未知"}）`;
        return tunnelError("TUNNEL_EXITED", detail, {
          exitCode: exitInfo?.exitCode ?? null,
          signal: exitInfo?.signal ?? null,
          stderr: stderr.trim()
        });
      };
      const probe = typeof runtime.probeLocalPort === "function"
        ? (host, port) => Promise.resolve(runtime.probeLocalPort(host, port))
        : probeTcpPort;

      try {
        await waitForTunnelReady({
          host: bindHost,
          port: localPort,
          timeoutMs,
          signal,
          isExited: () => exited,
          getExitError,
          probe
        });
      } catch (error) {
        terminateTunnelChild(child, () => exited, allowProcessGroup);
        await Promise.race([
          exitPromise,
          new Promise((resolve) => {
            const timer = setTimeout(resolve, 800);
            timer.unref?.();
          })
        ]);
        if (!error.stderr && stderr.trim()) error.stderr = stderr.trim();
        throw error;
      }

      let closingPromise = null;
      const close = () => {
        if (closingPromise) return closingPromise;
        closingPromise = new Promise((resolve) => {
          if (exited) {
            resolve();
            return;
          }
          let settled = false;
          const finish = () => {
            if (settled) return;
            settled = true;
            clearTimeout(forceTimer);
            clearTimeout(fallbackTimer);
            resolve();
          };
          const forceTimer = setTimeout(() => {
            signalTunnelChild(
              child,
              "SIGKILL",
              () => exited,
              allowProcessGroup
            );
          }, 650);
          const fallbackTimer = setTimeout(finish, 1500);
          forceTimer.unref?.();
          fallbackTimer.unref?.();
          exitPromise.then(finish);
          terminateTunnelChild(child, () => exited, allowProcessGroup);
        });
        return closingPromise;
      };

      return {
        ok: true,
        id,
        type: spec.type,
        host: bindHost,
        port: localPort,
        localPort,
        remoteHost: spec.remoteHost || "",
        remotePort: spec.remotePort || 0,
        pid: child.pid ?? null,
        close,
        waitForExit: () => exitPromise,
        getStderr: () => stderr.trim(),
        get exited() {
          return exited;
        }
      };
    }, tunnelOptions);
  }

  async function startSocksProxy(machine, tunnelOptions = {}) {
    const preferredPort = normalizeForwardPort(
      tunnelOptions.preferredPort ?? 0,
      "本地 SOCKS 端口",
      true
    );
    return launchTunnel(machine, {
      type: "socks",
      bindHost: "127.0.0.1",
      requestedLocalPort: preferredPort
    }, tunnelOptions);
  }

  async function startLocalForward(machine, tunnelOptions = {}) {
    const bindHost = normalizeLocalListenHost(tunnelOptions.localHost);
    const requestedLocalPort = normalizeForwardPort(
      tunnelOptions.localPort,
      "本地监听端口",
      true
    );
    const remoteHost = normalizeForwardHost(
      tunnelOptions.remoteHost,
      "远程目标主机"
    );
    const remotePort = normalizeForwardPort(
      tunnelOptions.remotePort,
      "远程目标端口"
    );
    return launchTunnel(machine, {
      type: "local",
      bindHost,
      requestedLocalPort,
      remoteHost,
      remotePort
    }, tunnelOptions);
  }

  async function runSsh(machine, command, commandOptions = {}) {
    const remoteCommand = typeof commandOptions.command === "string"
      ? commandOptions.command
      : String(command ?? "");
    if (!remoteCommand ||
        Buffer.byteLength(remoteCommand, "utf8") > REMOTE_COMMAND_MAX_BYTES) {
      throw validationError(
        `远程命令为空或超过 ${REMOTE_COMMAND_MAX_BYTES / 1024} KiB 安全上限`
      );
    }
    const timeoutMs = normalizePositiveInteger(
      commandOptions.timeoutMs ?? commandOptions.timeout,
      DEFAULT_TIMEOUT_MS,
      100,
      24 * 60 * 60 * 1000,
      "超时时间"
    );
    const maxOutputBytes = normalizePositiveInteger(
      commandOptions.maxOutputBytes,
      DEFAULT_MAX_OUTPUT_BYTES,
      1,
      32 * 1024 * 1024,
      "输出上限"
    );
    const connectTimeoutSeconds = normalizePositiveInteger(
      commandOptions.connectTimeoutSeconds,
      DEFAULT_CONNECT_TIMEOUT_SECONDS,
      1,
      300,
      "连接超时"
    );
    return withMachineContext(machine, async ({
      identityFile,
      usePassphrase,
      env,
      hostTrust
    }) => {
      const { args } = buildSshArguments(machine, knownHostsFile, {
        identityFile,
        usePassphrase,
        connectTimeoutSeconds,
        strictHostKey: hostTrust?.pinned === true
      });
      args.push(remoteCommand);
      return runSubprocess({
        command: sshCommand,
        args,
        env,
        cwd: options.cwd || os.homedir(),
        timeoutMs,
        maxOutputBytes,
        signal: commandOptions.signal,
        stdinText: commandOptions.stdinText
      }, options.runtime);
    }, commandOptions);
  }

  async function testConnection(machine, testOptions = {}) {
    const result = await runSsh(machine, "printf OrbitDesk-ready", {
      timeoutMs: testOptions.timeoutMs ?? 15_000,
      maxOutputBytes: 64 * 1024,
      connectTimeoutSeconds: testOptions.connectTimeoutSeconds ?? DEFAULT_CONNECT_TIMEOUT_SECONDS,
      hostTrustOptions: testOptions.hostTrustOptions,
      signal: testOptions.signal
    });
    return {
      ok: result.ok && result.stdout === "OrbitDesk-ready",
      message: result.ok && result.stdout === "OrbitDesk-ready"
        ? "连接测试成功"
        : (result.stderr || result.stdout || "连接测试失败").trim(),
      latencyMs: result.durationMs,
      timedOut: result.timedOut,
      exitCode: result.exitCode,
      hostKeyFingerprint: result.hostKeyFingerprint || "",
      hostKeyAlgorithm: result.hostKeyAlgorithm || ""
    };
  }

  async function runCommand(machine, command, commandOptions = {}) {
    return runSsh(machine, command, commandOptions);
  }

  async function getLoginShell(machine, commandOptions = {}) {
    const command = [
      'shell=$(getent passwd "$(id -un)" 2>/dev/null | awk -F: \'NR==1 {print $7}\')',
      'if [ -z "$shell" ] && command -v dscl >/dev/null 2>&1; then shell=$(dscl . -read "/Users/$(id -un)" UserShell 2>/dev/null | awk \'/UserShell:/ {print $2}\'); fi',
      'if [ -z "$shell" ]; then shell="${SHELL:-}"; fi',
      'printf \'%s\\n\' "$shell"'
    ].join("; ");
    const result = await runSsh(machine, command, {
      timeoutMs: 15_000,
      maxOutputBytes: 16 * 1024,
      ...commandOptions
    });
    const shell = String(result.stdout || "")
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
      ok: Boolean(result.ok && validShell),
      shell: validShell ? shell : "",
      available: [...LOGIN_SHELLS],
      error: result.ok
        ? (validShell ? "" : "无法读取远程登录 Shell")
        : remoteCommandError(result, "无法读取远程登录 Shell"),
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || "")
    };
  }

  async function switchLoginShell(machine, shellInput, operationOptions = {}) {
    const normalized = normalizeMachine(machine);
    const shell = normalizeLoginShell(shellInput);
    const user = shellSingleQuote(normalized.user);
    const targetShell = shellSingleQuote(shell);
    const sudoPassword = operationOptions.sudoPassword
      ? normalizeSudoPassword(operationOptions.sudoPassword)
      : "";
    let command;
    let stdinText;
    if (normalized.user === "root") {
      command = `chsh -s ${targetShell} ${user}`;
    } else if (sudoPassword) {
      command = `sudo -S -p '' chsh -s ${targetShell} ${user}`;
      stdinText = `${sudoPassword}\n`;
    } else {
      command = `sudo -n chsh -s ${targetShell} ${user}`;
    }
    const result = await runSsh(machine, command, {
      timeoutMs: 15_000,
      maxOutputBytes: 32 * 1024,
      ...operationOptions,
      ...(stdinText !== undefined ? { stdinText } : {})
    });
    return {
      ok: Boolean(result.ok),
      shell,
      error: remoteCommandError(result, "切换登录 Shell 失败"),
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || "")
    };
  }

  async function validateSudoPassword(machine, passwordInput, commandOptions = {}) {
    const password = normalizeSudoPassword(passwordInput);
    const result = await runSsh(machine, "sudo -k >/dev/null 2>&1; sudo -S -p '' -v", {
      timeoutMs: 10_000,
      maxOutputBytes: 16 * 1024,
      ...commandOptions,
      stdinText: `${password}\n`
    });
    return {
      ok: Boolean(result.ok),
      error: remoteCommandError(result, "sudo 密码校验失败"),
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0
    };
  }

  async function readBootMarker(machine, commandOptions = {}) {
    const command = [
      "if [ -r /proc/sys/kernel/random/boot_id ]; then cat /proc/sys/kernel/random/boot_id",
      "elif command -v sysctl >/dev/null 2>&1; then sysctl -n kern.boottime 2>/dev/null",
      "fi"
    ].join("; ");
    const result = await runSsh(machine, command, {
      timeoutMs: 15_000,
      maxOutputBytes: 4096,
      ...commandOptions
    });
    const marker = String(result.stdout || "").trim().slice(0, 512);
    return {
      ok: Boolean(result.ok && marker),
      marker,
      error: result.ok && !marker
        ? "无法读取远程启动标识"
        : remoteCommandError(result, "无法读取启动标识"),
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0
    };
  }

  async function scheduleReboot(machine, sudoPasswordInput, commandOptions = {}) {
    const normalized = normalizeMachine(machine);
    const sudoPassword = sudoPasswordInput
      ? normalizeSudoPassword(sudoPasswordInput)
      : "";
    const rebootScript = "nohup sh -c 'sleep 1; reboot 2>/dev/null || /sbin/reboot 2>/dev/null || /usr/sbin/reboot 2>/dev/null || systemctl reboot' >/dev/null 2>&1 </dev/null & printf '%s\\n' OrbitDesk-reboot-scheduled";
    const detached = `sh -c "${rebootScript}"`;
    let command;
    let stdinText;
    if (normalized.user === "root") {
      command = detached;
    } else if (sudoPassword) {
      command = `sudo -S -p '' ${detached}`;
      stdinText = `${sudoPassword}\n`;
    } else {
      command = `sudo -n ${detached}`;
    }
    const result = await runSsh(machine, command, {
      timeoutMs: 15_000,
      maxOutputBytes: 16 * 1024,
      ...commandOptions,
      ...(stdinText !== undefined ? { stdinText } : {})
    });
    return {
      ok: Boolean(result.ok),
      error: remoteCommandError(result, "远程重启失败"),
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || "")
    };
  }

  async function killRemoteProcess(machine, pidInput, signalInput = "TERM", commandOptions = {}) {
    const pid = normalizeProcessPid(pidInput);
    const signal = normalizeProcessSignal(signalInput);
    const result = await runSsh(machine, `kill -${signal} ${pid}`, {
      timeoutMs: 10_000,
      maxOutputBytes: 16 * 1024,
      ...commandOptions
    });
    return {
      ok: Boolean(result.ok),
      pid,
      signal,
      error: remoteCommandError(result, "结束进程失败"),
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || "")
    };
  }

  async function runScript(machine, language, script, commandOptions = {}) {
    const scriptText = String(script ?? "");
    if (!scriptText.trim()) {
      throw validationError("脚本内容不能为空");
    }
    const bytes = Buffer.from(scriptText, "utf8");
    if (bytes.length > SCRIPT_MAX_BYTES) {
      throw validationError(`脚本内容不能超过 ${SCRIPT_MAX_BYTES} 字节`);
    }
    const remoteCommand = buildRemoteScriptCommand(language);
    return runSsh(machine, remoteCommand, {
      ...commandOptions,
      stdinText: bytes
    });
  }

  async function runBatch(machines, command, commandOptions = {}) {
    if (!Array.isArray(machines) || machines.length === 0) {
      throw validationError("批量任务至少需要一个节点");
    }
    const concurrency = normalizePositiveInteger(
      commandOptions.concurrency,
      8,
      1,
      64,
      "批量并发数"
    );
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
            value: await runCommand(machines[index], command, commandOptions)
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
        stderr: entry.reason instanceof Error ? entry.reason.message : String(entry.reason),
        timedOut: false,
        aborted: Boolean(commandOptions.signal?.aborted),
        durationMs: 0
      };
    });
  }

  async function runSftp(machine, batchContent, transferOptions = {}) {
    normalizeResumeOption(transferOptions.resume);
    const rateLimitKbps = normalizeRateLimitKbps(transferOptions.rateLimitKbps);
    const rateOptions = rateLimitKbps === undefined
      ? {}
      : { rateLimitKbps };
    const timeoutMs = normalizePositiveInteger(
      transferOptions.timeoutMs,
      DEFAULT_TIMEOUT_MS,
      100,
      24 * 60 * 60 * 1000,
      "传输超时"
    );
    const normalized = normalizeMachine(machine);
    const useInteractivePassword = process.platform === "darwin" &&
      normalized.authentication === "password" &&
      typeof options.runtime?.commandRunner !== "function";
    if (useInteractivePassword) {
      prepareKnownHosts();
      const trust = await verifyHostTrust(normalized, {
        signal: transferOptions.signal,
        hostTrustOptions: transferOptions.hostTrustOptions
      });
      const directory = transferOptions.directory || createTempWorkspace();
      const passedDirectory = Boolean(transferOptions.directory);
      let helperFile = "";
      let passwordFile = "";
      let commandFile = "";
      try {
        helperFile = writePrivateFile(
          path.join(directory, "sftp-host.py"),
          sftpHelperSource,
          0o700
        );
        passwordFile = writePrivateFile(
          path.join(directory, "sftp.password"),
          normalized.identity,
          0o600
        );
        commandFile = writePrivateFile(
          path.join(directory, "sftp.commands"),
          batchContent,
          0o600
        );
        const rawArgs = buildSftpArguments(
          machine,
          knownHostsFile,
          commandFile,
          {
            identityFile: "",
            usePassphrase: false,
            connectTimeoutSeconds: transferOptions.connectTimeoutSeconds ??
              DEFAULT_CONNECT_TIMEOUT_SECONDS,
            strictHostKey: trust.pinned === true,
            ...rateOptions
          }
        ).args;
        const baseArgs = [];
        for (let index = 0; index < rawArgs.length; index += 1) {
          if (rawArgs[index] === "-q") continue;
          if (rawArgs[index] === "-b") {
            index += 1;
            continue;
          }
          baseArgs.push(rawArgs[index]);
        }
        const args = [
          ...pythonArgs,
          "-u",
          helperFile,
          passwordFile,
          commandFile,
          sftpCommand,
          ...baseArgs
        ];
        const result = await runSubprocess({
          command: pythonCommand,
          args,
          env: {
            ...process.env,
            ...baseEnv,
            LC_ALL: "C"
          },
          cwd: options.cwd || os.homedir(),
          timeoutMs,
          maxOutputBytes: transferOptions.maxOutputBytes ?? DEFAULT_MAX_OUTPUT_BYTES,
          signal: transferOptions.signal
        }, options.runtime);
        const normalizedResult = normalizeSftpResult(result);
        const cleanedOutput = normalizedResult.stdout.replace(
          /(?:Warning: Permanently added[^\n]*\n?)/g,
          ""
        ).replace(
          /^.*(?:password|passphrase).*?:[^\n]*\n?/gim,
          ""
        );
        return attachHostFingerprint({
          ...normalizedResult,
          stdout: cleanedOutput,
          batchFile: commandFile,
          args
        }, normalized, trust);
      } finally {
        if (commandFile) {
          try {
            if (transferOptions.keepBatchFile && passedDirectory) {
              fs.chmodSync(commandFile, 0o600);
            } else {
              fs.rmSync(commandFile, { force: true });
            }
          } catch {}
        }
        if (passwordFile) {
          try {
            fs.rmSync(passwordFile, { force: true });
          } catch {}
        }
        if (helperFile) {
          try {
            fs.rmSync(helperFile, { force: true });
          } catch {}
        }
        if (!passedDirectory) {
          try {
            fs.rmSync(directory, { recursive: true, force: true });
          } catch {}
        }
      }
    }
    return withMachineContext(machine, async ({
      identityFile,
      usePassphrase,
      env,
      hostTrust
    }) => {
      const providedDirectory = Boolean(transferOptions.directory);
      const batchDirectory = transferOptions.directory || createTempWorkspace();
      const batchFile = writePrivateFile(
        path.join(batchDirectory, "sftp.batch"),
        batchContent,
        0o600
      );
      try {
        const { args } = buildSftpArguments(machine, knownHostsFile, batchFile, {
          identityFile,
          usePassphrase,
          connectTimeoutSeconds: transferOptions.connectTimeoutSeconds ?? DEFAULT_CONNECT_TIMEOUT_SECONDS,
          strictHostKey: hostTrust?.pinned === true,
          ...rateOptions
        });
        return {
          ...normalizeSftpResult(await runSubprocess({
            command: sftpCommand,
            args,
            env,
            cwd: options.cwd || os.homedir(),
            timeoutMs,
            maxOutputBytes: transferOptions.maxOutputBytes ?? DEFAULT_MAX_OUTPUT_BYTES,
            signal: transferOptions.signal
          }, options.runtime)),
          batchFile,
          args
        };
      } finally {
        try {
          if (transferOptions.keepBatchFile && providedDirectory) {
            fs.chmodSync(batchFile, 0o600);
          } else {
            fs.rmSync(batchFile, { force: true });
          }
          if (!providedDirectory) {
            fs.rmSync(batchDirectory, { recursive: true, force: true });
          }
        } catch {
          try {
            fs.rmSync(batchDirectory, { recursive: true, force: true });
          } catch {}
        }
      }
    }, transferOptions);
  }

  function buildSafeSftpBatch(commands) {
    const lines = [];
    for (const command of commands) {
      if (!command || typeof command !== "object") throw validationError("SFTP 命令无效");
      const verb = String(command.verb || "").toLowerCase();
      if (!["pwd", "ls", "cd", "lcd", "get", "reget", "put", "reput", "mkdir", "rm", "rename"].includes(verb)) {
        throw validationError("不支持的 SFTP 操作");
      }
      if (verb === "pwd") {
        lines.push("pwd");
      } else if (verb === "ls") {
        const target = command.path ? ` ${escapeSftpToken(validateRemotePath(command.path))}` : "";
        lines.push(`ls -la${target}`);
      } else if (verb === "cd" || verb === "lcd") {
        const target = validateRemotePath(command.path);
        lines.push(`${verb} ${escapeSftpToken(target)}`);
      } else if (["get", "reget", "put", "reput"].includes(verb)) {
        const downloading = verb === "get" || verb === "reget";
        const first = downloading
          ? validateRemotePath(command.remotePath, "远程路径")
          : validateLocalPath(command.localPath, "本地路径");
        const second = downloading
          ? validateLocalPath(command.localPath, "本地路径")
          : validateRemotePath(command.remotePath, "远程路径");
        lines.push(`${verb} ${escapeSftpToken(first)} ${escapeSftpToken(second)}`);
      } else if (verb === "mkdir") {
        lines.push(`mkdir ${escapeSftpToken(validateRemotePath(command.path))}`);
      } else if (verb === "rm") {
        lines.push(`rm ${escapeSftpToken(validateRemotePath(command.path))}`);
      } else if (verb === "rename") {
        lines.push(
          `rename ${escapeSftpToken(validateRemotePath(command.from, "源路径"))} ${escapeSftpToken(validateRemotePath(command.to, "目标路径"))}`
        );
      }
    }
    lines.push("quit");
    return `${lines.join("\n")}\n`;
  }

  function normalizeSearchRoot(value) {
    const raw = String(value ?? "");
    if (!raw || /[\u0000-\u001f\u007f]/.test(raw)) {
      throw validationError("搜索目录不能为空或包含控制字符");
    }
    const trimmed = raw.trim();
    if (!trimmed.startsWith("/")) {
      throw validationError("搜索目录必须是远程绝对路径");
    }
    const validated = validateRemotePath(trimmed, "搜索目录");
    const normalized = path.posix.normalize(validated);
    if (normalized === "." || normalized === ".." || normalized.startsWith("../")) {
      throw validationError("搜索目录无效");
    }
    return normalized === "/" ? "/" : normalized.replace(/\/+$/, "");
  }

  function normalizeSearchQuery(value) {
    const raw = String(value ?? "");
    if (/[\u0000-\u001f\u007f]/.test(raw)) {
      throw validationError("搜索关键词包含控制字符");
    }
    const query = raw.trim();
    if (!query) throw validationError("搜索关键词不能为空");
    if (query.length > 256) throw validationError("搜索关键词不能超过 256 个字符");
    return query;
  }

  function normalizeSearchInteger(value, fallback, min, max, label) {
    if (value === undefined || value === null || value === "") return fallback;
    const number = Number(value);
    if (!Number.isInteger(number) || number < min || number > max) {
      throw validationError(`${label}必须是 ${min}-${max} 的整数`);
    }
    return number;
  }

  function escapeSearchGlobLiteral(value) {
    return String(value || "").replace(/[\\*?\[\]]/g, "\\$&");
  }

  function searchPermissionsFromMode(rawMode, type) {
    const mode = String(rawMode || "").trim();
    if (!/^[0-7]{3,4}$/.test(mode)) return "";
    const numeric = Number.parseInt(mode, 8);
    const typeChar = type === "directory" ? "d" : type === "symlink" ? "l" : "-";
    const execute = (mask, special, lower, upper) => {
      const canExecute = Boolean(numeric & mask);
      if (numeric & special) return canExecute ? lower : upper;
      return canExecute ? "x" : "-";
    };
    return `${typeChar}${numeric & 0o400 ? "r" : "-"}${numeric & 0o200 ? "w" : "-"}${execute(0o100, 0o4000, "s", "S")}` +
      `${numeric & 0o40 ? "r" : "-"}${numeric & 0o20 ? "w" : "-"}${execute(0o10, 0o2000, "s", "S")}` +
      `${numeric & 0o4 ? "r" : "-"}${numeric & 0o2 ? "w" : "-"}${execute(0o1, 0o1000, "t", "T")}`;
  }

  function searchTypeFromStat(rawType) {
    const value = String(rawType || "").trim().toLowerCase();
    if (value.includes("directory")) return "directory";
    if (value.includes("symbolic link") || value.includes("symlink")) return "symlink";
    if (value.includes("regular")) return "file";
    return "";
  }

  function resolveSearchResultPath(root, rawPath) {
    if (!rawPath.startsWith("./")) return "";
    const relative = rawPath.slice(2);
    if (!relative || /[\u0000-\u001f\u007f]/.test(relative)) return "";
    if (relative.startsWith("/") || /^[A-Za-z]:/.test(relative)) return "";
    const parts = relative.split("/");
    if (parts.some((part) => !part || part === "." || part === "..")) return "";
    const fullPath = root === "/" ? `/${relative}` : `${root}/${relative}`;
    return fullPath.length <= 4096 ? fullPath : "";
  }

  function searchEntryMatchesFilters(entry, filters, now = Date.now()) {
    if (filters.type !== "all" && entry.type !== filters.type) {
      return false;
    }
    if (entry.type !== "directory") {
      if (filters.minSizeBytes !== null &&
          entry.size < filters.minSizeBytes) {
        return false;
      }
      if (filters.maxSizeBytes !== null &&
          entry.size > filters.maxSizeBytes) {
        return false;
      }
    }
    if (filters.modifiedWithinDays > 0) {
      if (entry.modifiedAt === null ||
          now - entry.modifiedAt >
            filters.modifiedWithinDays * SEARCH_DAY_MS) {
        return false;
      }
    }
    return true;
  }

  function parseSearchEntries(
    stdout,
    root,
    maxResults,
    query,
    filters = normalizeSearchFilterOptions({}),
    now = Date.now()
  ) {
    const entries = [];
    let limited = false;
    let malformed = 0;
    const queryNeedle = String(query || "").toLowerCase();
    for (const rawLine of String(stdout || "").split("\n")) {
      const line = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
      if (!line) continue;
      if (line === "__OD_SEARCH_LIMITED__") {
        limited = true;
        continue;
      }
      const firstTab = line.indexOf("\t");
      if (firstTab <= 0) {
        malformed += 1;
        continue;
      }
      const statsText = line.slice(0, firstTab);
      const rest = line.slice(firstTab + 1);
      const secondTab = rest.indexOf("\t");
      const rawPath = secondTab >= 0 ? rest.slice(0, secondTab) : rest;
      const linkRaw = secondTab >= 0 ? rest.slice(secondTab + 1) : "";
      const stats = statsText.split("|");
      if (stats.length !== 4 || !rawPath) {
        malformed += 1;
        continue;
      }
      const [rawType, rawSize, rawMtime, rawModeInput] = stats;
      const type = searchTypeFromStat(rawType);
      if (!type) {
        malformed += 1;
        continue;
      }
      if (!/^\d+$/.test(rawSize) || !/^-?\d+$/.test(rawMtime)) {
        malformed += 1;
        continue;
      }
      const modeDigits = String(rawModeInput || "").padStart(4, "0");
      if (!/^[0-7]{4}$/.test(modeDigits)) {
        malformed += 1;
        continue;
      }
      const fullPath = resolveSearchResultPath(root, rawPath);
      if (!fullPath) {
        malformed += 1;
        continue;
      }
      const relativePath = fullPath === root
        ? ""
        : fullPath.slice(root === "/" ? 1 : root.length + 1);
      if (queryNeedle && !relativePath.toLowerCase().includes(queryNeedle)) {
        continue;
      }
      const size = Number(rawSize);
      if (!Number.isSafeInteger(size) || size < 0) {
        malformed += 1;
        continue;
      }
      const mtimeSeconds = Number(rawMtime);
      const modifiedAt = Number.isFinite(mtimeSeconds) && mtimeSeconds >= 0
        ? mtimeSeconds * 1000
        : null;
      const linkTarget = linkRaw && !/[\u0000-\u001f\u007f]/.test(linkRaw)
        ? linkRaw
        : null;
      const entry = {
        name: path.posix.basename(fullPath),
        path: fullPath,
        relativePath,
        type,
        size,
        mode: modeDigits,
        permissions: searchPermissionsFromMode(modeDigits, type),
        modified: modifiedAt === null ? "" : new Date(modifiedAt).toISOString(),
        modifiedAt,
        linkTarget
      };
      if (!searchEntryMatchesFilters(entry, filters, now)) {
        continue;
      }
      if (entries.length >= maxResults) {
        limited = true;
        continue;
      }
      entries.push(entry);
    }
    return { entries, limited, malformed };
  }

  async function searchRemoteFiles(
    machine,
    rootInput,
    queryInput,
    searchOptions = {}
  ) {
    const root = normalizeSearchRoot(rootInput);
    const query = normalizeSearchQuery(queryInput);
    const maxResults = normalizeSearchInteger(
      searchOptions.maxResults ?? searchOptions.limit,
      SEARCH_DEFAULT_MAX_RESULTS,
      1,
      SEARCH_MAX_RESULTS_LIMIT,
      "搜索结果上限"
    );
    const maxDepth = normalizeSearchInteger(
      searchOptions.maxDepth ?? searchOptions.depth,
      SEARCH_DEFAULT_MAX_DEPTH,
      1,
      SEARCH_MAX_DEPTH_LIMIT,
      "搜索深度上限"
    );
    const filters = normalizeSearchFilterOptions(searchOptions);
    const searchNow = Date.now();
    const requestedTimeout = Number(searchOptions.timeoutMs);
    const timeoutMs = Number.isFinite(requestedTimeout) && requestedTimeout > 0
      ? Math.min(SEARCH_MAX_TIMEOUT_MS, Math.max(1000, Math.round(requestedTimeout)))
      : SEARCH_DEFAULT_TIMEOUT_MS;
    const rootToken = shellSingleQuote(root);
    const patternToken = shellSingleQuote(
      `./*${escapeSearchGlobLiteral(query)}*`
    );
    const shellFilterLines = [];
    const needsKind = filters.type !== "all" ||
      filters.minSizeBytes !== null ||
      filters.maxSizeBytes !== null;
    if (needsKind || filters.modifiedWithinDays > 0) {
      shellFilterLines.push(
        "  raw_type=${stats%%|*}; rest=${stats#*|}; size=${rest%%|*}; rest=${rest#*|}; mtime=${rest%%|*}"
      );
    }
    if (needsKind) {
      shellFilterLines.push(
        "  case \"$raw_type\" in",
        "    [Dd]irectory) kind=directory ;;",
        "    *[Ss]ymbolic*[Ll]ink*) kind=symlink ;;",
        "    *[Rr]egular*[Ff]ile*) kind=file ;;",
        "    *) kind=other ;;",
        "  esac"
      );
    }
    if (filters.type !== "all") {
      shellFilterLines.push(
        `  if [ "$kind" != ${shellSingleQuote(filters.type)} ]; then continue; fi`
      );
    }
    if (filters.minSizeBytes !== null || filters.maxSizeBytes !== null) {
      const sizeChecks = [];
      if (filters.minSizeBytes !== null) {
        sizeChecks.push(`[ "$size" -lt ${filters.minSizeBytes} ]`);
      }
      if (filters.maxSizeBytes !== null) {
        sizeChecks.push(`[ "$size" -gt ${filters.maxSizeBytes} ]`);
      }
      shellFilterLines.push(
        "  if [ \"$kind\" != 'directory' ]; then",
        "    case \"$size\" in ''|*[!0-9]*) continue ;; esac",
        `    if ${sizeChecks.join(" || ")}; then continue; fi`,
        "  fi"
      );
    }
    if (filters.modifiedWithinDays > 0) {
      shellFilterLines.push(
        "  case \"$mtime\" in",
        "    -*) mtime_digits=${mtime#-} ;;",
        "    *) mtime_digits=$mtime ;;",
        "  esac",
        "  case \"$mtime_digits\" in ''|*[!0-9]*) continue ;; esac",
        `  age_ms=$(( ${searchNow} - mtime * 1000 ))`,
        `  if [ "$age_ms" -gt ${filters.modifiedWithinDays * SEARCH_DAY_MS} ]; then continue; fi`
      );
    }
    const command = [
      "LC_ALL=C",
      "export LC_ALL",
      "if ! command -v find >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: find is unavailable' >&2; exit 127; fi",
      "if ! command -v stat >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: stat is unavailable' >&2; exit 127; fi",
      `root=${rootToken}`,
      `pattern=${patternToken}`,
      `if [ ! -e "$root" ] && [ ! -L "$root" ]; then printf '%s\\n' 'OrbitDesk: search root not found' >&2; exit 2; fi`,
      `if [ -L "$root" ]; then printf '%s\\n' 'OrbitDesk: search root cannot be a symlink' >&2; exit 3; fi`,
      `if [ ! -d "$root" ]; then printf '%s\\n' 'OrbitDesk: search root is not a directory' >&2; exit 4; fi`,
      `if [ ! -r "$root" ] || [ ! -x "$root" ]; then printf '%s\\n' 'OrbitDesk: search root is not readable' >&2; exit 5; fi`,
      `if stat -c '%F' -- "$root" >/dev/null 2>&1; then stat_style=gnu; elif stat -f '%HT' "$root" >/dev/null 2>&1; then stat_style=bsd; else printf '%s\\n' 'OrbitDesk: unsupported stat implementation' >&2; exit 6; fi`,
      `cd "$root" || { printf '%s\\n' 'OrbitDesk: cannot enter search root' >&2; exit 4; }`,
      "count=0",
      `find -P . -mindepth 1 -maxdepth ${maxDepth} \\( -type f -o -type d -o -type l \\) -ipath "$pattern" -print | while IFS= read -r p; do`,
      "  case \"$p\" in ./*) ;; *) continue ;; esac",
      "  case \"/$p/\" in */../*) continue ;; esac",
      "  case \"$p\" in *[[:cntrl:]]*) continue ;; esac",
      "  if [ \"$stat_style\" = gnu ]; then",
      "    stats=$(stat -c '%F|%s|%Y|%a' -- \"$p\" 2>/dev/null) || continue",
      "  else",
      "    stats=$(stat -f '%HT|%z|%m|%Lp' \"$p\" 2>/dev/null) || continue",
      "  fi",
      ...shellFilterLines,
      "  count=$((count + 1))",
      `  if [ "$count" -gt ${maxResults} ]; then printf '__OD_SEARCH_LIMITED__\\n'; break; fi`,
      "  link=$(readlink \"$p\" 2>/dev/null || true)",
      "  case \"$link\" in *[[:cntrl:]]*) link='' ;; esac",
      "  printf '%s\\t%s\\t%s\\n' \"$stats\" \"$p\" \"$link\"",
      "done"
    ].join("\n");
    const result = await runSsh(machine, command, {
      ...commandOptionsFromTransfer(searchOptions),
      timeoutMs,
      maxOutputBytes: SEARCH_MAX_OUTPUT_BYTES
    });
    const base = {
      root,
      query,
      maxResults,
      maxDepth,
      limit: maxResults,
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0
    };
    if (result.aborted) {
      return {
        ...base,
        ok: false,
        cancelled: true,
        aborted: true,
        entries: [],
        count: 0,
        limited: false,
        truncated: false,
        error: "远程搜索已取消"
      };
    }
    if (!result.ok) {
      return {
        ...base,
        ok: false,
        entries: [],
        count: 0,
        limited: false,
        truncated: false,
        error: result.timedOut
          ? "远程搜索超时，请缩小目录范围或关键词"
          : remoteCommandError(result, "搜索远程文件失败")
      };
    }
    if (result.stdoutTruncated) {
      return {
        ...base,
        ok: false,
        entries: [],
        count: 0,
        limited: true,
        truncated: true,
        error: "远程搜索结果超过输出安全上限，请缩小搜索范围"
      };
    }
    const parsed = parseSearchEntries(
      result.stdout,
      root,
      maxResults,
      query,
      filters,
      searchNow
    );
    const warning = String(result.stderr || "").trim();
    if (!parsed.entries.length && warning) {
      return {
        ...base,
        ok: false,
        entries: [],
        count: 0,
        limited: false,
        truncated: false,
        error: warning
      };
    }
    if (!parsed.entries.length && parsed.malformed > 0 && !parsed.limited) {
      return {
        ...base,
        ok: false,
        entries: [],
        count: 0,
        limited: false,
        truncated: false,
        error: "无法解析远程搜索结果"
      };
    }
    const entries = parsed.entries.slice(0, maxResults);
    const limited = Boolean(parsed.limited || parsed.entries.length > maxResults);
    return {
      ...base,
      ok: true,
      entries,
      count: entries.length,
      limited,
      truncated: limited,
      error: "",
      warning
    };
  }

  async function listDirectory(machine, remotePath = ".", listOptions = {}) {
    const target = validateRemotePath(remotePath);
    const batch = buildSafeSftpBatch([{ verb: "ls", path: target }]);
    const result = await runSftp(machine, batch, listOptions);
    return {
      ok: result.ok,
      path: target,
      entries: formatSftpListOutput(result.stdout).map((entry) => ({
        ...entry,
        path: path.posix.join(target, entry.name)
      })),
      raw: result.stdout,
      error: result.ok ? "" : transferErrorMessage(result, machine, "读取远程目录失败"),
      timedOut: result.timedOut,
      durationMs: result.durationMs
    };
  }

  async function statRemotePath(machine, remotePath, transferOptions = {}) {
    const target = validateRemotePath(remotePath, "远程路径");
    const normalizedTarget = target.length > 1
      ? target.replace(/\/+$/, "")
      : target;
    const name = path.posix.basename(normalizedTarget);
    const parent = path.posix.dirname(normalizedTarget);
    const durationBase = {
      path: target,
      timedOut: false,
      durationMs: 0
    };
    if (!name || name === "." || name === "..") {
      return {
        ...durationBase,
        ok: false,
        exists: false,
        error: "无法确定远程文件名"
      };
    }
    const batch = buildSafeSftpBatch([{ verb: "ls", path: parent }]);
    const result = await runSftp(machine, batch, transferOptions);
    const base = {
      ...durationBase,
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0
    };
    if (!result.ok) {
      return {
        ...base,
        ok: false,
        exists: false,
        error: transferErrorMessage(result, machine, "读取远程文件状态失败")
      };
    }
    const parsed = parseSftpListOutput(result.stdout);
    const entry = parsed.entries.find((candidate) => candidate.name === name);
    if (!entry) {
      if (parsed.malformed > 0) {
        return {
          ...base,
          ok: false,
          exists: false,
          error: "无法解析远程文件状态"
        };
      }
      return {
        ...base,
        ok: true,
        exists: false,
        type: null,
        size: 0,
        modified: "",
        permissions: ""
      };
    }
    return {
      ...base,
      ok: true,
      exists: true,
      type: entry.type,
      size: entry.size,
      modified: entry.modified,
      permissions: entry.permissions
    };
  }

  async function downloadFile(machine, remotePath, localPath, transferOptions = {}) {
    const source = validateRemotePath(remotePath, "远程路径");
    const target = validateLocalPath(localPath, "本地路径");
    const resume = normalizeResumeOption(transferOptions.resume);
    normalizeRateLimitKbps(transferOptions.rateLimitKbps);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    const runDirectDownload = async () => {
      const batch = buildSafeSftpBatch([{
        verb: "get",
        remotePath: source,
        localPath: target
      }]);
      const result = await runSftp(machine, batch, transferOptions);
      const bytes = fs.existsSync(target) ? fs.statSync(target).size : 0;
      return {
        ok: result.ok,
        remotePath: source,
        localPath: target,
        bytes,
        error: result.ok
          ? ""
          : redactMachineSecrets(
            String(result.stderr || "").trim(),
            machine
          ),
        timedOut: result.timedOut,
        durationMs: result.durationMs
      };
    };
    if (!resume) return runDirectDownload();

    const remote = await statRemotePath(machine, source, transferOptions);
    if (!remote.ok ||
        !remote.exists ||
        remote.type !== "file" ||
        !Number.isSafeInteger(remote.size) ||
        remote.size < 0 ||
        !remote.modified) {
      return runDirectDownload();
    }

    const totalBytes = remote.size;
    let durationMs = Number(remote.durationMs) || 0;
    let timedOut = Boolean(remote.timedOut);
    let partPath = "";
    let metadataPath = "";
    const failure = (message, partialBytes) => {
      const partial = Number.isSafeInteger(partialBytes) && partialBytes > 0
        ? partialBytes
        : 0;
      return {
        ok: false,
        remotePath: source,
        localPath: target,
        bytes: partial,
        resumable: partial > 0 && partial < totalBytes,
        partialBytes: partial,
        totalBytes,
        partPath,
        metadataPath,
        error: redactMachineSecrets(message, machine),
        timedOut,
        durationMs
      };
    };

    const baseName = path.basename(target);
    if (!baseName ||
        baseName === "." ||
        baseName === ".." ||
        target === path.parse(target).root) {
      return failure("下载目标路径无效", 0);
    }
    partPath = validateLocalPath(
      path.join(path.dirname(target), `.${baseName}.orbitdesk-part`),
      "临时下载路径"
    );
    metadataPath = validateLocalPath(
      `${partPath}.json`,
      "下载元数据路径"
    );
    const partBefore = lstatOrNull(partPath);
    const metadataBefore = lstatOrNull(metadataPath);
    if (partBefore?.isSymbolicLink() || metadataBefore?.isSymbolicLink()) {
      return failure("拒绝使用符号链接作为下载断点文件", 0);
    }
    if ((partBefore && !partBefore.isFile()) ||
        (metadataBefore && !metadataBefore.isFile())) {
      return failure(
        "下载断点路径不是普通文件",
        partBefore?.isFile() ? partBefore.size : 0
      );
    }

    let metadataMatches = false;
    if (metadataBefore && metadataBefore.size <= 64 * 1024) {
      try {
        const metadata = readSecureLocalJson(metadataPath);
        metadataMatches = Boolean(
          metadata &&
          typeof metadata === "object" &&
          !Array.isArray(metadata) &&
          metadata.remotePath === source &&
          typeof metadata.size === "number" &&
          Number.isSafeInteger(metadata.size) &&
          metadata.size === totalBytes &&
          typeof metadata.modified === "string" &&
          metadata.modified === remote.modified
        );
      } catch {
        metadataMatches = false;
      }
    }

    let resumedFrom = 0;
    let action = "get";
    if (partBefore && metadataMatches && partBefore.size <= totalBytes) {
      resumedFrom = partBefore.size;
      if (partBefore.size === totalBytes) {
        try {
          replaceLocalFile(partPath, target);
          try {
            removeLocalResumeArtifact(metadataPath);
          } catch {}
          return {
            ok: true,
            remotePath: source,
            localPath: target,
            bytes: totalBytes,
            resumable: false,
            totalBytes,
            partPath,
            metadataPath,
            ...(resumedFrom > 0 ? { resumedFrom } : {}),
            error: "",
            timedOut,
            durationMs
          };
        } catch (error) {
          return failure(
            `完成下载失败: ${error?.message || "重命名临时文件失败"}`,
            totalBytes
          );
        }
      }
      action = "reget";
    } else {
      try {
        if (partBefore) removeLocalResumeArtifact(partPath);
        if (metadataBefore) removeLocalResumeArtifact(metadataPath);
      } catch (error) {
        return failure(
          `清理下载断点失败: ${error?.message || "无法删除旧临时文件"}`,
          partBefore?.isFile() ? partBefore.size : 0
        );
      }
    }

    const metadata = {
      remotePath: source,
      size: totalBytes,
      modified: remote.modified
    };
    try {
      writeSecureLocalJson(metadataPath, metadata);
      if (action === "get") createSecureLocalFile(partPath);
    } catch (error) {
      return failure(
        `准备下载断点失败: ${error?.message || "无法创建临时文件"}`,
        action === "reget" && partBefore?.isFile() ? partBefore.size : 0
      );
    }

    const batch = buildSafeSftpBatch([{
      verb: action,
      remotePath: source,
      localPath: partPath
    }]);
    const result = await runSftp(machine, batch, transferOptions);
    durationMs += Number(result.durationMs) || 0;
    timedOut = timedOut || Boolean(result.timedOut);
    if (!result.ok) {
      const partialStats = lstatOrNull(partPath);
      const partialBytes = partialStats?.isFile() ? partialStats.size : 0;
      return failure(
        transferErrorMessage(result, machine, "SFTP 下载失败"),
        partialBytes
      );
    }

    const downloadedStats = lstatOrNull(partPath);
    if (!downloadedStats ||
        downloadedStats.isSymbolicLink() ||
        !downloadedStats.isFile()) {
      return failure("下载后临时文件不是普通文件", 0);
    }
    if (downloadedStats.size !== totalBytes) {
      return failure(
        `下载文件大小校验失败 (${downloadedStats.size}/${totalBytes})`,
        downloadedStats.size
      );
    }
    try {
      replaceLocalFile(partPath, target);
    } catch (error) {
      return failure(
        `完成下载失败: ${error?.message || "重命名临时文件失败"}`,
        downloadedStats.size
      );
    }
    try {
      removeLocalResumeArtifact(metadataPath);
    } catch {}
    return {
      ok: true,
      remotePath: source,
      localPath: target,
      bytes: totalBytes,
      resumable: false,
      totalBytes,
      partPath,
      metadataPath,
      ...(resumedFrom > 0 ? { resumedFrom } : {}),
      error: "",
      timedOut,
      durationMs
    };
  }

  async function uploadFile(machine, localPath, remotePath, transferOptions = {}) {
    const source = validateLocalPath(localPath, "本地路径");
    const target = validateRemotePath(remotePath, "远程路径");
    const resume = normalizeResumeOption(transferOptions.resume);
    normalizeRateLimitKbps(transferOptions.rateLimitKbps);
    const sourceStats = fs.lstatSync(source, { throwIfNoEntry: false });
    if (!sourceStats || sourceStats.isSymbolicLink() || !sourceStats.isFile()) {
      throw validationError("只能上传普通文件");
    }
    let resolvedSource;
    try {
      resolvedSource = fs.realpathSync(source);
    } catch {
      throw validationError("本地文件不存在或不可访问");
    }
    const resolvedStats = fs.lstatSync(resolvedSource, { throwIfNoEntry: false });
    if (!resolvedStats || resolvedStats.isSymbolicLink() || !resolvedStats.isFile()) {
      throw validationError("只能上传普通文件");
    }
    if (!resume) {
      const batch = buildSafeSftpBatch([{
        verb: "put",
        localPath: resolvedSource,
        remotePath: target
      }]);
      const result = await runSftp(machine, batch, transferOptions);
      return {
        ok: result.ok,
        localPath: resolvedSource,
        remotePath: target,
        bytes: resolvedStats.size,
        error: result.ok
          ? ""
          : redactMachineSecrets(
            String(result.stderr || "").trim(),
            machine
          ),
        timedOut: result.timedOut,
        durationMs: result.durationMs
      };
    }

    const trimmedTarget = target.replace(/\/+$/, "");
    const baseName = path.posix.basename(trimmedTarget);
    const remoteDirectory = path.posix.dirname(trimmedTarget);
    if (!trimmedTarget ||
        target.endsWith("/") ||
        !baseName ||
        baseName === "." ||
        baseName === "..") {
      throw validationError("断点续传远程路径必须是文件路径");
    }
    const resumeId = buildUploadResumeId(
      machine,
      target,
      resolvedSource,
      resolvedStats
    );
    const partPath = validateRemotePath(
      path.posix.join(
        remoteDirectory,
        `.${baseName}.orbitdesk-${resumeId}.part`
      ),
      "远程临时分片路径"
    );
    const localSize = resolvedStats.size;
    let durationMs = 0;
    let timedOut = false;
    const failure = (message, partialBytes) => {
      const partial = Number.isSafeInteger(partialBytes) && partialBytes > 0
        ? partialBytes
        : 0;
      return {
        ok: false,
        localPath: resolvedSource,
        remotePath: target,
        bytes: partial,
        resumable: partial > 0 && partial < localSize,
        partialBytes: partial,
        totalBytes: localSize,
        partPath,
        metadataPath: "",
        error: redactMachineSecrets(message, machine),
        timedOut,
        durationMs
      };
    };

    const partBefore = await statRemotePath(machine, partPath, transferOptions);
    durationMs += Number(partBefore.durationMs) || 0;
    timedOut = timedOut || Boolean(partBefore.timedOut);
    if (!partBefore.ok) {
      return failure(partBefore.error || "无法检查远程临时分片", 0);
    }

    let action = "put";
    let beforeSize = 0;
    let resumedFrom = 0;
    if (partBefore.exists) {
      if (partBefore.type !== "file") {
        if (partBefore.type !== "symlink") {
          return failure("远程临时分片不是普通文件", 0);
        }
        const removed = await runSftp(
          machine,
          buildSafeSftpBatch([{ verb: "rm", path: partPath }]),
          transferOptions
        );
        durationMs += Number(removed.durationMs) || 0;
        timedOut = timedOut || Boolean(removed.timedOut);
        if (!removed.ok) {
          return failure(
            `清理远程临时分片失败: ${transferErrorMessage(removed, machine, "无法删除临时分片")}`,
            0
          );
        }
      } else if (partBefore.size > localSize) {
        const removed = await runSftp(
          machine,
          buildSafeSftpBatch([{ verb: "rm", path: partPath }]),
          transferOptions
        );
        durationMs += Number(removed.durationMs) || 0;
        timedOut = timedOut || Boolean(removed.timedOut);
        if (!removed.ok) {
          return failure(
            `清理过大的远程临时分片失败: ${transferErrorMessage(removed, machine, "无法删除临时分片")}`,
            partBefore.size
          );
        }
      } else if (partBefore.size === 0) {
        action = "put";
      } else if (partBefore.size === localSize) {
        action = "complete";
        resumedFrom = partBefore.size;
      } else if (partBefore.size > 0) {
        action = "reput";
        beforeSize = partBefore.size;
        resumedFrom = partBefore.size;
      }
    }

    if (action !== "complete") {
      const batch = buildSafeSftpBatch([{
        verb: action,
        localPath: resolvedSource,
        remotePath: partPath
      }]);
      const result = await runSftp(machine, batch, transferOptions);
      durationMs += Number(result.durationMs) || 0;
      timedOut = timedOut || Boolean(result.timedOut);
      if (!result.ok) {
        const partialStat = await statRemotePath(
          machine,
          partPath,
          transferOptions
        );
        durationMs += Number(partialStat.durationMs) || 0;
        timedOut = timedOut || Boolean(partialStat.timedOut);
        let partialBytes = 0;
        if (partialStat.ok && partialStat.exists && partialStat.type === "file") {
          partialBytes = partialStat.size;
        } else if (!partialStat.ok && action === "reput") {
          partialBytes = beforeSize;
        }
        return failure(
          transferErrorMessage(result, machine, "SFTP 上传失败"),
          partialBytes
        );
      }
    }

    const verifiedPart = await statRemotePath(
      machine,
      partPath,
      transferOptions
    );
    durationMs += Number(verifiedPart.durationMs) || 0;
    timedOut = timedOut || Boolean(verifiedPart.timedOut);
    if (!verifiedPart.ok) {
      return failure(
        verifiedPart.error || "无法验证远程临时分片",
        action === "reput" ? beforeSize : 0
      );
    }
    if (!verifiedPart.exists || verifiedPart.type !== "file") {
      return failure("远程临时分片不存在或不是普通文件", 0);
    }
    if (verifiedPart.size !== localSize) {
      return failure(
        `上传分片大小校验失败 (${verifiedPart.size}/${localSize})`,
        verifiedPart.size
      );
    }

    const firstRename = await runSftp(
      machine,
      buildSafeSftpBatch([{
        verb: "rename",
        from: partPath,
        to: target
      }]),
      transferOptions
    );
    durationMs += Number(firstRename.durationMs) || 0;
    timedOut = timedOut || Boolean(firstRename.timedOut);
    if (!firstRename.ok) {
      const firstError = transferErrorMessage(
        firstRename,
        machine,
        "重命名远程临时分片失败"
      );
      const backupPath = path.posix.join(
        path.posix.dirname(target),
        `.${path.posix.basename(target)}.orbitdesk-backup-${crypto.randomBytes(8).toString("hex")}`
      );
      const backupRename = await runSftp(
        machine,
        buildSafeSftpBatch([{
          verb: "rename",
          from: target,
          to: backupPath
        }]),
        transferOptions
      );
      durationMs += Number(backupRename.durationMs) || 0;
      timedOut = timedOut || Boolean(backupRename.timedOut);
      if (!backupRename.ok) {
        return failure(
          `重命名远程临时分片失败: ${firstError}；备份现有目标失败: ${transferErrorMessage(backupRename, machine, "无法备份现有目标")}`,
          verifiedPart.size
        );
      }
      const secondRename = await runSftp(
        machine,
        buildSafeSftpBatch([{
          verb: "rename",
          from: partPath,
          to: target
        }]),
        transferOptions
      );
      durationMs += Number(secondRename.durationMs) || 0;
      timedOut = timedOut || Boolean(secondRename.timedOut);
      if (!secondRename.ok) {
        const restoreRename = await runSftp(
          machine,
          buildSafeSftpBatch([{
            verb: "rename",
            from: backupPath,
            to: target
          }]),
          transferOptions
        );
        durationMs += Number(restoreRename.durationMs) || 0;
        timedOut = timedOut || Boolean(restoreRename.timedOut);
        const restoreNote = restoreRename.ok
          ? "已恢复原目标文件"
          : `恢复原目标文件失败: ${transferErrorMessage(restoreRename, machine, "无法恢复原目标")}`;
        return failure(
          `重命名远程临时分片失败: ${firstError}；覆盖目标失败: ${transferErrorMessage(secondRename, machine, "无法覆盖远程目标")}；${restoreNote}`,
          verifiedPart.size
        );
      }
      const cleanupBackup = await runSftp(
        machine,
        buildSafeSftpBatch([{ verb: "rm", path: backupPath }]),
        transferOptions
      );
      durationMs += Number(cleanupBackup.durationMs) || 0;
      timedOut = timedOut || Boolean(cleanupBackup.timedOut);
    }

    return {
      ok: true,
      localPath: resolvedSource,
      remotePath: target,
      bytes: localSize,
      resumable: false,
      totalBytes: localSize,
      partPath,
      metadataPath: "",
      ...(resumedFrom > 0 ? { resumedFrom } : {}),
      error: "",
      timedOut,
      durationMs
    };
  }

  async function removeUploadPartial(machine, partPath) {
    let target;
    try {
      target = validateRemotePath(partPath, "远程临时分片路径");
      if (target.endsWith("/") ||
          !/^\..+\.orbitdesk-[0-9a-f]{16,64}\.part$/.test(
            path.posix.basename(target)
          )) {
        return {
          ok: false,
          removed: false,
          error: "远程临时分片文件名无效"
        };
      }
    } catch (error) {
      return {
        ok: false,
        removed: false,
        error: error?.message || "远程临时分片路径无效"
      };
    }
    try {
      const inspected = await statRemotePath(machine, target);
      if (!inspected.ok) {
        return {
          ok: false,
          removed: false,
          error: inspected.error || "无法检查远程临时分片"
        };
      }
      if (!inspected.exists) {
        return {
          ok: true,
          removed: false,
          missing: true,
          error: ""
        };
      }
      if (inspected.type !== "file") {
        return {
          ok: false,
          removed: false,
          error: inspected.type === "symlink"
            ? "拒绝删除符号链接形式的远程临时分片"
            : "远程临时分片不是普通文件"
        };
      }
      const removed = await runSftp(
        machine,
        buildSafeSftpBatch([{ verb: "rm", path: target }])
      );
      if (!removed.ok) {
        return {
          ok: false,
          removed: false,
          error: transferErrorMessage(
            removed,
            machine,
            "删除远程临时分片失败"
          )
        };
      }
      return {
        ok: true,
        removed: true,
        error: ""
      };
    } catch (error) {
      return {
        ok: false,
        removed: false,
        error: redactMachineSecrets(
          error?.message || "删除远程临时分片失败",
          machine
        )
      };
    }
  }

  function removeDownloadPartials(localPartPath, metadataPath) {
    let partPath;
    let sidecarPath;
    try {
      partPath = validateLocalPath(localPartPath, "本地临时分片路径");
      sidecarPath = validateLocalPath(metadataPath, "分片元数据路径");
      if (!/^\..+\.orbitdesk-part$/.test(path.basename(partPath))) {
        return {
          ok: false,
          removed: false,
          error: "本地临时分片文件名无效"
        };
      }
      if (sidecarPath !== `${partPath}.json`) {
        return {
          ok: false,
          removed: false,
          error: "分片元数据路径与临时分片不匹配"
        };
      }
      const partStats = lstatOrNull(partPath);
      const metadataStats = lstatOrNull(sidecarPath);
      for (const [filePath, stats, label] of [
        [partPath, partStats, "下载临时分片"],
        [sidecarPath, metadataStats, "下载分片元数据"]
      ]) {
        if (!stats) continue;
        if (stats.isSymbolicLink() || !stats.isFile()) {
          return {
            ok: false,
            removed: false,
            error: `拒绝删除非普通文件：${label}`
          };
        }
      }
      if (!partStats && !metadataStats) {
        return {
          ok: true,
          removed: false,
          missing: true,
          error: ""
        };
      }
      if (partStats) fs.unlinkSync(partPath);
      if (metadataStats) fs.unlinkSync(sidecarPath);
      return {
        ok: true,
        removed: true,
        error: ""
      };
    } catch (error) {
      return {
        ok: false,
        removed: false,
        error: error?.message || "删除本地临时分片失败"
      };
    }
  }

  async function cleanupTransferPartial(machine, entry) {
    if (!entry || typeof entry !== "object") {
      return {
        ok: false,
        removed: false,
        error: "分片清理条目无效"
      };
    }
    const kind = String(entry.kind || "").toLowerCase();
    if (kind === "download") {
      return removeDownloadPartials(entry.partPath, entry.metadataPath);
    }
    if (kind === "upload") {
      if (!machine || typeof machine !== "object") {
        return {
          ok: false,
          removed: false,
          error: "节点不存在，无法清理远程分片"
        };
      }
      return removeUploadPartial(machine, entry.partPath);
    }
    return {
      ok: false,
      removed: false,
      error: "不支持的分片类型"
    };
  }

  async function uploadBuffer(machine, bufferInput, remotePath, transferOptions = {}) {
    const target = validateMutableRemotePath(remotePath, "远程路径");
    const buffer = Buffer.isBuffer(bufferInput)
      ? bufferInput
      : Buffer.from(bufferInput || []);
    const maxBytes = normalizePositiveInteger(
      transferOptions.maxBytes,
      64 * 1024 * 1024,
      1,
      64 * 1024 * 1024,
      "写入上限"
    );
    if (buffer.length > maxBytes) {
      throw validationError(
        `远程文件内容不能超过 ${Math.floor(maxBytes / 1024 / 1024)} MiB`
      );
    }
    const directory = createTempWorkspace();
    try {
      const localFile = writePrivateFile(
        path.join(directory, "external-upload"),
        buffer,
        0o600
      );
      const result = await uploadFile(machine, localFile, target, transferOptions);
      return {
        ok: result.ok,
        remotePath: target,
        bytes: buffer.length,
        error: result.error,
        timedOut: result.timedOut,
        durationMs: result.durationMs
      };
    } finally {
      try {
        fs.rmSync(directory, { recursive: true, force: true });
      } catch {}
    }
  }

  async function writeRemoteFile(machine, remotePath, content, transferOptions = {}) {
    const target = validateMutableRemotePath(remotePath, "远程路径");
    const text = String(content ?? "");
    const bytes = Buffer.byteLength(text, "utf8");
    if (bytes > 2 * 1024 * 1024) {
      throw validationError("远程文件内容不能超过 2 MiB");
    }
    if (transferOptions.createOnly === true) {
      const quoted = shellSingleQuote(target);
      const result = await runSsh(
        machine,
        `if [ -e ${quoted} ] || [ -L ${quoted} ]; then printf '%s\\n' 'OrbitDesk: file already exists' >&2; exit 17; fi; set -C; cat > ${quoted}`,
        {
          ...commandOptionsFromTransfer(transferOptions),
          stdinText: text
        }
      );
      return {
        ok: Boolean(result.ok),
        remotePath: target,
        bytes,
        error: remoteCommandError(result, "创建远程文件失败"),
        timedOut: Boolean(result.timedOut),
        durationMs: Number(result.durationMs) || 0,
        stdout: String(result.stdout || ""),
        stderr: String(result.stderr || "")
      };
    }
    const directory = createTempWorkspace();
    try {
      const localFile = writePrivateFile(
        path.join(directory, "editor-content"),
        text,
        0o600
      );
      const result = await uploadFile(machine, localFile, target, transferOptions);
      return {
        ok: result.ok,
        remotePath: target,
        bytes,
        error: result.error,
        timedOut: result.timedOut,
        durationMs: result.durationMs
      };
    } finally {
      try {
        fs.rmSync(directory, { recursive: true, force: true });
      } catch {}
    }
  }

  async function readRemoteFile(machine, remotePath, targetPath, readOptions = {}) {
    const maxBytes = normalizePositiveInteger(
      readOptions.maxBytes,
      readOptions.maxReadBytes ?? 2 * 1024 * 1024,
      1,
      16 * 1024 * 1024,
      "读取上限"
    );
    const precheck = await statRemotePath(machine, remotePath, readOptions);
    if (precheck.ok && precheck.exists && precheck.type === "file" &&
        precheck.size > maxBytes) {
      return {
        ok: false,
        remotePath: validateRemotePath(remotePath, "远程路径"),
        bytes: 0,
        error: `远程文件超过读取上限 (${maxBytes} 字节)`,
        timedOut: Boolean(precheck.timedOut),
        durationMs: Number(precheck.durationMs) || 0
      };
    }
    if (targetPath) {
      const result = await downloadFile(machine, remotePath, targetPath, readOptions);
      if (!result.ok) return result;
      if (result.bytes > maxBytes) {
        return {
          ...result,
          ok: false,
          error: `远程文件超过读取上限 (${maxBytes} 字节)`
        };
      }
      return result;
    }
    const directory = createTempWorkspace("orbitdesk-read-");
    const destination = path.join(directory, "remote-file");
    try {
      const result = await downloadFile(machine, remotePath, destination, readOptions);
      if (!result.ok) return result;
      if (result.bytes > maxBytes) {
        return {
          ...result,
          ok: false,
          error: `远程文件超过读取上限 (${maxBytes} 字节)`
        };
      }
      const buffer = fs.readFileSync(destination);
      return {
        ...result,
        ...encodeReadBuffer(buffer, readOptions)
      };
    } finally {
      fs.rmSync(directory, { recursive: true, force: true });
    }
  }

  async function createDirectory(machine, remotePath, transferOptions = {}) {
    if (remotePath === "/" || remotePath === ".") {
      throw validationError("远程目录不能是根目录");
    }
    const target = validateMutableRemotePath(remotePath, "远程目录");
    const batch = buildSafeSftpBatch([{ verb: "mkdir", path: target }]);
    const result = await runSftp(machine, batch, transferOptions);
    return {
      ok: result.ok,
      path: target,
      error: result.ok ? "" : transferErrorMessage(result, machine, "创建远程目录失败"),
      timedOut: result.timedOut,
      durationMs: result.durationMs
    };
  }

  async function renameRemotePath(machine, fromPath, toPath, transferOptions = {}) {
    if (fromPath === "/" || fromPath === "." ||
        toPath === "/" || toPath === ".") {
      throw validationError("源路径或目标路径不能是根目录");
    }
    const from = validateMutableRemotePath(fromPath, "源路径");
    const to = validateMutableRemotePath(toPath, "目标路径");
    const batch = buildSafeSftpBatch([{ verb: "rename", from, to }]);
    const result = await runSftp(machine, batch, transferOptions);
    return {
      ok: result.ok,
      from,
      to,
      error: result.ok ? "" : transferErrorMessage(result, machine, "重命名远程路径失败"),
      timedOut: result.timedOut,
      durationMs: result.durationMs
    };
  }

  function normalizeTransferPath(value, label) {
    const normalized = validateMutableRemotePath(value, label);
    return normalized.length > 1 ? normalized.replace(/\/+$/, "") : normalized;
  }

  function normalizeTransferPair(fromPath, toPath) {
    const from = normalizeTransferPath(fromPath, "源路径");
    const to = normalizeTransferPath(toPath, "目标路径");
    if (from === to) {
      throw validationError("源路径和目标路径不能相同");
    }
    if (to.startsWith(`${from}/`)) {
      throw validationError("目标路径不能位于源路径内部");
    }
    return { from, to };
  }

  async function transferRemotePath(machine, fromPath, toPath, mode, transferOptions = {}) {
    const { from, to } = normalizeTransferPair(fromPath, toPath);
    const fromToken = shellSingleQuote(from);
    const toToken = shellSingleQuote(to);
    const command = [
      `if [ -e ${toToken} ] || [ -L ${toToken} ]; then printf '%s\\n' 'OrbitDesk: target already exists' >&2; exit 17; fi`,
      mode === "copy" ? `cp -Rp -- ${fromToken} ${toToken}` : `mv -- ${fromToken} ${toToken}`
    ].join("; ");
    const options = {
      ...commandOptionsFromTransfer(transferOptions),
      timeoutMs: transferOptions.timeoutMs ?? 5 * 60 * 1000
    };
    const result = await runSsh(machine, command, options);
    const error = remoteCommandError(
      result,
      mode === "copy" ? "复制远程路径失败" : "移动远程路径失败"
    );
    return {
      ok: Boolean(result.ok),
      from,
      to,
      targetExists: !result.ok && /target already exists/i.test(error),
      error,
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || "")
    };
  }

  async function copyRemotePath(machine, fromPath, toPath, transferOptions = {}) {
    return transferRemotePath(machine, fromPath, toPath, "copy", transferOptions);
  }

  async function moveRemotePath(machine, fromPath, toPath, transferOptions = {}) {
    return transferRemotePath(machine, fromPath, toPath, "move", transferOptions);
  }

  async function deleteRemotePath(machine, remotePath, transferOptions = {}) {
    if (remotePath === "/" || remotePath === ".") {
      throw validationError("远程路径不能是根目录");
    }
    const target = validateMutableRemotePath(remotePath, "远程路径");
    if (transferOptions.recursive === true) {
      const result = await runSsh(
        machine,
        `rm -rf -- ${shellSingleQuote(target)}`,
        commandOptionsFromTransfer(transferOptions)
      );
      return {
        ok: Boolean(result.ok),
        path: target,
        error: remoteCommandError(result, "删除远程路径失败"),
        timedOut: Boolean(result.timedOut),
        durationMs: Number(result.durationMs) || 0
      };
    }
    const batch = buildSafeSftpBatch([{ verb: "rm", path: target }]);
    const result = await runSftp(machine, batch, transferOptions);
    return {
      ok: result.ok,
      path: target,
      error: result.ok ? "" : transferErrorMessage(result, machine, "删除远程路径失败"),
      timedOut: result.timedOut,
      durationMs: result.durationMs
    };
  }

  async function chmodRemotePath(machine, remotePath, modeInput, transferOptions = {}) {
    const target = validateMutableRemotePath(remotePath, "远程路径");
    const mode = String(modeInput ?? "").trim();
    if (!/^[0-7]{3,4}$/.test(mode)) {
      throw validationError("文件权限模式必须是 3-4 位八进制数");
    }
    const result = await runSsh(
      machine,
      `chmod ${mode} -- ${shellSingleQuote(target)}`,
      commandOptionsFromTransfer(transferOptions)
    );
    return {
      ok: Boolean(result.ok),
      path: target,
      mode,
      error: remoteCommandError(result, "修改文件权限失败"),
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0
    };
  }

  function normalizeArchiveRemotePath(value, label, options = {}) {
    const raw = String(value ?? "").trim();
    if (!raw) throw validationError(`${label}不能为空`);
    const validated = validateRemotePath(raw, label);
    if (!validated.startsWith("/")) {
      throw validationError(`${label}必须是远程绝对路径`);
    }
    const normalized = path.posix.normalize(validated);
    if (normalized === "/") {
      if (options.allowRoot) return "/";
      throw validationError(`${label}不能是根目录`);
    }
    if (normalized === "." || normalized === ".." || normalized.startsWith("../")) {
      throw validationError(`${label}无效`);
    }
    return normalized.replace(/\/+$/, "");
  }

  function normalizeArchiveSources(pathsInput) {
    if (!Array.isArray(pathsInput) || !pathsInput.length) {
      throw validationError("请选择要操作的远程文件或目录");
    }
    const paths = [];
    const seen = new Set();
    for (const raw of pathsInput) {
      const normalized = normalizeArchiveRemotePath(raw, "远程路径");
      if (seen.has(normalized)) continue;
      seen.add(normalized);
      paths.push(normalized);
      if (paths.length > ARCHIVE_MAX_SOURCES) {
        throw validationError(`一次最多操作 ${ARCHIVE_MAX_SOURCES} 个远程项目`);
      }
    }
    if (!paths.length) throw validationError("请选择要操作的远程文件或目录");
    const base = path.posix.dirname(paths[0]);
    if (paths.some((item) => path.posix.dirname(item) !== base)) {
      throw validationError("所选项目必须位于同一远程目录下");
    }
    return {
      base,
      paths,
      names: paths.map((item) => path.posix.basename(item))
    };
  }

  function normalizeArchiveDestination(value, sources) {
    const destination = normalizeArchiveRemotePath(value, "目标路径");
    for (const source of sources.paths) {
      if (destination === source || destination.startsWith(`${source}/`)) {
        throw validationError("压缩包不能位于被压缩的目录内部");
      }
    }
    return destination;
  }

  function normalizeArchiveFormat(formatInput, destination = "") {
    const raw = String(formatInput || "").trim().toLowerCase();
    const normalized = raw === "tgz" || raw === "gz" ? "tar.gz" : raw;
    if (normalized) {
      if (!["zip", "tar", "tar.gz"].includes(normalized)) {
        throw validationError("仅支持 zip、tar 或 tar.gz 压缩格式");
      }
      return normalized;
    }
    const lower = String(destination || "").toLowerCase();
    if (lower.endsWith(".tar.gz") || lower.endsWith(".tgz")) return "tar.gz";
    if (lower.endsWith(".tar")) return "tar";
    if (lower.endsWith(".zip")) return "zip";
    throw validationError("无法根据扩展名识别压缩格式，请显式选择 zip、tar 或 tar.gz");
  }

  function normalizeArchiveEntryTarget(entryInput) {
    const entry = String(entryInput ?? "");
    if (!entry ||
        entry.length > ARCHIVE_PREVIEW_MAX_NAME_CHARS ||
        /[\u0000-\u001f\u007f]/.test(entry)) {
      throw validationError("压缩包条目名称无效或过长");
    }
    if (entry.startsWith("/") ||
        /^[A-Za-z]:/.test(entry) ||
        entry.startsWith("-") ||
        entry.includes("\\") ||
        entry.includes("*") ||
        entry.includes("?") ||
        entry.includes("[")) {
      throw validationError("压缩包条目名称包含不安全字符，无法预览");
    }
    if (entry.split("/").includes("..")) {
      throw validationError("压缩包条目包含上级目录路径");
    }
    if (entry.endsWith("/")) {
      throw validationError("压缩包目录条目不能直接预览");
    }
    return entry;
  }

  function normalizeArchiveEntryList(stdout, limit = ARCHIVE_MAX_ENTRIES) {
    const entries = [];
    let count = 0;
    for (const rawLine of String(stdout || "").split("\n")) {
      const raw = rawLine.replace(/\r$/, "");
      if (!raw) continue;
      count += 1;
      if (count > limit) {
        throw validationError(`压缩包条目数量超过 ${limit} 项安全上限`);
      }
      if (/[\u0000-\u001f\u007f]/.test(raw)) {
        throw validationError("压缩包包含非法控制字符路径，已拒绝解压");
      }
      const normalizedSeparators = raw.replace(/\\/g, "/");
      if (normalizedSeparators.startsWith("/") ||
          /^[A-Za-z]:/.test(normalizedSeparators)) {
        throw validationError("压缩包包含绝对路径，已拒绝解压");
      }
      const parts = normalizedSeparators.split("/");
      if (parts.includes("..")) {
        throw validationError("压缩包包含上级目录路径，已拒绝解压");
      }
      entries.push(raw);
    }
    if (!entries.length) throw validationError("压缩包为空或无法读取条目列表");
    return entries;
  }

  const archiveTarVerbosePattern = /^[-d][rwxstST-]{9}[ \t]+(?:[^ \t]+[ \t]+){1,4}\d+[ \t]+(?:(?:\d{4}-\d{2}-\d{2}[ \t]+\d{2}:\d{2}(?::\d{2})?(?:\.\d+)?(?:[ \t]+[+-]\d{4})?)|(?:[A-Z][a-z]{2}[ \t]+\d{1,2}[ \t]+(?:\d{2}:\d{2}(?::\d{2})?|\d{4})))[ \t]+.+$/;
  const archiveZipVerbosePattern = /^[-d](?:[rwxstST-]{9}|[rwxahstAHST-]{6})[ \t]+\d+\.\d+[ \t]+\S+[ \t]+\d+[ \t]+\S+[ \t]+\d+[ \t]+\S+[ \t]+(?:(?:(?:\d{2,4}-[A-Za-z]{3}-\d{2,4}|\d{4}-\d{2}-\d{2})[ \t]+\d{2}:\d{2}(?::\d{2})?)|(?:[A-Za-z]{3}[ \t]+\d{1,2}[ \t]+(?:\d{2}:\d{2}(?::\d{2})?|\d{4})))[ \t]+.+$/;
  const archiveZipArchiveHeaderPattern = /^Archive:[ \t]+.+$/;
  const archiveZipSizeHeaderPattern = /^Zip file size:[ \t]+\d+ bytes, number of entries:[ \t]+(\d+)$/;
  const archiveZipFooterPattern = /^(\d+) files?,[ \t]+\d+ bytes? uncompressed,[ \t]+\d+ bytes? compressed:[ \t]+[+-]?\d+(?:\.\d+)?%$/;

  function normalizeArchiveEntryTypeList(stdout, format, expectedCount) {
    const lines = String(stdout || "").split("\n");
    let entries = 0;
    if (format !== "zip") {
      for (const rawLine of lines) {
        const line = rawLine.replace(/\r$/, "");
        if (!line) continue;
        if (/[\u0000-\u0008\u000b-\u001f\u007f]/.test(line)) {
          throw validationError("压缩包类型列表包含非法控制字符，已拒绝解压");
        }
        if (!archiveTarVerbosePattern.test(line)) {
          throw validationError("压缩包包含符号链接、硬链接、特殊条目或异常行，已拒绝解压");
        }
        entries += 1;
        if (entries > ARCHIVE_MAX_ENTRIES) {
          throw validationError(`压缩包条目数量超过 ${ARCHIVE_MAX_ENTRIES} 项安全上限`);
        }
      }
    } else {
      let declaredCount = null;
      let footerCount = null;
      let sawEntry = false;
      let sawArchiveHeader = false;
      let sawSizeHeader = false;
      let sawFooter = false;
      for (const rawLine of lines) {
        const line = rawLine.replace(/\r$/, "");
        if (!line) continue;
        if (/[\u0000-\u0008\u000b-\u001f\u007f]/.test(line)) {
          throw validationError("压缩包类型列表包含非法控制字符，已拒绝解压");
        }
        const archiveHeader = line.match(archiveZipArchiveHeaderPattern);
        if (archiveHeader) {
          if (sawArchiveHeader || sawEntry || sawFooter) {
            throw validationError("压缩包类型列表包含异常行，已拒绝解压");
          }
          sawArchiveHeader = true;
          continue;
        }
        const sizeHeader = line.match(archiveZipSizeHeaderPattern);
        if (sizeHeader) {
          if (sawSizeHeader || sawEntry || sawFooter) {
            throw validationError("压缩包类型列表包含异常行，已拒绝解压");
          }
          sawSizeHeader = true;
          declaredCount = Number(sizeHeader[1]);
          continue;
        }
        const footer = line.match(archiveZipFooterPattern);
        if (footer) {
          if (sawFooter) {
            throw validationError("压缩包类型列表包含异常行，已拒绝解压");
          }
          sawFooter = true;
          footerCount = Number(footer[1]);
          continue;
        }
        if (sawFooter || !archiveZipVerbosePattern.test(line)) {
          throw validationError("压缩包包含符号链接、特殊条目或异常行，已拒绝解压");
        }
        sawEntry = true;
        entries += 1;
        if (entries > ARCHIVE_MAX_ENTRIES) {
          throw validationError(`压缩包条目数量超过 ${ARCHIVE_MAX_ENTRIES} 项安全上限`);
        }
      }
      if (declaredCount !== null && declaredCount !== entries) {
        throw validationError("压缩包类型预检条目数量与目录数量不一致，已拒绝解压");
      }
      if (footerCount !== null && footerCount !== entries) {
        throw validationError("压缩包类型预检条目数量与目录数量不一致，已拒绝解压");
      }
    }
    if (!entries) throw validationError("压缩包为空或无法读取条目类型");
    if (entries !== expectedCount) {
      throw validationError("压缩包类型预检条目数量与目录数量不一致，已拒绝解压");
    }
    return entries;
  }

  async function listArchiveEntries(machine, archivePath, format, options = {}) {
    const quoted = shellSingleQuote(archivePath);
    const toolCheck = format === "zip"
      ? "if ! command -v unzip >/dev/null 2>&1 && ! command -v zipinfo >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: unzip is unavailable' >&2; exit 127; fi"
      : "if ! command -v tar >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: tar is unavailable' >&2; exit 127; fi";
    const listing = format === "zip"
      ? `if command -v unzip >/dev/null 2>&1; then unzip -Z1 ${quoted}; else zipinfo -1 ${quoted}; fi`
      : `${format === "tar.gz" ? "tar -tzf" : "tar -tf"} ${quoted}`;
    const command = [
      toolCheck,
      `if [ ! -f ${quoted} ]; then printf '%s\\n' 'OrbitDesk: archive not found' >&2; exit 2; fi`,
      ...(Number.isInteger(Number(options.maxArchiveBytes)) &&
          Number(options.maxArchiveBytes) > 0
        ? [
            `archive_bytes=$(wc -c < ${quoted} | tr -d ' ')`,
            `if [ "$archive_bytes" -gt ${Math.floor(Number(options.maxArchiveBytes))} ]; then printf '%s\\n' 'OrbitDesk: archive exceeds size limit' >&2; exit 23; fi`
          ]
        : []),
      listing
    ].join("; ");
    const result = await runSsh(machine, command, {
      ...commandOptionsFromTransfer(options),
      timeoutMs: Math.min(
        30 * 60 * 1000,
        Math.max(5000, Number(options.timeoutMs) || 60_000)
      ),
      maxOutputBytes: 2 * 1024 * 1024
    });
    if (!result.ok) {
      throw new Error(remoteCommandError(result, "无法读取压缩包目录"));
    }
    if (result.stdoutTruncated) {
      throw validationError(`压缩包条目数量超过 ${ARCHIVE_MAX_ENTRIES} 项安全上限`);
    }
    return normalizeArchiveEntryList(result.stdout);
  }

  async function readArchiveEntry(
    machine,
    archivePathInput,
    formatInput,
    entryInput,
    options = {}
  ) {
    const archivePath = normalizeArchiveRemotePath(archivePathInput, "压缩包路径");
    const format = normalizeArchiveFormat(formatInput, archivePath);
    const entry = normalizeArchiveEntryTarget(entryInput);
    const timeoutMs = Math.min(
      ARCHIVE_PREVIEW_TIMEOUT_MS,
      Math.max(5000, Number(options.timeoutMs) || ARCHIVE_PREVIEW_TIMEOUT_MS)
    );
    let entries;
    try {
      entries = await listArchiveEntries(machine, archivePath, format, {
        ...options,
        timeoutMs,
        maxArchiveBytes: ARCHIVE_PREVIEW_MAX_ARCHIVE_BYTES
      });
    } catch (error) {
      const message = String(error?.message || error || "");
      if (/archive exceeds size limit/i.test(message)) {
        throw validationError("压缩包超过 512 MB 安全预览上限");
      }
      throw error;
    }
    const matching = entries.filter((item) => item === entry).length;
    if (!matching) {
      throw validationError("压缩包中不存在指定条目");
    }
    if (matching > 1) {
      throw validationError("压缩包包含重复条目名称，无法安全预览");
    }
    await preflightArchiveEntryTypes(
      machine,
      archivePath,
      format,
      entries.length,
      { ...options, timeoutMs }
    );

    const quoted = shellSingleQuote(archivePath);
    const entryQuoted = shellSingleQuote(entry);
    const tool = format === "zip" ? "unzip" : "tar";
    const extractor = format === "zip"
      ? `unzip -p ${quoted} ${entryQuoted} </dev/null`
      : `${format === "tar.gz" ? "tar -xzOf" : "tar -xOf"} ${quoted} ${entryQuoted} </dev/null`;
    const command = [
      `if [ ! -f ${quoted} ]; then printf '%s\\n' 'OrbitDesk: archive not found' >&2; exit 2; fi`,
      `archive_bytes=$(wc -c < ${quoted} | tr -d ' ')`,
      `if [ "$archive_bytes" -gt ${ARCHIVE_PREVIEW_MAX_ARCHIVE_BYTES} ]; then printf '%s\\n' 'OrbitDesk: archive exceeds preview size limit' >&2; exit 23; fi`,
      `if ! command -v ${tool} >/dev/null 2>&1 || ! command -v base64 >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: archive preview tool is unavailable' >&2; exit 127; fi`,
      "umask 077",
      `tmp=$(mktemp /tmp/orbitdesk-archive-preview.XXXXXX) || { printf '%s\\n' 'OrbitDesk: temporary preview file unavailable' >&2; exit 4; }`,
      `status="$tmp.status"`,
      `cleanup() { rm -f -- "$tmp" "$status"; }`,
      `trap cleanup EXIT HUP INT TERM`,
      `( ${extractor}; rc=$?; printf '%s\\n' "$rc" > "$status"; exit "$rc" ) | head -c ${ARCHIVE_PREVIEW_MAX_BYTES + 1} > "$tmp"`,
      `bytes=$(wc -c < "$tmp" | tr -d ' ')`,
      `if [ "$bytes" -gt ${ARCHIVE_PREVIEW_MAX_BYTES} ]; then printf '%s\\n' 'OrbitDesk: archive entry exceeds preview size limit' >&2; exit 22; fi`,
      `rc=$(cat "$status" 2>/dev/null || printf '1')`,
      `if [ "$rc" -ne 0 ]; then printf '%s\\n' 'OrbitDesk: archive entry extraction failed' >&2; exit 18; fi`,
      `printf '__OD_ARCHIVE_ENTRY_BYTES__=%s\\n' "$bytes" >&2`,
      `base64 < "$tmp"`
    ].join("\n");
    const maxBase64Bytes =
      Math.ceil(ARCHIVE_PREVIEW_MAX_BYTES / 3) * 4 + 128 * 1024;
    const result = await runSsh(machine, command, {
      ...commandOptionsFromTransfer(options),
      timeoutMs,
      maxOutputBytes: maxBase64Bytes
    });
    const errorText = String(result.stderr || "").trim();
    if (!result.ok) {
      if (/archive exceeds preview size limit/i.test(errorText)) {
        throw validationError("压缩包超过 512 MB 安全预览上限");
      }
      if (/archive entry exceeds preview size limit/i.test(errorText)) {
        throw validationError("压缩包条目超过 2 MB 安全预览上限");
      }
      if (/temporary preview file unavailable/i.test(errorText)) {
        throw new Error("远程临时目录不可用，无法预览压缩包条目");
      }
      if (/archive preview tool is unavailable/i.test(errorText)) {
        throw new Error("远程缺少解压或 base64 工具，无法预览压缩包条目");
      }
      if (/archive entry extraction failed/i.test(errorText)) {
        throw validationError("无法提取压缩包条目，条目可能加密、损坏或不是普通文件");
      }
      throw new Error(remoteCommandError(result, "无法读取压缩包条目"));
    }
    if (result.stdoutTruncated) {
      throw validationError("压缩包条目预览输出超过安全上限");
    }
    const markers = [...errorText.matchAll(/^__OD_ARCHIVE_ENTRY_BYTES__=(\d+)$/gm)];
    const marker = markers.at(-1);
    if (!marker) {
      throw new Error("压缩包条目输出缺少大小校验标记");
    }
    const expectedBytes = Number(marker[1]);
    if (!Number.isSafeInteger(expectedBytes) ||
        expectedBytes < 0 ||
        expectedBytes > ARCHIVE_PREVIEW_MAX_BYTES) {
      throw validationError("压缩包条目超过 2 MB 安全预览上限");
    }
    const content = Buffer.from(String(result.stdout || ""), "base64");
    if (content.length !== expectedBytes) {
      throw new Error("压缩包条目输出字节数校验失败");
    }
    return {
      ok: true,
      archivePath,
      format,
      entry,
      bytes: content.length,
      contentBase64: content.toString("base64"),
      durationMs: Number(result.durationMs) || 0
    };
  }

  async function preflightArchiveEntryTypes(
    machine,
    archivePath,
    format,
    expectedCount,
    options = {}
  ) {
    const quoted = shellSingleQuote(archivePath);
    const toolCheck = format === "zip"
      ? "if ! command -v zipinfo >/dev/null 2>&1 && ! command -v unzip >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: unzip is unavailable' >&2; exit 127; fi"
      : "if ! command -v tar >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: tar is unavailable' >&2; exit 127; fi";
    const listing = format === "zip"
      ? `if command -v zipinfo >/dev/null 2>&1; then LC_ALL=C zipinfo -l ${quoted}; else LC_ALL=C unzip -Z -l ${quoted}; fi`
      : `LC_ALL=C ${format === "tar.gz" ? "tar -tvzf" : "tar -tvf"} ${quoted}`;
    const command = [
      toolCheck,
      `if [ ! -f ${quoted} ]; then printf '%s\\n' 'OrbitDesk: archive not found' >&2; exit 2; fi`,
      listing
    ].join("; ");
    const result = await runSsh(machine, command, {
      ...commandOptionsFromTransfer(options),
      timeoutMs: Math.min(
        30 * 60 * 1000,
        Math.max(5000, Number(options.timeoutMs) || 60_000)
      ),
      maxOutputBytes: 4 * 1024 * 1024
    });
    if (!result.ok) {
      throw new Error(remoteCommandError(result, "无法预检压缩包条目类型"));
    }
    if (result.stdoutTruncated) {
      throw validationError("压缩包类型列表超过安全上限，已拒绝解压");
    }
    return normalizeArchiveEntryTypeList(result.stdout, format, expectedCount);
  }

  async function createRemoteArchive(
    machine,
    pathsInput,
    destinationInput,
    transferOptions = {}
  ) {
    const sources = normalizeArchiveSources(pathsInput);
    const destination = normalizeArchiveDestination(destinationInput, sources);
    const format = normalizeArchiveFormat(transferOptions.format, destination);
    const base = shellSingleQuote(sources.base);
    const dest = shellSingleQuote(destination);
    const parent = shellSingleQuote(path.posix.dirname(destination));
    const sourceChecks = sources.paths.map(shellSingleQuote).join(" ");
    const inputs = sources.names.map((name) => shellSingleQuote(`./${name}`)).join(" ");
    const tool = format === "zip" ? "zip" : "tar";
    const create = format === "zip"
      ? `( cd ${base} && zip -y -q -r "$tmp" ${inputs} )`
      : format === "tar"
        ? `( cd ${base} && tar -cf "$tmp" ${inputs} )`
        : `( cd ${base} && tar -czf "$tmp" ${inputs} )`;
    const command = [
      `if ! command -v ${tool} >/dev/null 2>&1; then printf '%s\\n' ${shellSingleQuote(`OrbitDesk: ${tool} is unavailable`)} >&2; exit 127; fi`,
      `for item in ${sourceChecks}; do if [ ! -e "$item" ] && [ ! -L "$item" ]; then printf '%s\\n' 'OrbitDesk: source missing' >&2; exit 2; fi; done`,
      `if [ -e ${dest} ] || [ -L ${dest} ]; then printf '%s\\n' 'OrbitDesk: target already exists' >&2; exit 17; fi`,
      `if [ ! -d ${parent} ]; then printf '%s\\n' 'OrbitDesk: destination folder missing' >&2; exit 3; fi`,
      `dest=${dest}; tmp="\${dest}.orbitdesk-$$.tmp${format === "zip" ? ".zip" : ""}"; trap 'rm -f -- "$tmp"' EXIT HUP INT TERM`,
      `if ! ${create}; then exit 1; fi`,
      `mv -n -- "$tmp" "$dest"`,
      `if [ -e "$tmp" ]; then rm -f -- "$tmp"; printf '%s\\n' 'OrbitDesk: target already exists' >&2; exit 17; fi`,
      `bytes=$(wc -c < "$dest" | tr -d ' ')`,
      `printf '__OD_ARCHIVE_BYTES__=%s\\n' "$bytes"`
    ].join("\n");
    const result = await runSsh(machine, command, {
      ...commandOptionsFromTransfer(transferOptions),
      timeoutMs: Math.min(
        30 * 60 * 1000,
        Math.max(
          10_000,
          Number(transferOptions.timeoutMs) || 10 * 60 * 1000
        )
      ),
      maxOutputBytes: 64 * 1024
    });
    const error = remoteCommandError(result, "创建远程压缩包失败");
    const bytesMatch = String(result.stdout || "").match(/__OD_ARCHIVE_BYTES__=(\d+)/);
    return {
      ok: Boolean(result.ok),
      archivePath: destination,
      format,
      entries: sources.names.length,
      bytes: bytesMatch ? Number(bytesMatch[1]) : 0,
      targetExists: !result.ok && /target already exists/i.test(error),
      sourceMissing: !result.ok && /source missing/i.test(error),
      error,
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || "")
    };
  }

  async function extractRemoteArchive(
    machine,
    archiveInput,
    destinationInput,
    transferOptions = {}
  ) {
    const archivePath = normalizeArchiveRemotePath(archiveInput, "压缩包路径");
    const destination = normalizeArchiveRemotePath(destinationInput, "解压目标目录");
    if (destination === archivePath) {
      throw validationError("解压目录不能与压缩包相同");
    }
    const format = normalizeArchiveFormat(transferOptions.format, archivePath);
    const entries = await listArchiveEntries(machine, archivePath, format, transferOptions);
    await preflightArchiveEntryTypes(
      machine,
      archivePath,
      format,
      entries.length,
      transferOptions
    );
    const parent = path.posix.dirname(destination);
    const archive = shellSingleQuote(archivePath);
    const dest = shellSingleQuote(destination);
    const parentQuoted = shellSingleQuote(parent);
    const maxBytes = Math.min(
      ARCHIVE_DEFAULT_MAX_BYTES * 2,
      Math.max(
        1024 * 1024,
        Number(transferOptions.maxExtractedBytes) || ARCHIVE_DEFAULT_MAX_BYTES
      )
    );
    const maxKb = Math.floor(maxBytes / 1024);
    const extract = format === "zip"
      ? `unzip -qo ${archive} -d "$tmp"`
      : format === "tar.gz"
        ? `tar -xzf ${archive} -C "$tmp"`
        : `tar -xf ${archive} -C "$tmp"`;
    const command = [
      `if [ -e ${dest} ] || [ -L ${dest} ]; then printf '%s\\n' 'OrbitDesk: target already exists' >&2; exit 17; fi`,
      `if [ ! -d ${parentQuoted} ]; then printf '%s\\n' 'OrbitDesk: destination folder missing' >&2; exit 3; fi`,
      `if [ ! -f ${archive} ]; then printf '%s\\n' 'OrbitDesk: archive not found' >&2; exit 2; fi`,
      "umask 077",
      `tmp=$(mktemp -d ${shellSingleQuote(`${parent}/.orbitdesk-extract.XXXXXX`)}) || { printf '%s\\n' 'OrbitDesk: temporary folder unavailable' >&2; exit 4; }`,
      `cleanup() { rm -rf -- "$tmp"; }; trap cleanup EXIT HUP INT TERM`,
      `if ! ${extract}; then exit 1; fi`,
      `if find "$tmp" -type l -print -quit | grep -q .; then printf '%s\\n' 'OrbitDesk: symlink entry rejected' >&2; exit 18; fi`,
      `if find "$tmp" ! -type f ! -type d -print -quit | grep -q .; then printf '%s\\n' 'OrbitDesk: special entry rejected' >&2; exit 19; fi`,
      `if find "$tmp" \\( -perm -4000 -o -perm -2000 \\) -print -quit 2>/dev/null | grep -q .; then printf '%s\\n' 'OrbitDesk: privileged mode rejected' >&2; exit 20; fi`,
      `count=$(find "$tmp" -print | wc -l | tr -d ' ')`,
      `if [ "$count" -gt ${ARCHIVE_MAX_ENTRIES + 1} ]; then printf '%s\\n' 'OrbitDesk: extracted entry limit exceeded' >&2; exit 21; fi`,
      `kb=$(du -sk "$tmp" | awk '{print $1}')`,
      `if [ "$kb" -gt ${maxKb} ]; then printf '%s\\n' 'OrbitDesk: extracted size limit exceeded' >&2; exit 22; fi`,
      `if [ -e ${dest} ] || [ -L ${dest} ]; then printf '%s\\n' 'OrbitDesk: target already exists' >&2; exit 17; fi`,
      `mv -n -- "$tmp" ${dest}`,
      `if [ -e "$tmp" ]; then printf '%s\\n' 'OrbitDesk: target already exists' >&2; exit 17; fi`,
      `trap - EXIT HUP INT TERM`,
      `printf '__OD_EXTRACT_ENTRIES__=%s\\n__OD_EXTRACT_KB__=%s\\n' "$count" "$kb"`
    ].join("\n");
    const result = await runSsh(machine, command, {
      ...commandOptionsFromTransfer(transferOptions),
      timeoutMs: Math.min(
        30 * 60 * 1000,
        Math.max(
          15_000,
          Number(transferOptions.timeoutMs) || 15 * 60 * 1000
        )
      ),
      maxOutputBytes: 64 * 1024
    });
    const error = remoteCommandError(result, "解压远程压缩包失败");
    const countMatch = String(result.stdout || "").match(/__OD_EXTRACT_ENTRIES__=(\d+)/);
    const kbMatch = String(result.stdout || "").match(/__OD_EXTRACT_KB__=(\d+)/);
    return {
      ok: Boolean(result.ok),
      archivePath,
      destination,
      format,
      listedEntries: entries.length,
      extractedEntries: countMatch ? Math.max(0, Number(countMatch[1]) - 1) : 0,
      bytes: kbMatch ? Number(kbMatch[1]) * 1024 : 0,
      targetExists: !result.ok && /target already exists/i.test(error),
      unsafeArchive: !result.ok && /entry rejected|limit exceeded|unsafe/i.test(error),
      error,
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || "")
    };
  }

  function normalizeDownloadUrl(value) {
    const raw = String(value || "").trim();
    if (!raw || raw.length > 4096) throw validationError("下载 URL 无效或过长");
    let parsed;
    try {
      parsed = new URL(raw);
    } catch {
      throw validationError("下载 URL 格式无效");
    }
    if (!["http:", "https:"].includes(parsed.protocol)) {
      throw validationError("仅允许 http 或 https 下载地址");
    }
    if (parsed.username || parsed.password) {
      throw validationError("下载 URL 不允许包含用户名或密码");
    }
    return parsed;
  }

  function normalizeDownloadFileName(value, parsedUrl, required = false) {
    let name = String(value || "").trim();
    if (!name && parsedUrl) {
      const segments = parsedUrl.pathname.split("/").filter(Boolean);
      const leaf = segments.pop() || "";
      try {
        name = decodeURIComponent(leaf);
      } catch {
        name = leaf;
      }
      name = name
        .replace(/[\\/\u0000-\u001f\u007f]/g, "_")
        .trim()
        .slice(0, 200);
    }
    if (!name) {
      if (required) throw validationError("请输入下载文件名");
      name = `download-${Date.now()}`;
    }
    if (name.length > 255 ||
        name === "." ||
        name === ".." ||
        name.includes("/") ||
        name.includes("\\") ||
        /[\u0000-\u001f\u007f]/.test(name)) {
      throw validationError("下载文件名无效");
    }
    return name;
  }

  async function downloadUrlToRemote(
    machine,
    urlInput,
    directoryInput,
    fileNameInput = "",
    transferOptions = {}
  ) {
    const parsedUrl = normalizeDownloadUrl(urlInput);
    const directory = normalizeArchiveRemotePath(directoryInput, "下载目录", {
      allowRoot: true
    });
    const explicitName = String(fileNameInput || "").trim();
    const fileName = normalizeDownloadFileName(explicitName, parsedUrl, Boolean(explicitName));
    const destination = directory === "/" ? `/${fileName}` : `${directory}/${fileName}`;
    const maxBytes = Math.min(
      ARCHIVE_DEFAULT_MAX_BYTES * 2,
      Math.max(
        1024 * 1024,
        Number(transferOptions.maxBytes) || URL_DOWNLOAD_DEFAULT_MAX_BYTES
      )
    );
    const proxy = normalizeDownloadProxy(transferOptions.proxy);
    const url = parsedUrl.href;
    const quotedUrl = shellSingleQuote(url);
    const dest = shellSingleQuote(destination);
    const dir = shellSingleQuote(directory);
    const proxyArgs = proxy
      ? ` --proxy ${shellSingleQuote(proxy)} --noproxy ''`
      : "";
    const command = [
      `if ! command -v curl >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: curl is unavailable' >&2; exit 127; fi`,
      `if [ ! -d ${dir} ]; then printf '%s\\n' 'OrbitDesk: destination folder missing' >&2; exit 3; fi`,
      `if [ -e ${dest} ] || [ -L ${dest} ]; then printf '%s\\n' 'OrbitDesk: target already exists' >&2; exit 17; fi`,
      `dest=${dest}; tmp="\${dest}.orbitdesk-$$.dl"; trap 'rm -f -- "$tmp"' EXIT HUP INT TERM`,
      `if ! curl -fsSL --proto '=http,https' --proto-redir '=http,https' --max-redirs 5 --connect-timeout 10 --max-time 300 --max-filesize ${maxBytes}${proxyArgs} -o "$tmp" -- ${quotedUrl}; then exit 22; fi`,
      `bytes=$(wc -c < "$tmp" | tr -d ' ')`,
      `if [ "$bytes" -gt ${maxBytes} ]; then printf '%s\\n' 'OrbitDesk: download size limit exceeded' >&2; exit 23; fi`,
      `mv -n -- "$tmp" "$dest"`,
      `if [ -e "$tmp" ]; then printf '%s\\n' 'OrbitDesk: target already exists' >&2; exit 17; fi`,
      `printf '__OD_DOWNLOAD_BYTES__=%s\\n' "$bytes"`
    ].join("\n");
    const result = await runSsh(machine, command, {
      ...commandOptionsFromTransfer(transferOptions),
      timeoutMs: Math.min(
        15 * 60 * 1000,
        Math.max(
          15_000,
          Number(transferOptions.timeoutMs) || 6 * 60 * 1000
        )
      ),
      maxOutputBytes: 64 * 1024
    });
    const error = remoteCommandError(result, "下载远程 URL 失败");
    const bytesMatch = String(result.stdout || "").match(/__OD_DOWNLOAD_BYTES__=(\d+)/);
    return {
      ok: Boolean(result.ok),
      url,
      directory,
      fileName,
      remotePath: destination,
      proxy,
      bytes: bytesMatch ? Number(bytesMatch[1]) : 0,
      targetExists: !result.ok && /target already exists/i.test(error),
      sizeLimitExceeded: !result.ok && /size limit exceeded/i.test(error),
      toolUnavailable: !result.ok && /curl is unavailable/i.test(error),
      error,
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || "")
    };
  }

  async function downloadRemoteArchive(
    machine,
    pathsInput,
    localPathInput,
    transferOptions = {}
  ) {
    const sources = normalizeArchiveSources(pathsInput);
    const localPath = validateLocalPath(localPathInput, "本地保存路径");
    if (fs.existsSync(localPath) && fs.statSync(localPath).isDirectory()) {
      throw validationError("本地保存路径不能是目录");
    }
    const base = shellSingleQuote(sources.base);
    const sourceChecks = sources.paths.map(shellSingleQuote).join(" ");
    const inputs = sources.names.map((name) => shellSingleQuote(`./${name}`)).join(" ");
    const command = [
      "if ! command -v tar >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: tar is unavailable' >&2; exit 127; fi",
      "if ! command -v mktemp >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: mktemp is unavailable' >&2; exit 127; fi",
      `for item in ${sourceChecks}; do if [ ! -e "$item" ] && [ ! -L "$item" ]; then printf '%s\\n' 'OrbitDesk: source missing' >&2; exit 2; fi; done`,
      "umask 077",
      "tmp=$(mktemp /tmp/orbitdesk-download.XXXXXX) || { printf '%s\\n' 'OrbitDesk: temporary file unavailable' >&2; exit 4; }",
      `if ! ( cd ${base} && tar -czf "$tmp" ${inputs} ); then rm -f -- "$tmp"; printf '%s\\n' 'OrbitDesk: archive creation failed' >&2; exit 1; fi`,
      `printf '__OD_ARCHIVE_TMP__=%s\\n' "$tmp"`
    ].join("\n");
    const packed = await runSsh(machine, command, {
      ...commandOptionsFromTransfer(transferOptions),
      timeoutMs: Math.min(
        30 * 60 * 1000,
        Math.max(
          15_000,
          Number(transferOptions.packTimeoutMs) || 10 * 60 * 1000
        )
      ),
      maxOutputBytes: 32 * 1024
    });
    if (!packed.ok) {
      return {
        ok: false,
        localPath,
        remotePaths: sources.paths,
        format: "tar.gz",
        bytes: 0,
        cleanupOk: true,
        error: remoteCommandError(packed, "远程打包失败"),
        timedOut: Boolean(packed.timedOut),
        durationMs: Number(packed.durationMs) || 0
      };
    }
    const marker = String(packed.stdout || "").match(/__OD_ARCHIVE_TMP__=(\/tmp\/orbitdesk-download\.[A-Za-z0-9]+)/);
    if (!marker) {
      return {
        ok: false,
        localPath,
        remotePaths: sources.paths,
        format: "tar.gz",
        bytes: 0,
        cleanupOk: true,
        error: "远程打包未返回临时文件路径",
        timedOut: false,
        durationMs: Number(packed.durationMs) || 0
      };
    }
    const remoteTemporary = marker[1];
    let downloaded;
    let cleanupOk = false;
    try {
      downloaded = await downloadFile(
        machine,
        remoteTemporary,
        localPath,
        transferOptions
      );
    } finally {
      try {
        const cleanup = await runSsh(
          machine,
          `rm -f -- ${shellSingleQuote(remoteTemporary)}`,
          {
            ...commandOptionsFromTransfer(transferOptions),
            timeoutMs: 15_000,
            maxOutputBytes: 8 * 1024
          }
        );
        cleanupOk = Boolean(cleanup.ok);
      } catch {
        cleanupOk = false;
      }
    }
    return {
      ...(downloaded || {}),
      ok: Boolean(downloaded?.ok),
      localPath,
      remotePaths: sources.paths,
      format: "tar.gz",
      bytes: Number(downloaded?.bytes) || 0,
      cleanupOk,
      error: downloaded?.ok
        ? ""
        : (downloaded?.error || "下载远程打包文件失败"),
      timedOut: Boolean(downloaded?.timedOut),
      durationMs: Number(downloaded?.durationMs) || 0
    };
  }

  async function getRemoteFileProperties(machine, remotePathInput, options = {}) {
    const target = normalizeArchiveRemotePath(remotePathInput, "远程路径", {
      allowRoot: true
    });
    const quoted = shellSingleQuote(target);
    const command = [
      `p=${quoted}`,
      `if [ ! -e "$p" ] && [ ! -L "$p" ]; then printf '%s\\n' 'OrbitDesk: file not found' >&2; exit 2; fi`,
      `if LC_ALL=C stat -c '%F|%s|%a|%u|%g|%Y|%i|%h' -- "$p" >/dev/null 2>&1; then`,
      `  stats=$(LC_ALL=C stat -c '%F|%s|%a|%u|%g|%Y|%i|%h' -- "$p")`,
      `else`,
      `  stats=$(LC_ALL=C stat -f '%HT|%z|%Lp|%u|%g|%m|%i|%l' "$p" 2>/dev/null) || { printf '%s\\n' 'OrbitDesk: stat is unavailable' >&2; exit 1; }`,
      `fi`,
      `lsline=$(LC_ALL=C ls -ld "$p" 2>/dev/null || true)`,
      `target=$(readlink "$p" 2>/dev/null) || target=""`,
      `printf '__OD_PROP_STATS__\\n%s\\n__OD_PROP_LS__\\n%s\\n__OD_PROP_LINK__\\n%s\\n__OD_PROP_END__\\n' "$stats" "$lsline" "$target"`
    ].join("\n");
    const result = await runSsh(machine, command, {
      ...commandOptionsFromTransfer(options),
      timeoutMs: Math.min(
        2 * 60 * 1000,
        Math.max(5000, Number(options.timeoutMs) || 12_000)
      ),
      maxOutputBytes: 64 * 1024
    });
    if (!result.ok) {
      throw new Error(remoteCommandError(result, "无法读取远程文件属性"));
    }
    const match = String(result.stdout || "").match(
      /__OD_PROP_STATS__\r?\n([^\n]*)\r?\n__OD_PROP_LS__\r?\n([^\n]*)\r?\n__OD_PROP_LINK__\r?\n([^\n]*)\r?\n__OD_PROP_END__/
    );
    if (!match) throw new Error("无法解析远程文件属性");
    const stats = match[1].split("|");
    if (stats.length < 8) throw new Error("远程文件属性不完整");
    const [rawType, rawSize, rawMode, rawUid, rawGid, rawMtime, rawInode, rawNlink] = stats;
    const lowerType = String(rawType || "").toLowerCase();
    const type = /directory|文件夹|目录/.test(lowerType)
      ? "directory"
      : /symbolic|symlink|符号链接/.test(lowerType)
        ? "symlink"
        : /regular|regular file|普通文件/.test(lowerType)
          ? "file"
          : /fifo|named pipe/.test(lowerType)
            ? "fifo"
            : /socket/.test(lowerType)
              ? "socket"
              : /character/.test(lowerType)
                ? "char"
                : /block/.test(lowerType)
                  ? "block"
                  : "other";
    let mode = String(rawMode || "").trim();
    if (/^[0-7]{3,4}$/.test(mode)) mode = mode.padStart(4, "0");
    else mode = "";
    const lsTokens = String(match[2] || "").trim().split(/\s+/).filter(Boolean);
    const permissions = lsTokens[0] || "";
    const rawMtimeNumber = Number(rawMtime);
    return {
      ok: true,
      path: target,
      type,
      rawType: String(rawType || ""),
      size: Number(rawSize) || 0,
      mode,
      permissions,
      symbolicMode: permissions.length > 1 ? permissions.slice(1) : "",
      uid: Number.isFinite(Number(rawUid)) ? Number(rawUid) : null,
      gid: Number.isFinite(Number(rawGid)) ? Number(rawGid) : null,
      owner: lsTokens[2] || (rawUid !== "" ? String(rawUid) : ""),
      group: lsTokens[3] || (rawGid !== "" ? String(rawGid) : ""),
      mtime: Number.isFinite(rawMtimeNumber) && rawMtimeNumber >= 0
        ? rawMtimeNumber
        : null,
      modifiedAt: Number.isFinite(rawMtimeNumber) && rawMtimeNumber >= 0
        ? rawMtimeNumber * 1000
        : null,
      inode: Number.isFinite(Number(rawInode)) ? Number(rawInode) : null,
      nlink: Number.isFinite(Number(rawNlink)) ? Number(rawNlink) : null,
      linkTarget: String(match[3] || "").trim() || null,
      durationMs: Number(result.durationMs) || 0
    };
  }

  async function moveToTrash(machine, remotePath, trashIdInput, commandOptions = {}) {
    let target = validateMutableRemotePath(remotePath, "远程路径");
    if (target.length > 1) target = target.replace(/\/+$/, "");
    const trashId = normalizeTrashId(trashIdInput);
    const name = normalizeTrashLeaf(path.posix.basename(target));
    const directory = remoteTrashDirectoryExpression(trashId);
    const item = remoteTrashItemExpression(trashId, name);
    const result = await runSsh(
      machine,
      `mkdir -p -m 700 -- ${directory} && mv -- ${shellSingleQuote(target)} ${item}`,
      {
        timeoutMs: DEFAULT_TIMEOUT_MS,
        maxOutputBytes: 32 * 1024,
        ...commandOptions
      }
    );
    return {
      ok: Boolean(result.ok),
      path: target,
      name,
      trashId,
      error: remoteCommandError(result, "移入回收站失败"),
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || "")
    };
  }

  async function restoreFromTrash(machine, entry, commandOptions = {}) {
    if (!entry || typeof entry !== "object") {
      throw validationError("回收站条目无效");
    }
    const trashId = normalizeTrashId(entry.trashId);
    const name = normalizeTrashLeaf(entry.name);
    let originalPath = validateMutableRemotePath(entry.originalPath, "原路径");
    if (originalPath.length > 1) originalPath = originalPath.replace(/\/+$/, "");
    const parent = path.posix.dirname(originalPath);
    const item = remoteTrashItemExpression(trashId, name);
    const target = shellSingleQuote(originalPath);
    const command = [
      `if [ -e ${target} ] || [ -L ${target} ]; then printf '%s\\n' 'OrbitDesk: target already exists' >&2; exit 17; fi`,
      `mkdir -p -- ${shellSingleQuote(parent)} && mv -- ${item} ${target}`
    ].join("; ");
    const result = await runSsh(machine, command, {
      timeoutMs: DEFAULT_TIMEOUT_MS,
      maxOutputBytes: 32 * 1024,
      ...commandOptions
    });
    const error = remoteCommandError(result, "恢复回收站条目失败");
    return {
      ok: Boolean(result.ok),
      originalPath,
      name,
      trashId,
      targetExists: !result.ok && /target already exists/i.test(error),
      error,
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || "")
    };
  }

  async function purgeTrashEntry(machine, entry, commandOptions = {}) {
    if (!entry || typeof entry !== "object") {
      throw validationError("回收站条目无效");
    }
    const trashId = normalizeTrashId(entry.trashId);
    const name = normalizeTrashLeaf(entry.name);
    const directory = remoteTrashDirectoryExpression(trashId);
    const item = remoteTrashItemExpression(trashId, name);
    const result = await runSsh(
      machine,
      `rc=0; rm -rf -- ${item} || rc=$?; rmdir -- ${directory} 2>/dev/null || true; exit "$rc"`,
      {
        timeoutMs: DEFAULT_TIMEOUT_MS,
        maxOutputBytes: 32 * 1024,
        ...commandOptions
      }
    );
    return {
      ok: Boolean(result.ok),
      trashId,
      name,
      error: remoteCommandError(result, "彻底删除回收站条目失败"),
      timedOut: Boolean(result.timedOut),
      durationMs: Number(result.durationMs) || 0,
      stdout: String(result.stdout || ""),
      stderr: String(result.stderr || "")
    };
  }

  async function emptyTrash(machine, entries, commandOptions = {}) {
    if (!Array.isArray(entries)) {
      throw validationError("回收站条目列表无效");
    }
    const normalizedEntries = entries.map((entry) => {
      if (!entry || typeof entry !== "object") {
        throw validationError("回收站条目无效");
      }
      const trashId = normalizeTrashId(entry.trashId);
      const name = normalizeTrashLeaf(entry.name);
      return {
        id: entry.id ? String(entry.id) : "",
        item: remoteTrashItemExpression(trashId, name),
        directory: remoteTrashDirectoryExpression(trashId)
      };
    });
    if (!normalizedEntries.length) {
      return {
        ok: true,
        error: "",
        count: 0,
        succeededEntryIds: [],
        timedOut: false,
        durationMs: 0
      };
    }
    let totalDurationMs = 0;
    let timedOut = false;
    const succeededEntryIds = [];
    for (let offset = 0; offset < normalizedEntries.length; offset += 32) {
      const chunk = normalizedEntries.slice(offset, offset + 32);
      const items = [...new Set(chunk.map((entry) => entry.item))];
      const directories = [...new Set(chunk.map((entry) => entry.directory))];
      const commands = ["rc=0"];
      for (const item of items) {
        commands.push(`rm -rf -- ${item} || rc=$?`);
      }
      for (const directory of directories) {
        commands.push(`rmdir -- ${directory} 2>/dev/null || true`);
      }
      commands.push('exit "$rc"');
      const result = await runSsh(machine, commands.join("; "), {
        timeoutMs: DEFAULT_TIMEOUT_MS,
        maxOutputBytes: 32 * 1024,
        ...commandOptions
      });
      totalDurationMs += Number(result.durationMs) || 0;
      timedOut = timedOut || Boolean(result.timedOut);
      if (!result.ok) {
        return {
          ok: false,
          error: remoteCommandError(result, "清空回收站失败"),
          count: entries.length,
          completedCount: succeededEntryIds.length,
          succeededEntryIds,
          timedOut,
          durationMs: totalDurationMs,
          stdout: String(result.stdout || ""),
          stderr: String(result.stderr || "")
        };
      }
      for (const entry of chunk) {
        if (entry.id) succeededEntryIds.push(entry.id);
      }
    }
    return {
      ok: true,
      error: "",
      count: entries.length,
      completedCount: succeededEntryIds.length,
      succeededEntryIds,
      timedOut,
      durationMs: totalDurationMs,
      stdout: "",
      stderr: ""
    };
  }

  return {
    testConnection,
    runCommand,
    runScript,
    runBatch,
    startSocksProxy,
    startLocalForward,
    getLoginShell,
    switchLoginShell,
    validateSudoPassword,
    readBootMarker,
    scheduleReboot,
    killRemoteProcess,
    searchRemoteFiles,
    listDirectory,
    downloadFile,
    uploadFile,
    removeUploadPartial,
    removeDownloadPartials,
    cleanupTransferPartial,
    uploadBuffer,
    writeRemoteFile,
    readRemoteFile,
    createDirectory,
    renameRemotePath,
    copyRemotePath,
    moveRemotePath,
    deleteRemotePath,
    chmodRemotePath,
    createRemoteArchive,
    extractRemoteArchive,
    listArchiveEntries,
    readArchiveEntry,
    downloadUrlToRemote,
    downloadRemoteArchive,
    getRemoteFileProperties,
    moveToTrash,
    restoreFromTrash,
    purgeTrashEntry,
    emptyTrash,
    buildSafeSftpBatch,
    buildSshArguments,
    buildSftpArguments,
    escapeSftpToken,
    normalizeMachine,
    normalizeHost,
    normalizePort,
    normalizeUser,
    normalizeForwardHost,
    normalizeProxyJump,
    normalizeDownloadProxy,
    validateRemotePath,
    validateMutableRemotePath,
    normalizeScriptLanguage,
    buildRemoteScriptCommand,
    validateLocalPath
  };
}

module.exports = {
  createSshBackend,
  encodeReadBuffer,
  buildSafeSftpBatch: (commands) => createSshBackend().buildSafeSftpBatch(commands),
  buildSshArguments,
  buildSftpArguments,
  escapeSftpToken,
  normalizeMachine,
  normalizeHost,
  normalizePort,
  normalizeUser,
  normalizeForwardHost,
  normalizeProxyJump,
  normalizeDownloadProxy,
  normalizeSearchFilterOptions,
  normalizeScriptLanguage,
  buildRemoteScriptCommand,
  listArchiveEntries: (machine, archivePath, format, options = {}) =>
    createSshBackend().listArchiveEntries(machine, archivePath, format, options),
  readArchiveEntry: (machine, archivePath, format, entry, options = {}) =>
    createSshBackend().readArchiveEntry(machine, archivePath, format, entry, options),
  removeUploadPartial: (machine, partPath) =>
    createSshBackend().removeUploadPartial(machine, partPath),
  removeDownloadPartials: (localPartPath, metadataPath) =>
    createSshBackend().removeDownloadPartials(localPartPath, metadataPath),
  cleanupTransferPartial: (machine, entry) =>
    createSshBackend().cleanupTransferPartial(machine, entry),
  validateRemotePath,
  validateMutableRemotePath,
  validateLocalPath,
  shellSingleQuote,
  normalizeTrashId,
  normalizeLoginShell,
  normalizeProcessPid,
  normalizeProcessSignal,
  formatSftpListOutput,
  createAskpassHelper,
  writeIdentityFile,
  runSubprocess,
  LOGIN_SHELLS,
  PROCESS_SIGNALS,
  TRASH_ID_PATTERN,
  DEFAULT_TIMEOUT_MS,
  DEFAULT_MAX_OUTPUT_BYTES,
  TUNNEL_DEFAULT_TIMEOUT_MS,
  REMOTE_COMMAND_MAX_BYTES,
  SCRIPT_MAX_BYTES
};
