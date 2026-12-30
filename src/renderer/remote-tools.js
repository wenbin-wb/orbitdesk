(function () {
  "use strict";

  const Icons = window.OrbitIcons;
  const Api = window.OrbitApi;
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

  function formatBytes(value) {
    if (typeof Utils.formatBytes === "function") {
      return Utils.formatBytes(value, { fallback: "0 B" });
    }
    const bytes = Number(value || 0);
    if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(2)} MB`;
    return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
  }

  function normalizeRemotePath(value) {
    if (typeof Utils.normalizeRemotePath === "function") {
      return Utils.normalizeRemotePath(value);
    }
    const raw = String(value ?? "").trim().replace(/\\/g, "/");
    if (!raw) return "/";
    const absolute = raw.startsWith("/");
    const parts = [];
    for (const part of raw.split("/")) {
      if (!part || part === ".") continue;
      if (part === "..") {
        if (parts.length) parts.pop();
        continue;
      }
      parts.push(part);
    }
    const joined = parts.join("/");
    return absolute ? `/${joined}`.replace(/\/+/g, "/") : joined || ".";
  }

  function joinRemotePath(directory, name) {
    if (typeof Utils.joinRemotePath === "function") {
      return Utils.joinRemotePath(directory, name);
    }
    const base = normalizeRemotePath(directory || "/").replace(/\/+$/, "");
    const leaf = String(name || "").replace(/^\/+/, "");
    return normalizeRemotePath(`${base}/${leaf}`);
  }

  function parentRemotePath(value) {
    if (typeof Utils.parentRemotePath === "function") {
      return Utils.parentRemotePath(value);
    }
    const normalized = normalizeRemotePath(value);
    if (normalized === "/" || normalized === ".") return normalized;
    const parts = normalized.split("/").filter(Boolean);
    parts.pop();
    return normalized.startsWith("/") ? `/${parts.join("/")}` : parts.join("/") || ".";
  }

  function basenameRemotePath(value) {
    if (typeof Utils.baseNameRemotePath === "function") {
      return Utils.baseNameRemotePath(value);
    }
    const parts = normalizeRemotePath(value).split("/").filter(Boolean);
    return parts.pop() || "/";
  }

  const state = {
    machine: null,
    mode: "terminal",
    busy: false,
    busyLabel: "",
    command: "",
    result: null,
    remotePath: "/",
    files: [],
    lastPath: "",
    selectedPath: "",
    fileError: "",
    loadFailed: false,
    preview: null,
    dialog: null,
    dialogError: "",
    hooks: null,
    translate: null,
    generation: 0,
    operationSeq: 0
  };

  function icon(name, size = 16) {
    return Icons.get(name, size);
  }

  function t(zh, en) {
    if (typeof state.hooks?.translate === "function") {
      return state.hooks.translate(zh, en);
    }
    if (typeof state.translate === "function") {
      return state.translate(zh, en);
    }
    const language = document.documentElement?.lang || "zh-CN";
    return String(language).toLowerCase().startsWith("en") ? en : zh;
  }

  function toast(message, kind = "info") {
    state.hooks?.toast?.(message, kind);
  }

  function isBusy() {
    return state.busy;
  }

  function currentContext() {
    return {
      generation: state.generation,
      machineId: String(state.machine?.id || "")
    };
  }

  function isCurrentContext(context) {
    return Boolean(
      context &&
      context.generation === state.generation &&
      context.machineId === String(state.machine?.id || "")
    );
  }

  function beginOperation() {
    const context = currentContext();
    if (!isCurrentContext(context)) return null;
    context.seq = ++state.operationSeq;
    return context;
  }

  function isCurrentOperation(context) {
    return Boolean(
      isCurrentContext(context) &&
      context.seq === state.operationSeq
    );
  }

  function renderShell() {
    const machine = state.machine;
    if (!machine) return "";
    const target = `${machine.userName || machine.user || "root"}@${machine.ip || "-"}`;
    return `
      <div class="remote-tools-shell">
        <header class="remote-tools-head">
          <div class="remote-identity">
            <div class="remote-avatar" aria-hidden="true">${icon("terminal", 20)}</div>
            <div>
              <h3>${escapeHtml(machine.name || t("未命名节点", "Untitled node"))}</h3>
              <p>${escapeHtml(target)}:${escapeHtml(machine.port || 22)} · ${escapeHtml(machine.system || "Linux")}</p>
            </div>
          </div>
          <div class="remote-tabs" role="tablist" aria-label="${escapeHtml(t("节点工具", "Node tools"))}">
            <button id="remote-tab-terminal" class="remote-tab ${state.mode === "terminal" ? "is-active" : ""}" type="button" data-action="remote-mode" data-mode="terminal" role="tab" aria-selected="${state.mode === "terminal"}" aria-controls="remote-panel-terminal" tabindex="${state.mode === "terminal" ? "0" : "-1"}">
              ${icon("terminal", 14)} ${t("远程命令", "Remote command")}
            </button>
            <button id="remote-tab-files" class="remote-tab ${state.mode === "files" ? "is-active" : ""}" type="button" data-action="remote-mode" data-mode="files" role="tab" aria-selected="${state.mode === "files"}" aria-controls="remote-panel-files" tabindex="${state.mode === "files" ? "0" : "-1"}">
              ${icon("folder", 14)} ${t("文件浏览", "Files")}
            </button>
          </div>
        </header>
        <div class="remote-tools-body" id="remote-panel-${state.mode}" role="tabpanel" aria-labelledby="remote-tab-${state.mode}" tabindex="0">
          ${state.mode === "terminal" ? renderCommandPane(machine) : renderFilesPane(machine)}
        </div>
        ${renderDialog()}
      </div>`;
  }

  function renderCommandPane(machine) {
    const result = state.result;
    return `
      <form class="remote-command-form" data-form="remote-command">
        <label class="remote-command-label" for="remote-command-input">${t("远程命令", "Remote command")}</label>
        <div class="remote-command-row">
          <span class="remote-prompt" aria-hidden="true">$</span>
          <input id="remote-command-input" class="field remote-command-input" name="command"
            value="${escapeHtml(state.command)}"
            placeholder="${escapeHtml(t("输入远程命令，例如 uptime / df -h", "Enter a remote command, e.g. uptime / df -h"))}"
            autocomplete="off" spellcheck="false" ${state.busy ? "disabled" : ""}>
          <button class="btn btn-primary" type="submit" ${state.busy ? "disabled" : ""}>
            ${state.busy ? t("执行中…", "Running…") : t("运行", "Run")}
          </button>
        </div>
        <p class="remote-hint">${t("命令通过 OpenSSH 在目标节点执行，不经过本地 shell 拼接；凭据仅保存在本地加密存储。", "Commands run on the target through OpenSSH without local shell interpolation. Credentials remain in encrypted local storage.")}</p>
      </form>
      <section class="remote-output-card" aria-label="${escapeHtml(t("执行结果", "Execution result"))}">
        <div class="remote-output-head">
          <span>${t("执行结果", "Execution result")}</span>
          ${result ? `<span class="remote-meta">${result.ok ? `<b class="is-ok">${t("成功", "Success")}</b>` : `<b class="is-error">${t("失败", "Failed")}</b>`} · exit ${escapeHtml(result.exitCode ?? "—")} · ${Number(result.durationMs || 0)} ms</span>` : ""}
        </div>
        ${result ? `
          ${result.stdout ? `<div class="remote-output-label">STDOUT</div><pre class="remote-output" tabindex="0">${escapeHtml(result.stdout)}</pre>` : ""}
          ${result.stderr ? `<div class="remote-output-label is-error">STDERR</div><pre class="remote-output is-error" tabindex="0">${escapeHtml(result.stderr)}</pre>` : ""}
          ${!result.stdout && !result.stderr ? `<pre class="remote-output">${t("命令已执行，无输出。", "The command completed without output.")}</pre>` : ""}
          ${result.timedOut ? `<div class="form-error remote-inline-error">${t("命令执行超时", "Command timed out")}</div>` : ""}
        ` : `<div class="remote-empty">${icon("terminal", 30)}<strong>${t("等待执行", "Ready to run")}</strong><span>${t("输入命令并运行，结果会在这里按 stdout / stderr 分开显示。", "Enter a command and run it. Stdout and stderr will appear separately here.")}</span></div>`}
      </section>
      <div class="remote-note">${icon("shield", 14)}<span>${t("连接目标：", "Target: ")}${escapeHtml(machine.name || machine.ip || "")} · ${escapeHtml(machine.userName || machine.user || "root")}@${escapeHtml(machine.ip || "")}:${escapeHtml(machine.port || 22)}</span></div>`;
  }

  function renderEntry(entry) {
    const isDirectory = entry.type === "directory";
    const isLink = entry.type === "symlink";
    const selected = state.selectedPath === entry.path;
    const typeLabel = isDirectory
      ? t("目录", "Folder")
      : isLink
        ? t("链接", "Link")
        : formatBytes(entry.size);
    const modified = entry.modified ? ` · ${escapeHtml(entry.modified)}` : "";
    const name = entry.name || basenameRemotePath(entry.path);
    return `<div class="remote-file-row ${selected ? "is-selected" : ""}" data-file-path="${escapeHtml(entry.path)}">
      <button type="button" class="remote-file-main" data-action="remote-file-open"
        data-path="${escapeHtml(entry.path)}" data-type="${escapeHtml(entry.type || "file")}"
        data-name="${escapeHtml(name)}" aria-label="${escapeHtml(isDirectory ? t(`打开目录 ${name}`, `Open folder ${name}`) : t(`预览文件 ${name}`, `Preview file ${name}`))}">
        <span class="remote-file-icon ${isDirectory ? "is-dir" : isLink ? "is-link" : ""}" aria-hidden="true">${icon(isDirectory ? "folder" : isLink ? "globe" : "file", 16)}</span>
        <span class="remote-file-copy">
          <strong>${escapeHtml(name)}</strong>
          <small>${typeLabel}${modified}</small>
        </span>
        <span class="remote-file-chevron" aria-hidden="true">${icon(isDirectory ? "chevronRight" : "eye", 14)}</span>
      </button>
      <div class="remote-file-actions">
        ${!isDirectory && !isLink ? `<button class="remote-file-action" type="button" data-action="remote-download"
          data-path="${escapeHtml(entry.path)}" title="${escapeHtml(t("下载", "Download"))}" aria-label="${escapeHtml(t(`下载 ${name}`, `Download ${name}`))}">${icon("download", 14)}</button>` : ""}
        <button class="remote-file-action" type="button" data-action="remote-rename"
          data-path="${escapeHtml(entry.path)}" data-type="${escapeHtml(entry.type || "file")}"
          title="${escapeHtml(t("重命名", "Rename"))}" aria-label="${escapeHtml(t(`重命名 ${name}`, `Rename ${name}`))}">${icon("edit", 14)}</button>
        <button class="remote-file-action is-danger" type="button" data-action="remote-delete"
          data-path="${escapeHtml(entry.path)}" data-type="${escapeHtml(entry.type || "file")}" data-name="${escapeHtml(name)}"
          title="${escapeHtml(t("删除", "Delete"))}" aria-label="${escapeHtml(t(`删除 ${name}`, `Delete ${name}`))}">${icon("trash", 14)}</button>
      </div>
    </div>`;
  }

  function renderPreview(current) {
    if (!current) {
      return `<div class="remote-empty">${icon("eye", 28)}<strong>${t("选择文件预览", "Select a file to preview")}</strong><span>${t("点击左侧文件查看文本内容；二进制文件请下载后打开。", "Select a file to inspect text. Download binary files to open them locally.")}</span></div>`;
    }
    const binaryUnsupported = Boolean(current.binary) || current.encoding === "base64";
    return `
      <div class="remote-preview-head">
        <div>
          <strong>${escapeHtml(current.path || basenameRemotePath(state.selectedPath))}</strong>
          <span>${formatBytes(current.bytes)}${binaryUnsupported ? ` · ${t("二进制", "Binary")}` : ` · ${t("文本", "Text")}`}</span>
        </div>
        <button class="btn btn-ghost btn-icon btn-sm" type="button" data-action="remote-preview-close"
          title="${escapeHtml(t("关闭预览", "Close preview"))}" aria-label="${escapeHtml(t("关闭预览", "Close preview"))}">${icon("x", 14)}</button>
      </div>
      ${binaryUnsupported
        ? `<div class="remote-empty remote-binary-empty">${icon("file", 32)}<strong>${t("该文件无法在线预览", "This file cannot be previewed")}</strong><span>${t("这是二进制文件。请使用右侧下载按钮保存到本地打开。", "This is a binary file. Use the download button to save it locally.")}</span></div>`
        : `<pre class="remote-output remote-preview-output" tabindex="0">${escapeHtml(current.content || t("（空文件）", "(Empty file)"))}</pre>`}`;
  }

  function renderDialog() {
    if (!state.dialog) return "";
    const dialog = state.dialog;
    const title = dialog.type === "mkdir"
      ? t("新建目录", "New folder")
      : dialog.type === "rename"
        ? t("重命名", "Rename")
        : t("确认删除", "Confirm deletion");
    const body = dialog.type === "delete"
      ? `<p class="remote-dialog-copy">${t("将从远程服务器删除：", "This will delete from the remote server:")}</p>
         <code class="remote-dialog-path">${escapeHtml(dialog.path)}</code>
         <p class="remote-dialog-hint">${dialog.typeLabel === "directory" ? t("目录必须为空，或由 SFTP 服务端决定是否递归删除；操作不可撤销。", "Folders must be empty unless the SFTP server supports recursive deletion. This cannot be undone.") : t("此操作不可撤销。", "This cannot be undone.")}</p>`
      : `<label class="remote-dialog-label" for="remote-dialog-input">${dialog.type === "mkdir" ? t("目录名称", "Folder name") : t("新名称", "New name")}</label>
         <input id="remote-dialog-input" class="field" name="value" value="${escapeHtml(dialog.value || "")}" autocomplete="off" spellcheck="false">
         <p class="remote-dialog-hint">${escapeHtml(dialog.path || state.remotePath)}</p>`;
    return `<div class="remote-dialog-backdrop" data-action="remote-dialog-dismiss">
      <form class="remote-dialog" data-form="remote-dialog" role="dialog" aria-modal="true" aria-label="${escapeHtml(title)}">
        <div class="remote-dialog-head">
          <div>
            <h4>${title}</h4>
            <p>${dialog.type === "delete" ? escapeHtml(dialog.name || basenameRemotePath(dialog.path)) : escapeHtml(dialog.path || state.remotePath)}</p>
          </div>
          <button type="button" class="btn btn-ghost btn-icon btn-sm" data-action="remote-dialog-close" aria-label="${escapeHtml(t("关闭", "Close"))}">${icon("x", 14)}</button>
        </div>
        <div class="remote-dialog-body">${body}</div>
        ${state.dialogError ? `<div class="form-error remote-dialog-error">${escapeHtml(state.dialogError)}</div>` : ""}
        <div class="remote-dialog-actions">
          <button type="button" class="btn btn-secondary" data-action="remote-dialog-close">${t("取消", "Cancel")}</button>
          <button type="submit" class="btn ${dialog.type === "delete" ? "btn-danger" : "btn-primary"}" ${state.busy ? "disabled" : ""}>${dialog.type === "delete" ? t("删除", "Delete") : dialog.type === "rename" ? t("重命名", "Rename") : t("创建", "Create")}</button>
        </div>
      </form>
    </div>`;
  }

  function renderFilesPane(machine) {
    const files = state.files;
    const hasFiles = files.length > 0;
    const currentPath = normalizeRemotePath(state.remotePath);
    const busyText = state.busyLabel || t("处理中…", "Working…");
    return `
      <div class="remote-file-toolbar">
        <div class="remote-path-bar">
          <button class="btn btn-ghost btn-icon" type="button" data-action="remote-path-up"
            title="${escapeHtml(t("上级目录", "Parent folder"))}" aria-label="${escapeHtml(t("上级目录", "Parent folder"))}"
            ${currentPath === "/" || isBusy() ? "disabled" : ""}>${icon("arrowLeft", 15)}</button>
          <label class="remote-path-label" for="remote-path-input">${t("当前路径", "Current path")}</label>
          <input id="remote-path-input" class="field remote-path-input" name="remotePath" value="${escapeHtml(currentPath)}"
            placeholder="/" autocomplete="off" spellcheck="false" ${isBusy() ? "disabled" : ""}>
          <button class="btn btn-secondary" type="button" data-action="remote-list" ${isBusy() ? "disabled" : ""}>
            ${state.busy && state.busyLabel === t("读取中…", "Loading…") ? t("读取中…", "Loading…") : t("打开", "Open")}
          </button>
        </div>
        <div class="remote-file-actions-row">
          <div class="remote-file-meta">
            <span class="remote-current-path" title="${escapeHtml(currentPath)}">${escapeHtml(currentPath)}</span>
            <span class="remote-file-count">${t(`${files.length} 项`, `${files.length} items`)}</span>
          </div>
          <div class="remote-file-toolbar-actions">
            <button class="btn btn-ghost btn-sm" type="button" data-action="remote-mkdir" ${isBusy() ? "disabled" : ""}>${icon("folder", 14)} ${t("新建目录", "New folder")}</button>
            <button class="btn btn-primary btn-sm" type="button" data-action="remote-upload" ${isBusy() ? "disabled" : ""}>${icon("upload", 14)} ${state.busyLabel === t("上传中…", "Uploading…") ? busyText : t("上传", "Upload")}</button>
          </div>
        </div>
        ${state.busy ? `<div class="remote-progress" role="progressbar" aria-label="${escapeHtml(busyText)}"><span></span></div>` : ""}
      </div>
      ${state.fileError && !(state.loadFailed && !hasFiles) ? `<div class="remote-error-banner" role="alert">
        <div class="remote-error-copy">${icon("warning", 16)}<span>${escapeHtml(state.fileError)}</span></div>
        <button type="button" class="btn btn-secondary btn-sm" data-action="remote-retry" ${isBusy() ? "disabled" : ""}>${icon("refresh", 13)} ${t("重试", "Retry")}</button>
      </div>` : ""}
      <div class="remote-files-layout">
        <section class="remote-file-list" aria-label="${escapeHtml(t("远程文件列表", "Remote files"))}">
          ${hasFiles
            ? files.map(renderEntry).join("")
            : state.loadFailed
              ? `<div class="remote-empty remote-load-error">${icon("wifiOff", 28)}<strong>${t("目录读取失败", "Unable to load folder")}</strong><span>${t("检查网络、路径或权限后重试。", "Check the connection, path or permissions, then retry.")}</span><button type="button" class="btn btn-secondary btn-sm" data-action="remote-retry" ${isBusy() ? "disabled" : ""}>${icon("refresh", 13)} ${t("重试读取", "Retry")}</button></div>`
              : `<div class="remote-empty">${icon("folder", 28)}<strong>${t("目录为空", "This folder is empty")}</strong><span>${t("可以新建目录或上传文件到当前路径。", "Create a folder or upload a file into this path.")}</span></div>`}
        </section>
        <section class="remote-preview-pane" aria-label="${escapeHtml(t("文件预览", "File preview"))}">
          ${renderPreview(state.preview)}
        </section>
      </div>`;
  }

  function render() {
    const root = document.querySelector("#modal-root #remote-tools-root");
    if (!root) return;
    root.innerHTML = state.machine ? renderShell() : "";
  }

  function focusDialogInput() {
    const root = document.querySelector("#modal-root #remote-tools-root");
    const input = root?.querySelector("#remote-dialog-input");
    if (input) {
      input.focus();
      input.select?.();
    }
  }

  function openDialog(dialog) {
    state.dialog = dialog;
    state.dialogError = "";
    render();
    (window.requestAnimationFrame || ((callback) => setTimeout(callback, 0)))(focusDialogInput);
  }

  function closeDialog() {
    state.dialog = null;
    state.dialogError = "";
    render();
  }

  async function executeCommand(command) {
    const value = String(command || "").trim();
    if (!state.machine || !value || isBusy()) return;
    const context = beginOperation();
    if (!context) return;
    state.busy = true;
    state.busyLabel = t("执行中…", "Running…");
    state.command = value;
    state.result = null;
    render();
    try {
      const api = state.hooks?.api || Api;
      const result = await api.multiPost("/node/execute", {
        id: state.machine.id,
        command: value,
        timeout: 120
      });
      if (!isCurrentOperation(context)) return;
      state.result = result;
    } catch (error) {
      if (!isCurrentOperation(context)) return;
      state.result = {
        ok: false,
        exitCode: null,
        durationMs: 0,
        stdout: "",
        stderr: error?.message || String(error)
      };
    } finally {
      if (isCurrentOperation(context)) {
        state.busy = false;
        state.busyLabel = "";
        render();
      }
    }
  }

  async function listRemote(path, options = {}) {
    if (!state.machine || isBusy()) return;
    const context = beginOperation();
    if (!context) return;
    const normalized = normalizeRemotePath(path || state.remotePath || "/");
    state.lastPath = normalized;
    state.busy = true;
    state.busyLabel = t("读取中…", "Loading…");
    state.remotePath = normalized;
    state.lastPath = normalized;
    state.preview = null;
    state.selectedPath = "";
    state.fileError = "";
    state.loadFailed = false;
    if (!options.keepFiles) state.files = [];
    render();
    try {
      const api = state.hooks?.api || Api;
      let result;
      try {
        result = await api.multiPost("/node/files/list", {
          id: state.machine.id,
          path: normalized
        });
        if (!isCurrentOperation(context)) return;
        if (result?.ok === false) throw new Error(result.error || t("无法读取目录", "Unable to load folder"));
      } catch (error) {
        if (!isCurrentOperation(context)) return;
        state.remotePath = state.lastPath || normalized;
        throw error;
      }
      if (!isCurrentOperation(context)) return;
      state.files = Array.isArray(result?.entries) ? result.entries : [];
      state.remotePath = normalizeRemotePath(result?.path || normalized);
      state.lastPath = state.remotePath;
    } catch (error) {
      if (!isCurrentOperation(context)) return;
      state.files = [];
      state.fileError = error?.message || String(error) || t("无法读取目录", "Unable to load folder");
      state.loadFailed = true;
    } finally {
      if (isCurrentOperation(context)) {
        state.busy = false;
        state.busyLabel = "";
        render();
      }
    }
  }

  async function openRemoteEntry(entry) {
    if (!state.machine || !entry?.path || isBusy()) return;
    if (entry.type === "directory") {
      await listRemote(entry.path);
      return;
    }
    const context = beginOperation();
    if (!context) return;
    state.selectedPath = entry.path;
    state.busy = true;
    state.busyLabel = t("读取中…", "Loading…");
    state.fileError = "";
    state.loadFailed = false;
    render();
    try {
      const api = state.hooks?.api || Api;
      const result = await api.multiPost("/node/files/read", {
        id: state.machine.id,
        path: entry.path
      });
      if (!isCurrentOperation(context)) return;
      if (result?.ok === false) throw new Error(result.error || t("无法预览文件", "Unable to preview file"));
      state.preview = {
        ...result,
        path: result.remotePath || entry.path
      };
    } catch (error) {
      if (!isCurrentOperation(context)) return;
      state.preview = null;
      state.fileError = error?.message || String(error) || t("无法预览文件", "Unable to preview file");
    } finally {
      if (isCurrentOperation(context)) {
        state.busy = false;
        state.busyLabel = "";
        render();
      }
    }
  }

  async function downloadRemote(entry) {
    if (!state.machine || !entry?.path || isBusy()) return;
    const context = beginOperation();
    if (!context) return;
    try {
      const api = state.hooks?.api || Api;
      const picked = await api.chooseSavePath({
        title: t("保存远程文件", "Save remote file"),
        defaultName: entry.name || basenameRemotePath(entry.path)
      });
      if (!isCurrentOperation(context)) return;
      if (!picked || picked.canceled || !picked.filePath) return;
      state.busy = true;
      state.busyLabel = t("下载中…", "Downloading…");
      render();
      const result = await api.multiPost("/node/files/download", {
        id: state.machine.id,
        remotePath: entry.path,
        localPath: picked.filePath
      });
      if (!isCurrentOperation(context)) return;
      if (result?.ok === false) throw new Error(result.error || t("下载失败", "Download failed"));
      toast(t(`已下载到 ${result.localPath}`, `Downloaded to ${result.localPath}`), "success");
    } catch (error) {
      if (!isCurrentOperation(context)) return;
      state.fileError = error?.message || String(error) || t("下载失败", "Download failed");
      toast(state.fileError, "error");
    } finally {
      if (isCurrentOperation(context)) {
        state.busy = false;
        state.busyLabel = "";
        render();
      }
    }
  }

  async function uploadToRemote(remoteDirectory = state.remotePath) {
    if (!state.machine || isBusy()) return;
    const context = beginOperation();
    if (!context) return;
    const api = state.hooks?.api || Api;
    let picked;
    try {
      picked = await api.pickFile({ title: t("选择要上传的文件", "Choose a file to upload") });
      if (!isCurrentOperation(context)) return;
      if (!picked || picked.canceled || !picked.filePath) return;
      state.busy = true;
      state.busyLabel = t("上传中…", "Uploading…");
      render();
    } catch (error) {
      if (!isCurrentOperation(context)) return;
      toast(error?.message || t("无法选择文件", "Unable to choose a file"), "error");
      return;
    }
    const directory = remoteDirectory || state.remotePath || "/";
    const remotePath = joinRemotePath(directory, picked.name || basenameRemotePath(picked.filePath));
    try {
      state.fileError = "";
      state.loadFailed = false;
      render();
      const result = await api.multiPost("/node/files/upload", {
        id: state.machine.id,
        localPath: picked.filePath,
        remotePath
      });
      if (!isCurrentOperation(context)) return;
      if (result?.ok === false) throw new Error(result.error || t("上传失败", "Upload failed"));
      toast(t(`已上传 ${picked.name}`, `Uploaded ${picked.name}`), "success");
      state.busy = false;
      state.busyLabel = "";
    } catch (error) {
      if (!isCurrentOperation(context)) return;
      state.fileError = error?.message || String(error) || t("上传失败", "Upload failed");
      toast(state.fileError, "error");
      state.busy = false;
      state.busyLabel = "";
      render();
      return;
    }
    if (isCurrentContext(context)) await listRemote(directory);
  }

  async function createRemoteDirectory(name) {
    if (!state.machine || isBusy()) return;
    const leaf = String(name || "").trim();
    if (!leaf || leaf.includes("/") || leaf === "." || leaf === "..") {
      state.dialogError = t("请输入有效的目录名称，不能包含斜杠。", "Enter a valid folder name without slashes.");
      render();
      (window.requestAnimationFrame || ((callback) => setTimeout(callback, 0)))(focusDialogInput);
      return;
    }
    const context = beginOperation();
    if (!context) return;
    const target = joinRemotePath(state.remotePath || "/", leaf);
    state.busy = true;
    state.busyLabel = t("处理中…", "Working…");
    render();
    try {
      const api = state.hooks?.api || Api;
      const result = await api.multiPost("/node/files/mkdir", {
        id: state.machine.id,
        path: target
      });
      if (!isCurrentOperation(context)) return;
      if (result?.ok === false) throw new Error(result.error || t("新建目录失败", "Unable to create folder"));
      state.dialog = null;
      state.busy = false;
      state.busyLabel = "";
      toast(t(`已创建目录 ${leaf}`, `Created folder ${leaf}`), "success");
    } catch (error) {
      if (!isCurrentOperation(context)) return;
      state.busy = false;
      state.busyLabel = "";
      state.dialogError = error?.message || String(error) || t("新建目录失败", "Unable to create folder");
      render();
      (window.requestAnimationFrame || ((callback) => setTimeout(callback, 0)))(focusDialogInput);
      return;
    }
    if (isCurrentContext(context)) await listRemote(state.remotePath || "/");
  }

  async function renameRemotePath(sourcePath, newName) {
    if (!state.machine || isBusy()) return;
    const leaf = String(newName || "").trim();
    if (!leaf || leaf.includes("/") || leaf === "." || leaf === "..") {
      state.dialogError = t("请输入有效的新名称，不能包含斜杠。", "Enter a valid new name without slashes.");
      render();
      (window.requestAnimationFrame || ((callback) => setTimeout(callback, 0)))(focusDialogInput);
      return;
    }
    const target = joinRemotePath(parentRemotePath(sourcePath), leaf);
    if (normalizeRemotePath(sourcePath) === target) {
      state.dialogError = t("新名称不能与原名称相同。", "The new name must differ from the current name.");
      render();
      (window.requestAnimationFrame || ((callback) => setTimeout(callback, 0)))(focusDialogInput);
      return;
    }
    const context = beginOperation();
    if (!context) return;
    state.busy = true;
    state.busyLabel = t("处理中…", "Working…");
    render();
    try {
      const api = state.hooks?.api || Api;
      const result = await api.multiPost("/node/files/rename", {
        id: state.machine.id,
        from: normalizeRemotePath(sourcePath),
        to: target
      });
      if (!isCurrentOperation(context)) return;
      if (result?.ok === false) throw new Error(result.error || t("重命名失败", "Unable to rename"));
      state.dialog = null;
      state.selectedPath = target;
      state.preview = null;
      state.busy = false;
      state.busyLabel = "";
      toast(t(`已重命名为 ${leaf}`, `Renamed to ${leaf}`), "success");
    } catch (error) {
      if (!isCurrentOperation(context)) return;
      state.busy = false;
      state.busyLabel = "";
      state.dialogError = error?.message || String(error) || t("重命名失败", "Unable to rename");
      render();
      (window.requestAnimationFrame || ((callback) => setTimeout(callback, 0)))(focusDialogInput);
      return;
    }
    if (isCurrentContext(context)) await listRemote(state.remotePath || "/");
  }

  async function deleteRemotePath(targetPath) {
    if (!state.machine || isBusy()) return;
    const context = beginOperation();
    if (!context) return;
    state.busy = true;
    state.busyLabel = t("处理中…", "Working…");
    render();
    try {
      const api = state.hooks?.api || Api;
      const result = await api.multiPost("/node/files/delete", {
        id: state.machine.id,
        path: normalizeRemotePath(targetPath)
      });
      if (!isCurrentOperation(context)) return;
      if (result?.ok === false) throw new Error(result.error || t("删除失败", "Unable to delete"));
      state.dialog = null;
      state.selectedPath = "";
      state.preview = null;
      state.busy = false;
      state.busyLabel = "";
      toast(t("已从远程服务器删除", "Deleted from the remote server"), "success");
    } catch (error) {
      if (!isCurrentOperation(context)) return;
      state.busy = false;
      state.busyLabel = "";
      state.dialogError = error?.message || String(error) || t("删除失败", "Unable to delete");
      render();
      return;
    }
    if (isCurrentContext(context)) await listRemote(state.remotePath || "/");
  }

  function submitDialog(form) {
    const dialog = state.dialog;
    if (!dialog || isBusy()) return;
    const value = String(form?.elements?.value?.value || "").trim();
    if (dialog.type === "mkdir") createRemoteDirectory(value);
    else if (dialog.type === "rename") renameRemotePath(dialog.path, value);
    else if (dialog.type === "delete") deleteRemotePath(dialog.path);
  }

  function open(machine, options = {}) {
    state.generation += 1;
    state.operationSeq += 1;
    state.machine = machine;
    state.hooks = options;
    state.mode = options.mode || "terminal";
    state.translate = options.translate || null;
    state.result = null;
    state.files = [];
    state.selectedPath = "";
    state.preview = null;
    state.fileError = "";
    state.loadFailed = false;
    state.command = "";
    state.remotePath = normalizeRemotePath(options.path || "/");
    state.lastPath = state.remotePath;
    state.dialog = null;
    state.dialogError = "";
    state.busy = false;
    state.busyLabel = "";
    const context = currentContext();
    if (state.mode === "files") {
      state.busy = true;
      state.busyLabel = t("读取中…", "Loading…");
      render();
      const defer = typeof queueMicrotask === "function" ? queueMicrotask : (fn) => setTimeout(fn, 0);
      defer(() => {
        if (!isCurrentContext(context) || state.mode !== "files") return;
        state.busy = false;
        state.busyLabel = "";
        void listRemote(state.remotePath);
      });
    }
    else render();
  }

  function close() {
    state.generation += 1;
    state.operationSeq += 1;
    state.machine = null;
    state.result = null;
    state.files = [];
    state.selectedPath = "";
    state.preview = null;
    state.fileError = "";
    state.loadFailed = false;
    state.busy = false;
    state.busyLabel = "";
    state.dialog = null;
    state.dialogError = "";
    render();
  }

  function handleDialogKeydown(event) {
    if (!state.dialog) return;
    if (event.key === "Escape" && !event.isComposing) {
      event.preventDefault();
      event.stopPropagation();
      closeDialog();
      return;
    }
    if (event.key !== "Tab") return;
    const dialog = event.currentTarget.querySelector(".remote-dialog");
    const focusable = dialog
      ? [...dialog.querySelectorAll("button, input, select, textarea, [tabindex]:not([tabindex='-1'])")]
        .filter((element) => !element.disabled && !element.hidden)
      : [];
    if (!focusable.length) return;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  }

  function bind() {
    const root = document.querySelector("#modal-root #remote-tools-root");
    if (!root) return;
    root.addEventListener("submit", (event) => {
      const dialogForm = event.target.closest('[data-form="remote-dialog"]');
      if (dialogForm) {
        event.preventDefault();
        submitDialog(dialogForm);
        return;
      }
      const commandForm = event.target.closest('[data-form="remote-command"]');
      if (!commandForm) return;
      event.preventDefault();
      executeCommand(String(commandForm.elements.command?.value || "").trim());
    });
    root.addEventListener("keydown", (event) => {
      if (state.dialog) {
        handleDialogKeydown(event);
        return;
      }
      const tab = event.target?.closest?.(".remote-tab");
      if (tab && ["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) {
        event.preventDefault();
        if (isBusy()) return;
        const tabs = [...root.querySelectorAll(".remote-tab")];
        if (!tabs.length) return;
        const currentIndex = Math.max(0, tabs.indexOf(tab));
        let nextIndex = currentIndex;
        if (event.key === "ArrowLeft") {
          nextIndex = (currentIndex - 1 + tabs.length) % tabs.length;
        } else if (event.key === "ArrowRight") {
          nextIndex = (currentIndex + 1) % tabs.length;
        } else if (event.key === "Home") {
          nextIndex = 0;
        } else {
          nextIndex = tabs.length - 1;
        }
        const mode = tabs[nextIndex]?.dataset.mode === "files" ? "files" : "terminal";
        state.mode = mode;
        render();
        root.querySelector(`.remote-tab[data-mode="${mode}"]`)?.focus?.();
        if (mode === "files" && !state.files.length &&
            !state.loadFailed && !state.fileError && !isBusy()) {
          listRemote(state.remotePath || "/");
        }
        return;
      }
      if (event.key === "Enter" && event.target?.matches?.('[name="remotePath"]')) {
        event.preventDefault();
        listRemote(event.target.value);
      }
    });
    root.addEventListener("click", (event) => {
      const row = event.target.closest("[data-file-path]");
      const button = event.target.closest("[data-action]");
      const action = button?.dataset.action;
      if (action === "remote-dialog-dismiss" && event.target === button) {
        closeDialog();
        return;
      }
      if (!button && row) {
        state.selectedPath = row.dataset.filePath || "";
        render();
        return;
      }
      if (!button) return;
      if (action === "remote-dialog-close") {
        closeDialog();
      } else if (action === "remote-mode") {
        if (isBusy()) return;
        state.mode = button.dataset.mode === "files" ? "files" : "terminal";
        render();
        if (state.mode === "files" && !state.files.length &&
            !state.loadFailed && !state.fileError && !isBusy()) {
          listRemote(state.remotePath || "/");
        }
      } else if (action === "remote-list") {
        const input = root.querySelector('[name="remotePath"]');
        listRemote(String(input?.value || "/").trim());
      } else if (action === "remote-path-up") {
        if (!isBusy()) listRemote(parentRemotePath(state.remotePath));
      } else if (action === "remote-retry") {
        const inputPath = root.querySelector('[name="remotePath"]')?.value;
        listRemote(inputPath || state.lastPath || state.remotePath || "/");
      } else if (action === "remote-file-open") {
        state.selectedPath = button.dataset.path || "";
        openRemoteEntry({
          path: button.dataset.path || "",
          type: button.dataset.type || "file",
          name: button.dataset.name || basenameRemotePath(button.dataset.path)
        });
      } else if (action === "remote-preview-close") {
        state.preview = null;
        render();
      } else if (action === "remote-upload") {
        uploadToRemote(state.remotePath || "/");
      } else if (action === "remote-download") {
        event.stopPropagation();
        downloadRemote({
          path: button.dataset.path,
          name: basenameRemotePath(button.dataset.path),
          type: "file"
        });
      } else if (action === "remote-mkdir") {
        openDialog({
          type: "mkdir",
          path: state.remotePath || "/",
          value: ""
        });
      } else if (action === "remote-rename") {
        openDialog({
          type: "rename",
          path: button.dataset.path || "",
          value: basenameRemotePath(button.dataset.path)
        });
      } else if (action === "remote-delete") {
        openDialog({
          type: "delete",
          path: button.dataset.path || "",
          name: button.dataset.name || basenameRemotePath(button.dataset.path),
          typeLabel: button.dataset.type || "file"
        });
      }
    });
  }

  window.OrbitRemoteTools = {
    open,
    close,
    bind,
    render,
    executeCommand,
    listRemote,
    openRemoteEntry,
    uploadToRemote,
    downloadRemote,
    createRemoteDirectory,
    renameRemotePath,
    deleteRemotePath,
    normalizeRemotePath,
    parentRemotePath,
    joinRemotePath,
    formatBytes,
    get state() {
      return state;
    }
  };
})();
