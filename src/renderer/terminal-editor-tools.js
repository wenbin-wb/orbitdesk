(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  if (root && typeof root === "object") root.OrbitTerminalEditorTools = api;
})(typeof window !== "undefined" ? window : globalThis, function () {
  "use strict";

  const Utils = typeof window !== "undefined" ? window.OrbitUtils : null;
  const HISTORY_KEY_PREFIX = "orbitdesk:desktop:terminal-history:v1:";
  const DEFAULT_HISTORY_LIMIT = 100;
  const DEFAULT_INSTALL_TIMEOUT_MS = 10 * 60 * 1000;
  const LANGUAGE_LABELS = {
    plain: "Plain Text",
    javascript: "JavaScript",
    typescript: "TypeScript",
    json: "JSON",
    shell: "Shell",
    python: "Python",
    css: "CSS",
    html: "HTML / XML",
    yaml: "YAML",
    markdown: "Markdown",
    ini: "INI / TOML",
    dockerfile: "Dockerfile",
    sql: "SQL"
  };
  const EXTENSION_LANGUAGES = [
    [/(?:^|\/)(?:dockerfile|containerfile)(?:\.[^/]+)?$/i, "dockerfile"],
    [/\.(?:js|mjs|cjs|jsx)$/i, "javascript"],
    [/\.(?:ts|tsx|mts|cts)$/i, "typescript"],
    [/\.json$/i, "json"],
    [/\.(?:sh|bash|zsh|ksh)$/i, "shell"],
    [/\.py$/i, "python"],
    [/\.(?:css|scss|sass|less)$/i, "css"],
    [/\.(?:html?|xhtml|xml|svg)$/i, "html"],
    [/\.(?:ya?ml)$/i, "yaml"],
    [/\.(?:md|markdown|mdx)$/i, "markdown"],
    [/\.(?:ini|cfg|conf|toml|properties)$/i, "ini"],
    [/\.sql$/i, "sql"]
  ];
  const KEYWORDS = {
    javascript: [
      "async", "await", "break", "case", "catch", "class", "const", "continue",
      "debugger", "default", "delete", "do", "else", "export", "extends",
      "finally", "for", "from", "function", "if", "import", "in", "instanceof",
      "let", "new", "of", "return", "static", "super", "switch", "this",
      "throw", "try", "typeof", "var", "void", "while", "with", "yield"
    ],
    typescriptExtra: [
      "abstract", "as", "declare", "enum", "implements", "interface", "keyof",
      "namespace", "private", "protected", "public", "readonly", "satisfies",
      "type", "unknown", "never", "any", "number", "string", "boolean"
    ],
    shell: [
      "case", "do", "done", "elif", "else", "esac", "exit", "export", "fi",
      "for", "function", "if", "in", "local", "readonly", "return", "select",
      "set", "source", "then", "time", "trap", "unset", "until", "while"
    ],
    python: [
      "and", "as", "assert", "async", "await", "break", "class", "continue",
      "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
      "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass",
      "raise", "return", "try", "while", "with", "yield"
    ],
    sql: [
      "add", "all", "alter", "and", "as", "asc", "between", "by", "case",
      "create", "database", "default", "delete", "desc", "distinct", "drop",
      "else", "end", "exists", "from", "full", "group", "having", "in", "index",
      "inner", "insert", "into", "is", "join", "left", "like", "limit", "not",
      "null", "offset", "on", "or", "order", "outer", "primary", "select", "set",
      "table", "then", "union", "unique", "update", "values", "view", "when",
      "where"
    ],
    dockerfile: [
      "add", "arg", "cmd", "copy", "entrypoint", "env", "expose", "from",
      "healthcheck", "label", "maintainer", "onbuild", "run", "shell",
      "stopsignal", "user", "volume", "workdir"
    ]
  };

  function escapeRegExp(value) {
    if (Utils?.escapeRegExp) return Utils.escapeRegExp(value);
    return String(value ?? "").replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  }

  function escapeHtml(value) {
    if (Utils?.escapeHtml) return Utils.escapeHtml(value);
    return String(value ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function clampInt(value, min, max, fallback) {
    const numeric = Number(value);
    if (!Number.isFinite(numeric)) return fallback;
    return Math.min(max, Math.max(min, Math.trunc(numeric)));
  }

  function normalizeHistoryCommand(command) {
    const value = String(command ?? "").replace(/\r\n?/g, "\n").trim();
    if (!value) return "";
    return value.slice(0, 2000);
  }

  function normalizeHistoryList(value, limit = DEFAULT_HISTORY_LIMIT) {
    const seen = new Set();
    const result = [];
    for (const item of Array.isArray(value) ? value : []) {
      const command = normalizeHistoryCommand(item);
      if (!command || seen.has(command)) continue;
      seen.add(command);
      result.push(command);
      if (result.length >= limit) break;
    }
    return result;
  }

  function fuzzySubsequenceScore(text, query) {
    if (!query) return 0;
    let textIndex = 0;
    let queryIndex = 0;
    let gap = 0;
    let lastMatch = -1;
    while (textIndex < text.length && queryIndex < query.length) {
      if (text[textIndex] === query[queryIndex]) {
        if (lastMatch >= 0) gap += textIndex - lastMatch - 1;
        lastMatch = textIndex;
        queryIndex += 1;
      }
      textIndex += 1;
    }
    if (queryIndex !== query.length) return -1;
    return Math.max(1, 32 - gap);
  }

  function suggestHistory(commands, queryInput = "", options = {}) {
    const list = normalizeHistoryList(commands, 500);
    const limit = clampInt(options.limit, 1, 100, 8);
    const query = String(queryInput ?? "").trim().toLowerCase();
    if (!query) return list.slice(0, limit);
    const scored = [];
    list.forEach((command, index) => {
      const lower = command.toLowerCase();
      let score = -1;
      if (lower === query) score = 1000;
      else if (lower.startsWith(query)) score = 500 - Math.min(100, lower.length - query.length);
      else if (new RegExp(`(?:^|[\\s;&|])${escapeRegExp(query)}`, "i").test(lower)) score = 380;
      else if (lower.includes(query)) score = 260 - Math.min(80, lower.indexOf(query));
      else score = fuzzySubsequenceScore(lower, query);
      if (score >= 0) scored.push({ command, score, index });
    });
    scored.sort((left, right) => right.score - left.score || left.index - right.index);
    return scored.slice(0, limit).map((entry) => entry.command);
  }

  function createCommandHistory(options = {}) {
    const machineId = String(options.machineId || "default");
    const key = String(options.key || `${HISTORY_KEY_PREFIX}${machineId}`);
    const limit = clampInt(options.limit, 1, 500, DEFAULT_HISTORY_LIMIT);
    let storage = options.storage;
    if (!storage && typeof globalThis !== "undefined") {
      try {
        storage = globalThis.localStorage;
      } catch {}
    }
    let cache = null;
    const read = () => {
      if (cache) return cache;
      let parsed = null;
      try {
        parsed = storage?.getItem?.(key);
      } catch {}
      if (parsed) {
        try {
          cache = normalizeHistoryList(JSON.parse(parsed), limit);
        } catch {
          cache = [];
        }
      } else {
        cache = [];
      }
      return cache;
    };
    const write = (list) => {
      cache = normalizeHistoryList(list, limit);
      try {
        storage?.setItem?.(key, JSON.stringify(cache));
      } catch {}
      return cache.slice();
    };
    return {
      key,
      list() {
        return read().slice();
      },
      record(command) {
        const normalized = normalizeHistoryCommand(command);
        if (!normalized) return read().length;
        const next = [normalized, ...read().filter((item) => item !== normalized)];
        write(next);
        return read().length;
      },
      remove(command) {
        const normalized = normalizeHistoryCommand(command);
        if (!normalized) return read().length;
        return write(read().filter((item) => item !== normalized)).length;
      },
      clear() {
        cache = [];
        try {
          storage?.removeItem?.(key);
        } catch {}
      },
      suggest(query = "", suggestOptions = {}) {
        return suggestHistory(read(), query, suggestOptions);
      },
      search(keyword = "", searchLimit = 20) {
        const query = String(keyword ?? "").trim().toLowerCase();
        if (!query) return read().slice(0, searchLimit);
        return read().filter((item) => item.toLowerCase().includes(query)).slice(0, searchLimit);
      }
    };
  }

  function normalizeCommandCollection(raw) {
    const list = Array.isArray(raw)
      ? raw
      : Array.isArray(raw?.list)
        ? raw.list
        : Array.isArray(raw?.data)
          ? raw.data
          : Array.isArray(raw?.data?.list)
            ? raw.data.list
            : Array.isArray(raw?.items)
              ? raw.items
              : [];
    return list.filter((item) => item && typeof item === "object");
  }

  function normalizeCommandType(value) {
    const normalized = String(value ?? "").trim().toLowerCase();
    return normalized === "script" || normalized === "2" ? "script" : "command";
  }

  function normalizeCommandTags(value) {
    const raw = Array.isArray(value)
      ? value
      : typeof value === "string"
        ? value.split(/[,，]/)
        : [];
    return [...new Set(raw
      .map((item) => typeof item === "string" ? item : item?.name)
      .map((item) => String(item || "").trim())
      .filter(Boolean)
    )];
  }

  function detectCommandRisk(contentInput) {
    const content = String(contentInput ?? "");
    const highPatterns = [
      /\brm\s+(?:-[A-Za-z]*[rf][A-Za-z]*\s+){1,}[^\s]*|\brm\s+-[rf]{1,2}\b/i,
      /\b(?:mkfs(?:\.\w+)?|wipefs|shred)\b/i,
      /\bdd\s+if=/i,
      /\b(?:shutdown|reboot|poweroff|halt)\b/i,
      /\binit\s+[06]\b/i,
      /\bkillall\b|\bpkill\s+-9\b/i,
      /\bchmod\s+-R\s+777\b/i,
      /:\(\)\s*\{\s*:\|:&\s*\};:/,
      />\s*\/dev\/(?:sd|vd|nvme)/i,
      /\b(?:systemctl|service)\s+(?:stop|disable|mask)\b/i,
      /\b(?:iptables|nft)\s+.*(?:-F|flush)\b/i,
      /\b(?:userdel|groupdel)\b/i,
      /\bdrop\s+(?:database|table|schema)\b/i
    ];
    const mediumPatterns = [
      /\b(?:systemctl|service)\s+restart\b/i,
      /\b(?:docker|podman)\s+(?:rm|rmi|system\s+prune)\b/i,
      /\b(?:apt(?:-get)?|yum|dnf|zypper)\s+(?:remove|purge|autoremove)\b/i,
      /\btruncate\b|\bkill\s+-?\d*\b/i,
      /\bmv\s+\S+/i
    ];
    const reasons = [];
    let level = "low";
    for (const pattern of highPatterns) {
      if (pattern.test(content)) {
        level = "high";
        reasons.push("包含删除、重启、磁盘或权限类高风险操作");
        break;
      }
    }
    if (level !== "high") {
      for (const pattern of mediumPatterns) {
        if (pattern.test(content)) {
          level = "medium";
          reasons.push("包含变更服务或文件的操作");
          break;
        }
      }
    }
    return { level, reasons };
  }

  function normalizeQuickCommands(raw) {
    return normalizeCommandCollection(raw).map((item, index) => {
      const content = String(item.content ?? item.cmd ?? item.command ?? "").trim();
      const type = normalizeCommandType(item.type);
      const enabled = item.enabled !== false &&
        item.disabled !== true &&
        Number(item.enable ?? 1) !== 0;
      const name = String(
        item.name ||
        item.title ||
        item.label ||
        content.split(/\r?\n/)[0] ||
        "未命名命令"
      ).trim() || "未命名命令";
      const tags = normalizeCommandTags(item.tags ?? item.labels ?? item.tag);
      const description = String(item.intro ?? item.description ?? item.note ?? "").trim();
      return {
        id: String(item.id ?? item.cmdId ?? item.key ?? `command-${index + 1}`),
        name,
        type,
        language: String(item.language || (type === "script" ? "shell" : "")),
        content,
        description,
        tags,
        enabled,
        risk: detectCommandRisk(content),
        updatedAt: Number(item.updatedAt ?? item.updated_at ?? item.createdAt ?? 0) || 0,
        raw: item
      };
    });
  }

  function filterQuickCommands(raw, queryInput = "", options = {}) {
    const limit = clampInt(options.limit, 1, 200, 80);
    const query = String(queryInput ?? "").trim().toLowerCase();
    const commands = normalizeQuickCommands(raw).filter((item) => item.enabled);
    if (!query) return commands.slice(0, limit);
    const scored = [];
    commands.forEach((command, index) => {
      const name = command.name.toLowerCase();
      const haystack = [
        command.name,
        command.content,
        command.description,
        command.type,
        command.language,
        ...command.tags
      ].join(" ").toLowerCase();
      if (!haystack.includes(query)) return;
      const score = name.startsWith(query)
        ? 500
        : name.includes(query)
          ? 400
          : command.content.toLowerCase().includes(query)
            ? 300
            : 200;
      scored.push({ command, score, index });
    });
    scored.sort((left, right) => right.score - left.score || left.index - right.index);
    return scored.slice(0, limit).map((entry) => entry.command);
  }

  function splitPathSuffix(raw) {
    const match = String(raw).match(/^(.*?)(?::(\d+))(?::(\d+))?$/);
    if (!match || !match[1]) return { path: String(raw), line: null, column: null };
    return {
      path: match[1],
      line: Number(match[2]) || null,
      column: match[3] ? Number(match[3]) : null
    };
  }

  function looksLikeLinkPath(value) {
    const path = String(value || "");
    if (!path || path.length > 2048 || /[\r\n\u0000]/.test(path)) return false;
    if (path.startsWith("//")) return false;
    if (/^(?:https?|ftp|file|sftp):\/\//i.test(path)) return false;
    return /^(?:\/|~\/|\.{1,2}\/)/.test(path);
  }

  function findPathLinks(textInput) {
    const text = String(textInput ?? "");
    const matches = [];
    const occupied = [];
    const rangesOverlap = (start, end) =>
      occupied.some((range) => start < range.end && end > range.start);

    const quotedPatterns = [
      /"(?:\\"|[^"\r\n]){1,1024}"/g,
      /'(?:\\'|[^'\r\n]){1,1024}'/g
    ];
    for (const pattern of quotedPatterns) {
      for (const match of text.matchAll(pattern)) {
        const innerStart = match.index + 1;
        const innerRaw = match[0].slice(1, -1)
          .replace(/\\(["'\\])/g, "$1");
        const leading = innerRaw.length - innerRaw.trimStart().length;
        const trimmed = innerRaw.trim();
        if (!looksLikeLinkPath(trimmed)) continue;
        const suffix = splitPathSuffix(trimmed);
        if (!looksLikeLinkPath(suffix.path)) continue;
        const start = innerStart + leading;
        const end = start + trimmed.length;
        if (rangesOverlap(start, end)) continue;
        occupied.push({ start, end });
        matches.push({
          start,
          end,
          raw: trimmed,
          path: suffix.path,
          line: suffix.line,
          column: suffix.column,
          quoted: true,
          needsHomeExpansion: suffix.path.startsWith("~/")
        });
      }
    }

    const unquotedPattern = /(?:~|\.{1,2})?\/[A-Za-z0-9._@%+\-/]+(?::\d+(?::\d+)?)?/g;
    for (const match of text.matchAll(unquotedPattern)) {
      let raw = match[0];
      while (/[.,;)\]}]+$/.test(raw)) raw = raw.slice(0, -1);
      if (!raw || !/[A-Za-z0-9._@%+~-]/.test(raw)) continue;
      const start = match.index;
      const end = start + raw.length;
      if (rangesOverlap(start, end)) continue;
      const previous = start > 0 ? text[start - 1] : "";
      if (previous && !/[\s"'`(\[{=,;|>]/.test(previous)) continue;
      if (!looksLikeLinkPath(raw)) continue;
      const suffix = splitPathSuffix(raw);
      if (!looksLikeLinkPath(suffix.path)) continue;
      occupied.push({ start, end });
      matches.push({
        start,
        end,
        raw,
        path: suffix.path,
        line: suffix.line,
        column: suffix.column,
        quoted: false,
        needsHomeExpansion: suffix.path.startsWith("~/")
      });
    }
    matches.sort((left, right) => left.start - right.start);
    return matches;
  }

  function commandBaseName(token) {
    const value = String(token || "").replace(/^["']|["']$/g, "");
    const slash = value.lastIndexOf("/");
    return (slash >= 0 ? value.slice(slash + 1) : value).toLowerCase().replace(/\.exe$/, "");
  }

  function tokenizeShellSegment(segment) {
    const tokens = String(segment || "").match(/'(?:[^']*)'|"(?:\\.|[^"\\])*"|[^\s]+/g) || [];
    return tokens.map((token) => {
      if ((token.startsWith("'") && token.endsWith("'")) ||
          (token.startsWith("\"") && token.endsWith("\""))) {
        return token.slice(1, -1);
      }
      return token;
    });
  }

  function stripCommandLaunchers(tokens) {
    const list = tokens.slice();
    let index = 0;
    const sudoOptionsWithValue = new Set(["-u", "-g", "-p", "-C", "-h", "-r", "-t", "-U"]);
    while (index < list.length) {
      const token = list[index];
      if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(token)) {
        index += 1;
        continue;
      }
      const base = commandBaseName(token);
      if (base === "sudo" || base === "doas") {
        index += 1;
        while (index < list.length && list[index].startsWith("-")) {
          const flag = list[index];
          index += 1;
          if (flag === "--") break;
          if (sudoOptionsWithValue.has(flag) && index < list.length) index += 1;
        }
        continue;
      }
      if (base === "env") {
        index += 1;
        while (index < list.length &&
               (list[index].startsWith("-") || /^[A-Za-z_][A-Za-z0-9_]*=/.test(list[index]))) {
          const flag = list[index];
          index += 1;
          if (flag === "-u" || flag === "-C" || flag === "-S") index += 1;
        }
        continue;
      }
      if (base === "timeout") {
        index += 1;
        while (index < list.length && list[index].startsWith("-")) {
          const flag = list[index];
          index += 1;
          if (flag === "-s" || flag === "-k" || flag === "--signal" || flag === "--kill-after") index += 1;
        }
        if (index < list.length) index += 1;
        continue;
      }
      if (base === "nice") {
        index += 1;
        while (index < list.length && list[index].startsWith("-")) {
          const flag = list[index];
          index += 1;
          if (flag === "-n" && index < list.length) index += 1;
        }
        continue;
      }
      if (["nohup", "command", "exec", "time"].includes(base)) {
        index += 1;
        while (index < list.length && list[index].startsWith("-")) {
          if (list[index] === "--") {
            index += 1;
            break;
          }
          index += 1;
        }
        continue;
      }
      break;
    }
    return list.slice(index);
  }

  function detectInstallSegment(segment) {
    const tokens = stripCommandLaunchers(tokenizeShellSegment(segment));
    if (!tokens.length) return null;
    const manager = commandBaseName(tokens[0]);
    const args = tokens.slice(1);
    const helpOnly = args.some((arg) => /^(?:--help|-h|-\?|--version|-V)$/.test(arg));
    if (helpOnly) return null;
    const lowerArgs = args.map((arg) => String(arg).toLowerCase());
    const hasAction = (actions, blockedBefore = []) => {
      for (let index = 0; index < lowerArgs.length; index += 1) {
        const token = lowerArgs[index];
        if (blockedBefore.includes(token)) return null;
        if (actions.includes(token)) return token;
      }
      return null;
    };
    let action = "";
    let label = "";
    let category = "";
    if (["apt", "apt-get"].includes(manager)) {
      action = hasAction(["install", "upgrade", "dist-upgrade", "full-upgrade", "remove", "purge"]);
      label = action === "install" || action === "upgrade" || action === "dist-upgrade" || action === "full-upgrade"
        ? "正在安装或更新系统软件包"
        : "正在移除系统软件包";
      category = "system-package";
    } else if (["yum", "dnf"].includes(manager)) {
      action = hasAction(["install", "update", "upgrade", "groupinstall", "reinstall", "remove", "erase"]);
      label = "正在安装或更新 RPM 软件包";
      category = "system-package";
    } else if (manager === "zypper") {
      action = hasAction(["in", "install", "update", "up", "dup", "refresh"]);
      label = "正在安装或更新软件包";
      category = "system-package";
    } else if (manager === "apk") {
      action = hasAction(["add", "upgrade", "fix"]);
      label = "正在安装或更新 Alpine 软件包";
      category = "system-package";
    } else if (manager === "pacman") {
      action = args.find((arg) => /^-[A-Za-z]*S[A-Za-z]*$/.test(arg)) || "";
      label = "正在同步或安装 Arch 软件包";
      category = "system-package";
    } else if (manager === "brew") {
      action = hasAction(["install", "upgrade", "reinstall"]);
      label = "正在安装或升级 Homebrew 软件包";
      category = "system-package";
    } else if (manager === "snap") {
      action = hasAction(["install", "refresh"]);
      label = "正在安装或刷新 Snap 软件包";
      category = "system-package";
    } else if (manager === "flatpak") {
      action = hasAction(["install", "update", "upgrade"]);
      label = "正在安装或更新 Flatpak 应用";
      category = "system-package";
    } else if (manager === "npm") {
      action = hasAction(["install", "i", "ci", "update", "upgrade"], ["run", "run-script", "test", "exec", "x"]);
      label = "正在安装或更新 Node.js 依赖";
      category = "dependency";
    } else if (manager === "pnpm") {
      action = hasAction(["install", "i", "add", "update", "up", "upgrade"], ["run", "exec", "dlx"]);
      label = "正在安装或更新 pnpm 依赖";
      category = "dependency";
    } else if (manager === "yarn") {
      action = hasAction(["install", "add", "upgrade", "up"], ["run", "exec", "dlx"]);
      label = "正在安装或更新 Yarn 依赖";
      category = "dependency";
    } else if (["pip", "pip3", "pipx"].includes(manager)) {
      action = hasAction(["install", "download", "wheel"]);
      label = "正在安装 Python 依赖";
      category = "dependency";
    } else if (/^python(?:\d+(?:\.\d+)?)?$/.test(manager)) {
      if (lowerArgs[0] === "-m" && ["pip", "pip3"].includes(lowerArgs[1])) {
        action = lowerArgs.slice(2).find((item) => ["install", "download", "wheel"].includes(item)) || "";
        label = "正在安装 Python 依赖";
        category = "dependency";
      }
    } else if (manager === "docker" || manager === "podman") {
      const composeIndex = lowerArgs.indexOf("compose");
      if (composeIndex >= 0) {
        action = lowerArgs.slice(composeIndex + 1).find((item) => ["build", "pull", "up", "create"].includes(item)) || "";
      } else if (["image", "container"].includes(lowerArgs[0])) {
        action = lowerArgs.slice(1).find((item) => ["build", "pull", "create"].includes(item)) || "";
      } else {
        action = lowerArgs.find((item) => ["build", "pull"].includes(item)) || "";
      }
      label = "正在构建或拉取容器镜像";
      category = "container";
    } else if (["gem", "cargo", "go"].includes(manager)) {
      action = hasAction(["install"]);
      label = "正在安装开发依赖或工具";
      category = "dependency";
    } else if (manager === "dpkg") {
      action = args.find((arg) => /^-[A-Za-z]*i[A-Za-z]*$/.test(arg)) || "";
      label = "正在安装 Debian 软件包";
      category = "system-package";
    } else if (manager === "rpm") {
      action = args.find((arg) => /^-[A-Za-z]*[iU][A-Za-z]*$/.test(arg)) || "";
      label = "正在安装 RPM 软件包";
      category = "system-package";
    }
    if (!action) return null;
    return {
      active: true,
      manager,
      action,
      category,
      label,
      command: String(segment || "").trim(),
      timeoutMs: DEFAULT_INSTALL_TIMEOUT_MS,
      cancelHint: "可按 Ctrl+C 取消，或等待任务完成后再关闭窗口"
    };
  }

  function detectInstallCommand(commandInput) {
    const command = String(commandInput ?? "").trim();
    if (!command) return { active: false };
    const segments = command
      .split(/\s*(?:&&|\|\||;|\n)\s*/)
      .map((item) => item.trim())
      .filter(Boolean);
    for (const segment of segments) {
      const detected = detectInstallSegment(segment);
      if (detected) return detected;
    }
    return { active: false };
  }

  function createInstallGuard(options = {}) {
    const timeoutMs = clampInt(
      options.timeoutMs,
      30_000,
      60 * 60 * 1000,
      DEFAULT_INSTALL_TIMEOUT_MS
    );
    const now = typeof options.now === "function" ? options.now : () => Date.now();
    let current = null;
    const api = {
      observeCommand(command) {
        const detected = detectInstallCommand(command);
        if (!detected.active) return api.status();
        const startedAt = now();
        current = {
          ...detected,
          startedAt,
          expiresAt: startedAt + Math.min(timeoutMs, detected.timeoutMs || timeoutMs)
        };
        return api.status();
      },
      observeInput(input) {
        const text = String(input ?? "");
        if (text.includes("\u0003")) {
          api.clear();
          return null;
        }
        if (/[\r\n]/.test(text)) {
          const lastLine = text.split(/[\r\n]+/).map((item) => item.trim()).filter(Boolean).pop();
          if (lastLine) api.observeCommand(lastLine);
        }
        return api.status();
      },
      clear() {
        current = null;
      },
      cancel() {
        current = null;
      },
      status() {
        if (!current) return null;
        if (now() > current.expiresAt) {
          current = null;
          return null;
        }
        return { ...current };
      },
      shouldConfirmClose() {
        return api.status();
      }
    };
    return api;
  }

  function createCommandLineTracker(options = {}) {
    const guard = options.guard || createInstallGuard(options);
    let buffer = "";
    const maxLength = clampInt(options.maxLength, 32, 16_384, 8192);
    const feed = (input) => {
      const text = String(input ?? "");
      for (const char of text) {
        if (char === "\u0003") {
          buffer = "";
          guard.cancel();
          return { type: "cancel", command: "", guard: null };
        }
        if (char === "\r" || char === "\n") {
          const command = buffer.trim();
          buffer = "";
          if (!command) return { type: "empty", command: "", guard: guard.status() };
          return {
            type: "submit",
            command,
            guard: guard.observeCommand(command)
          };
        }
        if (char === "\u007f" || char === "\b") {
          buffer = buffer.slice(0, -1);
          continue;
        }
        if (char === "\u0015") {
          buffer = "";
          continue;
        }
        if (char === "\u0017") {
          buffer = buffer.replace(/\S+\s*$/, "");
          continue;
        }
        if (char < " ") continue;
        buffer += char;
        if (buffer.length > maxLength) buffer = buffer.slice(-maxLength);
      }
      return { type: "buffer", command: buffer, guard: guard.status() };
    };
    return {
      guard,
      feed,
      value: () => buffer,
      setBuffer(value) {
        buffer = String(value ?? "").slice(-maxLength);
        return buffer;
      },
      clearBuffer() {
        buffer = "";
        return buffer;
      },
      reset() {
        buffer = "";
        guard.clear();
      }
    };
  }

  function detectLanguage(filePathInput) {
    const filePath = String(filePathInput || "").trim().split(/[?#]/)[0];
    if (!filePath) return "plain";
    for (const [pattern, language] of EXTENSION_LANGUAGES) {
      if (pattern.test(filePath)) return language;
    }
    return "plain";
  }

  function keywordPattern(words) {
    return `\\b(?:${words.map(escapeRegExp).join("|")})\\b`;
  }

  const HIGHLIGHT_DEFINITIONS = {
    plain: null,
    javascript: {
      flags: "gm",
      types: {
        comment: "\\/\\/[^\\n]*|\\/\\*[\\s\\S]*?\\*\\/",
        string: "`(?:\\\\[\\s\\S]|[^`\\\\])*`|\"(?:\\\\.|[^\"\\\\\\n])*\"|'(?:\\\\.|[^'\\\\\\n])*'",
        number: "\\b(?:0[xX][0-9a-fA-F]+|0[bB][01]+|\\d+(?:\\.\\d+)?(?:[eE][+-]?\\d+)?)\\b",
        keyword: keywordPattern([...KEYWORDS.javascript, "true", "false", "null", "undefined"]),
        function: "\\b[A-Za-z_$][\\w$]*(?=\\s*\\()",
        operator: "[+\\-*/%=!<>&|^~?:]+"
      }
    },
    typescript: {
      flags: "gm",
      types: {
        comment: "\\/\\/[^\\n]*|\\/\\*[\\s\\S]*?\\*\\/",
        string: "`(?:\\\\[\\s\\S]|[^`\\\\])*`|\"(?:\\\\.|[^\"\\\\\\n])*\"|'(?:\\\\.|[^'\\\\\\n])*'",
        number: "\\b(?:0[xX][0-9a-fA-F]+|0[bB][01]+|\\d+(?:\\.\\d+)?(?:[eE][+-]?\\d+)?)\\b",
        keyword: keywordPattern([
          ...KEYWORDS.javascript,
          ...KEYWORDS.typescriptExtra,
          "true", "false", "null", "undefined"
        ]),
        function: "\\b[A-Za-z_$][\\w$]*(?=\\s*[<(])",
        operator: "[+\\-*/%=!<>&|^~?:]+"
      }
    },
    json: {
      flags: "gm",
      types: {
        property: "\"(?:\\\\.|[^\"\\\\\\n])*\"(?=\\s*:)",
        string: "\"(?:\\\\.|[^\"\\\\\\n])*\"",
        number: "-?\\b\\d+(?:\\.\\d+)?(?:[eE][+-]?\\d+)?\\b",
        keyword: "\\b(?:true|false|null)\\b",
        punctuation: "[{}\\[\\]:,]"
      }
    },
    shell: {
      flags: "gm",
      types: {
        comment: "#[^\\n]*",
        string: "'[^']*'|\"(?:\\\\[\\s\\S]|[^\"\\\\])*\"",
        variable: "\\$\\{[^}\\n]+\\}|\\$[A-Za-z_][A-Za-z0-9_]*|\\$[0-9@#?*!-]",
        number: "\\b\\d+(?:\\.\\d+)?\\b",
        keyword: keywordPattern(KEYWORDS.shell),
        function: "^[ \\t]*[A-Za-z_][A-Za-z0-9_-]*(?=\\s*\\(\\))",
        operator: "[|&;<>()]+|[+\\-*/%=!]+"
      }
    },
    python: {
      flags: "gm",
      types: {
        comment: "#[^\\n]*",
        string: "(?<![A-Za-z0-9_$])(?:[rRbBuUfF]{0,2})(?:'''[\\s\\S]*?'''|\"\"\"[\\s\\S]*?\"\"\"|'(?:\\\\.|[^'\\\\\\n])*'|\"(?:\\\\.|[^\"\\\\\\n])*\")",
        decorator: "^[ \\t]*@[A-Za-z_][\\w.]*",
        number: "\\b(?:0[xX][0-9a-fA-F]+|\\d+(?:\\.\\d+)?)\\b",
        keyword: keywordPattern([...KEYWORDS.python, "True", "False", "None"]),
        function: "\\b[A-Za-z_][\\w]*(?=\\s*\\()",
        operator: "[+\\-*/%=!<>&|^~:]+"
      }
    },
    css: {
      flags: "gm",
      types: {
        comment: "\\/\\*[\\s\\S]*?\\*\\/",
        string: "\"(?:\\\\.|[^\"\\\\\\n])*\"|'(?:\\\\.|[^'\\\\\\n])*'",
        atrule: "@[A-Za-z-]+",
        color: "#[0-9a-fA-F]{3,8}\\b",
        number: "-?\\b\\d+(?:\\.\\d+)?(?:%|px|rem|em|vh|vw|vmin|vmax|s|ms|deg|fr)?\\b",
        property: "[-A-Za-z]+(?=\\s*:)",
        function: "[A-Za-z-]+(?=\\()",
        operator: "[>+~*=/]+"
      }
    },
    html: {
      flags: "gm",
      types: {
        comment: "<!--[\\s\\S]*?-->",
        keyword: "<!DOCTYPE[^>]*>",
        tag: "<\\/?[A-Za-z][A-Za-z0-9:-]*",
        string: "\"(?:\\\\.|[^\"\\\\\\n])*\"|'(?:\\\\.|[^'\\\\\\n])*'",
        operator: "\\/?>|[=]+"
      }
    },
    yaml: {
      flags: "gm",
      caseInsensitive: true,
      types: {
        comment: "#[^\\n]*",
        key: "^[ \\t]*(?:-[ \\t]+)?[A-Za-z0-9_.-]+(?=\\s*:)",
        string: "\"(?:\\\\.|[^\"\\\\\\n])*\"|'(?:''|[^'\\n])*'",
        number: "-?\\b\\d+(?:\\.\\d+)?\\b",
        keyword: "\\b(?:true|false|null|yes|no|on|off)\\b",
        operator: "[\\[\\]{},:&*!|>-]+"
      }
    },
    markdown: {
      flags: "gm",
      types: {
        code: "^```[^\\n]*\\n[\\s\\S]*?^```[ \\t]*$|`[^`\\n]+`",
        comment: "^>[^\\n]*",
        heading: "^#{1,6}[ \\t]+[^\\n]*",
        strong: "\\*\\*[^*\\n]+\\*\\*|__[^_\\n]+__",
        emphasis: "\\*[^*\\n]+\\*|_[^_\\n]+_",
        link: "!?\\[[^\\]\\n]*\\]\\([^\\)\\n]+\\)",
        keyword: "^[ \\t]*(?:[-*+]|\\d+\\.)[ \\t]+"
      }
    },
    ini: {
      flags: "gm",
      types: {
        comment: "[#;][^\\n]*",
        keyword: "^[ \\t]*\\[[^\\]\\n]+\\]",
        property: "^[ \\t]*[^#;=\\s][^=:\\n]*(?=[=:])",
        string: "\"(?:\\\\.|[^\"\\\\\\n])*\"|'[^'\\n]*'",
        number: "\\b\\d+(?:\\.\\d+)?\\b",
        literal: "\\b(?:true|false|on|off|yes|no|null)\\b"
      }
    },
    dockerfile: {
      flags: "gmi",
      types: {
        comment: "#[^\\n]*",
        keyword: "^[ \\t]*(?:FROM|RUN|CMD|LABEL|EXPOSE|ENV|ADD|COPY|ENTRYPOINT|VOLUME|USER|WORKDIR|ARG|ONBUILD|STOPSIGNAL|HEALTHCHECK|SHELL)\\b",
        variable: "\\$\\{[^}\\n]+\\}|\\$[A-Za-z_][A-Za-z0-9_]*",
        string: "\"(?:\\\\.|[^\"\\\\\\n])*\"|'[^'\\n]*'",
        number: "\\b\\d+\\b",
        operator: "[\\\\&|]+"
      }
    },
    sql: {
      flags: "gmi",
      types: {
        comment: "--[^\\n]*|\\/\\*[\\s\\S]*?\\*\\/",
        string: "'(?:''|\\\\.|[^'])*'",
        quoted: "\"(?:[^\"]|\\\")*\"|`[^`]*`",
        number: "\\b\\d+(?:\\.\\d+)?\\b",
        keyword: keywordPattern(KEYWORDS.sql),
        function: "\\b[A-Za-z_][\\w]*(?=\\s*\\()",
        operator: "[+\\-*/%=!<>&|^~]+"
      }
    }
  };

  const highlightRegexCache = new Map();
  function highlightRegex(language) {
    const definition = HIGHLIGHT_DEFINITIONS[language];
    if (!definition) return null;
    if (highlightRegexCache.has(language)) return highlightRegexCache.get(language);
    const pattern = Object.entries(definition.types)
      .map(([type, source]) => `(?<${type}>${source})`)
      .join("|");
    const flags = `g${definition.flags.replace(/g/g, "")}`;
    const regex = new RegExp(pattern, flags);
    highlightRegexCache.set(language, regex);
    return regex;
  }

  function highlightCode(textInput, languageInput) {
    const text = String(textInput ?? "");
    const language = HIGHLIGHT_DEFINITIONS[languageInput] ? languageInput : detectLanguage(languageInput);
    const definition = HIGHLIGHT_DEFINITIONS[language];
    if (!definition) return escapeHtml(text);
    const template = highlightRegex(language);
    if (!template) return escapeHtml(text);
    const regex = new RegExp(template.source, template.flags);
    let output = "";
    let cursor = 0;
    for (const match of text.matchAll(regex)) {
      if (!match[0]) continue;
      const index = Number(match.index);
      if (index > cursor) output += escapeHtml(text.slice(cursor, index));
      let tokenType = "plain";
      if (match.groups) {
        for (const [name, value] of Object.entries(match.groups)) {
          if (value !== undefined) {
            tokenType = name;
            break;
          }
        }
      }
      output += `<span class="te-token te-${tokenType}">${escapeHtml(match[0])}</span>`;
      cursor = index + match[0].length;
    }
    if (cursor < text.length) output += escapeHtml(text.slice(cursor));
    return output;
  }

  function buildLineStarts(text) {
    const starts = [0];
    for (let index = 0; index < text.length; index += 1) {
      if (text.charCodeAt(index) === 10) starts.push(index + 1);
    }
    return starts;
  }

  function lineColumnAt(lineStarts, index) {
    let low = 0;
    let high = lineStarts.length - 1;
    while (low <= high) {
      const middle = (low + high) >> 1;
      if (lineStarts[middle] <= index) low = middle + 1;
      else high = middle - 1;
    }
    const lineIndex = Math.max(0, high);
    return {
      line: lineIndex + 1,
      column: index - lineStarts[lineIndex] + 1
    };
  }

  function compileSearchRegex(query, options = {}) {
    const regexMode = Boolean(options.regex);
    let source = regexMode ? String(query) : escapeRegExp(String(query));
    if (options.wholeWord) {
      source = `(?<![A-Za-z0-9_])(?:${source})(?![A-Za-z0-9_])`;
    }
    const flags = `g${options.matchCase ? "" : "i"}${regexMode ? "m" : ""}`;
    return new RegExp(source, flags);
  }

  function regexSafetyIssue(query) {
    const source = String(query || "");
    if (source.length > 500) {
      return "正则表达式过长，请缩短后重试";
    }
    if (/\((?!\?(?:[=!]|<[=!]))(?:[^()\\]|\\.)*[+*?{][^()]*\)\s*[+*?{]/.test(source)) {
      return "正则表达式包含嵌套量词，可能造成严重卡顿，请简化后重试";
    }
    if (/(\.\*){2,}|(\.\+){2,}/.test(source)) {
      return "正则表达式包含重复通配量词，请简化后重试";
    }
    if (hasQuantifiedOverlappingAlternation(source)) {
      return "正则表达式包含重叠分支量词，可能造成严重卡顿，请简化后重试";
    }
    return "";
  }

  function splitTopLevelAlternatives(source) {
    const parts = [];
    let start = 0;
    let depth = 0;
    let inClass = false;
    for (let index = 0; index < source.length; index += 1) {
      const char = source[index];
      if (char === "\\") {
        index += 1;
        continue;
      }
      if (inClass) {
        if (char === "]") inClass = false;
        continue;
      }
      if (char === "[") {
        inClass = true;
        continue;
      }
      if (char === "(") depth += 1;
      else if (char === ")") depth = Math.max(0, depth - 1);
      else if (char === "|" && depth === 0) {
        parts.push(source.slice(start, index));
        start = index + 1;
      }
    }
    parts.push(source.slice(start));
    return parts;
  }

  function quantifiedGroups(source) {
    const groups = [];
    for (let index = 0; index < source.length; index += 1) {
      const char = source[index];
      if (char === "\\") {
        index += 1;
        continue;
      }
      if (char === "[") {
        index += 1;
        while (index < source.length && source[index] !== "]") {
          if (source[index] === "\\") index += 1;
          index += 1;
        }
        continue;
      }
      if (char !== "(") continue;
      let depth = 1;
      let end = index + 1;
      let inClass = false;
      for (; end < source.length; end += 1) {
        const inner = source[end];
        if (inner === "\\") {
          end += 1;
          continue;
        }
        if (inClass) {
          if (inner === "]") inClass = false;
          continue;
        }
        if (inner === "[") {
          inClass = true;
          continue;
        }
        if (inner === "(") depth += 1;
        else if (inner === ")") {
          depth -= 1;
          if (depth === 0) break;
        }
      }
      if (depth !== 0) break;
      const suffix = source.slice(end + 1);
      if (/^(?:\*|\+|\{\d+,?\d*\})/.test(suffix)) {
        let inner = source.slice(index + 1, end);
        if (inner.startsWith("?:")) inner = inner.slice(2);
        else if (inner.startsWith("?<") &&
            !inner.startsWith("?<=") &&
            !inner.startsWith("?<!")) {
          const nameEnd = inner.indexOf(">");
          if (nameEnd > 0) inner = inner.slice(nameEnd + 1);
        } else if (/^\?(?:=|!|<=|<!)/.test(inner)) {
          continue;
        }
        groups.push(inner);
      }
    }
    return groups;
  }

  function hasQuantifiedOverlappingAlternation(source) {
    for (const group of quantifiedGroups(source)) {
      const branches = splitTopLevelAlternatives(group)
        .map((branch) => branch.trim())
        .filter(Boolean);
      if (branches.length < 2) continue;
      for (let left = 0; left < branches.length; left += 1) {
        for (let right = left + 1; right < branches.length; right += 1) {
          const first = branches[left];
          const second = branches[right];
          if (first.startsWith(second) || second.startsWith(first)) {
            return true;
          }
        }
      }
    }
    return false;
  }

  function findTextMatchesAdvanced(textInput, queryInput, options = {}) {
    const text = String(textInput ?? "");
    const query = String(queryInput ?? "");
    if (!query) {
      return {
        ok: true,
        error: "",
        query,
        matches: [],
        rangeStart: 0,
        rangeEnd: text.length
      };
    }
    let rangeStart = 0;
    let rangeEnd = text.length;
    if (options.selectionOnly) {
      const selectionStart = clampInt(options.selectionStart, 0, text.length, 0);
      const selectionEnd = clampInt(options.selectionEnd, 0, text.length, 0);
      rangeStart = Math.min(selectionStart, selectionEnd);
      rangeEnd = Math.max(selectionStart, selectionEnd);
      if (rangeStart === rangeEnd) {
        return {
          ok: true,
          error: "",
          query,
          matches: [],
          rangeStart,
          rangeEnd
        };
      }
    }
    let regex;
    try {
      regex = compileSearchRegex(query, options);
    } catch (error) {
      return {
        ok: false,
        error: `正则表达式无效：${error?.message || String(error)}`,
        query,
        matches: [],
        rangeStart,
        rangeEnd
      };
    }
    if (options.regex) {
      const safetyIssue = regexSafetyIssue(query);
      if (safetyIssue) {
        return {
          ok: false,
          error: safetyIssue,
          query,
          matches: [],
          rangeStart,
          rangeEnd
        };
      }
    }
    const slice = text.slice(rangeStart, rangeEnd);
    const lineStarts = buildLineStarts(text);
    const matches = [];
    let match;
    let guard = 0;
    const deadline = Date.now() + 2500;
    while ((match = regex.exec(slice)) !== null) {
      guard += 1;
      if (guard > 1_000_000) break;
      if ((guard & 2047) === 0 && Date.now() > deadline) {
        return {
          ok: false,
          error: "搜索耗时过长，已中止；请简化搜索条件",
          query,
          matches: [],
          rangeStart,
          rangeEnd
        };
      }
      if (!match[0]) {
        if (regex.lastIndex >= slice.length) break;
        regex.lastIndex += 1;
        continue;
      }
      const index = rangeStart + match.index;
      const position = lineColumnAt(lineStarts, index);
      matches.push({
        index,
        length: match[0].length,
        text: match[0],
        line: position.line,
        column: position.column,
        groups: Array.from(match).slice(1)
      });
    }
    return {
      ok: true,
      error: "",
      query,
      matches,
      rangeStart,
      rangeEnd
    };
  }

  function replaceAllAdvanced(textInput, queryInput, replacementInput, options = {}) {
    const text = String(textInput ?? "");
    const query = String(queryInput ?? "");
    const replacement = String(replacementInput ?? "");
    if (!query) {
      return { ok: true, text, count: 0, changed: false, error: "" };
    }
    if (options.regex) {
      const safetyIssue = regexSafetyIssue(query);
      if (safetyIssue) {
        return { ok: false, text, count: 0, changed: false, error: safetyIssue };
      }
    }
    let rangeStart = 0;
    let rangeEnd = text.length;
    if (options.selectionOnly) {
      const selectionStart = clampInt(options.selectionStart, 0, text.length, 0);
      const selectionEnd = clampInt(options.selectionEnd, 0, text.length, 0);
      rangeStart = Math.min(selectionStart, selectionEnd);
      rangeEnd = Math.max(selectionStart, selectionEnd);
      if (rangeStart === rangeEnd) {
        return { ok: true, text, count: 0, changed: false, error: "" };
      }
    }
    const slice = text.slice(rangeStart, rangeEnd);
    let regex;
    try {
      regex = compileSearchRegex(query, options);
    } catch (error) {
      return {
        ok: false,
        text,
        count: 0,
        changed: false,
        error: `正则表达式无效：${error?.message || String(error)}`
      };
    }
    let count = 0;
    const replaced = slice.replace(regex, (...args) => {
      count += 1;
      if (!options.regex) return replacement;
      const last = args[args.length - 1];
      const hasGroups = typeof last === "object" && last !== null;
      const offset = Number(args[args.length - (hasGroups ? 3 : 2)]);
      const fullText = String(args[args.length - (hasGroups ? 2 : 1)]);
      const captures = args.slice(1, args.length - (hasGroups ? 3 : 2));
      const named = hasGroups ? last : undefined;
      const match = String(args[0]);
      return String(replacement).replace(
        /\$(\$|&|`|'|<([^>]+)>|\d{1,2})/g,
        (token, kind, groupName) => {
          if (kind === "$") return "$";
          if (kind === "&") return match;
          if (kind === "`") return fullText.slice(0, offset);
          if (kind === "'") return fullText.slice(offset + match.length);
          if (groupName !== undefined) {
            const value = named?.[groupName];
            return value === undefined ? "" : String(value);
          }
          const index = Number(kind);
          if (index > 0 && index <= captures.length) {
            const value = captures[index - 1];
            return value === undefined ? "" : String(value);
          }
          if (kind.length === 2 && kind[0] !== "0") {
            const first = Number(kind[0]);
            if (first > 0 && first <= captures.length) {
              const value = captures[first - 1];
              return `${value === undefined ? "" : String(value)}${kind[1]}`;
            }
          }
          return `$${kind}`;
        }
      );
    });
    if (!count) {
      return { ok: true, text, count: 0, changed: false, error: "" };
    }
    const output = `${text.slice(0, rangeStart)}${replaced}${text.slice(rangeEnd)}`;
    const changed = output !== text;
    return {
      ok: true,
      text: output,
      count,
      changed,
      error: ""
    };
  }

  function detectNewlineStyle(textInput) {
    const text = String(textInput ?? "");
    let crlf = 0;
    let lf = 0;
    let cr = 0;
    for (let index = 0; index < text.length; index += 1) {
      const code = text.charCodeAt(index);
      if (code === 13) {
        if (text.charCodeAt(index + 1) === 10) {
          crlf += 1;
          index += 1;
        } else {
          cr += 1;
        }
      } else if (code === 10) {
        lf += 1;
      }
    }
    const styles = [
      crlf ? "crlf" : "",
      lf ? "lf" : "",
      cr ? "cr" : ""
    ].filter(Boolean);
    if (!styles.length) return "none";
    return styles.length === 1 ? styles[0] : "mixed";
  }

  function convertNewlines(textInput, styleInput = "lf") {
    const normalized = String(textInput ?? "").replace(/\r\n?/g, "\n");
    return String(styleInput).toLowerCase() === "crlf"
      ? normalized.replace(/\n/g, "\r\n")
      : normalized;
  }

  function hasUtf8Bom(textInput) {
    return String(textInput ?? "").charCodeAt(0) === 0xfeff;
  }

  function stripBom(textInput) {
    const text = String(textInput ?? "");
    return hasUtf8Bom(text) ? text.slice(1) : text;
  }

  function addUtf8Bom(textInput) {
    return `\uFEFF${stripBom(textInput)}`;
  }

  const TEXT_ENCODING_OPTIONS = Object.freeze([
    Object.freeze({ id: "utf-8", label: "UTF-8" }),
    Object.freeze({ id: "utf-8-bom", label: "UTF-8 BOM" }),
    Object.freeze({ id: "utf-16le", label: "UTF-16 LE" }),
    Object.freeze({ id: "utf-16be", label: "UTF-16 BE" }),
    Object.freeze({ id: "windows-1252", label: "Windows-1252" }),
    Object.freeze({ id: "gb18030", label: "GB18030 / GBK" }),
    Object.freeze({ id: "shift_jis", label: "Shift_JIS / CP932" }),
    Object.freeze({ id: "euc-jp", label: "EUC-JP" }),
    Object.freeze({ id: "big5", label: "Big5" })
  ]);
  const TEXT_ENCODING_ALIASES = Object.freeze({
    "big5-hkscs": "big5",
    cp1252: "windows-1252",
    cp932: "shift_jis",
    cp950: "big5",
    eucjp: "euc-jp",
    euc_jp: "euc-jp",
    gbk: "gb18030",
    sjis: "shift_jis",
    "shift-jis": "shift_jis",
    utf16be: "utf-16be",
    "utf-16-be": "utf-16be",
    utf16le: "utf-16le",
    "utf-16-le": "utf-16le",
    utf8: "utf-8",
    "utf-8bom": "utf-8-bom",
    win1252: "windows-1252",
    "windows-31j": "shift_jis",
    windows1252: "windows-1252"
  });
  const ENCODING_TEXT_LIMIT = 8 * 1024 * 1024;
  const CP1252_HIGH_CHARS = Object.freeze([
    "\u20AC", null, "\u201A", "\u0192", "\u201E", "\u2026", "\u2020", "\u2021",
    "\u02C6", "\u2030", "\u0160", "\u2039", "\u0152", null, "\u017D", null,
    null, "\u2018", "\u2019", "\u201C", "\u201D", "\u2022", "\u2013", "\u2014",
    "\u02DC", "\u2122", "\u0161", "\u203A", "\u0153", null, "\u017E", "\u0178"
  ]);
  const CP1252_REVERSE_MAP = (() => {
    const map = new Map();
    CP1252_HIGH_CHARS.forEach((char, index) => {
      if (char) map.set(char.charCodeAt(0), 0x80 + index);
    });
    return map;
  })();
  let gb18030ReverseMapCache = null;
  const GB18030_CJK_PATTERN =
    /[\u3000-\u30ff\u3400-\u9fff\uac00-\ud7af\uf900-\ufaff\uff00-\uffef]/;
  const CJK_MULTIBYTE_ENCODINGS = Object.freeze([
    Object.freeze({
      id: "shift_jis",
      label: "shift_jis",
      leadRanges: Object.freeze([[0x81, 0x9F], [0xE0, 0xFC]]),
      trailRanges: Object.freeze([[0x40, 0x7E], [0x80, 0xFC]]),
      encoderLabels: Object.freeze([
        "shift_jis",
        "shift-jis",
        "sjis",
        "cp932",
        "windows-31j"
      ])
    }),
    Object.freeze({
      id: "euc-jp",
      label: "euc-jp",
      leadRanges: Object.freeze([[0xA1, 0xFE]]),
      trailRanges: Object.freeze([[0xA1, 0xFE]]),
      encoderLabels: Object.freeze(["euc-jp", "euc_jp", "eucjp"])
    }),
    Object.freeze({
      id: "big5",
      label: "big5",
      leadRanges: Object.freeze([[0xA1, 0xF9]]),
      trailRanges: Object.freeze([[0x40, 0x7E], [0xA1, 0xFE]]),
      encoderLabels: Object.freeze(["big5", "big5-hkscs", "cp950"])
    })
  ]);
  const CJK_MULTIBYTE_BY_ID = Object.freeze(Object.fromEntries(
    CJK_MULTIBYTE_ENCODINGS.map((definition) => [definition.id, definition])
  ));
  const CJK_MULTIBYTE_DETECT_PATTERN =
    /[\u3040-\u30ff\u3400-\u9fff\uff00-\uffef]/;
  const cjkReverseMapCache = new Map();
  const BASE64_ALPHABET =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const MAX_FIND_HISTORY = 30;
  const MAX_FIND_QUERY_CHARS = 200;
  const FIND_QUERY_CONTROL_PATTERN = /[\u0000-\u001f\u007f-\u009f]/g;

  function encodingTextValue(value) {
    if (typeof value === "string") return value;
    if (value === undefined || value === null) return "";
    try {
      return String(value);
    } catch {
      return "";
    }
  }

  function normalizeTextEncoding(value) {
    let source;
    try {
      source = encodingTextValue(value);
    } catch {
      return "utf-8";
    }
    const raw = source.trim().toLowerCase();
    if (!raw) return "utf-8";
    const normalized = TEXT_ENCODING_ALIASES[raw] || raw;
    return TEXT_ENCODING_OPTIONS.some((option) => option.id === normalized)
      ? normalized
      : "utf-8";
  }

  function isStrictUtf8Text(text) {
    let hasWideCodeUnit = false;
    for (let index = 0; index < text.length; index += 1) {
      if (text.charCodeAt(index) > 0xFF) {
        hasWideCodeUnit = true;
        break;
      }
    }
    if (hasWideCodeUnit) {
      for (let index = 0; index < text.length; index += 1) {
        const code = text.charCodeAt(index);
        if (code === 0xFFFE || code === 0xFFFF) return false;
        if (code >= 0xD800 && code <= 0xDBFF) {
          const next = text.charCodeAt(index + 1);
          if (!(next >= 0xDC00 && next <= 0xDFFF)) return false;
          index += 1;
        } else if (code >= 0xDC00 && code <= 0xDFFF) {
          return false;
        }
      }
      return true;
    }
    for (let index = 0; index < text.length; index += 1) {
      const byte0 = text.charCodeAt(index);
      if (byte0 <= 0x7F) continue;
      if (byte0 >= 0xC2 && byte0 <= 0xDF) {
        const byte1 = text.charCodeAt(index + 1);
        if (!(byte1 >= 0x80 && byte1 <= 0xBF)) return false;
        index += 1;
        continue;
      }
      if (byte0 >= 0xE0 && byte0 <= 0xEF) {
        const byte1 = text.charCodeAt(index + 1);
        const byte2 = text.charCodeAt(index + 2);
        const secondMin = byte0 === 0xE0 ? 0xA0 : 0x80;
        const secondMax = byte0 === 0xED ? 0x9F : 0xBF;
        if (!(byte1 >= secondMin && byte1 <= secondMax) ||
            !(byte2 >= 0x80 && byte2 <= 0xBF)) {
          return false;
        }
        const codePoint =
          ((byte0 & 0x0F) << 12) |
          ((byte1 & 0x3F) << 6) |
          (byte2 & 0x3F);
        if (codePoint === 0xFFFE || codePoint === 0xFFFF) return false;
        index += 2;
        continue;
      }
      if (byte0 >= 0xF0 && byte0 <= 0xF4) {
        const byte1 = text.charCodeAt(index + 1);
        const byte2 = text.charCodeAt(index + 2);
        const byte3 = text.charCodeAt(index + 3);
        const secondMin = byte0 === 0xF0 ? 0x90 : 0x80;
        const secondMax = byte0 === 0xF4 ? 0x8F : 0xBF;
        if (!(byte1 >= secondMin && byte1 <= secondMax) ||
            !(byte2 >= 0x80 && byte2 <= 0xBF) ||
            !(byte3 >= 0x80 && byte3 <= 0xBF)) {
          return false;
        }
        index += 3;
        continue;
      }
      return false;
    }
    return true;
  }

  function createLabeledTextDecoder(label, fatal = false) {
    if (typeof TextDecoder !== "function") return null;
    try {
      return new TextDecoder(label, { fatal: Boolean(fatal) });
    } catch {
      return null;
    }
  }

  function createGb18030Decoder(fatal = false) {
    return createLabeledTextDecoder("gb18030", fatal);
  }

  function getGb18030TextEncoder() {
    if (typeof TextEncoder !== "function") return null;
    try {
      const encoder = new TextEncoder("gb18030");
      if (!encoder || typeof encoder.encode !== "function") return null;
      if (encoder.encoding === undefined || encoder.encoding === null) {
        return encoder;
      }
      const label = String(encoder.encoding).trim().toLowerCase();
      return label === "gb18030" || label === "gbk" || label === "gb2312"
        ? encoder
        : null;
    } catch {
      return null;
    }
  }

  function buildGb18030ReverseMap(decoder) {
    if (gb18030ReverseMapCache) return gb18030ReverseMapCache;
    const map = new Map();
    const pair = new Uint8Array(2);
    for (let lead = 0x81; lead <= 0xFE; lead += 1) {
      pair[0] = lead;
      for (let trail = 0x40; trail <= 0xFE; trail += 1) {
        if (trail === 0x7F) continue;
        pair[1] = trail;
        let decoded;
        try {
          decoded = decoder.decode(pair);
        } catch {
          continue;
        }
        if (!decoded || decoded === "\uFFFD") continue;
        const codePoint = decoded.codePointAt(0);
        if (codePoint === 0xFFFD) continue;
        const scalarLength = codePoint > 0xFFFF ? 2 : 1;
        if (decoded.length !== scalarLength) continue;
        if (!map.has(codePoint)) {
          map.set(codePoint, (lead << 8) | trail);
        }
      }
    }
    gb18030ReverseMapCache = map;
    return map;
  }

  function encodeGb18030Bytes(text) {
    const encoder = getGb18030TextEncoder();
    if (encoder) {
      try {
        const encoded = encoder.encode(text);
        if (encoded &&
            typeof encoded.length === "number" &&
            typeof encoded !== "string") {
          return encoded instanceof Uint8Array
            ? encoded
            : new Uint8Array(encoded);
        }
      } catch {}
    }
    const decoder = createGb18030Decoder(false);
    if (!decoder) return encodeWindows1252Bytes(text);
    const reverseMap = buildGb18030ReverseMap(decoder);
    let byteLength = 0;
    for (let index = 0; index < text.length;) {
      const codePoint = text.codePointAt(index);
      if (codePoint <= 0x7F) {
        byteLength += 1;
      } else {
        byteLength += reverseMap.has(codePoint) ? 2 : 1;
      }
      index += codePoint > 0xFFFF ? 2 : 1;
    }
    const output = new Uint8Array(byteLength);
    let offset = 0;
    for (let index = 0; index < text.length;) {
      const codePoint = text.codePointAt(index);
      if (codePoint <= 0x7F) {
        output[offset++] = codePoint;
      } else if (reverseMap.has(codePoint)) {
        const pair = reverseMap.get(codePoint);
        output[offset++] = pair >> 8;
        output[offset++] = pair & 0xFF;
      } else {
        output[offset++] = 0x3F;
      }
      index += codePoint > 0xFFFF ? 2 : 1;
    }
    return output;
  }

  function decodeGb18030Bytes(bytes) {
    const decoder = createGb18030Decoder(false);
    if (!decoder) return decodeWindows1252Bytes(bytes);
    try {
      return decoder.decode(bytes);
    } catch {
      return decodeWindows1252Bytes(bytes);
    }
  }

  function getCjkTextEncoder(definition) {
    if (typeof TextEncoder !== "function") return null;
    try {
      const encoder = new TextEncoder(definition.label);
      if (!encoder || typeof encoder.encode !== "function") return null;
      if (encoder.encoding === undefined || encoder.encoding === null) {
        return encoder;
      }
      const label = String(encoder.encoding).trim().toLowerCase();
      return definition.encoderLabels.includes(label) ? encoder : null;
    } catch {
      return null;
    }
  }

  function buildCjkReverseMap(definition, decoder) {
    if (cjkReverseMapCache.has(definition.id)) {
      return cjkReverseMapCache.get(definition.id);
    }
    const map = new Map();
    const pair = new Uint8Array(2);
    for (const [leadStart, leadEnd] of definition.leadRanges) {
      for (let lead = leadStart; lead <= leadEnd; lead += 1) {
        pair[0] = lead;
        for (const [trailStart, trailEnd] of definition.trailRanges) {
          for (let trail = trailStart; trail <= trailEnd; trail += 1) {
            pair[1] = trail;
            let decoded;
            try {
              decoded = decoder.decode(pair);
            } catch {
              continue;
            }
            if (!decoded || decoded === "\uFFFD") continue;
            const codePoint = decoded.codePointAt(0);
            if (codePoint === 0xFFFD) continue;
            const scalarLength = codePoint > 0xFFFF ? 2 : 1;
            if (decoded.length !== scalarLength) continue;
            if (!map.has(codePoint)) {
              map.set(codePoint, (lead << 8) | trail);
            }
          }
        }
      }
    }
    cjkReverseMapCache.set(definition.id, map);
    return map;
  }

  function encodeMappedMultibyteBytes(text, reverseMap) {
    let byteLength = 0;
    for (let index = 0; index < text.length;) {
      const codePoint = text.codePointAt(index);
      if (codePoint <= 0x7F) {
        byteLength += 1;
      } else {
        byteLength += reverseMap.has(codePoint) ? 2 : 1;
      }
      index += codePoint > 0xFFFF ? 2 : 1;
    }
    const output = new Uint8Array(byteLength);
    let offset = 0;
    for (let index = 0; index < text.length;) {
      const codePoint = text.codePointAt(index);
      if (codePoint <= 0x7F) {
        output[offset++] = codePoint;
      } else if (reverseMap.has(codePoint)) {
        const pair = reverseMap.get(codePoint);
        output[offset++] = pair >> 8;
        output[offset++] = pair & 0xFF;
      } else {
        output[offset++] = 0x3F;
      }
      index += codePoint > 0xFFFF ? 2 : 1;
    }
    return output;
  }

  function encodeCjkMultibyteBytes(text, definition) {
    const encoder = getCjkTextEncoder(definition);
    if (encoder) {
      try {
        const encoded = encoder.encode(text);
        if (encoded &&
            typeof encoded.length === "number" &&
            typeof encoded !== "string") {
          return encoded instanceof Uint8Array
            ? encoded
            : new Uint8Array(encoded);
        }
      } catch {}
    }
    const decoder = createLabeledTextDecoder(definition.label, false);
    if (!decoder) return encodeWindows1252Bytes(text);
    const reverseMap = buildCjkReverseMap(definition, decoder);
    return encodeMappedMultibyteBytes(text, reverseMap);
  }

  function decodeCjkMultibyteBytes(bytes, definition) {
    const decoder = createLabeledTextDecoder(definition.label, false);
    if (!decoder) return decodeWindows1252Bytes(bytes);
    try {
      return decoder.decode(bytes);
    } catch {
      return decodeWindows1252Bytes(bytes);
    }
  }

  function detectTextEncoding(textInput) {
    const text = encodingTextValue(textInput);
    if (text.length > ENCODING_TEXT_LIMIT) {
      return {
        encoding: "utf-8",
        bom: false,
        confidence: "fallback",
        ok: false,
        reason: "text-limit"
      };
    }
    const code0 = text.charCodeAt(0);
    const code1 = text.charCodeAt(1);
    const code2 = text.charCodeAt(2);
    if (code0 === 0x00FF && code1 === 0x00FE) {
      return { encoding: "utf-16le", bom: true, confidence: "bom" };
    }
    if (code0 === 0x00FE && code1 === 0x00FF) {
      return { encoding: "utf-16be", bom: true, confidence: "bom" };
    }
    if ((code0 === 0x00EF && code1 === 0x00BB && code2 === 0x00BF) ||
        code0 === 0xFEFF) {
      return { encoding: "utf-8-bom", bom: true, confidence: "bom" };
    }
    if (isStrictUtf8Text(text)) {
      return { encoding: "utf-8", bom: false, confidence: "strict" };
    }

    const sampleLength = Math.min(4096, text.length);
    if (sampleLength >= 2 && sampleLength % 2 === 0) {
      let byteSample = true;
      let evenZeros = 0;
      let oddZeros = 0;
      for (let index = 0; index < sampleLength; index += 1) {
        const code = text.charCodeAt(index);
        if (code > 0xFF) {
          byteSample = false;
          break;
        }
        if (code === 0) {
          if (index % 2 === 0) evenZeros += 1;
          else oddZeros += 1;
        }
      }
      if (byteSample) {
        const pairCount = sampleLength / 2;
        const minimum = Math.max(1, Math.ceil(pairCount * 0.25));
        if (oddZeros >= minimum && oddZeros >= evenZeros * 2) {
          return { encoding: "utf-16le", bom: false, confidence: "heuristic" };
        }
        if (evenZeros >= minimum && evenZeros >= oddZeros * 2) {
          return { encoding: "utf-16be", bom: false, confidence: "heuristic" };
        }
      }
    }
    if (text.length) {
      const bytes = new Uint8Array(text.length);
      let byteInput = true;
      for (let index = 0; index < text.length; index += 1) {
        const code = text.charCodeAt(index);
        if (code > 0xFF) {
          byteInput = false;
          break;
        }
        bytes[index] = code;
      }
      if (byteInput) {
        const decoder = createGb18030Decoder(true);
        if (decoder) {
          try {
            const decoded = decoder.decode(bytes);
            if (GB18030_CJK_PATTERN.test(decoded)) {
              return {
                encoding: "gb18030",
                bom: false,
                confidence: "heuristic"
              };
            }
          } catch {}
        }
        for (const definition of CJK_MULTIBYTE_ENCODINGS) {
          const cjkDecoder = createLabeledTextDecoder(
            definition.label,
            true
          );
          if (!cjkDecoder) continue;
          try {
            const decoded = cjkDecoder.decode(bytes);
            if (CJK_MULTIBYTE_DETECT_PATTERN.test(decoded)) {
              return {
                encoding: definition.id,
                bom: false,
                confidence: "heuristic"
              };
            }
          } catch {}
        }
      }
    }
    return {
      encoding: "windows-1252",
      bom: false,
      confidence: "fallback"
    };
  }

  function normalizeEncodingBytes(bytesInput) {
    if (bytesInput instanceof Uint8Array ||
        Object.prototype.toString.call(bytesInput) === "[object Uint8Array]") {
      return bytesInput;
    }
    if (!Array.isArray(bytesInput)) {
      throw new TypeError("INVALID_BYTES");
    }
    const bytes = new Uint8Array(bytesInput.length);
    for (let index = 0; index < bytesInput.length; index += 1) {
      const value = bytesInput[index];
      if (!Number.isInteger(value) || value < 0 || value > 255) {
        throw new TypeError("INVALID_BYTES");
      }
      bytes[index] = value;
    }
    return bytes;
  }

  function base64CharValue(char) {
    if (typeof char !== "string" || char.length !== 1) return -1;
    const code = char.charCodeAt(0);
    if (code >= 65 && code <= 90) return code - 65;
    if (code >= 97 && code <= 122) return code - 71;
    if (code >= 48 && code <= 57) return code + 4;
    if (code === 43) return 62;
    if (code === 47) return 63;
    return -1;
  }

  function invalidBase64() {
    return new TypeError("INVALID_BASE64");
  }

  function base64ToBytes(base64Input) {
    if (typeof base64Input !== "string" ||
        base64Input.length % 4 !== 0 ||
        /[^\x41-\x5a\x61-\x7a\x30-\x39+/=]/.test(base64Input)) {
      throw invalidBase64();
    }
    if (!base64Input.length) return new Uint8Array(0);
    let padding = 0;
    if (base64Input.endsWith("==")) padding = 2;
    else if (base64Input.endsWith("=")) padding = 1;
    const dataLength = base64Input.length - padding;
    if (dataLength < 2) throw invalidBase64();
    for (let index = 0; index < dataLength; index += 1) {
      if (base64CharValue(base64Input[index]) < 0) throw invalidBase64();
    }
    for (let index = dataLength; index < base64Input.length; index += 1) {
      if (base64Input[index] !== "=") throw invalidBase64();
    }
    if (padding === 2 &&
        (base64CharValue(base64Input[dataLength - 1]) & 0x0F) !== 0) {
      throw invalidBase64();
    }
    if (padding === 1 &&
        (base64CharValue(base64Input[dataLength - 1]) & 0x03) !== 0) {
      throw invalidBase64();
    }
    const output = new Uint8Array((base64Input.length / 4) * 3 - padding);
    let outputIndex = 0;
    for (let index = 0; index < base64Input.length; index += 4) {
      const value0 = base64CharValue(base64Input[index]);
      const value1 = base64CharValue(base64Input[index + 1]);
      const has2 = base64Input[index + 2] !== "=";
      const has3 = base64Input[index + 3] !== "=";
      const value2 = has2 ? base64CharValue(base64Input[index + 2]) : 0;
      const value3 = has3 ? base64CharValue(base64Input[index + 3]) : 0;
      output[outputIndex++] = (value0 << 2) | (value1 >> 4);
      if (has2) {
        output[outputIndex++] = ((value1 & 0x0F) << 4) | (value2 >> 2);
      }
      if (has3) output[outputIndex++] = ((value2 & 0x03) << 6) | value3;
    }
    return output;
  }

  function bytesToBase64(bytesInput) {
    const bytes = normalizeEncodingBytes(bytesInput);
    if (!bytes.length) return "";
    const parts = [];
    let chunk = "";
    for (let index = 0; index < bytes.length; index += 3) {
      const byte0 = bytes[index];
      const has1 = index + 1 < bytes.length;
      const has2 = index + 2 < bytes.length;
      const byte1 = has1 ? bytes[index + 1] : 0;
      const byte2 = has2 ? bytes[index + 2] : 0;
      chunk += BASE64_ALPHABET[byte0 >> 2];
      chunk += BASE64_ALPHABET[((byte0 & 0x03) << 4) | (byte1 >> 4)];
      chunk += has1
        ? BASE64_ALPHABET[((byte1 & 0x0F) << 2) | (byte2 >> 6)]
        : "=";
      chunk += has2 ? BASE64_ALPHABET[byte2 & 0x3F] : "=";
      if (chunk.length >= 8192) {
        parts.push(chunk);
        chunk = "";
      }
    }
    if (chunk) parts.push(chunk);
    return parts.join("");
  }

  function decodeUtf8Bytes(bytes, start) {
    const parts = [];
    let part = "";
    const push = (value) => {
      part += value;
      if (part.length >= 8192) {
        parts.push(part);
        part = "";
      }
    };
    let index = start;
    while (index < bytes.length) {
      const byte0 = bytes[index];
      if (byte0 <= 0x7F) {
        push(String.fromCharCode(byte0));
        index += 1;
        continue;
      }
      if (byte0 >= 0xC2 && byte0 <= 0xDF) {
        const byte1 = index + 1 < bytes.length ? bytes[index + 1] : -1;
        if (byte1 >= 0x80 && byte1 <= 0xBF) {
          push(String.fromCharCode(((byte0 & 0x1F) << 6) | (byte1 & 0x3F)));
          index += 2;
        } else {
          push("\uFFFD");
          index += 1;
        }
        continue;
      }
      if (byte0 >= 0xE0 && byte0 <= 0xEF) {
        const byte1 = index + 1 < bytes.length ? bytes[index + 1] : -1;
        const secondMin = byte0 === 0xE0 ? 0xA0 : 0x80;
        const secondMax = byte0 === 0xED ? 0x9F : 0xBF;
        if (byte1 >= secondMin && byte1 <= secondMax) {
          const byte2 = index + 2 < bytes.length ? bytes[index + 2] : -1;
          if (byte2 >= 0x80 && byte2 <= 0xBF) {
            const codePoint =
              ((byte0 & 0x0F) << 12) |
              ((byte1 & 0x3F) << 6) |
              (byte2 & 0x3F);
            push(codePoint === 0xFFFE || codePoint === 0xFFFF
              ? "\uFFFD"
              : String.fromCharCode(codePoint));
            index += 3;
          } else {
            push("\uFFFD");
            index += 2;
          }
        } else {
          push("\uFFFD");
          index += 1;
        }
        continue;
      }
      if (byte0 >= 0xF0 && byte0 <= 0xF4) {
        const byte1 = index + 1 < bytes.length ? bytes[index + 1] : -1;
        const secondMin = byte0 === 0xF0 ? 0x90 : 0x80;
        const secondMax = byte0 === 0xF4 ? 0x8F : 0xBF;
        if (byte1 >= secondMin && byte1 <= secondMax) {
          const byte2 = index + 2 < bytes.length ? bytes[index + 2] : -1;
          if (byte2 >= 0x80 && byte2 <= 0xBF) {
            const byte3 = index + 3 < bytes.length ? bytes[index + 3] : -1;
            if (byte3 >= 0x80 && byte3 <= 0xBF) {
              const codePoint =
                ((byte0 & 0x07) << 18) |
                ((byte1 & 0x3F) << 12) |
                ((byte2 & 0x3F) << 6) |
                (byte3 & 0x3F);
              const offset = codePoint - 0x10000;
              push(String.fromCharCode(
                0xD800 + (offset >> 10),
                0xDC00 + (offset & 0x3FF)
              ));
              index += 4;
            } else {
              push("\uFFFD");
              index += 3;
            }
          } else {
            push("\uFFFD");
            index += 2;
          }
        } else {
          push("\uFFFD");
          index += 1;
        }
        continue;
      }
      push("\uFFFD");
      index += 1;
    }
    if (part) parts.push(part);
    return parts.join("");
  }

  function decodeUtf16Bytes(bytes, littleEndian) {
    let start = 0;
    if (bytes.length >= 2) {
      if (littleEndian && bytes[0] === 0xFF && bytes[1] === 0xFE) start = 2;
      if (!littleEndian && bytes[0] === 0xFE && bytes[1] === 0xFF) start = 2;
    }
    const parts = [];
    let part = "";
    const push = (value) => {
      part += value;
      if (part.length >= 8192) {
        parts.push(part);
        part = "";
      }
    };
    const readUnit = (offset) => littleEndian
      ? bytes[offset] | (bytes[offset + 1] << 8)
      : (bytes[offset] << 8) | bytes[offset + 1];
    let index = start;
    while (index + 1 < bytes.length) {
      const unit = readUnit(index);
      if (unit >= 0xD800 && unit <= 0xDBFF) {
        if (index + 3 < bytes.length) {
          const next = readUnit(index + 2);
          if (next >= 0xDC00 && next <= 0xDFFF) {
            push(String.fromCharCode(unit, next));
            index += 4;
            continue;
          }
        }
        push("\uFFFD");
        index += 2;
        continue;
      }
      if (unit >= 0xDC00 && unit <= 0xDFFF) {
        push("\uFFFD");
      } else {
        push(String.fromCharCode(unit));
      }
      index += 2;
    }
    if (index < bytes.length) push("\uFFFD");
    if (part) parts.push(part);
    return parts.join("");
  }

  function decodeWindows1252Bytes(bytes) {
    const parts = [];
    let part = "";
    for (let index = 0; index < bytes.length; index += 1) {
      const byte = bytes[index];
      let value;
      if (byte >= 0x80 && byte <= 0x9F) {
        value = CP1252_HIGH_CHARS[byte - 0x80] ?? "\uFFFD";
      } else {
        value = String.fromCharCode(byte);
      }
      part += value;
      if (part.length >= 8192) {
        parts.push(part);
        part = "";
      }
    }
    if (part) parts.push(part);
    return parts.join("");
  }

  function decodeTextBytes(bytesInput, encodingInput) {
    const raw = bytesInput;
    let bytes;
    if ((raw instanceof Uint8Array ||
        Object.prototype.toString.call(raw) === "[object Uint8Array]") &&
        raw.length > ENCODING_TEXT_LIMIT) {
      return "";
    }
    if (Array.isArray(raw) && raw.length > ENCODING_TEXT_LIMIT) return "";
    bytes = normalizeEncodingBytes(raw);
    const encoding = normalizeTextEncoding(encodingInput);
    if (encoding === "utf-16le") return decodeUtf16Bytes(bytes, true);
    if (encoding === "utf-16be") return decodeUtf16Bytes(bytes, false);
    if (encoding === "windows-1252") return decodeWindows1252Bytes(bytes);
    if (encoding === "gb18030") return decodeGb18030Bytes(bytes);
    if (CJK_MULTIBYTE_BY_ID[encoding]) {
      return decodeCjkMultibyteBytes(bytes, CJK_MULTIBYTE_BY_ID[encoding]);
    }
    let start = 0;
    if (encoding === "utf-8-bom" &&
        bytes.length >= 3 &&
        bytes[0] === 0xEF &&
        bytes[1] === 0xBB &&
        bytes[2] === 0xBF) {
      start = 3;
    }
    return decodeUtf8Bytes(bytes, start);
  }

  function utf8ByteLengthForText(text) {
    let bytes = 0;
    for (let index = 0; index < text.length; index += 1) {
      const code = text.charCodeAt(index);
      if (code <= 0x7F) {
        bytes += 1;
      } else if (code <= 0x7FF) {
        bytes += 2;
      } else if (code >= 0xD800 && code <= 0xDBFF &&
          index + 1 < text.length &&
          text.charCodeAt(index + 1) >= 0xDC00 &&
          text.charCodeAt(index + 1) <= 0xDFFF) {
        bytes += 4;
        index += 1;
      } else {
        bytes += 3;
      }
    }
    return bytes;
  }

  function encodeUtf8Bytes(text, bom) {
    const bodyLength = utf8ByteLengthForText(text);
    const output = new Uint8Array(bodyLength + (bom ? 3 : 0));
    let offset = 0;
    if (bom) {
      output[offset++] = 0xEF;
      output[offset++] = 0xBB;
      output[offset++] = 0xBF;
    }
    for (let index = 0; index < text.length; index += 1) {
      const code = text.charCodeAt(index);
      if (code <= 0x7F) {
        output[offset++] = code;
      } else if (code <= 0x7FF) {
        output[offset++] = 0xC0 | (code >> 6);
        output[offset++] = 0x80 | (code & 0x3F);
      } else if (code >= 0xD800 && code <= 0xDBFF &&
          index + 1 < text.length &&
          text.charCodeAt(index + 1) >= 0xDC00 &&
          text.charCodeAt(index + 1) <= 0xDFFF) {
        const next = text.charCodeAt(index + 1);
        const codePoint = 0x10000 + ((code - 0xD800) << 10) + (next - 0xDC00);
        output[offset++] = 0xF0 | (codePoint >> 18);
        output[offset++] = 0x80 | ((codePoint >> 12) & 0x3F);
        output[offset++] = 0x80 | ((codePoint >> 6) & 0x3F);
        output[offset++] = 0x80 | (codePoint & 0x3F);
        index += 1;
      } else if (code >= 0xD800 && code <= 0xDFFF) {
        output[offset++] = 0xEF;
        output[offset++] = 0xBF;
        output[offset++] = 0xBD;
      } else {
        output[offset++] = 0xE0 | (code >> 12);
        output[offset++] = 0x80 | ((code >> 6) & 0x3F);
        output[offset++] = 0x80 | (code & 0x3F);
      }
    }
    return output;
  }

  function encodeUtf16Bytes(text, littleEndian) {
    let unitCount = 0;
    for (let index = 0; index < text.length; index += 1) {
      const code = text.charCodeAt(index);
      if (code >= 0xD800 && code <= 0xDBFF &&
          index + 1 < text.length &&
          text.charCodeAt(index + 1) >= 0xDC00 &&
          text.charCodeAt(index + 1) <= 0xDFFF) {
        unitCount += 2;
        index += 1;
      } else {
        unitCount += 1;
      }
    }
    const output = new Uint8Array(2 + unitCount * 2);
    let offset = 0;
    output[offset++] = littleEndian ? 0xFF : 0xFE;
    output[offset++] = littleEndian ? 0xFE : 0xFF;
    const writeUnit = (unit) => {
      if (littleEndian) {
        output[offset++] = unit & 0xFF;
        output[offset++] = unit >> 8;
      } else {
        output[offset++] = unit >> 8;
        output[offset++] = unit & 0xFF;
      }
    };
    for (let index = 0; index < text.length; index += 1) {
      const code = text.charCodeAt(index);
      if (code >= 0xD800 && code <= 0xDBFF) {
        const next = text.charCodeAt(index + 1);
        if (next >= 0xDC00 && next <= 0xDFFF) {
          writeUnit(code);
          writeUnit(next);
          index += 1;
        } else {
          writeUnit(0xFFFD);
        }
      } else if (code >= 0xDC00 && code <= 0xDFFF) {
        writeUnit(0xFFFD);
      } else {
        writeUnit(code);
      }
    }
    return output;
  }

  function windows1252ByteForCodePoint(codePoint) {
    if (codePoint <= 0x7F || (codePoint >= 0xA0 && codePoint <= 0xFF)) {
      return codePoint;
    }
    return CP1252_REVERSE_MAP.get(codePoint) ?? 0x3F;
  }

  function encodeWindows1252Bytes(text) {
    let length = 0;
    for (let index = 0; index < text.length;) {
      const codePoint = text.codePointAt(index);
      length += 1;
      index += codePoint > 0xFFFF ? 2 : 1;
    }
    const output = new Uint8Array(length);
    let offset = 0;
    for (let index = 0; index < text.length;) {
      const codePoint = text.codePointAt(index);
      output[offset++] = windows1252ByteForCodePoint(codePoint);
      index += codePoint > 0xFFFF ? 2 : 1;
    }
    return output;
  }

  function encodeTextBytes(textInput, encodingInput) {
    const text = encodingTextValue(textInput);
    const encoding = normalizeTextEncoding(encodingInput);
    if (text.length > ENCODING_TEXT_LIMIT) return new Uint8Array(0);
    if (encoding === "utf-8-bom") return encodeUtf8Bytes(text, true);
    if (encoding === "utf-16le") return encodeUtf16Bytes(text, true);
    if (encoding === "utf-16be") return encodeUtf16Bytes(text, false);
    if (encoding === "windows-1252") return encodeWindows1252Bytes(text);
    if (encoding === "gb18030") return encodeGb18030Bytes(text);
    if (CJK_MULTIBYTE_BY_ID[encoding]) {
      return encodeCjkMultibyteBytes(text, CJK_MULTIBYTE_BY_ID[encoding]);
    }
    return encodeUtf8Bytes(text, false);
  }

  function encodeTextForTransport(textInput, encodingInput) {
    const text = encodingTextValue(textInput);
    const encoding = normalizeTextEncoding(encodingInput);
    if (text.length > ENCODING_TEXT_LIMIT) {
      return {
        bytes: new Uint8Array(0),
        base64: "",
        encoding,
        ok: false,
        reason: "text-limit",
        text
      };
    }
    const bytes = encodeTextBytes(text, encoding);
    return {
      bytes,
      base64: bytesToBase64(bytes),
      encoding
    };
  }

  function inspectTextEncoding(textInput) {
    const text = encodingTextValue(textInput);
    if (text.length > ENCODING_TEXT_LIMIT) {
      const fallback = detectTextEncoding(text);
      const bom = hasUtf8Bom(text);
      return {
        ok: false,
        reason: "text-limit",
        text,
        hasBom: bom,
        encoding: bom ? "utf-8-bom" : "utf-8",
        newlineStyle: "none",
        label: bom ? "UTF-8 BOM" : "UTF-8",
        detectedEncoding: fallback,
        windows1252: false,
        utf16: false,
        gb18030: false,
        shiftJis: false,
        eucJp: false,
        big5: false
      };
    }
    const bom = hasUtf8Bom(text);
    const detected = detectTextEncoding(text);
    return {
      hasBom: bom,
      encoding: bom ? "utf-8-bom" : "utf-8",
      newlineStyle: detectNewlineStyle(text),
      label: bom ? "UTF-8 BOM" : "UTF-8",
      detectedEncoding: detected,
      windows1252: detected.encoding === "windows-1252",
      utf16: detected.encoding === "utf-16le" ||
        detected.encoding === "utf-16be",
      gb18030: detected.encoding === "gb18030",
      shiftJis: detected.encoding === "shift_jis",
      eucJp: detected.encoding === "euc-jp",
      big5: detected.encoding === "big5"
    };
  }

  function normalizeFindHistoryLimit(limit) {
    if (limit === undefined || limit === null || limit === "") {
      return MAX_FIND_HISTORY;
    }
    let numeric;
    try {
      numeric = Number(limit);
    } catch {
      return MAX_FIND_HISTORY;
    }
    if (!Number.isFinite(numeric)) return MAX_FIND_HISTORY;
    return Math.max(0, Math.min(MAX_FIND_HISTORY, Math.trunc(numeric)));
  }

  function normalizeFindQuery(queryInput) {
    if (typeof queryInput !== "string") return "";
    let query = queryInput
      .trim()
      .replace(FIND_QUERY_CONTROL_PATTERN, "")
      .trim();
    if (query.length > MAX_FIND_QUERY_CHARS) {
      query = query.slice(0, MAX_FIND_QUERY_CHARS);
      const last = query.charCodeAt(query.length - 1);
      if (last >= 0xD800 && last <= 0xDBFF) query = query.slice(0, -1);
      query = query.trimEnd();
    }
    return query;
  }

  function normalizeFindTimestamp(value) {
    let numeric;
    try {
      numeric = Number(value);
    } catch {
      return 0;
    }
    return Number.isFinite(numeric) && numeric >= 0 ? numeric : 0;
  }

  function normalizeFindHistory(input, limit = MAX_FIND_HISTORY) {
    if (!Array.isArray(input)) return [];
    const maxItems = normalizeFindHistoryLimit(limit);
    const byQuery = new Map();
    input.forEach((item, index) => {
      let rawQuery;
      let rawAt = 0;
      if (typeof item === "string") {
        rawQuery = item;
      } else if (item && typeof item === "object" && !Array.isArray(item)) {
        if (typeof item.query !== "string") return;
        rawQuery = item.query;
        rawAt = item.at;
      } else {
        return;
      }
      const query = normalizeFindQuery(rawQuery);
      if (!query) return;
      const at = normalizeFindTimestamp(rawAt);
      const existing = byQuery.get(query);
      if (!existing || at > existing.at) {
        byQuery.set(query, { query, at, order: index });
      }
    });
    return [...byQuery.values()]
      .sort((left, right) => right.at - left.at || left.order - right.order)
      .slice(0, maxItems)
      .map((entry) => ({ query: entry.query, at: entry.at }));
  }

  function recordFindQuery(history, query, at = Date.now()) {
    const normalized = normalizeFindQuery(query);
    const source = Array.isArray(history) ? history : [];
    if (!normalized) {
      return normalizeFindHistory(source, MAX_FIND_HISTORY)
        .map((entry) => ({ ...entry }));
    }
    return normalizeFindHistory(
      [{
        query: normalized,
        at: normalizeFindTimestamp(at)
      }, ...source],
      MAX_FIND_HISTORY
    ).map((entry) => ({ ...entry }));
  }

  function findHistoryQuery(history, query) {
    const normalized = normalizeFindQuery(query);
    if (!normalized) return null;
    return normalizeFindHistory(history, MAX_FIND_HISTORY)
      .find((entry) => entry.query === normalized) || null;
  }

  function extractOutline(textInput, languageOrPathInput, options = {}) {
    const text = String(textInput ?? "");
    const fileOrLanguage = String(languageOrPathInput || options.language || "");
    const language = HIGHLIGHT_DEFINITIONS[fileOrLanguage]
      ? fileOrLanguage
      : detectLanguage(fileOrLanguage);
    const lines = text.split(/\r\n?|\n/);
    const entries = [];
    const push = (lineIndex, column, kind, label, level = 0) => {
      const clean = String(label || "").trim().slice(0, 160);
      if (!clean) return;
      entries.push({
        line: lineIndex + 1,
        column,
        kind,
        label: clean,
        level
      });
    };

    if (language === "markdown") {
      let fence = "";
      lines.forEach((line, index) => {
        const fenceMatch = line.match(/^\s*(```+|~~~+)/);
        if (fenceMatch) {
          const marker = fenceMatch[1];
          if (!fence) fence = marker[0].repeat(Math.min(3, marker.length));
          else if (marker.startsWith(fence)) fence = "";
          return;
        }
        if (fence) return;
        const heading = line.match(/^(#{1,6})\s+(.+?)\s*#*\s*$/);
        if (heading) {
          push(index, 1, "heading", heading[2], heading[1].length);
        }
      });
      return entries.slice(0, 500);
    }

    lines.forEach((line, index) => {
      if (language === "javascript" || language === "typescript") {
        let match = line.match(/^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s+([A-Za-z_$][\w$]*)/);
        if (match) {
          push(index, line.indexOf(match[1]) + 1, "function", match[1]);
          return;
        }
        match = line.match(/^\s*(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)/);
        if (match) {
          push(index, line.indexOf(match[1]) + 1, "class", match[1]);
          return;
        }
        match = line.match(/^\s*(?:export\s+)?(?:interface|type|enum)\s+([A-Za-z_$][\w$]*)/);
        if (match) {
          push(index, line.indexOf(match[1]) + 1, "type", match[1]);
          return;
        }
        match = line.match(/^\s*(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*=\s*(?:async\s*)?(?:\([^)]*\)|[A-Za-z_$][\w$]*)\s*=>/);
        if (match) {
          push(index, line.indexOf(match[1]) + 1, "function", match[1]);
          return;
        }
        match = line.match(/^\s*(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*=\s*(?:async\s+)?function\b/);
        if (match) {
          push(index, line.indexOf(match[1]) + 1, "function", match[1]);
        }
        return;
      }
      if (language === "python") {
        let match = line.match(/^(\s*)(?:async\s+)?def\s+([A-Za-z_]\w*)\s*\(/);
        if (match) {
          push(index, match[1].length + 1, "function", match[2], Math.floor(match[1].length / 4));
          return;
        }
        match = line.match(/^(\s*)class\s+([A-Za-z_]\w*)/);
        if (match) {
          push(index, match[1].length + 1, "class", match[2], Math.floor(match[1].length / 4));
        }
        return;
      }
      if (language === "shell") {
        const match = line.match(/^\s*(?:function\s+)?([A-Za-z_][A-Za-z0-9_-]*)\s*\(\s*\)\s*\{?/);
        if (match) push(index, line.indexOf(match[1]) + 1, "function", match[1]);
      }
    });
    return entries.slice(0, 500);
  }

  const EDIT_TEXT_MAX_BYTES = 2 * 1024 * 1024;
  const BRACKET_PAIRS = Object.freeze({
    "(": ")",
    "[": "]",
    "{": "}"
  });
  const BRACKET_OPENERS = Object.freeze({
    ")": "(",
    "]": "[",
    "}": "{"
  });

  function textByteLength(value) {
    const text = String(value ?? "");
    if (typeof TextEncoder === "function") {
      return new TextEncoder().encode(text).length;
    }
    let bytes = 0;
    for (let index = 0; index < text.length; index += 1) {
      const code = text.charCodeAt(index);
      if (code <= 0x7f) bytes += 1;
      else if (code <= 0x7ff) bytes += 2;
      else if (code >= 0xd800 && code <= 0xdbff &&
          index + 1 < text.length &&
          text.charCodeAt(index + 1) >= 0xdc00 &&
          text.charCodeAt(index + 1) <= 0xdfff) {
        bytes += 4;
        index += 1;
      } else bytes += 3;
    }
    return bytes;
  }

  function resolveEditLanguage(languageInput, options = {}) {
    const raw = String(
      languageInput || options.language || options.path || ""
    ).trim().toLowerCase();
    if (LANGUAGE_LABELS[raw]) return raw;
    const detected = detectLanguage(raw);
    return LANGUAGE_LABELS[detected] ? detected : "plain";
  }

  function bracketLanguageFeatures(language) {
    const features = {
      quotes: ["'", "\""],
      lineComments: [],
      blockComments: []
    };
    if (["javascript", "typescript", "json", "css"].includes(language)) {
      features.quotes.push("`");
      features.lineComments.push("//");
      features.blockComments.push(["/*", "*/"]);
    }
    if (language === "sql") features.lineComments.push("--");
    if (["python", "shell", "yaml", "ini", "dockerfile"].includes(language)) {
      features.lineComments.push("#");
    }
    if (["html", "markdown"].includes(language)) {
      features.blockComments.push(["<!--", "-->"]);
    }
    if (["python"].includes(language)) {
      features.blockComments.push(["'''", "'''"], ["\"\"\"", "\"\"\""]);
    }
    return features;
  }

  function bracketLineColumn(text, index) {
    let line = 1;
    let lineStart = 0;
    for (let cursor = 0; cursor < index && cursor < text.length; cursor += 1) {
      if (text.charCodeAt(cursor) === 10) {
        line += 1;
        lineStart = cursor + 1;
      }
    }
    return { line, column: index - lineStart + 1 };
  }

  function findMatchingBracket(textInput, offsetInput, options = {}) {
    const text = String(textInput ?? "");
    const offset = clampInt(offsetInput, 0, text.length, 0);
    const language = resolveEditLanguage(options.language, options);
    const candidateOffsets = [];
    if (offset > 0) candidateOffsets.push(offset - 1);
    if (offset < text.length) candidateOffsets.push(offset);
    let bracketIndex = -1;
    let isOpening = false;
    for (const candidate of candidateOffsets) {
      const char = text[candidate];
      if (BRACKET_PAIRS[char] || BRACKET_OPENERS[char]) {
        bracketIndex = candidate;
        isOpening = Boolean(BRACKET_PAIRS[char]);
        break;
      }
    }
    if (bracketIndex < 0) {
      return {
        ok: true,
        matched: false,
        bracketIndex: -1,
        opener: "",
        closer: "",
        openIndex: -1,
        closeIndex: -1,
        line: 0,
        column: 0,
        scanLimitHit: false
      };
    }
    const features = bracketLanguageFeatures(language);
    const maxScan = 200000;
    const scanForward = (start, end, visit) => {
      let quote = "";
      let blockClose = "";
      let lineComment = "";
      let limitHit = false;
      for (let index = start; index < end; index += 1) {
        if (lineComment) {
          if (text[index] === "\n" || text[index] === "\r") lineComment = "";
          limitHit = false;
          continue;
        }
        if (blockClose) {
          if (text.startsWith(blockClose, index)) {
            index += blockClose.length - 1;
            blockClose = "";
          }
          continue;
        }
        if (quote) {
          if (text[index] === "\\" && index + 1 < end) {
            index += 1;
            continue;
          }
          if (text[index] === quote) quote = "";
          continue;
        }
        const block = features.blockComments.find(([open]) =>
          text.startsWith(open, index)
        );
        if (block) {
          blockClose = block[1];
          index += block[0].length - 1;
          continue;
        }
        const comment = features.lineComments.find((token) =>
          text.startsWith(token, index)
        );
        if (comment) {
          lineComment = comment;
          index += comment.length - 1;
          continue;
        }
        if (features.quotes.includes(text[index])) {
          quote = text[index];
          continue;
        }
        const stop = visit(index, text[index]);
        if (stop) return stop;
      }
      return { limitHit };
    };
    if (isOpening) {
      const opener = text[bracketIndex];
      const closer = BRACKET_PAIRS[opener];
      let depth = 1;
      const end = Math.min(text.length, bracketIndex + maxScan);
      let matchedAt = -1;
      const result = scanForward(bracketIndex + 1, end, (index, char) => {
        if (char === opener) depth += 1;
        else if (char === closer) {
          depth -= 1;
          if (depth === 0) {
            matchedAt = index;
            return { matchedAt };
          }
        }
        return null;
      });
      const matched = matchedAt >= 0;
      const position = bracketLineColumn(text, bracketIndex);
      return {
        ok: true,
        matched,
        bracketIndex,
        opener,
        closer,
        openIndex: bracketIndex,
        closeIndex: matchedAt,
        line: position.line,
        column: position.column,
        scanLimitHit: !matched && end < text.length
      };
    }
    const closer = text[bracketIndex];
    const opener = BRACKET_OPENERS[closer];
    const start = Math.max(0, bracketIndex - maxScan);
    const openStack = [];
    const result = scanForward(start, bracketIndex + 1, (index, char) => {
      if (BRACKET_PAIRS[char]) {
        openStack.push({ index, char });
      } else if (BRACKET_OPENERS[char]) {
        for (let cursor = openStack.length - 1; cursor >= 0; cursor -= 1) {
          if (openStack[cursor].char === BRACKET_OPENERS[char]) {
            const opened = openStack[cursor];
            openStack.length = cursor;
            if (index === bracketIndex && char === closer) {
              return { openerIndex: opened.index };
            }
            break;
          }
        }
      }
      return null;
    });
    const matchedIndex = Number.isInteger(result.openerIndex)
      ? result.openerIndex
      : -1;
    const position = bracketLineColumn(text, bracketIndex);
    return {
      ok: true,
      matched: matchedIndex >= 0,
      bracketIndex,
      opener,
      closer,
      openIndex: matchedIndex,
      closeIndex: bracketIndex,
      line: position.line,
      column: position.column,
      scanLimitHit: matchedIndex < 0 && start > 0
    };
  }

  function createEditLineModel(text) {
    const lines = [];
    let start = 0;
    let index = 0;
    while (index < text.length) {
      const char = text[index];
      if (char === "\r" || char === "\n") {
        let breakText = char;
        if (char === "\r" && text[index + 1] === "\n") {
          breakText = "\r\n";
          index += 2;
        } else {
          index += 1;
        }
        lines.push({
          start,
          contentEnd: index - breakText.length,
          end: index,
          text: text.slice(start, index - breakText.length),
          break: breakText
        });
        start = index;
        continue;
      }
      index += 1;
    }
    lines.push({
      start,
      contentEnd: text.length,
      end: text.length,
      text: text.slice(start),
      break: ""
    });
    return lines;
  }

  function editLineIndexAt(lines, offset, textLength) {
    if (!lines.length) return 0;
    if (offset >= textLength) return lines.length - 1;
    for (let index = 0; index < lines.length; index += 1) {
      if (offset < lines[index].end) return index;
    }
    return lines.length - 1;
  }

  function selectedEditLineRange(lines, start, end, textLength) {
    let first = editLineIndexAt(lines, start, textLength);
    let last = editLineIndexAt(lines, end, textLength);
    if (end > start &&
        last > first &&
        end === lines[last].start) {
      last -= 1;
    }
    return { first, last };
  }

  function editFallback(text, start, end, limit = "") {
    return {
      ok: true,
      changed: false,
      fallback: true,
      limit,
      text,
      selectionStart: start,
      selectionEnd: end
    };
  }

  function normalizeEditSelection(text, startInput, endInput) {
    const startRaw = clampInt(startInput, 0, text.length, 0);
    const endRaw = clampInt(endInput, 0, text.length, startRaw);
    return startRaw <= endRaw
      ? { start: startRaw, end: endRaw }
      : { start: endRaw, end: startRaw };
  }

  function buildEditedLineResult(text, lines, changes, selectionMap) {
    const newText = lines.map((line) => `${line.text}${line.break}`).join("");
    if (textByteLength(newText) > EDIT_TEXT_MAX_BYTES) {
      return null;
    }
    const newLines = createEditLineModel(newText);
    const mapOffset = (offset) => {
      const oldLineIndex = editLineIndexAt(lines, offset, text.length);
      const oldLine = lines[oldLineIndex];
      const newLine = newLines[oldLineIndex] || newLines[newLines.length - 1];
      const column = Math.max(0, offset - oldLine.start);
      const mappedColumn = selectionMap(oldLineIndex, column, oldLine, newLine);
      const newStart = newLine.start;
      const maxColumn = newLine.end - newLine.start;
      return Math.max(newStart, Math.min(newLine.end, newStart + Math.min(maxColumn, mappedColumn)));
    };
    const selectionStart = mapOffset(selectionMap.start);
    const selectionEnd = mapOffset(selectionMap.end);
    return {
      ok: true,
      changed: changes > 0,
      fallback: false,
      limit: "",
      text: newText,
      selectionStart,
      selectionEnd
    };
  }

  function commentTokenForLanguage(language) {
    if (language === "sql") {
      return { prefix: "--", suffix: "" };
    }
    if (language === "css") {
      return { prefix: "/*", suffix: "*/" };
    }
    if (language === "html") {
      return { prefix: "<!--", suffix: "-->" };
    }
    if (["python", "shell", "yaml", "ini", "dockerfile", "markdown"].includes(language)) {
      return { prefix: "#", suffix: "" };
    }
    return { prefix: "//", suffix: "" };
  }

  function toggleLineComment(textInput, startInput, endInput, languageInput = "") {
    const text = String(textInput ?? "");
    const selection = normalizeEditSelection(text, startInput, endInput);
    if (textByteLength(text) > EDIT_TEXT_MAX_BYTES) {
      return editFallback(text, selection.start, selection.end, "text-bytes");
    }
    const language = resolveEditLanguage(languageInput);
    const token = commentTokenForLanguage(language);
    const lines = createEditLineModel(text);
    const range = selectedEditLineRange(lines, selection.start, selection.end, text.length);
    const activeIndexes = [];
    for (let index = range.first; index <= range.last; index += 1) {
      if (lines[index]?.text.trim()) activeIndexes.push(index);
    }
    if (!activeIndexes.length) {
      return {
        ok: true,
        changed: false,
        fallback: false,
        limit: "",
        text,
        selectionStart: selection.start,
        selectionEnd: selection.end,
        action: "none"
      };
    }
    const isCommented = (value) => {
      const trimmedStart = value.replace(/^[ \t]*/, "");
      if (!trimmedStart.startsWith(token.prefix)) return false;
      if (!token.suffix) return true;
      return trimmedStart.trimEnd().endsWith(token.suffix);
    };
    const uncomment = activeIndexes.every((index) => isCommented(lines[index].text));
    const prefixesRemoved = new Map();
    const suffixRemoved = new Map();
    const prefixesAdded = new Map();
    const suffixesAdded = new Map();
    let changed = 0;
    for (const index of activeIndexes) {
      const line = lines[index];
      const oldText = line.text;
      const indentMatch = oldText.match(/^[ \t]*/);
      const indent = indentMatch ? indentMatch[0] : "";
      if (uncomment) {
        let rest = oldText.slice(indent.length);
        let removeStart = indent.length;
        let removeLength = token.prefix.length;
        rest = rest.slice(token.prefix.length);
        if (rest.startsWith(" ")) {
          rest = rest.slice(1);
          removeLength += 1;
        }
        let suffixTrim = 0;
        if (token.suffix) {
          const trimmedEnd = rest.replace(/[ \t]+$/, "");
          const suffixIndex = trimmedEnd.lastIndexOf(token.suffix);
          if (suffixIndex >= 0 &&
              suffixIndex + token.suffix.length === trimmedEnd.length) {
            const beforeNode = trimmedEnd.slice(0, suffixIndex).replace(/[ \t]+$/, "");
            const spacesBefore = trimmedEnd.slice(beforeNode.length, suffixIndex).length;
            rest = beforeNode + trimmedEnd.slice(suffixIndex + token.suffix.length);
            suffixTrim = spacesBefore + token.suffix.length;
            suffixRemoved.set(index, suffixTrim);
          }
        }
        line.text = `${indent}${rest}`;
        prefixesRemoved.set(index, { at: removeStart, length: removeLength });
        changed += 1;
      } else {
        const prefixText = `${token.prefix} `;
        const suffixText = token.suffix ? ` ${token.suffix}` : "";
        line.text = `${indent}${prefixText}${oldText.slice(indent.length)}${suffixText}`;
        prefixesAdded.set(index, { at: indent.length, length: prefixText.length });
        if (suffixText) suffixesAdded.set(index, suffixText.length);
        changed += 1;
      }
    }
    const result = buildEditedLineResult(text, lines, changed, Object.assign(
      (index, column, oldLine) => {
        if (prefixesAdded.has(index)) {
          const info = prefixesAdded.get(index);
          let nextColumn = column + (column >= info.at ? info.length : 0);
          if (suffixesAdded.has(index) &&
              column >= oldLine.text.length) {
            nextColumn += suffixesAdded.get(index);
          }
          return nextColumn;
        }
        if (prefixesRemoved.has(index)) {
          const info = prefixesRemoved.get(index);
          if (column <= info.at) return column;
          if (column < info.at + info.length) return info.at;
          return column - info.length;
        }
        return column;
      },
      {
        start: selection.start,
        end: selection.end
      }
    ));
    if (!result || result.fallback) {
      return editFallback(text, selection.start, selection.end, "output-bytes");
    }
    return { ...result, action: uncomment ? "uncomment" : "comment" };
  }

  function indentLines(textInput, startInput, endInput, options = {}) {
    const text = String(textInput ?? "");
    const selection = normalizeEditSelection(text, startInput, endInput);
    if (textByteLength(text) > EDIT_TEXT_MAX_BYTES) {
      return editFallback(text, selection.start, selection.end, "text-bytes");
    }
    const direction = options.direction === "outdent" ? "outdent" : "indent";
    const indentText = String(options.indentText ?? "  ")
      .replace(/[^\t ]/g, "")
      .slice(0, 8) || "  ";
    const lines = createEditLineModel(text);
    const range = selectedEditLineRange(lines, selection.start, selection.end, text.length);
    const shifts = new Map();
    let changed = 0;
    for (let index = range.first; index <= range.last; index += 1) {
      const line = lines[index];
      if (!line || !line.text.length) continue;
      if (direction === "indent") {
        line.text = `${indentText}${line.text}`;
        shifts.set(index, indentText.length);
        changed += 1;
      } else {
        let removed = 0;
        if (line.text.startsWith(indentText)) {
          removed = indentText.length;
        } else {
          const match = line.text.match(/^[ \t]+/);
          if (match) removed = Math.min(match[0].length, indentText.length);
        }
        if (removed > 0) {
          line.text = line.text.slice(removed);
          shifts.set(index, -removed);
          changed += 1;
        }
      }
    }
    if (!changed) {
      return {
        ok: true,
        changed: false,
        fallback: false,
        limit: "",
        text,
        selectionStart: selection.start,
        selectionEnd: selection.end
      };
    }
    const result = buildEditedLineResult(text, lines, changed, Object.assign(
      (index, column) => {
        const shift = shifts.get(index) || 0;
        return Math.max(0, column + shift);
      },
      {
        start: selection.start,
        end: selection.end
      }
    ));
    if (!result || result.fallback) {
      return editFallback(text, selection.start, selection.end, "output-bytes");
    }
    return result;
  }

  function splitRealEditLines(text) {
    const lines = createEditLineModel(text);
    const trailingSentinel = text.length > 0 &&
      lines.length > 1 &&
      lines[lines.length - 1].text === "" &&
      lines[lines.length - 1].break === "" &&
      lines[lines.length - 2].break !== "";
    const realLines = trailingSentinel ? lines.slice(0, -1) : lines.slice();
    return { lines, trailingSentinel, realLines };
  }

  function editRecordsSelectionOffsets(records, first, last) {
    let start = 0;
    for (let index = 0; index < first; index += 1) {
      start += records[index].text.length + records[index].break.length;
    }
    let end = start;
    for (let index = first; index <= last; index += 1) {
      end += records[index].text.length;
      if (index < last) end += records[index].break.length;
    }
    return { start, end };
  }

  function recordText(records) {
    return records.map((line) => `${line.text}${line.break}`).join("");
  }

  function defaultNewlineForLines(realLines) {
    const breakLine = realLines.find((line) => line.break);
    return breakLine ? breakLine.break : "\n";
  }

  function duplicateLines(textInput, startInput, endInput) {
    const text = String(textInput ?? "");
    const selection = normalizeEditSelection(text, startInput, endInput);
    if (textByteLength(text) > EDIT_TEXT_MAX_BYTES) {
      return editFallback(text, selection.start, selection.end, "text-bytes");
    }
    const { lines, realLines, trailingSentinel } = splitRealEditLines(text);
    if (!realLines.length) {
      return {
        ok: true,
        changed: false,
        fallback: false,
        limit: "",
        text,
        selectionStart: selection.start,
        selectionEnd: selection.end
      };
    }
    if (trailingSentinel &&
        selection.start === selection.end &&
        selection.start === text.length) {
      return {
        ok: true,
        changed: false,
        fallback: false,
        limit: "",
        text,
        selectionStart: selection.start,
        selectionEnd: selection.end
      };
    }
    const range = selectedEditLineRange(lines, selection.start, selection.end, text.length);
    const first = Math.max(0, Math.min(realLines.length - 1, range.first));
    const last = Math.max(first, Math.min(realLines.length - 1, range.last));
    const records = realLines.map((line) => ({
      text: line.text,
      break: line.break
    }));
    const copies = records.slice(first, last + 1).map((line) => ({ ...line }));
    if (last === records.length - 1 && !records[last].break) {
      records[last].break = defaultNewlineForLines(realLines);
      copies[copies.length - 1].break = "";
    }
    records.splice(last + 1, 0, ...copies);
    const newText = recordText(records);
    if (textByteLength(newText) > EDIT_TEXT_MAX_BYTES) {
      return editFallback(text, selection.start, selection.end, "output-bytes");
    }
    const copySelection = editRecordsSelectionOffsets(records, last + 1, last + copies.length);
    return {
      ok: true,
      changed: true,
      fallback: false,
      limit: "",
      text: newText,
      selectionStart: copySelection.start,
      selectionEnd: copySelection.end
    };
  }

  function moveLines(textInput, startInput, endInput, directionInput = "up") {
    const text = String(textInput ?? "");
    const selection = normalizeEditSelection(text, startInput, endInput);
    if (textByteLength(text) > EDIT_TEXT_MAX_BYTES) {
      return editFallback(text, selection.start, selection.end, "text-bytes");
    }
    const direction = directionInput === "down" ? "down" : "up";
    const { lines, realLines, trailingSentinel } = splitRealEditLines(text);
    if (!realLines.length ||
        (trailingSentinel && selection.start === selection.end && selection.start === text.length)) {
      return {
        ok: true,
        changed: false,
        fallback: false,
        limit: "",
        text,
        selectionStart: selection.start,
        selectionEnd: selection.end
      };
    }
    const range = selectedEditLineRange(lines, selection.start, selection.end, text.length);
    const first = Math.max(0, Math.min(realLines.length - 1, range.first));
    const last = Math.max(first, Math.min(realLines.length - 1, range.last));
    if (direction === "up" && first === 0) {
      return {
        ok: true,
        changed: false,
        fallback: false,
        limit: "",
        text,
        selectionStart: selection.start,
        selectionEnd: selection.end
      };
    }
    if (direction === "down" && last >= realLines.length - 1) {
      return {
        ok: true,
        changed: false,
        fallback: false,
        limit: "",
        text,
        selectionStart: selection.start,
        selectionEnd: selection.end
      };
    }
    const texts = realLines.map((line) => line.text);
    const breaks = realLines.map((line) => line.break);
    let nextTexts;
    let nextFirst;
    let nextLast;
    if (direction === "up") {
      const previous = first - 1;
      nextTexts = [
        ...texts.slice(0, previous),
        ...texts.slice(first, last + 1),
        texts[previous],
        ...texts.slice(last + 1)
      ];
      nextFirst = previous;
      nextLast = previous + (last - first);
    } else {
      const next = last + 1;
      nextTexts = [
        ...texts.slice(0, first),
        texts[next],
        ...texts.slice(first, last + 1),
        ...texts.slice(next + 1)
      ];
      nextFirst = first + 1;
      nextLast = first + (last - first) + 1;
    }
    const records = nextTexts.map((lineText, index) => ({
      text: lineText,
      break: breaks[index] || ""
    }));
    const newText = recordText(records);
    if (textByteLength(newText) > EDIT_TEXT_MAX_BYTES) {
      return editFallback(text, selection.start, selection.end, "output-bytes");
    }
    const nextSelection = editRecordsSelectionOffsets(records, nextFirst, nextLast);
    return {
      ok: true,
      changed: true,
      fallback: false,
      limit: "",
      text: newText,
      selectionStart: nextSelection.start,
      selectionEnd: nextSelection.end
    };
  }

  return {
    HISTORY_KEY_PREFIX,
    DEFAULT_HISTORY_LIMIT,
    DEFAULT_INSTALL_TIMEOUT_MS,
    LANGUAGE_LABELS,
    normalizeHistoryCommand,
    suggestHistory,
    createCommandHistory,
    normalizeQuickCommands,
    filterQuickCommands,
    detectCommandRisk,
    findPathLinks,
    detectInstallCommand,
    createInstallGuard,
    createCommandLineTracker,
    detectLanguage,
    highlightCode,
    findTextMatchesAdvanced,
    replaceAllAdvanced,
    detectNewlineStyle,
    convertNewlines,
    hasUtf8Bom,
    stripBom,
    addUtf8Bom,
    TEXT_ENCODING_OPTIONS,
    normalizeTextEncoding,
    detectTextEncoding,
    base64ToBytes,
    bytesToBase64,
    decodeTextBytes,
    encodeTextBytes,
    encodeTextForTransport,
    inspectTextEncoding,
    MAX_FIND_HISTORY,
    MAX_FIND_QUERY_CHARS,
    normalizeFindHistory,
    recordFindQuery,
    findHistoryQuery,
    extractOutline,
    EDIT_TEXT_MAX_BYTES,
    findMatchingBracket,
    toggleLineComment,
    indentLines,
    duplicateLines,
    moveLines
  };
});
