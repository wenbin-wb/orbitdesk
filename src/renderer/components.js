(function () {
  "use strict";

  const Icons = window.OrbitIcons;
  const Utils = window.OrbitUtils || {};

  const KEY_INFO = {
    gs: {
      zh: "主服务运行时",
      en: "Core service runtime",
      detailZh: "节点、SSH、终端、文件与系统 API 协议参考",
      detailEn: "Nodes, SSH, terminal, files and system API contracts"
    },
    gc: {
      zh: "批量执行引擎",
      en: "Batch engine",
      detailZh: "多机任务调度、状态、日志与取消能力",
      detailEn: "Multi-node scheduling, state, logs and cancellation"
    },
    ga: {
      zh: "远端连接代理",
      en: "Remote connector",
      detailZh: "远端代理、桌面与 SSH 通道能力",
      detailEn: "Remote agent, desktop and SSH channel capabilities"
    },
    browser: {
      zh: "内置浏览器服务",
      en: "Browser service",
      detailZh: "隔离浏览器、代理与扩展运行时",
      detailEn: "Isolated browser, proxy and extension runtime"
    },
    web: {
      zh: "Web 控制台资源",
      en: "Web console assets",
      detailZh: "经典控制台页面资源参考",
      detailEn: "Classic console page reference"
    },
    new_web: {
      zh: "桌面前端资源",
      en: "Desktop web assets",
      detailZh: "远程桌面、编辑器与文件面板资源参考",
      detailEn: "Remote desktop, editor and file panel reference"
    },
    appcenter: {
      zh: "扩展中心资源",
      en: "Extension center assets",
      detailZh: "扩展发现、安装与更新资源参考",
      detailEn: "Extension discovery, installation and update reference"
    }
  };

  const state = {
    busy: false,
    error: "",
    data: null,
    imported: null,
    verification: null,
    updates: null,
    trustedKeys: [],
    trustedKeysOpen: false,
    revocations: [],
    revocationsOpen: false,
    revocationError: "",
    revocationDraft: { target: "", reason: "" },
    selected: new Set(),
    toast: null,
    confirm: null,
    rootElement: null,
    language: "zh-CN"
  };

  function text(zh, en) {
    return state.language === "en" ? en : zh;
  }

  function escapeHtml(value) {
    if (typeof Utils.escapeHtml === "function") return Utils.escapeHtml(value);
    return String(value ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function icon(name, size = 16) {
    return Icons?.get?.(name, size) || "";
  }

  function notify(message, kind = "success") {
    if (typeof state.toast === "function") state.toast(message, kind);
  }

  function bridge() {
    return window.orbit?.components || null;
  }

  function activeRoot() {
    if (state.rootElement && state.rootElement.isConnected !== false) {
      return state.rootElement;
    }
    return document.getElementById("components-center");
  }

  async function askConfirm(message, title = "") {
    if (typeof state.confirm === "function") {
      try {
        return Boolean(await state.confirm({
          title: title || text("请确认", "Confirm"),
          message,
          confirmLabel: text("确定", "Confirm"),
          danger: true
        }));
      } catch {
        return false;
      }
    }
    if (typeof window.confirm === "function") {
      return Boolean(window.confirm(message));
    }
    return true;
  }

  function focusRevocationField(field) {
    const run = () => {
      const root = activeRoot();
      const selector = `[data-revocation-field='${field}']`;
      const input = root?.querySelector?.(selector) ||
        document.querySelector?.(selector);
      input?.focus?.();
    };
    if (typeof window.requestAnimationFrame === "function") {
      window.requestAnimationFrame(run);
    } else {
      setTimeout(run, 0);
    }
  }

  function keyName(key) {
    return KEY_INFO[key]?.[state.language === "en" ? "en" : "zh"] || key;
  }

  function keyDetail(key) {
    return KEY_INFO[key]?.[state.language === "en" ? "detailEn" : "detailZh"] || "";
  }

  function statusDot(ok, label) {
    return `<span class="component-check ${ok ? "is-ok" : "is-bad"}">
      <span class="status-dot ${ok ? "is-online" : "is-offline"}"></span>
      <span>${escapeHtml(label)}</span>
    </span>`;
  }

  function versionParts(value) {
    return String(value || "")
      .trim()
      .replace(/^v/i, "")
      .replace(/[-+].*$/, "")
      .split(".")
      .map((part) => {
        const numeric = Number.parseInt(part, 10);
        return Number.isFinite(numeric) && numeric > 0 ? numeric : 0;
      });
  }

  function compareVersions(left, right) {
    const a = versionParts(left);
    const b = versionParts(right);
    const length = Math.max(a.length, b.length);
    for (let index = 0; index < length; index += 1) {
      const leftValue = a[index] || 0;
      const rightValue = b[index] || 0;
      if (leftValue > rightValue) return 1;
      if (leftValue < rightValue) return -1;
    }
    return 0;
  }

  function computeComponentUpdates(installedInput, manifestInput) {
    const installed = new Map(
      (Array.isArray(installedInput) ? installedInput : [])
        .filter((item) => item && item.key && item.installed)
        .map((item) => [String(item.key), item])
    );
    const updates = [];
    for (const item of Array.isArray(manifestInput) ? manifestInput : []) {
      if (!item || !item.key) continue;
      const current = installed.get(String(item.key));
      if (!current) continue;
      if (compareVersions(current.version, item.version) < 0) {
        updates.push({
          key: String(item.key),
          name: String(item.name || keyName(item.key)),
          installedVersion: String(current.version || "—"),
          availableVersion: String(item.version || "—")
        });
      }
    }
    return updates;
  }

  function signatureStatusLabel(status) {
    if (status === "verified") return text("Ed25519 签名已验证", "Ed25519 signature verified");
    if (status === "expired") return text("Ed25519 签名已过期", "Ed25519 signature expired");
    if (status === "revoked") return text("Ed25519 签名已吊销", "Ed25519 signature revoked");
    if (status === "unsigned") return text("未签名清单", "Unsigned manifest");
    if (status === "untrusted") return text("签名公钥未信任", "Signing key untrusted");
    return text("签名无效", "Invalid signature");
  }

  function signatureStatusClass(status) {
    if (status === "verified") return "is-success";
    if (status === "expired") return "is-warning";
    if (status === "revoked" || status === "untrusted") return "is-danger";
    return "is-neutral";
  }

  function formatTimestamp(value) {
    if (value === undefined || value === null || value === "") return "";
    const numeric = typeof value === "number"
      ? value
      : (/^\d+$/.test(String(value).trim()) ? Number(String(value).trim()) : Date.parse(String(value)));
    if (!Number.isFinite(numeric)) return String(value);
    const timestamp = new Date(numeric);
    if (Number.isNaN(timestamp.getTime())) return String(value);
    try {
      return new Intl.DateTimeFormat(state.language, {
        dateStyle: "medium",
        timeStyle: "short"
      }).format(timestamp);
    } catch {
      return timestamp.toISOString();
    }
  }

  function signatureStatusFor(item) {
    return String(item?.signatureStatus || item?.status || "");
  }

  function signatureDetail(item) {
    const expiresAt = item?.signatureExpiresAt ?? item?.signature?.expiresAt ?? item?.expiresAt ?? "";
    const reason = item?.signatureReason ?? item?.signature?.reason ?? item?.signature?.message ?? item?.reason ?? "";
    const status = signatureStatusFor(item);
    const parts = [];
    if (expiresAt) {
      parts.push(text(
        `有效期至 ${formatTimestamp(expiresAt)}`,
        `Valid until ${formatTimestamp(expiresAt)}`
      ));
    }
    if (reason && !["verified", "unsigned"].includes(status)) {
      parts.push(String(reason));
    }
    return parts.join(" · ");
  }

  function renderTrustedKeys() {
    const keys = Array.isArray(state.trustedKeys) ? state.trustedKeys : [];
    const revocations = Array.isArray(state.revocations) ? state.revocations : [];
    return `<section class="component-trust-panel" data-component-trusted-keys>
      <div class="component-panel-head">
        <div>
          <strong>${text("Ed25519 组件签名信任", "Ed25519 component signing trust")}</strong>
          <span>${text(`已信任 ${keys.length} 个公钥 · 已吊销 ${revocations.length} 条记录；有效签名清单会标记为已验证，过期或已吊销的签名将被拒绝，未签名清单仍可安装但会明确提示。`, `${keys.length} trusted public key(s) · ${revocations.length} revocation(s). Validly signed manifests are marked verified; expired or revoked signatures are rejected, while unsigned manifests remain installable with a clear warning.`)}</span>
        </div>
        <div class="component-panel-actions">
          <button class="btn btn-secondary btn-sm" type="button" data-component-action="add-trusted-key" ${state.busy ? "disabled" : ""}>${icon("key", 12)} ${text("导入公钥", "Import public key")}</button>
          <button class="btn btn-ghost btn-sm" type="button" data-component-action="toggle-trusted-keys">${state.trustedKeysOpen ? text("收起", "Collapse") : text("管理", "Manage")}</button>
        </div>
      </div>
      ${state.trustedKeysOpen
        ? (keys.length
          ? `<div class="component-trust-list">${keys.map((item) => `<div class="component-trust-row">
              <span class="component-mark">${icon("shield", 15)}</span>
              <span class="component-trust-copy">
                <strong>${escapeHtml(item.label || item.keyId)}</strong>
                <code>${escapeHtml(item.keyId)}</code>
                <small>SHA-256 ${escapeHtml(item.fingerprint || "—")}</small>
                ${item.expiresAt ? `<small>${text("有效期至", "Valid until")} ${escapeHtml(formatTimestamp(item.expiresAt))}</small>` : ""}
              </span>
              <button class="btn btn-danger btn-sm" type="button" data-component-action="remove-trusted-key" data-key="${escapeHtml(item.keyId)}" ${state.busy ? "disabled" : ""}>${icon("trash", 12)} ${text("移除", "Remove")}</button>
            </div>`).join("")}</div>`
          : `<div class="component-panel-empty">${text("尚未导入受信任公钥。可将 PEM 格式的 Ed25519 公钥文件导入；清单签名文件支持内嵌 signature 或同名 .sig.json。", "No trusted public keys imported. Import a PEM Ed25519 public key; manifests may embed a signature or use a matching .sig.json sidecar.")}</div>`)
        : ""}
    </section>`;
  }

  function renderRevocations() {
    const revocations = Array.isArray(state.revocations) ? state.revocations : [];
    const describedBy = state.revocationError ? `aria-describedby="component-revocation-error"` : "";
    return `<section class="component-revocation-panel" data-component-revocations>
      <div class="component-panel-head">
        <div>
          <strong>${text("组件签名吊销列表", "Component signature revocations")}</strong>
          <span>${text(`可按键 ID 或清单 SHA-256 吊销签名；${revocations.length} 条记录持久保存在本地。撤销吊销前会再次确认。`, `Revoke signatures by key ID or manifest SHA-256. ${revocations.length} record(s) are persisted locally; removing a revocation requires confirmation.`)}</span>
        </div>
        <button class="btn btn-ghost btn-sm" type="button" data-component-action="toggle-revocations">${state.revocationsOpen ? text("收起", "Collapse") : text("管理吊销", "Manage revocations")}</button>
      </div>
      ${state.revocationError ? `<div class="component-revocation-error form-error" id="component-revocation-error" role="alert">${escapeHtml(state.revocationError)}</div>` : ""}
      ${state.revocationsOpen
        ? `${revocations.length
          ? `<div class="component-revocation-list">
            ${revocations.map((item) => {
              const isKey = Boolean(item?.keyId);
              const target = String(isKey ? item.keyId : (item?.manifestHash || ""));
              return `<div class="component-trust-row component-revocation-row">
                <span class="component-mark">${icon("shield", 15)}</span>
                <span class="component-trust-copy">
                  <strong>${isKey ? text("公钥吊销", "Revoked key") : text("清单哈希吊销", "Revoked manifest hash")}</strong>
                  <code>${escapeHtml(target)}</code>
                  ${item.reason ? `<small>${escapeHtml(item.reason)}</small>` : ""}
                  <small>${item.createdAt ? `${text("吊销于", "Revoked")} ${escapeHtml(formatTimestamp(item.createdAt))}` : ""}${item.expiresAt ? ` · ${text("有效期至", "Valid until")} ${escapeHtml(formatTimestamp(item.expiresAt))}` : ""}</small>
                </span>
                <button class="btn btn-secondary btn-sm" type="button" data-component-action="remove-revocation" data-revocation-type="${isKey ? "key" : "manifest"}" data-revocation-value="${escapeHtml(target)}" ${state.busy ? "disabled" : ""}>${text("撤销吊销", "Remove")}</button>
              </div>`;
            }).join("")}
          </div>`
          : `<div class="component-panel-empty">${text("尚无可吊销记录。添加记录后，匹配的 keyId 或清单哈希会立即被拒绝。", "No revocations recorded. Matching key IDs or manifest hashes are rejected immediately after a record is added.")}</div>`}
          <form class="component-revocation-form" data-component-form data-revocation-form>
            <label>
              <span>${text("签名公钥 keyId 或清单 SHA-256", "Signing key ID or manifest SHA-256")}</span>
              <input type="text" name="revocation-target" data-revocation-field="target" value="${escapeHtml(state.revocationDraft.target)}" maxlength="128" autocomplete="off" spellcheck="false" placeholder="ed25519:… / ${"a".repeat(16)}…" ${describedBy} required ${state.busy ? "disabled" : ""}>
            </label>
            <label class="component-revocation-reason-field">
              <span>${text("吊销原因", "Revocation reason")}</span>
              <input type="text" name="revocation-reason" data-revocation-field="reason" value="${escapeHtml(state.revocationDraft.reason)}" maxlength="240" autocomplete="off" placeholder="${escapeHtml(text("例如：密钥疑似泄露、清单哈希已撤回", "e.g. suspected key leak or withdrawn manifest hash"))}" ${describedBy} required ${state.busy ? "disabled" : ""}>
            </label>
            <button class="btn btn-danger btn-sm" type="submit" data-component-action="add-revocation" data-component-submit ${state.busy ? "disabled" : ""}>${icon("shield", 12)} ${text("添加吊销", "Add revocation")}</button>
          </form>`
        : ""}
    </section>`;
  }

  function renderRuntime() {
    const runtime = state.data?.runtime;
    if (!runtime) return "";
    return `<div class="component-runtime">
      ${runtime.checks.map((item) =>
        statusDot(item.ok, `${item.name}${item.required ? "" : "（可选）"}`)
      ).join("")}
      <span class="component-runtime-note">${escapeHtml(runtime.platform)} · ${escapeHtml(runtime.arch)} · ${text("核心环境", "Core environment")} ${runtime.coreReady ? text("就绪", "ready") : text("需修复", "needs attention")}</span>
    </div>`;
  }

  function renderVerification() {
    const verification = state.verification;
    if (!verification) return "";
    const results = Array.isArray(verification.results) ? verification.results : [];
    return `<section class="component-verify-panel" data-component-verification>
      <div class="component-panel-head">
        <div>
          <strong>${text("组件完整性校验", "Component integrity check")}</strong>
          <span>${text(`通过 ${verification.verified || 0} · 失败 ${verification.failed || 0} · 共 ${verification.total || results.length}`, `${verification.verified || 0} passed · ${verification.failed || 0} failed · ${verification.total || results.length} total`)}</span>
        </div>
        <button class="btn btn-ghost btn-sm" type="button" data-component-action="dismiss-verification">${text("收起", "Dismiss")}</button>
      </div>
      ${!results.length
        ? `<div class="component-panel-empty">${text("尚未安装离线组件，无需校验。", "No offline components are installed.")}</div>`
        : `<div class="component-verify-list">${results.map((item) => `<article class="component-verify-row ${item.ok ? "is-ok" : "is-bad"}">
            <span class="status-dot ${item.ok ? "is-online" : "is-offline"}"></span>
            <div>
              <strong>${escapeHtml(keyName(item.key))} <small>${escapeHtml(item.name || item.key)}</small></strong>
              <span>${text("模块目录", "Module")}: ${item.modulePresent ? text("存在", "present") : text("缺失", "missing")} · ${text("归档", "Archive")}: ${item.archivePresent ? `${text("存在", "present")} (${escapeHtml(item.archiveBytes || 0)} B)` : text("缺失", "missing")} · SHA-256: ${item.hashVerified ? text("匹配", "matched") : item.legacyHash ? text("旧安装未记录", "legacy unrecorded") : text("不匹配", "mismatch")}</span>
              ${item.actualSha256 ? `<code>${escapeHtml(item.actualSha256)}</code>` : ""}
              ${item.error ? `<span class="component-panel-error">${escapeHtml(item.error)}</span>` : ""}
              ${item.warning ? `<span class="component-panel-warning">${escapeHtml(item.warning)}</span>` : ""}
            </div>
          </article>`).join("")}</div>`}
    </section>`;
  }

  function renderUpdates() {
    const updatesState = state.updates;
    if (!updatesState) return "";
    const updates = Array.isArray(updatesState.updates) ? updatesState.updates : [];
    return `<section class="component-update-panel" data-component-updates>
      <div class="component-panel-head">
        <div>
          <strong>${text("组件更新检查", "Component updates")}</strong>
          <span>${escapeHtml(updatesState.message || text(`发现 ${updates.length} 个可更新组件`, `${updates.length} update(s) available`))}</span>
        </div>
        <div class="component-panel-actions">
          ${updates.length ? `<button class="btn btn-primary btn-sm" type="button" data-component-action="install-updates" ${state.busy ? "disabled" : ""}>${icon("download", 12)} ${text("安装更新", "Install updates")}</button>` : ""}
          <button class="btn btn-ghost btn-sm" type="button" data-component-action="dismiss-updates">${text("收起", "Dismiss")}</button>
        </div>
      </div>
      ${updates.length
        ? `<div class="component-update-list">${updates.map((item) => `<div class="component-update-row">
            <span class="component-mark">${icon("package", 15)}</span>
            <span><strong>${escapeHtml(keyName(item.key))}</strong><small>${escapeHtml(item.name || item.key)}</small></span>
            <code>${escapeHtml(item.installedVersion)} <span>→</span> ${escapeHtml(item.availableVersion)}</code>
          </div>`).join("")}</div>`
        : ""}
    </section>`;
  }

  function renderImported() {
    if (!state.imported) {
      return `<div class="component-import-empty">
        <div>
          <strong>${text("未导入离线组件清单", "No offline component manifest imported")}</strong>
          <p>${text("可一次选择最多 8 个 JSON 清单来源；系统会校验 SHA-256、ZIP 结构、目录边界及可选 Ed25519 签名。", "Select up to 8 manifest sources at once. SHA-256, ZIP structure, paths and optional Ed25519 signatures are verified.")}</p>
        </div>
        <button class="btn btn-primary btn-sm" type="button" data-component-action="import">${icon("folder", 14)} ${text("导入清单", "Import manifest")}</button>
      </div>`;
    }
    const sources = Array.isArray(state.imported.sources) ? state.imported.sources : [];
    const verifiedSources = sources.filter((item) => item.verified).length;
    const unsignedSources = sources.filter((item) => item.status === "unsigned").length;
    const expiredSources = sources.filter((item) => item.status === "expired").length;
    const revokedSources = sources.filter((item) => item.status === "revoked").length;
    const rejectedSources = sources.filter((item) =>
      !["verified", "unsigned"].includes(String(item.status || ""))
    ).length;
    const warnings = Array.isArray(state.imported.warnings) ? state.imported.warnings : [];
    return `<div class="component-manifest">
      <div class="component-manifest-head">
        <div>
          <strong>${escapeHtml(state.imported.name || "manifest.json")}</strong>
          <span>${escapeHtml(state.imported.source || text("本地离线来源", "Local offline source"))}</span>
        </div>
        <div class="component-manifest-actions">
          <button class="btn btn-ghost btn-sm" type="button" data-component-action="select-all">${text("全选", "Select all")}</button>
          <button class="btn btn-secondary btn-sm" type="button" data-component-action="import">${icon("folder", 13)} ${text("更换清单", "Change")}</button>
          <button class="btn btn-primary btn-sm" type="button" data-component-action="install-selected" ${state.selected.size ? "" : "disabled"}>${icon("download", 13)} ${text("安装所选", "Install selected")}</button>
        </div>
      </div>
      ${sources.length ? `<div class="component-source-summary">
        <span class="status-badge is-neutral">${text(`${sources.length} 个来源`, `${sources.length} source(s)`)}</span>
        ${verifiedSources ? `<span class="status-badge is-success">${text(`签名通过 ${verifiedSources}`, `${verifiedSources} verified`)}</span>` : ""}
        ${expiredSources ? `<span class="status-badge is-warning">${text(`签名过期 ${expiredSources}`, `${expiredSources} expired`)}</span>` : ""}
        ${revokedSources ? `<span class="status-badge is-danger">${text(`已吊销 ${revokedSources}`, `${revokedSources} revoked`)}</span>` : ""}
        ${unsignedSources ? `<span class="status-badge is-warning">${text(`未签名 ${unsignedSources}`, `${unsignedSources} unsigned`)}</span>` : ""}
        ${rejectedSources ? `<span class="status-badge is-danger">${text(`已拒绝 ${rejectedSources}`, `${rejectedSources} rejected`)}</span>` : ""}
      </div>` : ""}
      ${warnings.length ? `<div class="component-source-warnings">${warnings.map((item) => `<span>${icon("warning", 11)} ${escapeHtml(item)}</span>`).join("")}</div>` : ""}
      <div class="component-manifest-list">
        ${(state.imported.components || []).map((item) => {
          const selected = state.selected.has(item.key);
          const installed = state.data?.components?.find((entry) => entry.key === item.key);
          const signatureDetailText = signatureDetail(item);
          return `<label class="component-manifest-row">
            <input type="checkbox" data-component-key="${escapeHtml(item.key)}" ${selected ? "checked" : ""}>
            <span class="component-mark">${icon("package", 16)}</span>
            <span class="component-copy">
              <strong>${escapeHtml(keyName(item.key))} <small>${escapeHtml(item.version)}</small></strong>
              <span>${escapeHtml(item.archive)} · ${escapeHtml(item.target)}</span>
              <span>${escapeHtml(item.sourceName || text("未知来源", "Unknown source"))} · <span class="component-signature-badge ${signatureStatusClass(signatureStatusFor(item))}">${escapeHtml(signatureStatusLabel(signatureStatusFor(item)))}</span></span>
              ${signatureDetailText ? `<span class="component-signature-detail" title="${escapeHtml(signatureDetailText)}">${escapeHtml(signatureDetailText)}</span>` : ""}
              <code>${escapeHtml(item.sha256.slice(0, 16))}…</code>
            </span>
            ${installed?.installed
              ? `<span class="status-badge is-success">${text("已安装", "Installed")}</span>`
              : `<span class="status-badge is-neutral">${text("可安装", "Available")}</span>`}
          </label>`;
        }).join("")}
      </div>
    </div>`;
  }

  function renderCards() {
    const components = state.data?.components || [];
    return `<div class="component-grid">${components.map((item) => {
      const verification = Array.isArray(state.verification?.results)
        ? state.verification.results.find((entry) => entry.key === item.key)
        : null;
      return `<article class="component-card ${item.installed ? "is-installed" : ""}">
        <div class="component-card-head">
          <span class="component-icon">${icon("package", 17)}</span>
          <div>
            <strong>${escapeHtml(keyName(item.key))}</strong>
            <span>${escapeHtml(keyDetail(item.key))}</span>
          </div>
          <span class="status-badge ${item.installed ? "is-success" : "is-neutral"}">${item.installed ? text("已安装", "Installed") : text("未安装（可选）", "Not installed (optional)")}</span>
        </div>
        <div class="component-card-meta">
          <span class="chip">${escapeHtml(item.version || text("未导入扩展包", "No extension package"))}</span>
          <span class="chip">${escapeHtml(item.target || "—")}</span>
          ${item.verified ? `<span class="chip">SHA-256 ${text("已验证", "verified")}</span>` : ""}
          ${verification ? `<span class="chip ${verification.ok ? "is-success" : "is-danger"}">${verification.ok ? text("完整性通过", "Integrity OK") : text("完整性失败", "Integrity failed")}</span>` : ""}
        </div>
        <div class="component-card-actions">
          ${item.installed ? `<button class="btn btn-ghost btn-sm" type="button" data-component-action="rollback" data-key="${escapeHtml(item.key)}">${icon("refresh", 13)} ${text("回滚", "Rollback")}</button>
            <button class="btn btn-danger btn-sm" type="button" data-component-action="remove" data-key="${escapeHtml(item.key)}">${icon("trash", 13)} ${text("卸载", "Remove")}</button>` : `<span class="form-hint">${text("未导入离线扩展包，不影响核心功能；需要时从清单安装", "No offline extension package imported. Core features are unaffected; install from a manifest when needed.")}</span>`}
        </div>
      </article>`;
    }).join("")}</div>`;
  }

  function render() {
    const root = activeRoot();
    if (!root) return;
    root.innerHTML = `<section class="components-center">
      <div class="components-header">
        <div class="components-title">
          <span class="settings-icon">${icon("package", 18)}</span>
          <div>
            <h2 class="settings-title">${text("离线扩展组件（可选）", "Optional offline extensions")}</h2>
            <p class="settings-description">${text("这里的 gs、gc、ga、browser、web、new_web、appcenter 是可选离线扩展模块，不是应用运行所需依赖；核心 SSH、终端、SFTP、系统中心与 AI 已内置。应用不会自动下载扩展，只有手动导入带签名的离线清单并安装后才会显示已安装，因此默认全部为未安装是正常状态。", "The gs, gc, ga, browser, web, new_web and appcenter entries are optional offline extension modules, not runtime dependencies; core SSH, terminal, SFTP, system center and AI are built in. Extensions are never downloaded automatically and show Installed only after a signed offline manifest/package is imported. Showing all as Not installed by default is expected.")}</p>
          </div>
        </div>
        <div class="components-header-actions">
          <button class="btn btn-secondary btn-sm" type="button" data-component-action="verify-all" ${state.busy ? "disabled" : ""}>${icon("shield", 14)} ${text("校验完整性", "Verify integrity")}</button>
          <button class="btn btn-secondary btn-sm" type="button" data-component-action="check-updates" ${state.busy ? "disabled" : ""}>${icon("refresh", 14)} ${text("检查更新", "Check updates")}</button>
          <button class="btn btn-secondary btn-sm" type="button" data-component-action="refresh">${icon("refresh", 14)} ${text("刷新", "Refresh")}</button>
          <button class="btn btn-ghost btn-sm" type="button" data-component-action="open-folder">${icon("folder", 14)} ${text("数据目录", "Data folder")}</button>
        </div>
      </div>
      ${state.error ? `<div class="form-error">${escapeHtml(state.error)}</div>` : ""}
      ${renderRuntime()}
      ${renderVerification()}
      ${renderUpdates()}
      ${renderCards()}
      <div class="component-install-card">
        <div class="component-install-title">
          <span class="component-icon">${icon("package", 17)}</span>
          <div>
            <strong>${text("离线组件安装", "Offline component install")}</strong>
            <p>${text("受支持模块：gs、gc、ga、browser、web、new_web、appcenter。安装前逐项验证签名、结构与目录边界，失败自动回滚。", "Supported modules: gs, gc, ga, browser, web, new_web, appcenter. Each install is verified and rolled back on failure.")}</p>
          </div>
        </div>
        ${renderRevocations()}
        ${renderTrustedKeys()}
        ${renderImported()}
      </div>
      <p class="form-hint">${text("安装后的模块仅解压到独立数据目录，不替换正在运行的应用；当前核心能力不受组件是否安装影响。", "Installed modules stay in the separate data directory and never replace the running app. Core capabilities remain available regardless of component state.")}</p>
    </section>`;
  }

  async function refresh() {
    const api = bridge();
    if (!api) {
      state.error = text("桌面桥接不可用", "Desktop bridge is unavailable");
      render();
      return;
    }
    state.busy = true;
    state.error = "";
    render();
    try {
      const keyRequest = typeof api.listTrustedKeys === "function"
        ? api.listTrustedKeys().catch(() => ({ ok: false }))
        : Promise.resolve({ ok: false });
      const revocationRequest = typeof api.listRevocations === "function"
        ? api.listRevocations().catch(() => ({ ok: false }))
        : Promise.resolve({ ok: false });
      const [result, keyResult, revocationResult] = await Promise.all([
        api.getStatus(),
        keyRequest,
        revocationRequest
      ]);
      if (!result?.ok) throw new Error(result?.error || text("读取组件状态失败", "Failed to read component status"));
      state.data = result;
      if (keyResult?.ok && Array.isArray(keyResult.keys)) {
        state.trustedKeys = keyResult.keys;
      }
      if (revocationResult?.ok && Array.isArray(revocationResult.revocations)) {
        state.revocations = revocationResult.revocations;
      }
      if (state.updates && state.imported) {
        const updates = computeComponentUpdates(
          result.components,
          state.imported.components
        );
        state.updates = {
          updates,
          message: updates.length
            ? text(`发现 ${updates.length} 个可更新组件`, `${updates.length} update(s) available`)
            : text("所有已安装组件均为最新", "All installed components are up to date")
        };
      }
    } catch (error) {
      state.error = error?.message || String(error);
    } finally {
      state.busy = false;
      render();
    }
  }

  async function importManifest() {
    const api = bridge();
    if (!api) return;
    state.busy = true;
    state.error = "";
    render();
    try {
      const result = await api.importManifest();
      if (result?.canceled) return;
      if (!result?.ok) throw new Error(result?.error || text("导入清单失败", "Manifest import failed"));
      state.imported = result;
      state.updates = null;
      state.selected = new Set(result.components.map((item) => item.key));
    } catch (error) {
      state.error = error?.message || String(error);
    } finally {
      state.busy = false;
      render();
    }
  }

  async function installSelected() {
    const api = bridge();
    if (!api || !state.imported || !state.selected.size) return;
    state.busy = true;
    state.error = "";
    render();
    try {
      const result = await api.install({
        token: state.imported.token,
        keys: [...state.selected]
      });
      if (!result?.ok) throw new Error(result?.error || text("组件安装失败", "Component install failed"));
      state.data = result.status;
      state.imported = null;
      state.verification = null;
      state.updates = null;
      state.selected.clear();
      notify(text("组件已完成校验并安装", "Components verified and installed"), "success");
    } catch (error) {
      state.error = error?.message || String(error);
    } finally {
      state.busy = false;
      render();
    }
  }

  async function act(action, key, source) {
    const api = bridge();
    if (!api) return;
    if (action === "refresh") return refresh();
    if (action === "open-folder") {
      const result = await api.openFolder();
      if (!result?.ok) notify(result?.error || text("无法打开数据目录", "Unable to open data folder"), "error");
      return;
    }
    if (action === "import") return importManifest();
    if (action === "toggle-trusted-keys") {
      state.trustedKeysOpen = !state.trustedKeysOpen;
      render();
      return;
    }
    if (action === "toggle-revocations") {
      if (state.revocationsOpen) state.revocationError = "";
      state.revocationsOpen = !state.revocationsOpen;
      render();
      return;
    }
    if (action === "add-trusted-key") {
      if (typeof api.addTrustedKey !== "function") {
        state.error = text("当前桌面桥接不支持组件信任公钥", "Trusted component keys are unavailable");
        render();
        return;
      }
      state.busy = true;
      state.error = "";
      render();
      try {
        const result = await api.addTrustedKey();
        if (result?.canceled) return;
        if (!result?.ok) {
          throw new Error(result?.error || text("导入公钥失败", "Public key import failed"));
        }
        state.trustedKeys = Array.isArray(result.keys) ? result.keys : state.trustedKeys;
        state.trustedKeysOpen = true;
        notify(
          result.added
            ? text("Ed25519 受信任公钥已导入", "Ed25519 trusted public key imported")
            : text("该公钥已在受信任列表中", "This public key is already trusted"),
          result.added ? "success" : "info"
        );
      } catch (error) {
        state.error = error?.message || String(error);
      } finally {
        state.busy = false;
        render();
      }
      return;
    }
    if (action === "add-revocation") {
      if (typeof api.addRevocation !== "function") {
        state.revocationError = text("当前桌面桥接不支持组件签名吊销", "Component signature revocations are unavailable");
        render();
        return;
      }
      const form = (source?.matches?.("[data-revocation-form]") ? source : null) ||
        source?.closest?.("[data-revocation-form]") ||
        document.querySelector?.("[data-revocation-form]");
      const targetInput = form?.querySelector?.("[data-revocation-field='target']") ||
        document.querySelector?.("[data-revocation-field='target']");
      const reasonInput = form?.querySelector?.("[data-revocation-field='reason']") ||
        document.querySelector?.("[data-revocation-field='reason']");
      const formData = form?.dataset?.componentsSubmit === "1" &&
          (!targetInput || !reasonInput) &&
          typeof FormData === "function"
        ? new FormData(form)
        : null;
      const target = String(
        targetInput?.value || formData?.get?.("revocation-target") || ""
      ).trim();
      const reason = String(
        reasonInput?.value || formData?.get?.("revocation-reason") || ""
      ).trim();
      state.revocationDraft = { target, reason };
      if (!target) {
        state.revocationError = text("请输入要吊销的 keyId 或清单 SHA-256", "Enter a key ID or manifest SHA-256 to revoke");
        render();
        focusRevocationField("target");
        return;
      }
      if (!reason) {
        state.revocationError = text("请填写吊销原因", "Enter a revocation reason");
        render();
        focusRevocationField("reason");
        return;
      }
      const isKeyId = /^ed25519:[0-9a-f]{16}$/i.test(target);
      const isManifestHash = /^[0-9a-f]{64}$/i.test(target);
      if (!isKeyId && !isManifestHash) {
        state.revocationError = text(
          "请输入形如 ed25519:… 的 keyId，或 64 位十六进制清单 SHA-256",
          "Enter an ed25519 key ID or a 64-character hexadecimal manifest SHA-256"
        );
        render();
        focusRevocationField("target");
        return;
      }
      const payload = isKeyId
        ? { keyId: target.toLowerCase(), reason }
        : { manifestHash: target.toLowerCase(), reason };
      state.busy = true;
      state.revocationError = "";
      state.error = "";
      render();
      try {
        const result = await api.addRevocation(payload);
        if (!result?.ok) {
          throw new Error(result?.error || text("添加吊销记录失败", "Failed to add revocation"));
        }
        state.revocations = Array.isArray(result.revocations)
          ? result.revocations
          : (result.revocation
            ? [
              ...state.revocations.filter((item) =>
                payload.keyId
                  ? item.keyId !== payload.keyId
                  : item.manifestHash !== payload.manifestHash
              ),
              result.revocation
            ]
            : state.revocations);
        state.revocationsOpen = true;
        state.revocationDraft = { target: "", reason: "" };
        notify(
          result.added === false
            ? text("该吊销记录已存在", "This revocation already exists")
            : text("吊销记录已保存并立即生效", "Revocation saved and effective immediately"),
          result.added === false ? "info" : "success"
        );
      } catch (error) {
        state.revocationError = error?.message || String(error);
      } finally {
        state.busy = false;
        render();
      }
      return;
    }
    if (action === "remove-revocation") {
      if (!source || typeof api.removeRevocation !== "function") return;
      const target = String(source.dataset.revocationValue || "").trim();
      const isKeyId = source.dataset.revocationType === "key";
      if (!target) return;
      if (!(await askConfirm(
        text(
          `撤销对 ${target} 的吊销？恢复后，匹配该${isKeyId ? "公钥" : "清单哈希"}的签名可再次通过校验。`,
          `Remove the revocation for ${target}? Matching ${isKeyId ? "key" : "manifest hash"} signatures can be accepted again after recovery.`
        ),
        text("移除吊销记录", "Remove revocation")
      ))) {
        return;
      }
      state.busy = true;
      state.revocationError = "";
      state.error = "";
      render();
      try {
        const result = await api.removeRevocation(
          isKeyId ? { keyId: target } : { manifestHash: target }
        );
        if (!result?.ok) {
          throw new Error(result?.error || text("撤销吊销失败", "Failed to remove revocation"));
        }
        state.revocations = Array.isArray(result.revocations)
          ? result.revocations
          : state.revocations.filter((item) =>
            isKeyId ? item.keyId !== target : item.manifestHash !== target
          );
        notify(text("吊销记录已移除，匹配签名恢复可校验", "Revocation removed; matching signatures can verify again"), "success");
      } catch (error) {
        state.revocationError = error?.message || String(error);
      } finally {
        state.busy = false;
        render();
      }
      return;
    }
    if (action === "remove-trusted-key") {
      if (!key || typeof api.removeTrustedKey !== "function") return;
      if (!(await askConfirm(
        text(
          `移除受信任公钥 ${key}？之后引用该密钥的签名清单将被拒绝。`,
          `Remove trusted public key ${key}? Manifests signed with it will be rejected.`
        ),
        text("移除受信任公钥", "Remove trusted public key")
      ))) {
        return;
      }
      state.busy = true;
      state.error = "";
      render();
      try {
        const result = await api.removeTrustedKey(key);
        if (!result?.ok) {
          throw new Error(result?.error || text("移除公钥失败", "Failed to remove public key"));
        }
        state.trustedKeys = Array.isArray(result.keys) ? result.keys : [];
        notify(text("受信任公钥已移除", "Trusted public key removed"), "success");
      } catch (error) {
        state.error = error?.message || String(error);
      } finally {
        state.busy = false;
        render();
      }
      return;
    }
    if (action === "install-selected") return installSelected();
    if (action === "select-all") {
      state.selected = new Set((state.imported?.components || []).map((item) => item.key));
      render();
      return;
    }
    if (action === "dismiss-verification") {
      state.verification = null;
      render();
      return;
    }
    if (action === "dismiss-updates") {
      state.updates = null;
      render();
      return;
    }
    if (action === "verify-all") {
      if (typeof api.verifyInstalled !== "function") {
        state.error = text("当前桌面桥接不支持组件完整性校验", "Component integrity verification is unavailable");
        render();
        return;
      }
      state.busy = true;
      state.error = "";
      render();
      try {
        const result = await api.verifyInstalled();
        if (!result || (!Array.isArray(result.results) && result.ok === false)) {
          throw new Error(result?.error || text("组件完整性校验失败", "Component verification failed"));
        }
        state.verification = result;
        if (result.failed > 0) {
          notify(
            text(`完整性校验完成：${result.verified} 个通过，${result.failed} 个失败`, `Verification finished: ${result.verified} passed, ${result.failed} failed`),
            "error"
          );
        } else {
          notify(
            text(`完整性校验通过：${result.verified} 个组件`, `Integrity verified: ${result.verified} component(s)`),
            "success"
          );
        }
      } catch (error) {
        state.error = error?.message || String(error);
      } finally {
        state.busy = false;
        render();
      }
      return;
    }
    if (action === "check-updates") {
      if (!state.imported) {
        state.updates = {
          updates: [],
          message: text("请先导入离线组件清单，再检查可用更新。", "Import an offline manifest before checking for updates.")
        };
        notify(state.updates.message, "warning");
        render();
        return;
      }
      const updates = computeComponentUpdates(
        state.data?.components || [],
        state.imported.components || []
      );
      state.updates = {
        updates,
        message: updates.length
          ? text(`发现 ${updates.length} 个可更新组件`, `${updates.length} update(s) available`)
          : text("所有已安装组件均为最新", "All installed components are up to date")
      };
      render();
      return;
    }
    if (action === "install-updates") {
      const keys = (state.updates?.updates || []).map((item) => item.key);
      if (!keys.length || !state.imported) return;
      state.selected = new Set(keys);
      render();
      return installSelected();
    }
    if (action === "rollback") {
      if (!(await askConfirm(
        text(
          `确定将组件 ${key} 回滚到上一个备份？当前版本会被替换。`,
          `Roll back component ${key} to the previous backup? The current version will be replaced.`
        ),
        text("回滚组件", "Roll back component")
      ))) return;
      state.busy = true;
      state.error = "";
      render();
      try {
        const result = await api.rollback(key);
        if (!result?.ok) throw new Error(result?.error || text("回滚失败", "Rollback failed"));
        state.data = result.status;
        state.verification = null;
        state.updates = null;
        notify(text("已恢复到上一个备份", "Restored the previous backup"), "success");
      } catch (error) {
        state.error = error?.message || String(error);
      } finally {
        state.busy = false;
        render();
      }
      return;
    }
    if (action === "remove") {
      if (!(await askConfirm(
        text(
          `确定卸载组件 ${key}？之后可从离线清单重新安装。`,
          `Remove component ${key}? It can be reinstalled from an offline manifest later.`
        ),
        text("卸载组件", "Remove component")
      ))) return;
      state.busy = true;
      state.error = "";
      render();
      try {
        const result = await api.remove(key);
        if (!result?.ok) throw new Error(result?.error || text("卸载失败", "Remove failed"));
        state.data = result.status;
        state.verification = null;
        state.updates = null;
        notify(text("组件已卸载", "Component removed"), "success");
      } catch (error) {
        state.error = error?.message || String(error);
      } finally {
        state.busy = false;
        render();
      }
    }
  }

  function bindRoot() {
    const root = activeRoot();
    if (!root || root.dataset.componentsBound === "1") return;
    root.dataset.componentsBound = "1";
    root.addEventListener("click", (event) => {
      const button = event.target.closest("[data-component-action]");
      if (!button || button.disabled || state.busy) return;
      if (button.hasAttribute("data-component-submit")) return;
      act(button.dataset.componentAction, button.dataset.key || "", button);
    });
    root.addEventListener("submit", (event) => {
      const form = event.target?.closest?.("[data-revocation-form]");
      if (!form) return;
      event.preventDefault();
      const submitter = event.submitter ||
        form.querySelector?.("[data-component-submit]");
      if (submitter && !state.busy) {
        form.dataset.componentsSubmit = "1";
        act("add-revocation", "", form);
        delete form.dataset.componentsSubmit;
      }
    });
    root.addEventListener("change", (event) => {
      if (event.target instanceof HTMLInputElement && event.target.dataset.componentKey) {
        const key = event.target.dataset.componentKey;
        if (event.target.checked) state.selected.add(key);
        else state.selected.delete(key);
        render();
      }
    });
    root.addEventListener("input", (event) => {
      const field = event.target?.dataset?.revocationField;
      if (field === "target" || field === "reason") {
        state.revocationDraft[field] = String(event.target.value || "");
      }
    });
  }

  async function mount(rootElement, options = {}) {
    state.toast = options.toast || state.toast;
    state.language = options.language || state.language;
    if (state.trustedKeysOpen === undefined) state.trustedKeysOpen = false;
    if (!Array.isArray(state.revocations)) state.revocations = [];
    if (state.revocationsOpen === undefined) state.revocationsOpen = false;
    if (state.revocationError === undefined) state.revocationError = "";
    const root = rootElement && typeof rootElement === "object"
      ? rootElement
      : document.getElementById("components-center");
    if (!root) return;
    state.rootElement = root;
    state.confirm = typeof options.confirm === "function" ? options.confirm : null;
    if (!state.data) {
      state.error = "";
      render();
      await refresh();
    } else {
      render();
    }
    bindRoot();
  }

  window.OrbitComponents = {
    mount,
    refresh,
    render,
    compareVersions,
    computeComponentUpdates,
    get state() {
      return state;
    }
  };
})();
