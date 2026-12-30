(function () {
  "use strict";

  const Utils = window.OrbitUtils || {};
  const state = {
    machine: null,
    tunnels: [],
    active: new Set(),
    runtime: new Map(),
    loading: false,
    refreshing: false,
    busyId: "",
    error: "",
    confirmDeleteId: "",
    generation: 0,
    requestSeq: 0,
    pollTimer: null,
    poller: null,
    hooks: null,
    root: null,
    form: {
      name: "",
      localPort: "",
      remoteHost: "127.0.0.1",
      remotePort: ""
    }
  };

  function escapeHtml(value) {
    if (typeof Utils.escapeHtml === "function") return Utils.escapeHtml(value);
    return String(value ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function t(zh, en) {
    if (typeof Utils.t === "function") {
      return Utils.t(zh, en, {
        translate: state.hooks?.translate,
        lang: document.documentElement?.lang
      });
    }
    if (typeof state.hooks?.translate === "function") {
      return state.hooks.translate(zh, en);
    }
    return String(document.documentElement?.lang || "zh-CN").toLowerCase().startsWith("en")
      ? en
      : zh;
  }

  function icon(name, size = 15) {
    return window.OrbitIcons?.get?.(name, size) || "";
  }

  function toast(message, kind = "info") {
    state.hooks?.toast?.(message, kind);
  }

  function api() {
    return state.hooks?.api || window.OrbitApi;
  }

  function bridge() {
    return window.orbit?.tunnels || null;
  }

  function normalizePort(value, fallbackLabel, min, max) {
    const port = Number(value);
    if (!Number.isInteger(port) || port < min || port > max) {
      throw new Error(t(
        `${fallbackLabel}必须是 ${min}-${max} 的整数`,
        `${fallbackLabel} must be an integer between ${min}-${max}`
      ));
    }
    return port;
  }

  function normalizeRemoteHost(value) {
    const host = String(value || "").trim();
    if (!host || host.length > 255 || /[\u0000-\u0020\u007f]/.test(host)) {
      throw new Error(t("远程主机地址无效", "Invalid remote host"));
    }
    if (/^-/.test(host) || /[;&|`$<>]/.test(host)) {
      throw new Error(t("远程主机地址包含非法字符", "Remote host contains unsupported characters"));
    }
    return host;
  }

  function activeRuntimeIds() {
    return new Set([...state.active]);
  }

  function isRunning(tunnel) {
    return tunnelRuntimeStatus(tunnel) === "running";
  }

  function runtimeEntry(tunnel) {
    return state.runtime.get(`forward:${tunnel.id}`) || null;
  }

  function tunnelRuntimeStatus(tunnel) {
    const entry = runtimeEntry(tunnel);
    const status = String(entry?.status || "").toLowerCase();
    if (status === "running" && activeRuntimeIds().has(`forward:${tunnel.id}`)) {
      return "running";
    }
    if (status === "starting") return "starting";
    if (status === "error") return "error";
    return "stopped";
  }

  function applyRuntimeSnapshot(runtimeInput) {
    const list = Array.isArray(runtimeInput) ? runtimeInput : [];
    const runtime = new Map();
    const active = new Set();
    for (const item of list) {
      if (!item) continue;
      if (typeof item === "string") {
        const id = item.trim();
        if (!id) continue;
        runtime.set(id, { id, status: "unknown" });
        continue;
      }
      const id = String(item.id || "").trim();
      if (!id) continue;
      const normalized = { ...item, id, status: String(item.status || "error") };
      runtime.set(id, normalized);
      if (normalized.status === "running") active.add(id);
    }
    state.runtime = runtime;
    state.active = active;
    return { runtime, active };
  }

  function currentContext() {
    return {
      generation: state.generation,
      machineId: state.machine?.id || ""
    };
  }

  function isCurrentContext(context) {
    return Boolean(
      context &&
      context.generation === state.generation &&
      context.machineId &&
      context.machineId === state.machine?.id
    );
  }

  function viewFingerprint() {
    const tunnels = state.tunnels.map((tunnel) => [
      tunnel.id,
      tunnel.name || "",
      tunnel.localPort,
      tunnel.remoteHost || "",
      tunnel.remotePort,
      Boolean(tunnel.running)
    ]);
    const runtime = [...state.runtime.entries()]
      .sort(([left], [right]) => left.localeCompare(right))
      .map(([id, entry]) => [
        id,
        entry.status || "",
        entry.error || "",
        entry.port || entry.localPort || 0
      ]);
    return JSON.stringify({ tunnels, runtime, error: state.error });
  }

  function stopPolling() {
    if (state.poller) {
      state.poller.stop();
      state.poller = null;
      state.pollTimer = null;
      return;
    }
    if (state.pollTimer) {
      clearInterval(state.pollTimer);
      state.pollTimer = null;
    }
    if (state.visibilityHandler) {
      document.removeEventListener?.("visibilitychange", state.visibilityHandler);
      state.visibilityHandler = null;
    }
  }

  function hasStartingTunnel() {
    return state.tunnels.some((tunnel) => tunnelRuntimeStatus(tunnel) === "starting");
  }

  function isInteractionBusy() {
    return Boolean(state.busyId) || hasStartingTunnel();
  }

  function startPolling() {
    stopPolling();
    if (typeof Utils.createVisibilityPoller === "function") {
      state.poller = Utils.createVisibilityPoller(
        () => refresh({ silent: true }),
        2000,
        () => Boolean(state.machine) && !state.busyId && !state.loading && !state.refreshing
      );
      state.pollTimer = state.poller;
      state.poller.start();
      return;
    }
    state.visibilityHandler = () => {
      if (document.hidden) return;
      if (!state.machine || state.busyId || state.loading || state.refreshing) return;
      void refresh({ silent: true });
    };
    document.addEventListener?.("visibilitychange", state.visibilityHandler);
    state.pollTimer = setInterval(() => {
      if (document.hidden) return;
      if (!state.machine || state.busyId || state.loading || state.refreshing) return;
      void refresh({ silent: true });
    }, 2000);
  }

  function renderRow(tunnel) {
    const running = isRunning(tunnel);
    const runtime = runtimeEntry(tunnel);
    const runtimeStatus = tunnelRuntimeStatus(tunnel);
    const starting = runtimeStatus === "starting";
    const failed = runtimeStatus === "error";
    const busy = state.busyId === tunnel.id || starting;
    const controlsDisabled = isInteractionBusy();
    const localAddress = `127.0.0.1:${tunnel.localPort}`;
    const remoteAddress = `${tunnel.remoteHost || "127.0.0.1"}:${tunnel.remotePort}`;
    const confirming = state.confirmDeleteId === tunnel.id;
    const statusClass = running
      ? "is-running"
      : starting
        ? "is-starting"
        : failed
          ? "is-error"
          : "is-stopped";
    const statusLabel = running
      ? t("运行中", "Running")
      : starting
        ? t("启动中…", "Starting…")
        : failed
          ? t("启动失败", "Failed")
          : t("已停止", "Stopped");
    const errorText = failed
      ? String(runtime?.error || t("SSH 转发进程已异常退出", "SSH forward process exited unexpectedly"))
      : "";
    return `<article class="tunnel-row ${running ? "is-running" : ""} ${failed ? "is-error" : ""} ${busy ? "is-busy" : ""}" data-tunnel-id="${escapeHtml(tunnel.id)}">
      <div class="tunnel-row-main">
        <div class="tunnel-row-icon">${icon("arrowUpRight", 17)}</div>
        <div class="tunnel-row-copy">
          <div class="tunnel-row-title">
            <strong>${escapeHtml(tunnel.name || t("端口映射", "Port forward"))}</strong>
            <span class="tunnel-state ${statusClass}">${escapeHtml(statusLabel)}</span>
          </div>
          <div class="tunnel-route-line">
            <code>${escapeHtml(localAddress)}</code>
            <span class="tunnel-arrow" aria-hidden="true">→</span>
            <code>${escapeHtml(remoteAddress)}</code>
          </div>
          ${errorText ? `<div class="tunnel-row-error" title="${escapeHtml(errorText)}">${escapeHtml(errorText)}</div>` : ""}
        </div>
      </div>
      <div class="tunnel-row-actions">
        <button class="btn btn-ghost btn-sm" type="button" data-tunnel-action="copy" data-id="${escapeHtml(tunnel.id)}">${icon("copy", 13)} ${t("复制本地地址", "Copy local")}</button>
        <button class="btn ${running ? "btn-secondary" : "btn-primary"} btn-sm" type="button" data-tunnel-action="${running ? "stop" : "start"}" data-id="${escapeHtml(tunnel.id)}" ${controlsDisabled ? "disabled" : ""}>${busy ? t("处理中…", "Working…") : running ? `${icon("power", 13)} ${t("停止", "Stop")}` : `${icon("play", 13)} ${t("启动", "Start")}`}</button>
        ${confirming
          ? `<button class="btn btn-danger btn-sm" type="button" data-tunnel-action="delete-confirm" data-id="${escapeHtml(tunnel.id)}" ${controlsDisabled ? "disabled" : ""}>${t("确认删除", "Confirm")}</button>
             <button class="btn btn-ghost btn-sm" type="button" data-tunnel-action="delete-cancel">${t("取消", "Cancel")}</button>`
          : `<button class="btn btn-ghost btn-icon btn-sm" type="button" data-tunnel-action="delete" data-id="${escapeHtml(tunnel.id)}" title="${t("删除映射", "Delete forward")}" aria-label="${t("删除映射", "Delete forward")}" ${controlsDisabled ? "disabled" : ""}>${icon("trash", 14)}</button>`}
      </div>
    </article>`;
  }

  function renderShell() {
    const root = state.root;
    if (!root || !state.machine) return;
    const machine = state.machine;
    const target = `${machine.userName || machine.user || "root"}@${machine.ip || "-"}:${machine.port || 22}`;
    const runningCount = state.tunnels.filter(isRunning).length;
    const failedCount = state.tunnels.filter((tunnel) => tunnelRuntimeStatus(tunnel) === "error").length;
    const interactionBusy = isInteractionBusy();
    root.innerHTML = `<div class="port-forward-shell">
      <header class="port-forward-hero">
        <div class="port-forward-identity">
          <div class="port-forward-mark">${icon("arrowUpRight", 20)}</div>
          <div>
            <h3>${escapeHtml(machine.name || t("远程节点", "Remote node"))}</h3>
            <p>${escapeHtml(target)}</p>
          </div>
        </div>
        <div class="port-forward-summary" data-port-forward-summary>
          <span><strong>${state.tunnels.length}</strong> ${t("条映射", "forwards")}</span>
          <span class="is-running"><strong>${runningCount}</strong> ${t("运行中", "running")}</span>
          ${failedCount ? `<span class="is-error"><strong>${failedCount}</strong> ${t("失败", "failed")}</span>` : ""}
        </div>
      </header>

      <form class="port-forward-form" data-port-forward-form>
        <div class="port-forward-form-head">
          <div>
            <strong>${t("新建本地端口映射", "New local port forward")}</strong>
            <span>${t("将本机 127.0.0.1 端口安全转发到服务器可达的地址。", "Forward a local 127.0.0.1 port to an address reachable from the server.")}</span>
          </div>
        </div>
        <div class="port-forward-fields">
          <label class="port-forward-field is-wide">
            <span>${t("名称（可选）", "Name (optional)")}</span>
            <input class="field" name="name" value="${escapeHtml(state.form.name)}" maxlength="40" placeholder="${t("例如：内部 Grafana", "e.g. Internal Grafana")}" autocomplete="off">
          </label>
          <label class="port-forward-field">
            <span>${t("本地端口", "Local port")}<em>*</em></span>
            <input class="field" name="localPort" type="number" min="1024" max="65535" value="${escapeHtml(state.form.localPort)}" placeholder="18080" required>
          </label>
          <label class="port-forward-field">
            <span>${t("远程主机", "Remote host")}<em>*</em></span>
            <input class="field" name="remoteHost" value="${escapeHtml(state.form.remoteHost)}" placeholder="127.0.0.1" required autocomplete="off" spellcheck="false">
          </label>
          <label class="port-forward-field">
            <span>${t("远程端口", "Remote port")}<em>*</em></span>
            <input class="field" name="remotePort" type="number" min="1" max="65535" value="${escapeHtml(state.form.remotePort)}" placeholder="3000" required>
          </label>
          <button class="btn btn-primary port-forward-create" type="submit" ${interactionBusy ? "disabled" : ""}>${icon("plus", 14)} ${state.busyId === "create" ? t("正在建立…", "Connecting…") : interactionBusy ? t("处理中…", "Working…") : t("创建并启动", "Create & start")}</button>
        </div>
      </form>

      <div class="port-forward-error" role="alert" data-port-forward-error ${state.error ? "" : "hidden"}>${state.error ? `${icon("warning", 15)}<span>${escapeHtml(state.error)}</span>` : ""}</div>
      <section class="port-forward-list" aria-label="${escapeHtml(t("端口映射列表", "Port forwards"))}">
        <div class="port-forward-list-head">
          <span>${t("已保存的映射", "Saved forwards")}</span>
          <button class="btn btn-ghost btn-sm" type="button" data-tunnel-action="refresh" ${state.loading ? "disabled" : ""}>${icon("refresh", 13)} ${state.loading ? t("同步中…", "Syncing…") : t("刷新", "Refresh")}</button>
        </div>
        <div class="port-forward-rows" data-port-forward-rows>
        ${state.loading && !state.tunnels.length
          ? `<div class="port-forward-empty">${icon("refresh", 24)}<span>${t("正在读取端口映射…", "Loading port forwards…")}</span></div>`
          : state.tunnels.length
            ? state.tunnels.map(renderRow).join("")
            : `<div class="port-forward-empty">
                ${icon("arrowUpRight", 28)}
                <strong>${t("还没有端口映射", "No port forwards yet")}</strong>
                <span>${t("添加一条映射后，即可从本机访问服务器内网服务。", "Add a forward to reach intranet services from this Mac.")}</span>
              </div>`}
        </div>
      </section>
      <p class="port-forward-note">${icon("shield", 13)} ${t("映射仅监听 127.0.0.1，不对局域网或公网暴露；停止应用后台服务或退出应用会关闭全部转发。", "Forwards bind to 127.0.0.1 only. Stopping the app service or quitting the app closes every forward.")}</p>
    </div>`;
  }

  function summaryMarkup() {
    const runningCount = state.tunnels.filter(isRunning).length;
    const failedCount = state.tunnels.filter((tunnel) =>
      tunnelRuntimeStatus(tunnel) === "error"
    ).length;
    return `<span><strong>${state.tunnels.length}</strong> ${t("条映射", "forwards")}</span>
      <span class="is-running"><strong>${runningCount}</strong> ${t("运行中", "running")}</span>
      ${failedCount ? `<span class="is-error"><strong>${failedCount}</strong> ${t("失败", "failed")}</span>` : ""}`;
  }

  function rowsMarkup() {
    if (state.loading && !state.tunnels.length) {
      return `<div class="port-forward-empty">${icon("refresh", 24)}<span>${t("正在读取端口映射…", "Loading port forwards…")}</span></div>`;
    }
    if (state.tunnels.length) {
      return state.tunnels.map(renderRow).join("");
    }
    return `<div class="port-forward-empty">
      ${icon("arrowUpRight", 28)}
      <strong>${t("还没有端口映射", "No port forwards yet")}</strong>
      <span>${t("添加一条映射后，即可从本机访问服务器内网服务。", "Add a forward to reach intranet services from this Mac.")}</span>
    </div>`;
  }

  function syncFormValues(shell) {
    for (const input of shell.querySelectorAll("[data-port-forward-form] [name]")) {
      if (!Object.prototype.hasOwnProperty.call(state.form, input.name)) continue;
      const nextValue = String(state.form[input.name] ?? "");
      if (input.value !== nextValue) input.value = nextValue;
    }
  }

  function updateShell(options = {}) {
    const shell = state.root?.querySelector(".port-forward-shell");
    if (!shell) return;
    const summary = shell.querySelector("[data-port-forward-summary]");
    if (summary) summary.innerHTML = summaryMarkup();
    const errorNode = shell.querySelector("[data-port-forward-error]");
    if (errorNode) {
      errorNode.hidden = !state.error;
      errorNode.innerHTML = state.error
        ? `${icon("warning", 15)}<span>${escapeHtml(state.error)}</span>`
        : "";
    }
    const refreshButton = shell.querySelector('[data-tunnel-action="refresh"]');
    if (refreshButton) {
      refreshButton.disabled = Boolean(state.loading);
      refreshButton.innerHTML = `${icon("refresh", 13)} ${state.loading ? t("同步中…", "Syncing…") : t("刷新", "Refresh")}`;
    }
    const createButton = shell.querySelector(".port-forward-create");
    if (createButton) {
      const interactionBusy = isInteractionBusy();
      createButton.disabled = interactionBusy;
      createButton.innerHTML = `${icon("plus", 14)} ${state.busyId === "create" ? t("正在建立…", "Connecting…") : interactionBusy ? t("处理中…", "Working…") : t("创建并启动", "Create & start")}`;
    }
    const rows = shell.querySelector("[data-port-forward-rows]");
    if (rows) {
      const active = typeof document !== "undefined" ? document.activeElement : null;
      const rowFocused = Boolean(active && rows.contains?.(active));
      const preserveRows = options.preserveRows === true &&
        (rowFocused || Boolean(state.confirmDeleteId) || isInteractionBusy());
      if (!preserveRows) rows.innerHTML = rowsMarkup();
    }
    syncFormValues(shell);
  }

  function render(options = {}) {
    const root = state.root;
    const machine = state.machine;
    if (!root || !machine) return;
    const contextKey = `${machine.id || ""}|${machine.ip || ""}|${machine.port || 22}|${machine.userName || machine.user || ""}`;
    const canQuery = typeof root.querySelector === "function";
    if (!canQuery || state.shellKey !== contextKey ||
        !root.querySelector(".port-forward-shell")) {
      state.shellKey = contextKey;
      renderShell();
    } else {
      updateShell(options);
    }
  }

  async function refresh(options = {}) {
    if (!state.machine) return;
    const context = currentContext();
    const requestSeq = ++state.requestSeq;
    const silent = Boolean(options.silent);
    state.refreshing = true;
    const beforeFingerprint = viewFingerprint();
    let needsRender = !silent;
    if (!silent) {
      state.loading = true;
      state.error = "";
      render();
    }
    const isCurrentRequest = () =>
      isCurrentContext(context) && requestSeq === state.requestSeq;
    try {
      const runtimePromise = bridge()?.list
        ? Promise.resolve(bridge().list())
        : Promise.resolve([]);
      const [storedResult, runtimeResult] = await Promise.allSettled([
        api().multiPost("/tunnel/list", { machineId: context.machineId }),
        runtimePromise
      ]);
      if (!isCurrentRequest()) return;
      if (storedResult.status === "fulfilled") {
        state.tunnels = Array.isArray(storedResult.value?.list)
          ? storedResult.value.list
          : [];
      } else if (!silent) {
        throw storedResult.reason;
      }
      if (runtimeResult.status === "fulfilled") {
        applyRuntimeSnapshot(runtimeResult.value);
      } else if (!silent) {
        throw runtimeResult.reason;
      }
      const stale = state.tunnels.filter((tunnel) =>
        Boolean(tunnel.running) && !state.active.has(`forward:${tunnel.id}`)
      );
      await Promise.all(stale.map((tunnel) =>
        api().multiPost("/tunnel/stop", { id: tunnel.id }).catch(() => null)
      ));
      if (!isCurrentRequest()) return;
      for (const tunnel of stale) {
        tunnel.running = false;
      }
      if (silent && viewFingerprint() !== beforeFingerprint) {
        needsRender = true;
      }
    } catch (error) {
      if (!isCurrentRequest()) return;
      if (!silent) {
        state.error = error?.message || String(error) || t("读取端口映射失败", "Unable to load port forwards");
      }
    } finally {
      if (!isCurrentRequest()) return;
      state.refreshing = false;
      if (!silent) state.loading = false;
      if (needsRender) render({ preserveRows: silent });
    }
  }

  async function startTunnel(tunnel, options = {}) {
    if (!tunnel || !bridge()?.start) {
      throw new Error(t("端口转发桥接不可用", "Port-forward bridge is unavailable"));
    }
    const context = options.context || currentContext();
    const machineId = tunnel.machineId || context.machineId;
    if (!machineId) throw new Error(t("缺少节点标识", "Missing node id"));
    let started = false;
    try {
      const response = await bridge().start({
        id: tunnel.id,
        machineId,
        localPort: Number(tunnel.localPort),
        remoteHost: tunnel.remoteHost || "127.0.0.1",
        remotePort: Number(tunnel.remotePort)
      });
      if (!response?.ok) throw new Error(response?.error || t("端口映射启动失败", "Unable to start forward"));
      started = true;
      await api().multiPost("/tunnel/start", { id: tunnel.id });
      if (isCurrentContext(context)) {
        const runtimeId = `forward:${tunnel.id}`;
        const entry = response?.entry || {
          id: runtimeId,
          status: "running",
          localPort: Number(tunnel.localPort),
          remoteHost: tunnel.remoteHost || "127.0.0.1",
          remotePort: Number(tunnel.remotePort)
        };
        const normalized = { ...entry, id: runtimeId, status: entry.status || "running" };
        state.runtime.set(runtimeId, normalized);
        if (normalized.status === "running") state.active.add(runtimeId);
      }
    } catch (error) {
      if (started && bridge()?.stop) {
        await Promise.resolve(bridge().stop(tunnel.id)).catch(() => null);
      }
      throw error;
    }
  }

  async function stopTunnel(tunnel, options = {}) {
    if (!tunnel) return;
    const context = options.context || currentContext();
    if (bridge()?.stop) {
      await Promise.resolve(bridge().stop(tunnel.id)).catch(() => null);
    }
    if (isCurrentContext(context)) {
      const runtimeId = `forward:${tunnel.id}`;
      state.active.delete(runtimeId);
      state.runtime.delete(runtimeId);
    }
    await api().multiPost("/tunnel/stop", { id: tunnel.id }).catch(() => null);
  }

  async function handleSubmit(event) {
    const form = event.target.closest("[data-port-forward-form]");
    if (!form) return;
    event.preventDefault();
    if (isInteractionBusy()) return;
    const context = currentContext();
    if (!isCurrentContext(context)) return;
    state.error = "";
    state.form = {
      name: String(form.elements.name?.value || "").trim(),
      localPort: String(form.elements.localPort?.value || "").trim(),
      remoteHost: String(form.elements.remoteHost?.value || "").trim(),
      remotePort: String(form.elements.remotePort?.value || "").trim()
    };
    let localPort;
    let remotePort;
    let remoteHost;
    try {
      localPort = normalizePort(state.form.localPort, t("本地端口", "Local port"), 1024, 65535);
      remotePort = normalizePort(state.form.remotePort, t("远程端口", "Remote port"), 1, 65535);
      remoteHost = normalizeRemoteHost(state.form.remoteHost);
    } catch (error) {
      state.error = error.message;
      render();
      return;
    }
    state.busyId = "create";
    render();
    try {
      const tunnel = await api().multiPost("/tunnel/add", {
        machineId: context.machineId,
        name: state.form.name || `${remoteHost}:${remotePort}`,
        localPort,
        remoteHost,
        remotePort,
        running: false
      });
      if (!isCurrentContext(context)) return;
      state.tunnels.unshift(tunnel);
      state.form = { name: "", localPort: "", remoteHost: "127.0.0.1", remotePort: "" };
      state.busyId = tunnel.id;
      render();
      await startTunnel(tunnel, { context });
      if (!isCurrentContext(context)) return;
      state.busyId = "";
      toast(t(`已启动 127.0.0.1:${localPort} → ${remoteHost}:${remotePort}`, `Started 127.0.0.1:${localPort} → ${remoteHost}:${remotePort}`), "success");
      await refresh();
    } catch (error) {
      if (!isCurrentContext(context)) return;
      state.busyId = "";
      state.error = error?.message || String(error) || t("创建端口映射失败", "Unable to create forward");
      toast(state.error, "error");
      render();
    }
  }

  async function handleAction(button) {
    const action = button.dataset.tunnelAction;
    if (!action) return;
    const context = currentContext();
    if (!isCurrentContext(context)) return;
    if (action === "refresh") {
      await refresh();
      return;
    }
    if (action === "delete-cancel") {
      state.confirmDeleteId = "";
      render();
      return;
    }
    if (action !== "refresh" && action !== "delete-cancel" && action !== "copy" &&
        isInteractionBusy()) {
      return;
    }
    const tunnel = state.tunnels.find((item) => String(item.id) === String(button.dataset.id));
    if (action === "copy" && tunnel) {
      const text = `127.0.0.1:${tunnel.localPort}`;
      const copied = typeof Utils.copyText === "function"
        ? await Utils.copyText(text)
        : await navigator.clipboard.writeText(text).then(() => true, () => false);
      if (copied) {
        toast(t("本地地址已复制", "Local address copied"), "success");
      } else {
        toast(t("无法访问剪贴板", "Clipboard unavailable"), "error");
      }
      return;
    }
    if (action === "delete") {
      state.confirmDeleteId = button.dataset.id || "";
      render();
      return;
    }
    if (!tunnel) return;
    state.busyId = tunnel.id;
    state.error = "";
    render();
    try {
      if (action === "start") {
        await startTunnel(tunnel, { context });
        if (!isCurrentContext(context)) return;
        toast(t("端口映射已启动", "Port forward started"), "success");
      } else if (action === "stop") {
        await stopTunnel(tunnel, { context });
        if (!isCurrentContext(context)) return;
        toast(t("端口映射已停止", "Port forward stopped"));
      } else if (action === "delete-confirm") {
        await stopTunnel(tunnel, { context });
        await api().multiPost("/tunnel/delete", { id: tunnel.id });
        if (!isCurrentContext(context)) return;
        state.tunnels = state.tunnels.filter((item) => item.id !== tunnel.id);
        state.confirmDeleteId = "";
        toast(t("端口映射已删除", "Port forward deleted"));
      }
    } catch (error) {
      if (!isCurrentContext(context)) return;
      state.error = error?.message || String(error) || t("端口映射操作失败", "Port-forward operation failed");
      toast(state.error, "error");
    } finally {
      if (!isCurrentContext(context)) return;
      state.busyId = "";
      render();
    }
  }

  function handleInput(event) {
    const input = event.target.closest("[name]");
    if (!input) return;
    if (Object.prototype.hasOwnProperty.call(state.form, input.name)) {
      state.form[input.name] = input.value;
    }
  }

  function mount(root, machine, hooks = {}) {
    if (!root || !machine) return;
    stopPolling();
    state.generation += 1;
    state.requestSeq += 1;
    state.root = root;
    state.machine = machine;
    state.shellKey = "";
    state.hooks = hooks;
    state.tunnels = [];
    state.active = new Set();
    state.runtime = new Map();
    state.loading = false;
    state.refreshing = false;
    state.busyId = "";
    state.error = "";
    state.confirmDeleteId = "";
    state.form = {
      name: "",
      localPort: "",
      remoteHost: "127.0.0.1",
      remotePort: ""
    };
    root.onclick = (event) => {
      const button = event.target.closest("[data-tunnel-action]");
      if (button) handleAction(button);
    };
    root.oninput = handleInput;
    root.onsubmit = handleSubmit;
    render();
    void refresh();
    startPolling();
  }

  function close() {
    stopPolling();
    state.generation += 1;
    state.requestSeq += 1;
    state.machine = null;
    state.tunnels = [];
    state.active = new Set();
    state.runtime = new Map();
    state.refreshing = false;
    state.root = null;
    state.shellKey = "";
    state.hooks = null;
    state.busyId = "";
    state.error = "";
    state.confirmDeleteId = "";
  }

  window.OrbitPortForwards = {
    mount,
    close,
    refresh,
    startTunnel,
    stopTunnel,
    applyRuntimeSnapshot,
    isRunning,
    tunnelRuntimeStatus,
    normalizePort,
    normalizeRemoteHost,
    get state() {
      return state;
    }
  };
})();
