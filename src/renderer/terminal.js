(function () {
  "use strict";

  const ANSI_COLORS = [
    "ansi-black",
    "ansi-red",
    "ansi-green",
    "ansi-yellow",
    "ansi-blue",
    "ansi-magenta",
    "ansi-cyan",
    "ansi-white"
  ];
  const ANSI_BRIGHT = [
    "ansi-bright-black",
    "ansi-bright-red",
    "ansi-bright-green",
    "ansi-bright-yellow",
    "ansi-bright-blue",
    "ansi-bright-magenta",
    "ansi-bright-cyan",
    "ansi-bright-white"
  ];
  const MAX_HISTORY_LINES = 2500;
  const MAX_HISTORY_CHARS = 900000;
  const MIN_SPLIT = 31;
  const MAX_SPLIT = 72;
  const DEFAULT_SPLIT = 55;
  const SPLIT_STORAGE_KEY = "orbitdesk:terminal-split:v1";
  const FONT_STORAGE_KEY = "orbitdesk:terminal-font-size:v1";
  let sharedTextEncoder = null;
  const Utils = window.OrbitUtils || {};

  function escapeHtml(value) {
    if (typeof Utils.escapeHtml === "function") return Utils.escapeHtml(value);
    return String(value ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function stylesToClass(styles) {
    const classes = [];
    if (styles.bold) classes.push("ansi-bold");
    if (styles.dim) classes.push("ansi-dim");
    if (styles.italic) classes.push("ansi-italic");
    if (styles.underline) classes.push("ansi-underline");
    if (styles.inverse) classes.push("ansi-inverse");
    if (styles.strike) classes.push("ansi-strike");
    if (styles.fg) classes.push(styles.fg);
    if (styles.bg) classes.push(styles.bg);
    return classes.join(" ");
  }

  function applySgr(styles, params) {
    const codes = params.length ? params : [0];
    let index = 0;
    while (index < codes.length) {
      const code = Number(codes[index]);
      if (!Number.isFinite(code)) {
        index += 1;
        continue;
      }
      if (code === 0) {
        styles.bold = false;
        styles.dim = false;
        styles.italic = false;
        styles.underline = false;
        styles.inverse = false;
        styles.strike = false;
        styles.fg = "";
        styles.bg = "";
      } else if (code === 1) {
        styles.bold = true;
      } else if (code === 2) {
        styles.dim = true;
      } else if (code === 3) {
        styles.italic = true;
      } else if (code === 4) {
        styles.underline = true;
      } else if (code === 7) {
        styles.inverse = true;
      } else if (code === 9) {
        styles.strike = true;
      } else if (code === 22) {
        styles.bold = false;
        styles.dim = false;
      } else if (code === 23) {
        styles.italic = false;
      } else if (code === 24) {
        styles.underline = false;
      } else if (code === 27) {
        styles.inverse = false;
      } else if (code === 29) {
        styles.strike = false;
      } else if (code >= 30 && code <= 37) {
        styles.fg = ANSI_COLORS[code - 30];
      } else if (code === 39) {
        styles.fg = "";
      } else if (code >= 40 && code <= 47) {
        styles.bg = `bg-${ANSI_COLORS[code - 40]}`;
      } else if (code === 49) {
        styles.bg = "";
      } else if (code >= 90 && code <= 97) {
        styles.fg = ANSI_BRIGHT[code - 90];
      } else if (code >= 100 && code <= 107) {
        styles.bg = `bg-${ANSI_BRIGHT[code - 100]}`;
      } else if (code === 38 || code === 48) {
        const target = code === 38 ? "fg" : "bg";
        const mode = Number(codes[index + 1]);
        if (mode === 5) {
          const colorIndex = Math.max(0, Math.min(255, Number(codes[index + 2])));
          styles[target] = target === "fg"
            ? `ansi-256-fg-${colorIndex}`
            : `ansi-256-bg-${colorIndex}`;
          index += 2;
        } else if (mode === 2) {
          styles[target] = "";
          index += 4;
        }
      }
      index += 1;
    }
  }

  function tokenizeAnsi(input) {
    const text = String(input ?? "");
    const tokens = [];
    const pattern = /\x1b\[([0-9;?]*)([A-Za-z])/g;
    let cursor = 0;
    let match;
    while ((match = pattern.exec(text)) !== null) {
      if (match.index > cursor) {
        tokens.push({ type: "text", value: text.slice(cursor, match.index) });
      }
      if (match[2] === "m") {
        tokens.push({
          type: "sgr",
          params: match[1]
            .split(";")
            .filter((part) => part.length > 0)
            .map((part) => Number(part))
        });
      }
      cursor = pattern.lastIndex;
    }
    if (cursor < text.length) {
      tokens.push({ type: "text", value: text.slice(cursor) });
    }
    return tokens;
  }

  function ansiToHtml(input) {
    const styles = {
      bold: false,
      dim: false,
      italic: false,
      underline: false,
      inverse: false,
      strike: false,
      fg: "",
      bg: ""
    };
    return tokenizeAnsi(input).map((token) => {
      if (token.type === "sgr") {
        applySgr(styles, token.params);
        return "";
      }
      const escaped = escapeHtml(token.value);
      const className = stylesToClass(styles);
      return className ? `<span class="${className}">${escaped}</span>` : escaped;
    }).join("");
  }

  function stripAnsi(input) {
    return tokenizeAnsi(input)
      .filter((token) => token.type === "text")
      .map((token) => token.value)
      .join("");
  }

  function ansiToPlain(input) {
    return stripAnsi(input);
  }

  function readStoredSplit() {
    try {
      const stored = Number(window.localStorage?.getItem(SPLIT_STORAGE_KEY));
      if (Number.isFinite(stored) && stored >= MIN_SPLIT && stored <= MAX_SPLIT) {
        return stored;
      }
    } catch {}
    return DEFAULT_SPLIT;
  }

  function readStoredFontSize() {
    try {
      const stored = Number(window.localStorage?.getItem(FONT_STORAGE_KEY));
      if (Number.isFinite(stored) && stored >= 10 && stored <= 18) {
        return stored;
      }
    } catch {}
    return 12.5;
  }

  const state = {
    sessions: new Map(),
    activeId: null,
    root: null,
    listenerBound: false,
    toast: null,
    resolveMachine: null,
    listMachines: null,
    translate: null,
    fontSize: readStoredFontSize(),
    layoutMode: "workspace",
    splitPercent: DEFAULT_SPLIT,
    fullscreen: false,
    fitFrame: 0,
    resizeObserver: null,
    splitterCleanup: null,
    installation: null,
    unmatchedMessages: [],
    sessionOrder: 0,
    sessionMenuOpen: false
  };

  function t(zh, en) {
    const translator = typeof state.translate === "function" ? state.translate : null;
    if (typeof Utils.t === "function") {
      return Utils.t(zh, en, { translate: translator, lang: document.documentElement?.lang });
    }
    if (translator) return translator(zh, en ?? zh) ?? en ?? zh;
    return String(document.documentElement?.lang || "zh-CN").toLowerCase().startsWith("en")
      ? (en ?? zh)
      : zh;
  }

  function bridge() {
    const api = window.orbit || {};
    if (api.terminal) return api.terminal;
    return api;
  }

  function isSupported() {
    const api = bridge();
    return Boolean(terminalConstructor() && fitAddonConstructor()) &&
      typeof api.openTerminal === "function" &&
      typeof api.sendTerminalInput === "function";
  }

  function notify(message, kind = "info") {
    if (typeof state.toast === "function") {
      state.toast(message, kind);
      return;
    }
    const root = document.getElementById("toast-root");
    if (!root) return;
    const element = document.createElement("div");
    element.className = `toast is-${kind}`;
    element.textContent = message;
    root.appendChild(element);
    setTimeout(() => element.remove(), 3200);
  }

  function terminalConstructor() {
    return window.Terminal || window.xterm?.Terminal || null;
  }

  function fitAddonConstructor() {
    return window.FitAddon?.FitAddon || window.FitAddon || null;
  }

  function iconGlyph(name, fallback) {
    const icons = window.OrbitIcons;
    return icons?.get ? icons.get(name, 15) : `<span aria-hidden="true">${fallback}</span>`;
  }

  function defaultLayoutMode(mode) {
    return mode === "terminal" ? "terminal" : "workspace";
  }

  function validSessionId(value) {
    return /^term_[A-Za-z0-9_-]{1,100}$/.test(String(value || ""));
  }

  let sessionFallbackSequence = 0;

  function allocateSessionId(preferred = "") {
    const candidate = String(preferred || "").trim();
    if (validSessionId(candidate) && !state.sessions.has(candidate)) {
      return candidate;
    }
    const cryptoApi = globalThis.crypto;
    if (cryptoApi && typeof cryptoApi.randomUUID === "function") {
      for (let attempt = 0; attempt < 8; attempt += 1) {
        const generated = `term_${cryptoApi.randomUUID().replace(/-/g, "")}`;
        if (!state.sessions.has(generated)) return generated;
      }
    }
    let generated;
    do {
      sessionFallbackSequence += 1;
      generated = `term_${Date.now().toString(36)}_${sessionFallbackSequence}_${Math.random().toString(36).slice(2, 12)}`;
    } while (state.sessions.has(generated) || !validSessionId(generated));
    return generated;
  }

  function replaceSessionId(session, nextIdInput) {
    if (!session) return false;
    const nextId = String(nextIdInput || "").trim();
    if (nextId === session.id) return true;
    if (!validSessionId(nextId)) return false;
    if (state.sessions.has(nextId) && state.sessions.get(nextId) !== session) {
      return false;
    }
    const previousId = session.id;
    if (state.sessions.get(previousId) === session) {
      state.sessions.delete(previousId);
    }
    state.sessions.set(nextId, session);
    session.id = nextId;
    if (state.activeId === previousId) state.activeId = nextId;
    if (session.host) session.host.dataset.sessionId = nextId;
    renderSessionTabs({ revealActive: state.activeId === nextId });
    const pending = state.unmatchedMessages.filter(
      (message) => message?.sessionId === nextId
    );
    state.unmatchedMessages = state.unmatchedMessages.filter(
      (message) => message?.sessionId !== nextId
    );
    for (const message of pending) handleTerminalMessage(message);
    return true;
  }

  function orderedSessions() {
    return [...state.sessions.values()].sort(
      (left, right) => Number(left.order || 0) - Number(right.order || 0)
    );
  }

  function sessionMachine(session) {
    return session?.machine && typeof session.machine === "object"
      ? session.machine
      : {};
  }

  function sessionHostLabel(session) {
    const machine = sessionMachine(session);
    const user = machine.userName || machine.user || "root";
    const host = machine.ip || machine.host || "";
    return host
      ? `${user}@${host}:${machine.port || 22}`
      : t("远程终端会话", "Remote terminal session");
  }

  function sessionDisplayName(session) {
    const machine = sessionMachine(session);
    return String(
      machine.name ||
      session.machineId ||
      t("未命名节点", "Untitled node")
    );
  }

  function sessionStatusTone(status) {
    if (status === "connected") return "online";
    if (status === "connecting") return "warning";
    if (status === "error") return "error";
    return "idle";
  }

  function machineAddressLabel(machine) {
    const user = machine?.userName || machine?.user || "root";
    const host = machine?.ip || machine?.host || "";
    return host ? `${user}@${host}:${machine?.port || 22}` : "";
  }

  function resolveMachineList() {
    if (typeof state.listMachines !== "function") return [];
    try {
      const list = state.listMachines();
      return Array.isArray(list)
        ? list.filter((machine) => machine && String(machine.id || "").trim())
        : [];
    } catch {
      return [];
    }
  }

  function renderSessionTabs(options = {}) {
    if (!state.root) return;
    const container = state.root.querySelector(".terminal-session-tabs");
    if (!container) return;
    const previousScroll = container.scrollLeft;
    const sessions = orderedSessions();
    const counts = new Map();
    container.innerHTML = sessions.map((session) => {
      const machineId = String(session.machineId || "");
      const count = (counts.get(machineId) || 0) + 1;
      counts.set(machineId, count);
      const active = session.id === state.activeId;
      const name = sessionDisplayName(session);
      const host = sessionHostLabel(session);
      const subtitle = count > 1
        ? `${host} · #${count}`
        : host;
      const tone = sessionStatusTone(session.status);
      const title = `${name} · ${host} · ${statusText(session.status)}`;
      return `<div class="terminal-session-tab ${active ? "is-active" : ""}" role="presentation">
        <button type="button" class="terminal-session-tab-main" role="tab" aria-selected="${active}" data-terminal-action="switch-session" data-session-id="${escapeHtml(session.id)}" title="${escapeHtml(title)}">
          <span class="terminal-session-tab-dot is-${tone}" aria-hidden="true"></span>
          <span class="terminal-session-tab-copy">
            <strong>${escapeHtml(name)}</strong>
            <small>${escapeHtml(subtitle)}</small>
          </span>
        </button>
        <button type="button" class="terminal-session-tab-close" data-terminal-action="close-session-tab" data-session-id="${escapeHtml(session.id)}" title="${escapeHtml(t("关闭会话", "Close session"))}" aria-label="${escapeHtml(t("关闭会话", "Close session"))} ${escapeHtml(name)}">
          ${iconGlyph("x", "×")}
        </button>
      </div>`;
    }).join("");
    container.scrollLeft = previousScroll;
    if (options.revealActive) {
      const activeTab = container.querySelector(".terminal-session-tab.is-active");
      if (activeTab) {
        const left = Number(activeTab.offsetLeft || 0);
        const right = left + Number(activeTab.offsetWidth || 0);
        const viewLeft = Number(container.scrollLeft || 0);
        const viewRight = viewLeft + Number(container.clientWidth || 0);
        if (left < viewLeft) container.scrollLeft = Math.max(0, left - 8);
        else if (right > viewRight) {
          container.scrollLeft = right - Number(container.clientWidth || 0) + 8;
        }
      }
    }
    if (options.syncMenu !== false) renderSessionMenu();
  }

  function renderSessionMenu() {
    if (!state.root) return;
    const menu = state.root.querySelector(".terminal-session-menu");
    const button = state.root.querySelector('[data-terminal-action="toggle-session-menu"]');
    if (!menu || !button) return;
    button.setAttribute("aria-expanded", String(state.sessionMenuOpen));
    if (!state.sessionMenuOpen) {
      menu.hidden = true;
      menu.innerHTML = "";
      return;
    }
    menu.hidden = false;
    const active = activeSession();
    const currentMachine = active?.machineId
      ? { ...(active.machine || {}), id: active.machineId }
      : null;
    const seen = new Set();
    const entries = [];
    if (currentMachine) {
      seen.add(String(currentMachine.id));
      entries.push({ machine: currentMachine, current: true });
    }
    for (const machine of resolveMachineList()) {
      const id = String(machine.id || "").trim();
      if (!id || seen.has(id)) continue;
      seen.add(id);
      entries.push({ machine, current: false });
    }
    if (!entries.length) {
      menu.innerHTML = `<div class="terminal-session-menu-empty">${iconGlyph("servers", "▤")}<span>${t("暂无可选节点", "No nodes available")}</span></div>`;
      return;
    }
    const renderEntry = (entry) => {
      const machine = entry.machine;
      const id = String(machine.id || "");
      const name = String(machine.name || id);
      const address = machineAddressLabel(machine);
      return `<button type="button" class="terminal-session-menu-item" role="menuitem" data-terminal-action="new-session" data-machine-id="${escapeHtml(id)}">
        <span class="terminal-session-menu-mark">${iconGlyph("plus", "+")}</span>
        <span class="terminal-session-menu-copy">
          <strong>${escapeHtml(name)}</strong>
          <small>${escapeHtml(entry.current ? t("当前节点 · 开启新会话", "Current node · new session") : (address || t("远程节点", "Remote node")))}</small>
        </span>
        ${entry.current ? `<span class="terminal-session-menu-badge">${t("当前", "Current")}</span>` : ""}
      </button>`;
    };
    menu.innerHTML = `<div class="terminal-session-menu-title">${iconGlyph("plus", "+")} ${t("新建终端会话", "New terminal session")}</div>${entries.map(renderEntry).join("")}`;
  }

  function closeSessionMenu() {
    if (!state.sessionMenuOpen) return;
    state.sessionMenuOpen = false;
    renderSessionMenu();
  }

  function toggleSessionMenu() {
    state.sessionMenuOpen = !state.sessionMenuOpen;
    renderSessionMenu();
    if (state.sessionMenuOpen) {
      requestAnimationFrame(() => {
        state.root?.querySelector(".terminal-session-menu-item")?.focus?.({ preventScroll: true });
      });
    }
  }

  function switchSession(sessionId) {
    const session = state.sessions.get(String(sessionId || ""));
    if (!session) return false;
    closeSessionMenu();
    state.activeId = session.id;
    mountActiveSession();
    requestAnimationFrame(() => {
      const current = activeSession();
      if (!current) return;
      fitSession(current);
      focusTerminal();
      renderSessionTabs({ revealActive: true });
    });
    return true;
  }

  function switchSessionRelative(delta) {
    const sessions = orderedSessions();
    if (sessions.length < 2) return false;
    const index = sessions.findIndex((session) => session.id === state.activeId);
    if (index < 0) return false;
    const next = (index + delta + sessions.length) % sessions.length;
    return switchSession(sessions[next].id);
  }

  function switchSessionByNumber(index) {
    const sessions = orderedSessions();
    if (index < 0 || index >= sessions.length) return false;
    return switchSession(sessions[index].id);
  }

  function handleSessionShortcut(event) {
    if (!event || (event.type && event.type !== "keydown")) return false;
    const key = String(event.key || "");
    if (event.ctrlKey && !event.metaKey && !event.altKey && key === "Tab") {
      if (orderedSessions().length < 2) return false;
      event.preventDefault();
      event.stopPropagation();
      switchSessionRelative(event.shiftKey ? -1 : 1);
      return true;
    }
    if ((event.metaKey || event.ctrlKey) && event.altKey && !event.shiftKey) {
      const codeMatch = /^(?:Digit|Numpad)([1-9])$/.exec(String(event.code || ""));
      const digit = codeMatch ? Number(codeMatch[1]) : (/^[1-9]$/.test(key) ? Number(key) : 0);
      if (digit > 0 && digit <= orderedSessions().length) {
        event.preventDefault();
        event.stopPropagation();
        switchSessionByNumber(digit - 1);
        return true;
      }
    }
    return false;
  }

  async function startNewSession(machineIdInput) {
    const machineId = String(machineIdInput || "").trim();
    if (!machineId) return null;
    const active = activeSession();
    const listed = resolveMachineList();
    const machine = active?.machineId === machineId
      ? { ...(active.machine || {}), id: machineId }
      : listed.find((entry) => String(entry.id) === machineId)
        || machineFromId(machineId);
    closeSessionMenu();
    if (!machine) {
      notify(t("节点不存在，无法新建会话", "Node not found; unable to create a session"), "error");
      return null;
    }
    return open(machineId, machine, {
      newSession: true,
      mode: state.layoutMode
    });
  }

  function drawerElement() {
    return state.root?.querySelector(".terminal-drawer") || null;
  }

  function applyLayoutAttributes() {
    if (!state.root) return;
    const drawer = drawerElement();
    if (!drawer) return;
    drawer.dataset.layout = state.layoutMode;
    drawer.classList.toggle("is-fullscreen", state.fullscreen);
    drawer.style.setProperty("--terminal-split", `${state.splitPercent}%`);
    state.root.style.setProperty("--terminal-font-size", `${state.fontSize}px`);
    const workspaceButton = drawer.querySelector('[data-terminal-action="layout-workspace"]');
    const terminalButton = drawer.querySelector('[data-terminal-action="layout-terminal"]');
    workspaceButton?.setAttribute("aria-pressed", String(state.layoutMode === "workspace"));
    terminalButton?.setAttribute("aria-pressed", String(state.layoutMode === "terminal"));
    const splitter = drawer.querySelector(".terminal-splitter");
    if (splitter) {
      splitter.setAttribute("aria-valuenow", String(Math.round(state.splitPercent)));
      splitter.setAttribute(
        "aria-valuetext",
        t(`终端占 ${Math.round(state.splitPercent)}%，文件树占 ${Math.round(100 - state.splitPercent)}%`,
          `Terminal ${Math.round(state.splitPercent)}%, files ${Math.round(100 - state.splitPercent)}%`)
      );
    }
  }

  function ensureRoot() {
    if (state.root) return state.root;
    const root = document.createElement("div");
    root.id = "terminal-root";
    root.className = "terminal-root";
    root.hidden = true;
    root.style.setProperty("--terminal-font-size", `${state.fontSize}px`);
    root.innerHTML = `
      <div class="terminal-backdrop" data-terminal-action="hide"></div>
      <section class="terminal-drawer" data-layout="workspace" role="dialog" aria-modal="false" aria-label="${escapeHtml(t("远程终端工作台", "Remote terminal workspace"))}">
        <header class="terminal-toolbar">
          <div class="terminal-identity">
            <span class="terminal-brand-mark" aria-hidden="true">${iconGlyph("terminal", ">_")}</span>
            <div class="terminal-title-wrap">
              <strong class="terminal-title"></strong>
              <span class="terminal-subtitle"></span>
            </div>
            <span class="terminal-status"><span class="terminal-status-dot"></span><span class="terminal-status-text"></span></span>
          </div>
          <div class="terminal-layout-switch" role="group" aria-label="${escapeHtml(t("工作区布局", "Workspace layout"))}">
            <button type="button" class="terminal-layout-btn" data-terminal-action="layout-workspace" aria-pressed="true" title="${escapeHtml(t("分栏工作台：终端与文件树", "Split workspace: terminal and file tree"))}">
              ${iconGlyph("layers", "▤")}<span>${t("分栏", "Split")}</span>
            </button>
            <button type="button" class="terminal-layout-btn" data-terminal-action="layout-terminal" aria-pressed="false" title="${escapeHtml(t("仅终端全高显示", "Terminal only"))}">
              ${iconGlyph("terminal", ">_")}<span>${t("仅终端", "Terminal")}</span>
            </button>
          </div>
          <div class="terminal-toolbar-actions">
            <button type="button" class="terminal-tool" data-terminal-action="copy" title="${escapeHtml(t("复制输出", "Copy output"))}" aria-label="${escapeHtml(t("复制输出", "Copy output"))}">
              <span class="terminal-tool-icon" aria-hidden="true">${iconGlyph("copy", "⧉")}</span><span>${t("复制", "Copy")}</span>
            </button>
            <button type="button" class="terminal-tool" data-terminal-action="paste" title="${escapeHtml(t("粘贴剪贴板内容", "Paste clipboard"))}" aria-label="${escapeHtml(t("粘贴剪贴板内容", "Paste clipboard"))}">
              <span class="terminal-tool-icon" aria-hidden="true">${iconGlyph("download", "⇩")}</span><span>${t("粘贴", "Paste")}</span>
            </button>
            <button type="button" class="terminal-tool" data-terminal-action="clear" title="${escapeHtml(t("清屏", "Clear screen"))}" aria-label="${escapeHtml(t("清屏", "Clear screen"))}">
              <span class="terminal-tool-icon" aria-hidden="true">${iconGlyph("trash", "⌫")}</span><span>${t("清屏", "Clear")}</span>
            </button>
            <button type="button" class="terminal-tool terminal-tool-icon-only" data-terminal-action="font-smaller" title="${escapeHtml(t("减小字号", "Smaller text"))}" aria-label="${escapeHtml(t("减小字号", "Smaller text"))}">
              <span class="terminal-tool-icon terminal-font-glyph" aria-hidden="true">A−</span>
            </button>
            <button type="button" class="terminal-tool terminal-tool-icon-only" data-terminal-action="font-larger" title="${escapeHtml(t("增大字号", "Larger text"))}" aria-label="${escapeHtml(t("增大字号", "Larger text"))}">
              <span class="terminal-tool-icon terminal-font-glyph" aria-hidden="true">A+</span>
            </button>
            <button type="button" class="terminal-tool" data-terminal-action="reconnect" title="${escapeHtml(t("重新连接", "Reconnect"))}" aria-label="${escapeHtml(t("重新连接", "Reconnect"))}">
              <span class="terminal-tool-icon" aria-hidden="true">${iconGlyph("refresh", "↻")}</span><span>${t("重连", "Reconnect")}</span>
            </button>
            <button type="button" class="terminal-tool is-danger" data-terminal-action="disconnect" title="${escapeHtml(t("断开连接", "Disconnect"))}" aria-label="${escapeHtml(t("断开连接", "Disconnect"))}">
              <span class="terminal-tool-icon" aria-hidden="true">${iconGlyph("power", "⏻")}</span><span>${t("断开", "Disconnect")}</span>
            </button>
            <button type="button" class="terminal-tool terminal-tool-icon-only" data-terminal-action="fullscreen" title="${escapeHtml(t("切换工作区高度", "Toggle workspace height"))}" aria-label="${escapeHtml(t("切换工作区高度", "Toggle workspace height"))}" aria-pressed="false">
              <span class="terminal-tool-icon" aria-hidden="true">${iconGlyph("maximize", "⤢")}</span>
            </button>
            <button type="button" class="terminal-tool terminal-tool-icon-only" data-terminal-action="hide" title="${escapeHtml(t("收起工作台（会话保留）", "Hide workspace (keep sessions)"))}" aria-label="${escapeHtml(t("收起工作台（会话保留）", "Hide workspace (keep sessions)"))}">
              <span class="terminal-tool-icon" aria-hidden="true">${iconGlyph("chevronDown", "⌄")}</span>
            </button>
          </div>
        </header>
        <div class="terminal-session-bar">
          <div class="terminal-session-tabs" role="tablist" aria-label="${escapeHtml(t("终端会话", "Terminal sessions"))}"></div>
          <div class="terminal-session-picker">
            <button type="button" class="terminal-new-session-btn" data-terminal-action="toggle-session-menu" aria-haspopup="menu" aria-expanded="false" title="${escapeHtml(t("新建终端会话", "New terminal session"))}" aria-label="${escapeHtml(t("新建终端会话", "New terminal session"))}">
              ${iconGlyph("plus", "+")}<span>${t("新建会话", "New session")}</span>
            </button>
            <div class="terminal-session-menu" role="menu" hidden></div>
          </div>
        </div>
        <div class="terminal-workspace">
          <div class="terminal-pane">
            <div class="terminal-screen" aria-label="${escapeHtml(t("终端输出", "Terminal output"))}">
              <div class="terminal-xterm-host"></div>
              <div class="terminal-idle" hidden>
                <span class="terminal-idle-spinner" aria-hidden="true"></span>
                <p class="terminal-idle-title"></p>
                <p class="terminal-idle-desc"></p>
                <div class="terminal-idle-actions"></div>
              </div>
            </div>
          </div>
          <div class="terminal-splitter" role="separator" tabindex="0" aria-orientation="horizontal" aria-label="${escapeHtml(t("调整终端与文件树高度", "Resize terminal and file tree"))}" aria-valuemin="${MIN_SPLIT}" aria-valuemax="${MAX_SPLIT}" aria-valuenow="${state.splitPercent}">
            <span class="terminal-splitter-grip" aria-hidden="true"></span>
          </div>
          <section class="terminal-files-pane" aria-label="${escapeHtml(t("远程文件树", "Remote file tree"))}">
            <div class="terminal-files-host"></div>
          </section>
        </div>
        <footer class="terminal-footer">
          <span class="terminal-hint"><kbd>⌘/Ctrl</kbd> <kbd>Shift</kbd> <kbd>E</kbd> ${t("收起工作台", "hide workspace")} · <kbd>⌘/Ctrl</kbd> <kbd>+/-</kbd> ${t("调整字号", "font size")} · ${t("拖拽分隔条调整文件树", "drag divider to resize files")}</span>
          <span class="terminal-metrics"></span>
        </footer>
      </section>
    `;
    document.body.appendChild(root);
    state.root = root;

    root.addEventListener("click", handleRootClick);
    root.addEventListener("keydown", handleRootKeydown);
    root.addEventListener("contextmenu", handleRootContextMenu);
    const splitter = root.querySelector(".terminal-splitter");
    splitter.addEventListener("pointerdown", handleSplitterPointerDown);
    splitter.addEventListener("dblclick", () => setSplitPercent(DEFAULT_SPLIT));
    const filesHost = root.querySelector(".terminal-files-host");
    if (window.OrbitTerminalFiles?.mount) {
      window.OrbitTerminalFiles.mount(filesHost, {
        api: window.OrbitApi,
        translate: t,
        toast: notify
      });
    } else {
      filesHost.innerHTML = `<div class="terminal-files-fallback">${escapeHtml(t("文件树模块尚未加载", "File tree module unavailable"))}</div>`;
    }
    state.splitPercent = readStoredSplit();
    applyLayoutAttributes();
    renderSessionTabs();
    if (typeof ResizeObserver === "function") {
      state.resizeObserver = new ResizeObserver(() => scheduleFit());
      state.resizeObserver.observe(root.querySelector(".terminal-workspace"));
    }
    return root;
  }

  function activeSession() {
    return state.activeId ? state.sessions.get(state.activeId) : null;
  }

  function machineFromId(machineId) {
    if (typeof state.resolveMachine === "function") {
      return state.resolveMachine(machineId) || {};
    }
    return {};
  }

  function statusText(status) {
    const labels = {
      connecting: t("正在连接", "Connecting"),
      connected: t("已连接", "Connected"),
      disconnected: t("已断开", "Disconnected"),
      error: t("连接异常", "Connection error"),
      closed: t("已关闭", "Closed")
    };
    return labels[status] || t("未连接", "Disconnected");
  }

  function terminalLineCount(session) {
    if (!session?.term) return 0;
    try {
      return session.term.buffer?.active?.length || 0;
    } catch {
      return 0;
    }
  }

  function updateToolbar(session = activeSession()) {
    if (!state.root) return;
    const drawer = drawerElement();
    if (!drawer) return;
    drawer.dataset.status = session?.status || "closed";
    state.root.querySelector(".terminal-title").textContent =
      session?.machine?.name || "OrbitDesk Terminal";
    const host = session?.machine?.ip
      ? `${session.machine.userName || session.machine.user || "root"}@${session.machine.ip}:${session.machine.port || 22}`
      : t("远程终端会话", "Remote terminal session");
    state.root.querySelector(".terminal-subtitle").textContent = host;
    state.root.querySelector(".terminal-status-text").textContent =
      statusText(session?.status);
    state.root.querySelector(".terminal-metrics").textContent = session
      ? `${session.term?.cols || session.cols}×${session.term?.rows || session.rows} · ${t(`${terminalLineCount(session)} 行`, `${terminalLineCount(session)} lines`)} · ${state.fontSize.toFixed(1)}px`
      : "";
    state.root.style.setProperty("--terminal-font-size", `${state.fontSize}px`);
    updateToolButtons(session);
  }

  function updateToolButtons(session = activeSession()) {
    if (!state.root) return;
    const reconnect = state.root.querySelector('[data-terminal-action="reconnect"]');
    const disconnect = state.root.querySelector('[data-terminal-action="disconnect"]');
    const copy = state.root.querySelector('[data-terminal-action="copy"]');
    const smaller = state.root.querySelector('[data-terminal-action="font-smaller"]');
    const larger = state.root.querySelector('[data-terminal-action="font-larger"]');
    if (reconnect) {
      reconnect.hidden = Boolean(session) &&
        (session.status === "connected" || session.status === "connecting");
    }
    if (disconnect) {
      disconnect.disabled = !session ||
        session.status === "closed" ||
        session.status === "disconnected";
    }
    if (copy) {
      copy.disabled = !session?.term && !session?.hasOutput;
    }
    if (smaller) smaller.disabled = state.fontSize <= 10;
    if (larger) larger.disabled = state.fontSize >= 18;
  }

  function showIdle(session = activeSession()) {
    if (!state.root) return;
    const idle = state.root.querySelector(".terminal-idle");
    if (!idle) return;
    const show = Boolean(session) && session.status !== "connected";
    idle.hidden = !show;
    if (!show) return;
    const spinner = idle.querySelector(".terminal-idle-spinner");
    const connecting = session.status === "connecting";
    if (spinner) spinner.hidden = !connecting;
    idle.classList.toggle("is-connecting", connecting);
    idle.classList.toggle("is-error", session.status === "error");
    const title = session.status === "connecting"
      ? t("正在建立远程会话", "Connecting remote session")
      : session.status === "error"
        ? t("终端连接失败", "Terminal connection failed")
        : t("终端会话已断开", "Terminal session disconnected");
    idle.querySelector(".terminal-idle-title").textContent = title;
    const lastMessage = session.messages[session.messages.length - 1] || "";
    idle.querySelector(".terminal-idle-desc").textContent = connecting
      ? t("通过 SSH 启动交互式 PTY，正在协商终端尺寸…", "Starting an interactive PTY over SSH and negotiating terminal size…")
      : lastMessage || t("点击重连以重新建立会话。", "Reconnect to establish the session again.");
    const actions = idle.querySelector(".terminal-idle-actions");
    actions.innerHTML = "";
    if (!connecting) {
      const reconnectButton = document.createElement("button");
      reconnectButton.type = "button";
      reconnectButton.className = "btn btn-primary btn-sm";
      reconnectButton.dataset.terminalAction = "reconnect";
      reconnectButton.textContent = t("重新连接", "Reconnect");
      actions.appendChild(reconnectButton);
      const closeButton = document.createElement("button");
      closeButton.type = "button";
      closeButton.className = "btn btn-secondary btn-sm";
      closeButton.dataset.terminalAction = "close-session";
      closeButton.textContent = t("关闭会话", "Close session");
      actions.appendChild(closeButton);
    }
  }

  function createTerminalInstance(session) {
    if (session.term) return session.term;
    const TerminalCtor = terminalConstructor();
    if (!TerminalCtor) {
      const message = t("xterm.js 终端组件未能加载", "xterm.js terminal component failed to load");
      session.messages.push(message);
      session.status = "error";
      return null;
    }
    const Core = window.OrbitTerminalCore;
    const term = Core?.createTerminal?.(TerminalCtor, {
      fontSize: state.fontSize,
      overrides: { scrollback: MAX_HISTORY_LINES }
    });
    if (!term) {
      const message = t("终端公共组件不可用", "Terminal core module is unavailable");
      session.messages.push(message);
      session.status = "error";
      return null;
    }
    const FitCtor = fitAddonConstructor();
    const fitAddon = FitCtor ? new FitCtor() : null;
    session.host.hidden = false;
    term.open(session.host);
    if (fitAddon) term.loadAddon(fitAddon);
    session.term = term;
    session.fitAddon = fitAddon;
    ensureShellIntegration(session);
    session.dataDisposable = term.onData((data) => {
      if (session.status !== "connected") return;
      session.shellIntegration?.noteUserInput?.(data);
      sendInputText(session, data);
    });
    session.resizeDisposable = term.onResize(({ cols, rows }) => {
      if (!cols || !rows) return;
      session.cols = cols;
      session.rows = rows;
      if (session === activeSession()) updateToolbar(session);
    });
    try {
      term.attachCustomKeyEventHandler((event) => {
        if (event.type !== "keydown") return true;
        if (event.isComposing) return true;
        if (handleSessionShortcut(event)) return false;
        if ((event.metaKey || event.ctrlKey) && !event.altKey) {
          const key = event.key.toLowerCase();
          if (key === "=" || key === "+") {
            event.preventDefault();
            event.stopPropagation();
            changeFontSize(0.5);
            return false;
          }
          if (key === "-" || key === "_") {
            event.preventDefault();
            event.stopPropagation();
            changeFontSize(-0.5);
            return false;
          }
          if (key === "0") {
            event.preventDefault();
            event.stopPropagation();
            setFontSize(12.5);
            return false;
          }
          if (event.shiftKey && key === "e") {
            event.preventDefault();
            event.stopPropagation();
            hidePanel();
            return false;
          }
        }
        return true;
      });
    } catch {}
    return term;
  }

  function ensureShellIntegration(session) {
    if (!session) return null;
    if (session.shellIntegration && !session.shellIntegration.state?.disposed) {
      return session.shellIntegration;
    }
    const api = window.OrbitTerminalShellIntegration;
    if (!api?.createSessionController) return null;
    const controller = api.createSessionController({
      term: () => session.term,
      machineId: session.machineId,
      shellHint: session.shellHint || "",
      sendInput: (text) => sendInputText(session, text),
      resolveShell: async (machineId) => {
        const service = window.OrbitApi;
        if (!service?.multiPost) return "";
        const result = await service.multiPost("/node/loginShell", { id: machineId });
        return String(result?.shell || "");
      },
      onStateChange: () => {
        if (session === activeSession()) updateToolbar(session);
      }
    });
    session.shellIntegration = controller;
    controller.attach?.();
    return controller;
  }

  function resetShellIntegration(session) {
    if (!session) return;
    session.shellIntegration?.dispose?.();
    session.shellIntegration = null;
  }

  function disposeSessionTerminal(session) {
    if (!session) return;
    resetShellIntegration(session);
    if (toolbarUpdateSession === session) {
      if (toolbarUpdateTimer) {
        clearTimeout(toolbarUpdateTimer);
        toolbarUpdateTimer = null;
      }
      toolbarUpdateSession = null;
    }
    try {
      session.dataDisposable?.dispose?.();
    } catch {}
    try {
      session.resizeDisposable?.dispose?.();
    } catch {}
    try {
      session.term?.dispose?.();
    } catch {}
    session.dataDisposable = null;
    session.resizeDisposable = null;
    session.fitAddon = null;
    session.term = null;
    session.host?.remove?.();
    session.host = null;
  }

  function createSession(machineId, machine) {
    const id = allocateSessionId();
    const host = document.createElement("div");
    host.className = "terminal-xterm-session";
    host.dataset.sessionId = id;
    host.hidden = true;
    const session = {
      id,
      order: ++state.sessionOrder,
      machineId,
      machine: { ...machine },
      status: "connecting",
      ready: false,
      cols: 100,
      rows: 28,
      messages: [],
      host,
      term: null,
      fitAddon: null,
      dataDisposable: null,
      resizeDisposable: null,
      hasOutput: false,
      connectedOnce: false,
      connectToken: 0,
      pendingClose: null,
      shellHint: String(machine?.loginShell || ""),
      shellIntegration: null
    };
    state.sessions.set(id, session);
    const xtermHost = state.root?.querySelector(".terminal-xterm-host");
    if (xtermHost) xtermHost.appendChild(host);
    return session;
  }

  function mountActiveSession() {
    if (!state.root) return;
    const session = activeSession();
    const xtermHost = state.root.querySelector(".terminal-xterm-host");
    for (const candidate of state.sessions.values()) {
      if (candidate.host) candidate.host.hidden = candidate !== session;
    }
    state.root.hidden = !session;
    if (!session) {
      showIdle(null);
      renderSessionTabs();
      return;
    }
    if (!session.host) {
      const host = document.createElement("div");
      host.className = "terminal-xterm-session";
      host.dataset.sessionId = session.id;
      session.host = host;
    }
    if (session.host.parentElement !== xtermHost) xtermHost.appendChild(session.host);
    session.host.hidden = false;
    createTerminalInstance(session);
    updateToolbar(session);
    updateToolLabelsLayout();
    showIdle(session);
    syncFilesForSession(session);
    renderSessionTabs({ revealActive: true });
    scheduleFit();
  }

  function updateToolLabelsLayout() {
    applyLayoutAttributes();
  }

  function syncFilesForSession(session) {
    if (!session || !window.OrbitTerminalFiles?.show) return;
    if (state.layoutMode === "terminal") return;
    window.OrbitTerminalFiles.show(session.machine);
  }

  function focusTerminal() {
    const session = activeSession();
    if (!state.root || !session) return;
    if (session.term) {
      session.term.focus();
      return;
    }
    state.root.querySelector(".terminal-screen")?.focus?.({ preventScroll: true });
  }

  function focusFiles() {
    if (!state.root) return;
    const input = state.root.querySelector(".tfiles-path-input")
      || state.root.querySelector(".tfiles-tree-label");
    input?.focus?.({ preventScroll: true });
  }

  function fitSession(session) {
    if (!session?.term || !session.fitAddon) return false;
    if (!state.root || state.root.hidden) return false;
    const screen = state.root.querySelector(".terminal-screen");
    if (!screen || screen.clientWidth < 80 || screen.clientHeight < 60) return false;
    const beforeCols = session.cols;
    const beforeRows = session.rows;
    try {
      session.fitAddon.fit();
    } catch {
      return false;
    }
    const cols = session.term.cols;
    const rows = session.term.rows;
    if (!cols || !rows) return false;
    session.cols = cols;
    session.rows = rows;
    if (session === activeSession()) updateToolbar(session);
    if (session.connectedOnce &&
        session.status === "connected" &&
        (cols !== beforeCols || rows !== beforeRows)) {
      sendResize(session);
    }
    return true;
  }

  function scheduleFit() {
    if (!state.root || state.root.hidden) return;
    if (typeof window.requestAnimationFrame !== "function") {
      fitSession(activeSession());
      return;
    }
    if (state.fitFrame) window.cancelAnimationFrame(state.fitFrame);
    state.fitFrame = window.requestAnimationFrame(() => {
      state.fitFrame = 0;
      fitSession(activeSession());
    });
  }

  function sendResize(session) {
    const api = bridge();
    if (!session || typeof api.resizeTerminal !== "function") return;
    if (!session.connectedOnce) return;
    Promise.resolve(api.resizeTerminal(session.id, session.cols, session.rows))
      .catch(() => {});
  }

  function sendInputText(session, data) {
    const api = bridge();
    if (!session || typeof api.sendTerminalInput !== "function") return;
    Promise.resolve(api.sendTerminalInput(session.id, String(data ?? "")))
      .catch(() => {});
  }

  async function connectSession(session) {
    if (!session) return false;
    const api = bridge();
    if (typeof api.openTerminal !== "function") {
      session.messages.push(t("当前版本尚未启用终端后端", "Terminal backend is not enabled in this version"));
      setStatus(session, "error", session.messages[session.messages.length - 1]);
      return false;
    }
    const isRegistered = () => state.sessions.get(session.id) === session;
    if (!isRegistered()) return false;
    const connectionToken = ++session.connectToken;
    const isCurrent = () =>
      isRegistered() && session.connectToken === connectionToken;
    if (session.pendingClose) {
      try {
        await session.pendingClose;
      } catch {}
      if (!isCurrent()) return false;
    }
    const previousId = session.id;
    const wasConnected = session.connectedOnce;
    if (wasConnected && typeof api.closeTerminal === "function") {
      try {
        await api.closeTerminal(previousId);
      } catch {}
    }
    if (!isCurrent()) return false;
    if (wasConnected) {
      session.connectedOnce = false;
    }
    if (wasConnected || connectionToken > 1) {
      if (!replaceSessionId(session, allocateSessionId())) return false;
    }
    session.ready = false;
    setStatus(session, "connecting");
    let actualId = "";
    try {
      const requestedId = session.id;
      const result = await api.openTerminal(
        session.machineId,
        session.cols,
        session.rows,
        requestedId
      );
      actualId = String(result?.sessionId || "").trim();
      if (!isCurrent()) {
        if (actualId && typeof api.closeTerminal === "function") {
          try {
            await api.closeTerminal(actualId);
          } catch {}
          actualId = "";
        }
        return false;
      }
      if (result === false || result?.ok === false) {
        if (actualId && typeof api.closeTerminal === "function") {
          try {
            await api.closeTerminal(actualId);
          } catch {}
          actualId = "";
        }
        throw new Error(
          result?.error ||
          result?.message ||
          t("无法启动终端会话", "Unable to start terminal session")
        );
      }
      if (actualId && actualId !== session.id) {
        if (!replaceSessionId(session, actualId)) {
          if (typeof api.closeTerminal === "function") {
            try {
              await api.closeTerminal(actualId);
            } catch {}
          }
          actualId = "";
          throw new Error(t("终端会话标识冲突，无法建立安全会话", "Terminal session identifier conflict"));
        }
      }
      if (!isCurrent()) {
        if ((actualId || session.id) && typeof api.closeTerminal === "function") {
          try {
            await api.closeTerminal(actualId || session.id);
          } catch {}
        }
        return false;
      }
      session.connectedOnce = true;
      session.ready = Boolean(result?.ready) || session.ready;
      if (result?.shellHint) {
        session.shellHint = String(result.shellHint);
      }
      if (result?.ready) {
        session.shellIntegration?.noteReady?.(session.shellHint || "");
      }
      sendResize(session);
      scheduleFit();
      return true;
    } catch (error) {
      if (!isCurrent()) {
        if (actualId && typeof api.closeTerminal === "function") {
          try {
            await api.closeTerminal(actualId);
          } catch {}
        }
        return false;
      }
      session.connectedOnce = false;
      session.ready = false;
      const message = error?.message || String(error);
      session.messages.push(message);
      setStatus(session, "error", message);
      return false;
    }
  }

  function setStatus(session, status, message = "") {
    if (!session) return;
    session.status = status;
    if (message) {
      const last = session.messages[session.messages.length - 1];
      if (last !== message) session.messages.push(message);
      if (session.term && session.connectedOnce && status !== "connected") {
        const color = status === "error" ? "31" : "33";
        try {
          const safeMessage = stripAnsi(String(message))
            .replace(/\r\n?/g, "\n")
            .replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g, "");
          session.term.write(`\r\n\x1b[${color}m[OrbitDesk] ${safeMessage}\x1b[0m\r\n`);
        } catch {}
      }
    }
    if (status === "disconnected" || status === "error") {
      session.connectedOnce = false;
    }
    if (session === activeSession()) {
      updateToolbar(session);
      showIdle(session);
    }
    renderSessionTabs({
      revealActive: session === activeSession(),
      syncMenu: false
    });
  }

  function setFontSize(nextSize) {
    state.fontSize = Math.min(18, Math.max(10, Number(nextSize) || 12.5));
    try {
      window.localStorage?.setItem(FONT_STORAGE_KEY, String(state.fontSize));
    } catch {}
    if (state.root) {
      state.root.style.setProperty("--terminal-font-size", `${state.fontSize}px`);
    }
    for (const session of state.sessions.values()) {
      if (session.term) {
        try {
          session.term.options.fontSize = state.fontSize;
        } catch {}
      }
    }
    updateToolbar(activeSession());
    scheduleFit();
  }

  function changeFontSize(delta) {
    setFontSize(state.fontSize + Number(delta || 0));
  }

  function sessionPlainText(session) {
    const Core = window.OrbitTerminalCore;
    if (!session?.term || !Core?.terminalPlainText) return "";
    return Core.terminalPlainText(session.term);
  }

  async function copyActive() {
    const session = activeSession();
    if (!session) return;
    const text = sessionPlainText(session);
    if (!text) return;
    const copied = await window.OrbitTerminalCore?.copyText?.(text);
    notify(
      copied
        ? t("终端输出已复制到剪贴板", "Terminal output copied to clipboard")
        : t("无法写入剪贴板", "Unable to write to clipboard"),
      copied ? "success" : "error"
    );
  }

  async function pasteActive() {
    const session = activeSession();
    if (!session) return;
    const text = String(await window.OrbitUtils?.readText?.() ?? "");
    const sanitized = text.replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, "");
    if (!sanitized) {
      notify(t("剪贴板为空或无法读取", "Clipboard is empty or unavailable"), "warning");
      return;
    }
    if (typeof session.term?.paste === "function") {
      session.term.paste(sanitized);
    } else {
      sendInputText(session, sanitized);
    }
    session.term?.focus?.();
  }

  async function handleRootContextMenu(event) {
    if (!event.target?.closest?.(".terminal-screen")) return;
    event.preventDefault();
    event.stopPropagation();
    const session = activeSession();
    const selection = window.OrbitTerminalCore?.terminalSelection?.(session?.term) || "";
    if (selection) {
      const copied = await window.OrbitTerminalCore?.copyText?.(selection);
      notify(
        copied
          ? t("终端选区已复制", "Terminal selection copied")
          : t("无法写入剪贴板", "Unable to write to clipboard"),
        copied ? "success" : "error"
      );
      return;
    }
    await pasteActive();
  }

  function clearActive() {
    const session = activeSession();
    if (!session?.term) return;
    try {
      session.term.clear();
      session.term.focus();
    } catch {}
    session.hasOutput = false;
    updateToolbar(session);
  }

  function applySplitPercent(value, persist = true) {
    const numeric = Number(value);
    state.splitPercent = Math.min(
      MAX_SPLIT,
      Math.max(MIN_SPLIT, Number.isFinite(numeric) ? numeric : DEFAULT_SPLIT)
    );
    applyLayoutAttributes();
    if (persist) {
      try {
        window.localStorage?.setItem(SPLIT_STORAGE_KEY, String(state.splitPercent));
      } catch {}
    }
    scheduleFit();
  }

  function setSplitPercent(value) {
    applySplitPercent(value, true);
  }

  function handleSplitterPointerDown(event) {
    if (state.layoutMode === "terminal") return;
    if (event.button !== undefined && event.button !== 0) return;
    const workspace = state.root?.querySelector(".terminal-workspace");
    const pane = state.root?.querySelector(".terminal-pane");
    const splitter = event.currentTarget;
    if (!workspace || !pane || !splitter) return;
    event.preventDefault();
    state.splitterCleanup?.();
    const total = workspace.getBoundingClientRect().height;
    if (total <= 0) return;
    const startTop = pane.getBoundingClientRect().height;
    const startY = event.clientY;
    const minTop = 190;
    const minBottom = 150;
    try {
      splitter.setPointerCapture?.(event.pointerId);
    } catch {}
    const move = (moveEvent) => {
      const top = Math.min(
        total - minBottom,
        Math.max(minTop, startTop + moveEvent.clientY - startY)
      );
      applySplitPercent((top / total) * 100, false);
    };
    const finish = () => {
      try {
        splitter.releasePointerCapture?.(event.pointerId);
      } catch {}
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", finish);
      window.removeEventListener("pointercancel", finish);
      state.splitterCleanup = null;
      try {
        window.localStorage?.setItem(SPLIT_STORAGE_KEY, String(state.splitPercent));
      } catch {}
      scheduleFit();
    };
    state.splitterCleanup = finish;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", finish);
    window.addEventListener("pointercancel", finish);
  }

  function handleSplitterKeydown(event) {
    if (state.layoutMode === "terminal") return false;
    if (!["ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown"].includes(event.key)) {
      return false;
    }
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Home") applySplitPercent(32);
    else if (event.key === "End") applySplitPercent(70);
    else if (event.key === "ArrowUp" || event.key === "PageUp") {
      applySplitPercent(state.splitPercent - (event.key === "PageUp" ? 8 : 3));
    } else {
      applySplitPercent(state.splitPercent + (event.key === "PageDown" ? 8 : 3));
    }
    return true;
  }

  function setLayoutMode(mode, options = {}) {
    const normalized = defaultLayoutMode(mode);
    state.layoutMode = normalized;
    applyLayoutAttributes();
    const session = activeSession();
    if (normalized === "workspace" && session && window.OrbitTerminalFiles?.show) {
      window.OrbitTerminalFiles.show(session.machine);
    }
    scheduleFit();
    if (options.focus === "files" && normalized === "workspace") {
      requestAnimationFrame(focusFiles);
    } else if (options.focus !== "files" && session) {
      requestAnimationFrame(focusTerminal);
    }
    return normalized;
  }

  function toggleFullscreen() {
    setFullscreen(!state.fullscreen);
  }

  function setFullscreen(enabled) {
    state.fullscreen = Boolean(enabled);
    if (!state.root) return state.fullscreen;
    const drawer = drawerElement();
    drawer.classList.toggle("is-fullscreen", state.fullscreen);
    const button = drawer.querySelector('[data-terminal-action="fullscreen"]');
    if (button) {
      button.setAttribute("aria-pressed", String(state.fullscreen));
      button.title = state.fullscreen
        ? t("恢复默认高度", "Restore default height")
        : t("切换工作区高度", "Toggle workspace height");
      button.setAttribute("aria-label", button.title);
    }
    scheduleFit();
    return state.fullscreen;
  }

  function hidePanel() {
    closeSessionMenu();
    if (state.root) state.root.hidden = true;
  }

  function showPanel() {
    ensureRoot();
    if (!state.activeId && state.sessions.size) {
      state.activeId = [...state.sessions.keys()][0];
    }
    mountActiveSession();
    scheduleFit();
  }

  async function open(machineId, machineOverride, options = {}) {
    const machine = { ...(machineOverride || machineFromId(machineId)) };
    ensureRoot();
    closeSessionMenu();
    const selectedMode = options.mode
      ? defaultLayoutMode(options.mode)
      : state.layoutMode;
    state.layoutMode = selectedMode;
    applyLayoutAttributes();
    const existing = options.newSession
      ? null
      : [...state.sessions.values()]
          .filter((session) => session.machineId === machineId)
          .sort((left, right) => Number(right.order || 0) - Number(left.order || 0))[0];
    if (existing) {
      state.activeId = existing.id;
      existing.machine = { ...existing.machine, ...machine };
      mountActiveSession();
      if (state.layoutMode === "workspace" && window.OrbitTerminalFiles?.show) {
        window.OrbitTerminalFiles.show(existing.machine);
      }
      if (existing.status === "disconnected" || existing.status === "error") {
        await reconnect(existing);
      } else {
        scheduleFit();
        if (options.mode === "files") requestAnimationFrame(focusFiles);
        else requestAnimationFrame(focusTerminal);
      }
      return existing;
    }

    const session = createSession(machineId, machine);
    state.activeId = session.id;
    if (state.layoutMode === "workspace" && !window.OrbitTerminalFiles?.show) {
      notify(t("文件树模块尚未加载，仅显示终端", "File tree module is unavailable; showing terminal only"), "warning");
      state.layoutMode = "terminal";
      applyLayoutAttributes();
    }
    mountActiveSession();
    await new Promise((resolve) => {
      const frame = window.requestAnimationFrame || ((callback) => setTimeout(callback, 0));
      frame(resolve);
    });
    if (state.sessions.get(session.id) !== session) return session;
    fitSession(session);
    if (!isSupported()) {
      const message = t("终端后端尚未启用", "Terminal backend is not enabled");
      session.messages.push(message);
      setStatus(session, "error", message);
      return session;
    }
    await connectSession(session);
    if (state.sessions.get(session.id) !== session) return session;
    if (options.mode === "files") requestAnimationFrame(focusFiles);
    else requestAnimationFrame(focusTerminal);
    return session;
  }

  async function reconnect(session = activeSession()) {
    if (!session) return false;
    session.messages = [];
    session.hasOutput = false;
    resetShellIntegration(session);
    if (session.term) {
      try {
        session.term.reset();
      } catch {}
    }
    ensureShellIntegration(session);
    return connectSession(session);
  }

  async function disconnect(session = activeSession(), remove = false) {
    if (!session) return;
    session.connectToken += 1;
    session.connectedOnce = false;
    session.ready = false;
    const targetId = session.id;
    const api = bridge();
    const closePromise = typeof api.closeTerminal === "function"
      ? Promise.resolve(api.closeTerminal(targetId)).catch(() => {})
      : Promise.resolve();
    session.pendingClose = closePromise;
    if (!remove) {
      setStatus(session, "disconnected", t("会话已断开，可点击重连恢复。", "Session disconnected. Reconnect to resume."));
    }
    await closePromise;
    if (session.pendingClose === closePromise) session.pendingClose = null;
    if (state.sessions.get(session.id) !== session) return;
    if (remove) {
      const machineId = session.machineId;
      const wasActive = state.activeId === session.id;
      const ordered = orderedSessions();
      const closingIndex = ordered.findIndex((candidate) => candidate.id === session.id);
      disposeSessionTerminal(session);
      state.sessions.delete(session.id);
      state.unmatchedMessages = state.unmatchedMessages.filter(
        (message) => message?.sessionId !== session.id
      );
      if (wasActive) {
        const remaining = orderedSessions();
        const nextIndex = Math.min(closingIndex, remaining.length - 1);
        state.activeId = remaining[nextIndex]?.id || null;
        mountActiveSession();
      } else {
        renderSessionTabs({ revealActive: true });
      }
      const machineStillOpen = [...state.sessions.values()]
        .some((candidate) => candidate.machineId === machineId);
      if (!machineStillOpen) {
        window.OrbitTerminalFiles?.clearMachine?.(machineId);
      }
      return;
    }
  }

  function handleRootClick(event) {
    const target = event.target.closest("[data-terminal-action]");
    if (!target || !state.root?.contains(target)) {
      if (state.sessionMenuOpen &&
          !event.target.closest?.(".terminal-session-picker")) {
        closeSessionMenu();
      }
      return;
    }
    const action = target.dataset.terminalAction;
    if (state.sessionMenuOpen &&
        action !== "toggle-session-menu" &&
        action !== "new-session" &&
        !event.target.closest?.(".terminal-session-picker")) {
      closeSessionMenu();
    }
    if (action === "toggle-session-menu") {
      event.preventDefault();
      toggleSessionMenu();
      return;
    }
    if (action === "new-session") {
      event.preventDefault();
      const machineId = target.dataset.machineId || "";
      closeSessionMenu();
      void startNewSession(machineId);
      return;
    }
    if (action === "switch-session") {
      event.preventDefault();
      switchSession(target.dataset.sessionId);
      return;
    }
    if (action === "close-session-tab") {
      event.preventDefault();
      event.stopPropagation();
      const session = state.sessions.get(String(target.dataset.sessionId || ""));
      if (session) void disconnect(session, true);
      return;
    }
    if (action === "hide") {
      hidePanel();
      return;
    }
    if (action === "clear") {
      clearActive();
      return;
    }
    if (action === "copy") {
      void copyActive();
      return;
    }
    if (action === "paste") {
      void pasteActive();
      return;
    }
    if (action === "fullscreen") {
      toggleFullscreen();
      return;
    }
    if (action === "font-smaller") {
      changeFontSize(-0.5);
      return;
    }
    if (action === "font-larger") {
      changeFontSize(0.5);
      return;
    }
    if (action === "disconnect") {
      void disconnect(activeSession(), false);
      return;
    }
    if (action === "close-session") {
      void disconnect(activeSession(), true);
      return;
    }
    if (action === "reconnect") {
      void reconnect(activeSession());
      return;
    }
    if (action === "layout-workspace") {
      setLayoutMode("workspace");
      return;
    }
    if (action === "layout-terminal") {
      setLayoutMode("terminal");
    }
  }

  function handleRootKeydown(event) {
    if (state.sessionMenuOpen && ["ArrowDown", "ArrowUp"].includes(event.key)) {
      const items = [...(state.root?.querySelectorAll(".terminal-session-menu-item") || [])];
      if (items.length) {
        event.preventDefault();
        event.stopPropagation();
        const current = items.indexOf(document.activeElement);
        const direction = event.key === "ArrowDown" ? 1 : -1;
        const next = current < 0
          ? 0
          : (current + direction + items.length) % items.length;
        items[next]?.focus?.({ preventScroll: true });
        return;
      }
    }
    if (state.sessionMenuOpen && event.key === "Escape" && !event.isComposing) {
      event.preventDefault();
      event.stopPropagation();
      closeSessionMenu();
      return;
    }
    if (event.target?.matches?.(".terminal-splitter") && handleSplitterKeydown(event)) {
      return;
    }
    if (event.key === "Escape" && !event.isComposing) {
      if (event.target?.closest?.(".terminal-files-pane")) {
        event.stopPropagation();
        return;
      }
      if (event.target?.closest?.(".terminal-screen")) {
        event.stopPropagation();
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      hidePanel();
      return;
    }
    if (handleSessionShortcut(event)) return;
    if (!event.metaKey && !event.ctrlKey) return;
    const key = String(event.key || "").toLowerCase();
    if (key === "=" || key === "+") {
      event.preventDefault();
      changeFontSize(0.5);
    } else if (key === "-" || key === "_") {
      event.preventDefault();
      changeFontSize(-0.5);
    } else if (key === "0") {
      event.preventDefault();
      setFontSize(12.5);
    } else if (event.shiftKey && key === "e") {
      event.preventDefault();
      event.stopPropagation();
      hidePanel();
    }
  }

  function byteLengthOfText(text) {
    const value = String(text ?? "");
    try {
      if (!sharedTextEncoder) sharedTextEncoder = new TextEncoder();
      return sharedTextEncoder.encode(value).byteLength;
    } catch {
      return value.length;
    }
  }

  let toolbarUpdateTimer = null;
  let toolbarUpdateSession = null;

  function scheduleToolbarUpdate(session) {
    toolbarUpdateSession = session;
    if (toolbarUpdateTimer) return;
    toolbarUpdateTimer = setTimeout(() => {
      toolbarUpdateTimer = null;
      const target = toolbarUpdateSession;
      toolbarUpdateSession = null;
      if (target) updateToolbar(target);
    }, 120);
  }

  function acknowledgeOutput(session, bytes) {
    if (!session || !bytes) return;
    const api = bridge();
    const ack = typeof api.ackTerminal === "function"
      ? api.ackTerminal
      : typeof api.sendTerminalAck === "function"
        ? api.sendTerminalAck
        : null;
    if (!ack) return;
    Promise.resolve(ack.call(api, session.id, bytes)).catch(() => {});
  }

  function handleTerminalMessage(message) {
    if (!message || typeof message !== "object") return;
    const session = [...state.sessions.values()]
      .reverse()
      .find((candidate) => candidate.id === message.sessionId);
    if (!session) {
      const timestamp = Date.now();
      state.unmatchedMessages.push({
        ...message,
        _bufferedAt: timestamp
      });
      if (state.unmatchedMessages.length > 48) {
        state.unmatchedMessages = state.unmatchedMessages.slice(-48);
      }
      return;
    }
    if (message.type === "data") {
      createTerminalInstance(session);
      const text = String(message.data ?? "");
      const bytes = byteLengthOfText(text);
      const displayText = session.shellIntegration
        ? session.shellIntegration.filterOutput?.(text) ?? text
        : text;
      session.shellIntegration?.noteOutput?.(displayText);
      try {
        if (session.term && typeof session.term.write === "function") {
          session.term.write(displayText, () => acknowledgeOutput(session, bytes));
        } else {
          acknowledgeOutput(session, bytes);
        }
      } catch {
        acknowledgeOutput(session, bytes);
      }
      session.hasOutput = true;
      if (session === activeSession()) {
        const idle = state.root?.querySelector(".terminal-idle");
        if (idle && session.status === "connected") idle.hidden = true;
        scheduleToolbarUpdate(session);
      }
    } else if (message.type === "exit") {
      session.ready = false;
      const status = message.exitCode === 0 ? "disconnected" : "error";
      const text = message.exitCode === 0
        ? t("远程会话已结束", "Remote session ended")
        : t(`会话退出，代码 ${message.exitCode ?? "未知"}`, `Session exited with code ${message.exitCode ?? "unknown"}`);
      setStatus(session, status, text);
    } else if (message.type === "error") {
      session.ready = false;
      setStatus(session, "error", message.message || t("终端连接异常", "Terminal connection error"));
    } else if (message.type === "ready") {
      session.ready = true;
      session.shellIntegration?.noteReady?.(message.shellHint || session.shellHint || "");
      if (session.status === "connecting") {
        setStatus(session, "connected");
      }
    }
  }

  function bindBridgeListener() {
    if (state.listenerBound) return;
    const api = bridge();
    if (typeof api.onTerminalData !== "function") return;
    state.listenerBound = true;
    api.onTerminalData((message) => {
      const now = Date.now();
      state.unmatchedMessages = state.unmatchedMessages.filter(
        (entry) => now - Number(entry._bufferedAt || now) < 10000
      );
      handleTerminalMessage(message);
    });
  }

  function install(options = {}) {
    if (typeof options.resolveMachine === "function") {
      state.resolveMachine = options.resolveMachine;
    }
    if (typeof options.listMachines === "function") {
      state.listMachines = options.listMachines;
    }
    if (typeof options.translate === "function") {
      state.translate = options.translate;
    }
    if (typeof options.toast === "function") {
      state.toast = options.toast;
    }
    state.installation = {
      resolveMachine: state.resolveMachine,
      listMachines: state.listMachines,
      translate: state.translate,
      toast: state.toast
    };
    bindBridgeListener();
    if (state.root) renderSessionMenu();
  }

  function focusInput() {
    focusTerminal();
  }

  function isScreenFocused() {
    if (!state.root || state.root.hidden) return false;
    const active = document.activeElement;
    return Boolean(active && state.root.contains(active));
  }

  window.OrbitTerminal = {
    ANSI_COLORS: [...ANSI_COLORS, ...ANSI_BRIGHT],
    MAX_HISTORY_LINES,
    MAX_HISTORY_CHARS,
    ansiToHtml,
    ansiToPlain,
    stripAnsi,
    escapeHtml,
    install,
    open,
    reconnect,
    disconnect,
    hidePanel,
    showPanel,
    clearActive,
    copyActive,
    changeFontSize,
    toggleFullscreen,
    setFullscreen,
    setLayoutMode,
    setSplitPercent,
    focusInput,
    isScreenFocused,
    isSupported,
    get fontSize() {
      return state.fontSize;
    },
    get activeId() {
      return state.activeId;
    },
    get sessions() {
      return state.sessions;
    },
    get layoutMode() {
      return state.layoutMode;
    },
    get splitPercent() {
      return state.splitPercent;
    }
  };
})();
