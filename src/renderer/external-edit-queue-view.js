(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  if (root && typeof root === "object") root.OrbitExternalQueueView = api;
})(typeof window !== "undefined" ? window : globalThis, function () {
  "use strict";

  const Utils = typeof window !== "undefined" ? window.OrbitUtils : null;
  const BUSY_STATUSES = new Set([
    "queued",
    "preparing",
    "downloading",
    "opening",
    "checking",
    "saving",
    "uploading",
    "committing"
  ]);
  const TOTAL_STATUSES = new Set([...BUSY_STATUSES, "ready", "changed", "saved", "error"]);

  function escapeHtml(value) {
    if (Utils?.escapeHtml) return Utils.escapeHtml(value);
    return String(value ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function attr(value) {
    return escapeHtml(value);
  }

  function formatBytes(value) {
    if (Utils?.formatBytes) return Utils.formatBytes(value, { fallback: "0 B" });
    const bytes = Number(value);
    if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
    if (bytes < 1024) return `${Math.round(bytes)} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes < 10 * 1024 ? 1 : 0)} KB`;
    if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(bytes < 100 * 1024 * 1024 ? 1 : 0)} MB`;
    return `${(bytes / 1024 / 1024 / 1024).toFixed(1)} GB`;
  }

  function statusTone(session) {
    if (!TOTAL_STATUSES.has(session?.status)) return "is-idle";
    if (session.status === "error") return "is-error";
    if (session.status === "changed") return "is-changed";
    if (session.status === "saved") return "is-saved";
    if (Boolean(session.changed) && !BUSY_STATUSES.has(session.status)) return "is-changed";
    if (BUSY_STATUSES.has(session.status)) return "is-busy";
    return "is-ready";
  }

  function statusLabel(session, t = (zh) => zh) {
    switch (session?.status) {
      case "queued":
        return t("排队等待", "Queued");
      case "preparing":
        return t("准备受控缓存", "Preparing cache");
      case "downloading":
        return t("下载到本机", "Downloading");
      case "opening":
        return t("启动本机应用", "Opening locally");
      case "checking":
        return t("正在检查修改", "Checking changes");
      case "changed":
        return t("已修改，可回写", "Modified · ready");
      case "saving":
        return t("校验远程状态", "Checking remote state");
      case "uploading":
        return t("正在上传修改", "Uploading changes");
      case "committing":
        return t("确认回写状态", "Confirming write-back");
      case "saved":
        return t("已回写，持续监听", "Written back · watching");
      case "error":
        return t("处理失败", "Failed");
      default:
        if (session?.checkError) return t("检查暂时失败", "Check failed");
        return session?.changed
          ? t("已修改，可回写", "Modified · ready")
          : t("未检测到修改", "Up to date");
    }
  }

  function statusDetail(session, t = (zh) => zh) {
    const uploadState = uploadProgressState(session);
    if (session?.status === "error") {
      const resumable = Boolean(session.uploadResumable && session.uploadId);
      if (resumable) {
        const resumeText = uploadState && uploadState.total > 0
          ? t(
              `上传中断，已上传 ${formatBytes(uploadState.uploaded)} / ${formatBytes(uploadState.total)}，可从 ${uploadState.percent}% 继续。`,
              `Upload interrupted at ${formatBytes(uploadState.uploaded)} / ${formatBytes(uploadState.total)}; resume from ${uploadState.percent}%.`
            )
          : t("上传已准备，可重试继续完成。", "Upload is prepared and can be resumed.");
        return session.error ? `${resumeText} ${session.error}` : resumeText;
      }
      return session.error || t("请检查错误并重试。", "Review the error and retry.");
    }
    if (session?.checkError) return session.checkError;
    if (session?.status === "preparing") return t("正在创建隔离缓存并校验会话。", "Creating an isolated cache and validating the session.");
    if (session?.status === "downloading") return t("远程文件正在通过 SFTP 写入本机缓存。", "Downloading the remote file into the local cache over SFTP.");
    if (session?.status === "opening") return t("正在交给所选本机应用。", "Handing the file to the selected local app.");
    if (session?.status === "checking") return t("正在核对本机文件 SHA-256。", "Comparing the local file SHA-256.");
    if (session?.status === "uploading") {
      if (uploadState && uploadState.total > 0) {
        return t(
          `正在分块上传修改：${formatBytes(uploadState.uploaded)} / ${formatBytes(uploadState.total)}（${uploadState.percent}%），中断后可从断点续传。`,
          `Uploading changes in chunks: ${formatBytes(uploadState.uploaded)} / ${formatBytes(uploadState.total)} (${uploadState.percent}%); interrupted uploads resume from the last chunk.`
        );
      }
      return t("正在准备分块上传。", "Preparing the chunked upload.");
    }
    if (session?.status === "committing") {
      if (uploadState && uploadState.total > 0) {
        return t(
          `分块已全部发送（${formatBytes(uploadState.total)}），正在核对 SHA-256 并原子替换远程文件。`,
          `All chunks sent (${formatBytes(uploadState.total)}); verifying SHA-256 and atomically replacing the remote file.`
        );
      }
      return t("正在核对 SHA-256 并原子替换远程文件。", "Verifying SHA-256 and atomically replacing the remote file.");
    }
    if (session?.status === "saving") {
      return t("正在执行安全回写链路，请勿关闭应用。", "Running the guarded write-back pipeline; keep the app open.");
    }
    if (session?.status === "saved") return t("本机缓存仍会继续检测后续修改。", "The local cache keeps watching for later edits.");
    if (session?.status === "changed") return t("回写前将核对远程 mtime/size 并阻止并发覆盖。", "Remote mtime/size will be checked before write-back to prevent overwrites.");
    if (session?.status === "ready") return t("可在 WPS、Office 或浏览器中编辑后回写。", "Edit in WPS, Office or a browser, then write back.");
    return t("等待文件进入本机编辑队列。", "Waiting in the local edit queue.");
  }

  function uploadProgressState(session) {
    const total = Number(session?.totalBytes);
    const uploaded = Number(session?.uploadedBytes);
    if (!Number.isFinite(total) || total < 0 ||
        !Number.isFinite(uploaded) || uploaded < 0) {
      return null;
    }
    const boundedUploaded = Math.min(uploaded, total);
    const percent = total > 0
      ? Math.max(0, Math.min(100, Math.round((boundedUploaded / total) * 100)))
      : 0;
    return {
      uploaded: boundedUploaded,
      total,
      percent
    };
  }

  function progressPercent(session) {
    const uploadState = uploadProgressState(session);
    if (uploadState && uploadState.total > 0 &&
        (session?.status === "uploading" ||
          session?.status === "committing")) {
      return uploadState.percent;
    }
    if (uploadState && uploadState.total > 0 &&
        session?.status === "error" &&
        session?.uploadResumable &&
        session?.uploadId) {
      return uploadState.percent;
    }
    const numeric = Number(session?.progress);
    if (!Number.isFinite(numeric)) return 0;
    return Math.max(0, Math.min(100, Math.round(numeric)));
  }

  function renderQueueItem(session, options = {}) {
    const t = options.t || ((zh) => zh);
    const icon = options.icon || (() => "");
    const busy = BUSY_STATUSES.has(session.status);
    const progress = progressPercent(session);
    const uploadState = uploadProgressState(session);
    const resumable = session.status === "error" &&
      Boolean(session.uploadResumable && session.uploadId);
    const tone = statusTone(session);
    const canRetryOpen = session.status === "error" && session.retryable && !session.sessionId;
    const canWriteBack = session.status === "changed" ||
      (Boolean(session.changed) && !busy && session.sessionId);
    const canCheck = Boolean(session.sessionId) && !busy;
    const actionButtons = [];
    if (canRetryOpen) {
      actionButtons.push(`<button class="btn btn-primary btn-sm" type="button" data-tf-action="external-retry-open" data-session-id="${attr(session.id)}">${icon("refresh", 12)} ${t("重试打开", "Retry open")}</button>`);
    } else {
      if (canWriteBack) {
        actionButtons.push(`<button class="btn btn-primary btn-sm" type="button" data-tf-action="external-writeback-one" data-session-id="${attr(session.id)}">${icon("upload", 12)} ${session.status === "error" ? t("重试回写", "Retry write-back") : t("回写", "Write back")}</button>`);
      }
      if (canCheck) {
        actionButtons.push(`<button class="tfiles-mini-btn" type="button" data-tf-action="external-check" data-session-id="${attr(session.id)}" ${session.status === "checking" ? "disabled" : ""}>${icon("refresh", 12)} ${session.status === "error" ? t("重新检查", "Recheck") : t("检查", "Check")}</button>`);
      }
    }
    if (session.localPath && !busy) {
      actionButtons.push(`<button class="tfiles-icon-btn" type="button" data-tf-action="external-reveal" data-session-id="${attr(session.id)}" title="${attr(t("在 Finder/文件管理器中显示缓存", "Reveal cache in Finder/file manager"))}" aria-label="${attr(t("在 Finder/文件管理器中显示缓存", "Reveal cache in Finder/file manager"))}">${icon("folder", 13)}</button>`);
    }
    actionButtons.push(`<button class="tfiles-icon-btn" type="button" data-tf-action="external-dismiss" data-session-id="${attr(session.id)}" title="${attr(busy ? t("正在处理，暂时无法移除", "Busy and cannot be removed yet") : t("从队列移除（不删除缓存）", "Remove from queue without deleting cache"))}" aria-label="${attr(t("从队列移除", "Remove from queue"))}" ${busy ? "disabled" : ""}>${icon("x", 13)}</button>`);
    return `<article class="tfiles-ext-item ${tone}" role="listitem" data-ext-session-id="${attr(session.id)}">
      <span class="tfiles-ext-item-icon" aria-hidden="true">${icon(busy ? "clock" : tone === "is-saved" ? "check" : tone === "is-error" ? "warning" : "externalLink", 15)}</span>
      <div class="tfiles-ext-item-main">
        <div class="tfiles-ext-item-top">
          <div class="tfiles-ext-item-title">
            <strong title="${attr(session.remotePath)}">${escapeHtml(session.name)}</strong>
            <code title="${attr(session.localPath || session.remotePath)}">${escapeHtml(session.remotePath)}</code>
          </div>
          <span class="tfiles-ext-status">${escapeHtml(statusLabel(session, t))}</span>
        </div>
        <div class="tfiles-ext-item-meta">
          <span>${escapeHtml(session.appName || t("系统默认应用", "System default app"))}</span>
          ${uploadState && (session.status === "uploading" || session.status === "committing" || resumable)
            ? `<span>${escapeHtml(formatBytes(uploadState.uploaded))} / ${escapeHtml(formatBytes(uploadState.total))}</span>`
            : Number(session.size) > 0
              ? `<span>${escapeHtml(formatBytes(session.size))}</span>`
              : ""}
          ${session.status === "checking" || busy || resumable ? `<span>${progress}%</span>` : ""}
        </div>
        <p class="tfiles-ext-item-detail ${session.error || session.checkError ? "is-error" : ""}">${escapeHtml(statusDetail(session, t))}</p>
        ${busy || resumable ? `<div class="tfiles-ext-progress ${resumable ? "is-resumable" : ""}" role="progressbar" aria-label="${attr(t("外部编辑进度", "External edit progress"))}" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${progress}"><span style="width:${progress}%"></span></div>` : ""}
      </div>
      <div class="tfiles-ext-item-actions">${actionButtons.join("")}</div>
    </article>`;
  }

  function summarizeSessions(sessions) {
    const list = Array.isArray(sessions) ? sessions : [];
    return {
      total: list.length,
      waiting: list.filter((session) => BUSY_STATUSES.has(session.status)).length,
      changed: list.filter((session) => session.changed || session.status === "changed").length,
      saved: list.filter((session) => session.status === "saved").length,
      failed: list.filter((session) => session.status === "error").length
    };
  }

  function renderQueuePanel(options = {}) {
    const sessions = Array.isArray(options.sessions) ? options.sessions : [];
    if (!sessions.length) return "";
    const t = options.t || ((zh) => zh);
    const icon = options.icon || (() => "");
    const collapsed = options.collapsed === true;
    const summary = summarizeSessions(sessions);
    const waiting = summary.waiting > 0;
    const chips = [
      summary.changed ? `<span class="tfiles-ext-chip is-changed">${t(`已修改 ${summary.changed}`, `${summary.changed} modified`)}</span>` : "",
      summary.saved ? `<span class="tfiles-ext-chip is-saved">${t(`已回写 ${summary.saved}`, `${summary.saved} saved`)}</span>` : "",
      summary.failed ? `<span class="tfiles-ext-chip is-error">${t(`失败 ${summary.failed}`, `${summary.failed} failed`)}</span>` : "",
      summary.waiting ? `<span class="tfiles-ext-chip is-busy">${t(`进行中 ${summary.waiting}`, `${summary.waiting} busy`)}</span>` : ""
    ].filter(Boolean).join("");
    const list = collapsed
      ? ""
      : `<div class="tfiles-ext-list" role="list">${sessions.map((session) =>
          renderQueueItem(session, { t, icon })
        ).join("")}</div>`;
    return `<section class="tfiles-external-panel ${waiting ? "is-busy" : ""}" data-tf-region="external-edit" aria-label="${attr(t("本机编辑队列", "Local edit queue"))}">
      <div class="tfiles-ext-head">
        <button class="tfiles-ext-toggle" type="button" data-tf-action="external-queue-toggle" aria-expanded="${collapsed ? "false" : "true"}" title="${attr(collapsed ? t("展开本机编辑队列", "Expand local edit queue") : t("收起本机编辑队列", "Collapse local edit queue"))}">
          <span class="tfiles-external-icon" aria-hidden="true">${icon("externalLink", 14)}</span>
          <span class="tfiles-ext-heading">
            <strong>${t("本机编辑队列", "Local edit queue")}</strong>
            <small>${t(`${summary.total} 个文件`, `${summary.total} file${summary.total === 1 ? "" : "s"}`)}</small>
          </span>
          ${icon(collapsed ? "chevronRight" : "chevronDown", 13)}
        </button>
        <div class="tfiles-ext-chips" aria-live="polite">${chips}</div>
        <div class="tfiles-ext-head-actions">
          <button class="tfiles-mini-btn" type="button" data-tf-action="external-check-all" ${sessions.some((session) => session.sessionId) ? "" : "disabled"}>${icon("refresh", 12)} ${t("全部检查", "Check all")}</button>
          <button class="tfiles-mini-btn is-primary" type="button" data-tf-action="external-writeback-changed" ${summary.changed && !waiting ? "" : "disabled"}>${icon("upload", 12)} ${t(`回写已修改 (${summary.changed})`, `Write back (${summary.changed})`)}</button>
        </div>
      </div>
      ${list}
    </section>`;
  }

  function recommendationPattern(entry) {
    const extension = String(entry?.name || entry?.path || "")
      .toLowerCase()
      .match(/\.[^.]+$/)?.[0] || "";
    if ([".doc", ".docx", ".xls", ".xlsx", ".xlsm", ".ppt", ".pptx", ".pptm", ".wps", ".et", ".dps", ".odt", ".ods", ".odp", ".rtf"].includes(extension)) {
      return /wps|word|excel|powerpoint|libreoffice|pages|numbers|keynote/i;
    }
    if ([".html", ".htm", ".xhtml", ".svg", ".webp"].includes(extension)) {
      return /chrome|chromium|edge|firefox|safari|brave/i;
    }
    if ([".png", ".jpg", ".jpeg", ".gif", ".bmp", ".tif", ".tiff", ".heic", ".psd"].includes(extension)) {
      return /preview|photoshop|gimp|pixelmator/i;
    }
    if (extension === ".pdf") return /preview|acrobat|wps|pdf/i;
    return null;
  }

  function renderAppDialog(options = {}) {
    const entries = Array.isArray(options.entries) ? options.entries : [];
    const apps = Array.isArray(options.apps) ? options.apps : [];
    const t = options.t || ((zh) => zh);
    const icon = options.icon || (() => "");
    const loading = options.loading === true;
    const selected = String(options.selected || "default");
    const selectedIndex = Number.isInteger(options.selectedIndex)
      ? options.selectedIndex
      : 0;
    const choices = [
      {
        id: "default",
        name: t("系统默认应用", "System default app"),
        executable: "",
        default: true
      },
      ...apps.filter((app) => app && app.name && app.executable)
    ];
    const normalizedSelected = choices.some((app) =>
      app.id === selected || app.executable === selected
    ) ? selected : "default";
    const primaryEntry = entries[0] || null;
    const recommendation = recommendationPattern(primaryEntry);
    const batch = entries.length > 1;
    const fileSummary = batch
      ? `<ul class="tfiles-ext-file-picks">${entries.slice(0, 5).map((entry) =>
          `<li title="${attr(entry.path)}">${escapeHtml(entry.name || entry.path)}</li>`
        ).join("")}${entries.length > 5 ? `<li>+${entries.length - 5}</li>` : ""}</ul>`
      : `<strong class="tfiles-ext-single-file">${escapeHtml(primaryEntry?.name || "")}</strong>`;
    const rows = choices.map((app, index) => {
      const active = app.id === normalizedSelected ||
        app.executable === normalizedSelected;
      const recommended = !app.default &&
        recommendation &&
        recommendation.test(String(app.name || ""));
      return `<button type="button" class="tfiles-external-app-option ${active ? "is-selected" : ""}" data-tf-action="external-app" data-tf-external-app="${attr(app.id)}" data-tf-external-index="${index}" role="option" aria-selected="${active ? "true" : "false"}" tabindex="${index === selectedIndex ? "0" : "-1"}" ${loading ? "disabled" : ""}>
        <span class="tfiles-external-app-glyph" aria-hidden="true">${icon(app.default ? "externalLink" : "desktop", 15)}</span>
        <span class="tfiles-external-app-text">
          <strong>${escapeHtml(app.name)}</strong>
          <small>${app.default ? t("调用系统默认关联程序", "Use the system file association") : escapeHtml(app.executable)}</small>
        </span>
        ${recommended ? `<em>${t("推荐", "Recommended")}</em>` : ""}
        ${active ? `<span class="tfiles-external-check">${icon("check", 13)}</span>` : ""}
      </button>`;
    }).join("");
    return `<div class="tfiles-dialog-layer tfiles-external-layer" data-tf-action="external-backdrop">
      <div class="tfiles-dialog tfiles-external-dialog" role="dialog" aria-modal="true" aria-labelledby="tfiles-external-title">
        <div class="tfiles-dialog-head">
          <div>
            <strong id="tfiles-external-title">${batch ? t(`批量用本机应用打开 (${entries.length})`, `Open ${entries.length} files locally`) : t("用本机应用打开", "Open with a local app")}</strong>
            <small>${batch ? t("文件会按队列依次下载到独立受控缓存，可在编辑后批量检查与回写。", "Files download into isolated guarded caches, then can be checked and written back in a batch.") : t("文件会下载到受控缓存目录，编辑后可从队列安全回写。", "The file downloads into a guarded cache and can be safely written back from the queue afterward.")}</small>
          </div>
          <button class="tfiles-icon-btn" type="button" data-tf-action="external-cancel" aria-label="${attr(t("关闭", "Close"))}" ${loading ? "disabled" : ""}>${icon("x", 14)}</button>
        </div>
        <div class="tfiles-external-dialog-body">
          <div class="tfiles-ext-dialog-files">${fileSummary}</div>
          <div class="tfiles-external-options" role="listbox" aria-label="${attr(t("选择本机应用", "Choose a local app"))}">${rows}</div>
          <div class="tfiles-external-hint">${icon("shield", 12)} ${t("只允许打开并回写本次生成的受控缓存；每个文件独立校验 SHA-256、远程目标与并发修改。", "Only guarded cache files from this session can be opened and written back; each file independently verifies SHA-256, remote target and concurrent changes.")}</div>
          ${options.error ? `<div class="tfiles-dialog-error" role="alert">${escapeHtml(options.error)}</div>` : ""}
        </div>
        <div class="tfiles-dialog-actions">
          <button class="btn btn-secondary btn-sm" type="button" data-tf-action="external-cancel" ${loading ? "disabled" : ""}>${t("取消", "Cancel")}</button>
          <button class="btn btn-primary btn-sm" type="button" data-tf-action="external-confirm" ${loading ? "disabled" : ""}>${loading ? t("正在处理…", "Working…") : batch ? t(`下载并打开 ${entries.length} 个文件`, `Download & open ${entries.length}`) : t("下载并用此应用打开", "Download & open")}</button>
        </div>
      </div>
    </div>`;
  }

  function renderWriteBackConfirm(options = {}) {
    const sessions = Array.isArray(options.sessions) ? options.sessions : [];
    const t = options.t || ((zh) => zh);
    const icon = options.icon || (() => "");
    const loading = options.loading === true;
    const batch = sessions.length > 1;
    const rows = sessions.map((session) => `<li title="${attr(session.remotePath)}">
      <span class="tfiles-ext-confirm-file">${icon("file", 13)} <strong>${escapeHtml(session.name)}</strong><code>${escapeHtml(session.remotePath)}</code></span>
      <span class="tfiles-ext-confirm-meta">${escapeHtml(session.appName || t("系统默认应用", "System default app"))}${Number(session.size) > 0 ? ` · ${escapeHtml(formatBytes(session.size))}` : ""}</span>
    </li>`).join("");
    return `<div class="tfiles-dialog-layer tfiles-external-layer" data-tf-action="external-backdrop">
      <div class="tfiles-dialog tfiles-external-confirm" role="dialog" aria-modal="true" aria-labelledby="tfiles-external-confirm-title">
        <div class="tfiles-dialog-head">
          <div>
            <strong id="tfiles-external-confirm-title">${batch ? t(`确认回写 ${sessions.length} 个远程文件`, `Write back ${sessions.length} remote files`) : t("确认回写远程文件", "Confirm remote write-back")}</strong>
            <small>${t("这会覆盖对应远程文件，请确认本机编辑已经保存；将逐项校验并回写，单个失败不会阻断其余项目。", "This overwrites the remote files. Confirm local edits are saved; items are validated and written sequentially, and one failure will not block the rest.")}</small>
          </div>
          <button class="tfiles-icon-btn" type="button" data-tf-action="external-writeback-cancel" aria-label="${attr(t("关闭", "Close"))}" ${loading ? "disabled" : ""}>${icon("x", 14)}</button>
        </div>
        <div class="tfiles-external-dialog-body">
          <ul class="tfiles-ext-confirm-list">${rows}</ul>
          <div class="tfiles-external-warning">${icon("warning", 13)} ${t("回写前核对远程 mtime/size 与本地 SHA-256；若远程在打开后被修改，将阻止覆盖该项。", "Remote mtime/size and local SHA-256 are verified before write-back; if a remote file changed after opening, overwriting that item is blocked.")}</div>
          ${options.error ? `<div class="tfiles-dialog-error" role="alert">${escapeHtml(options.error)}</div>` : ""}
        </div>
        <div class="tfiles-dialog-actions">
          <button class="btn btn-secondary btn-sm" type="button" data-tf-action="external-writeback-cancel" ${loading ? "disabled" : ""}>${t("取消", "Cancel")}</button>
          <button class="btn btn-primary btn-sm" type="button" data-tf-action="external-writeback-confirm" ${loading || !sessions.length ? "disabled" : ""}>${loading ? t("正在回写…", "Writing back…") : batch ? t(`确认回写 ${sessions.length} 项`, `Write back ${sessions.length}`) : t("确认覆盖并回写", "Overwrite & write back")}</button>
        </div>
      </div>
    </div>`;
  }

  return {
    escapeHtml,
    formatBytes,
    statusLabel,
    statusDetail,
    statusTone,
    progressPercent,
    summarizeSessions,
    renderQueueItem,
    renderQueuePanel,
    renderAppDialog,
    renderWriteBackConfirm
  };
});
