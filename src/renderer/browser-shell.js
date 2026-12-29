(function () {
  "use strict";

  const params = new URLSearchParams(window.location.search);
  const partition = params.get("partition") || "";
  const machineName = params.get("machine") || "远程服务器";
  const target = params.get("target") || "";
  const initialUrl = params.get("initial") || "";
  const proxyPort = params.get("proxyPort") || "";
  const HOST_INPUT_PATTERN = /^(?:localhost|\[[0-9a-f:]+\]|(?:\d{1,3}\.){3}\d{1,3}|[a-z0-9_-]+(?:\.[a-z0-9_-]+)*)(?::\d{1,5})?(?:[/?#].*)?$/i;
  const HOST_PORT_PREFIX_PATTERN = /^[a-z0-9_.-]+:\d{1,5}(?:[/?#]|$)/i;

  const elements = {
    brand: document.getElementById("browser-brand-icon"),
    form: document.getElementById("browser-address-form"),
    address: document.getElementById("browser-address"),
    lock: document.getElementById("browser-address-lock"),
    back: document.getElementById("browser-back"),
    forward: document.getElementById("browser-forward"),
    reload: document.getElementById("browser-reload"),
    copyUrl: document.getElementById("browser-copy-url"),
    openExternal: document.getElementById("browser-open-external"),
    host: document.getElementById("browser-webview-host"),
    start: document.getElementById("browser-start"),
    startDesc: document.getElementById("browser-start-desc"),
    startFocus: document.getElementById("browser-start-focus"),
    error: document.getElementById("browser-error"),
    errorTitle: document.getElementById("browser-error-title"),
    errorDesc: document.getElementById("browser-error-desc"),
    errorUrl: document.getElementById("browser-error-url"),
    errorRetry: document.getElementById("browser-error-retry"),
    errorEdit: document.getElementById("browser-error-edit"),
    progress: document.getElementById("browser-load-progress"),
    status: document.getElementById("browser-status-text"),
    pageTitle: document.getElementById("browser-page-title"),
    proxyDetail: document.getElementById("browser-proxy-detail"),
    routeBadge: document.getElementById("browser-route-badge"),
    routeLabel: document.getElementById("browser-route-label"),
    tunnelAlert: document.getElementById("browser-tunnel-alert"),
    tunnelAlertTitle: document.getElementById("browser-tunnel-alert-title"),
    tunnelAlertDesc: document.getElementById("browser-tunnel-alert-desc"),
    tunnelAlertClose: document.getElementById("browser-tunnel-alert-close"),
    minimize: document.getElementById("browser-minimize"),
    maximize: document.getElementById("browser-maximize"),
    close: document.getElementById("browser-close")
  };

  let webview = null;
  let currentUrl = "about:blank";
  let lastRequestedUrl = "";
  let loadFailed = false;
  let webviewReady = false;
  let pendingUrl = initialUrl;
  let loadingFallback = null;
  let addressDirty = false;
  let tunnelState = "running";
  let statusRevision = 0;
  let transientStatusTimer = null;

  function safeText(value) {
    return String(value ?? "");
  }

  function isSupportedUrl(value) {
    try {
      const parsed = new URL(value);
      return parsed.protocol === "http:" || parsed.protocol === "https:";
    } catch {
      return false;
    }
  }

  function normalizeBrowserInput(value) {
    const raw = safeText(value).trim();
    if (!raw) return "";
    if (/^https?:\/\//i.test(raw)) {
      if (!isSupportedUrl(raw)) throw new Error("只允许访问 HTTP 或 HTTPS 地址");
      return raw;
    }
    if (/^(?:javascript|data|file|blob|about|chrome|devtools|ftp|mailto|tel):/i.test(raw) ||
        (/^[a-z][a-z0-9+.-]*:/i.test(raw) && !HOST_PORT_PREFIX_PATTERN.test(raw))) {
      throw new Error("只允许访问 HTTP 或 HTTPS 地址");
    }
    if (HOST_INPUT_PATTERN.test(raw)) {
      let url;
      try {
        url = new URL(`http://${raw}`).toString();
      } catch {
        throw new Error("地址格式无效");
      }
      if (!isSupportedUrl(url)) throw new Error("地址格式无效");
      return url;
    }
    return `https://www.baidu.com/s?wd=${encodeURIComponent(raw)}`;
  }

  function updateAddress(value) {
    if (document.activeElement === elements.address && addressDirty) return;
    elements.address.value = value === "about:blank" ? "" : value;
    addressDirty = false;
  }

  function updateLock(value) {
    const secure = /^https:\/\//i.test(value);
    elements.lock.classList.toggle("is-secure", secure);
    elements.lock.title = secure ? "HTTPS 加密连接" : "HTTP 连接";
  }

  function updateNavigationState() {
    if (!webview) return;
    let canBack = false;
    let canForward = false;
    try {
      canBack = webview.canGoBack();
      canForward = webview.canGoForward();
    } catch {}
    elements.back.disabled = !canBack;
    elements.forward.disabled = !canForward;
    elements.copyUrl.disabled = !isSupportedUrl(currentUrl);
  }

  function isTunnelOffline() {
    return tunnelState === "error" || tunnelState === "closed";
  }

  function defaultStatusText() {
    if (isTunnelOffline()) return "SSH 隧道已断开";
    if (tunnelState === "starting") return "SSH 隧道正在启动…";
    if (loadFailed) return "加载失败";
    if (elements.progress.classList.contains("is-loading")) {
      return "正在通过服务器加载页面…";
    }
    return isSupportedUrl(currentUrl) ? "加载完成" : "等待输入地址";
  }

  function cancelTransientStatus() {
    if (transientStatusTimer) {
      clearTimeout(transientStatusTimer);
      transientStatusTimer = null;
    }
    statusRevision += 1;
  }

  function setStatusText(message) {
    cancelTransientStatus();
    elements.status.textContent = message;
  }

  function setDefaultStatus() {
    if (transientStatusTimer) return;
    elements.status.textContent = defaultStatusText();
  }

  function setTransientStatus(message, durationMs = 1500) {
    cancelTransientStatus();
    const revision = statusRevision;
    elements.status.textContent = message;
    transientStatusTimer = setTimeout(() => {
      transientStatusTimer = null;
      if (revision !== statusRevision) return;
      elements.status.textContent = defaultStatusText();
    }, durationMs);
  }

  function setLoading(loading) {
    elements.progress.classList.toggle("is-loading", loading);
    elements.reload.title = loading ? "停止加载" : "刷新";
    elements.reload.setAttribute("aria-label", loading ? "停止加载" : "刷新");
    if (loading) {
      setStatusText("正在通过服务器加载页面…");
      elements.error.hidden = true;
    }
  }

  function clearLoadingFallback() {
    if (loadingFallback) {
      clearTimeout(loadingFallback);
      loadingFallback = null;
    }
  }

  function armLoadingFallback(delayMs = 5000) {
    if (loadingFallback) return;
    loadingFallback = setTimeout(markLoaded, delayMs);
  }

  function markLoaded() {
    clearLoadingFallback();
    elements.progress.classList.remove("is-loading");
    updateNavigationState();
    if (loadFailed || isTunnelOffline() || tunnelState === "starting") return;
    setDefaultStatus();
  }

  function showStart() {
    elements.start.hidden = false;
    elements.error.hidden = true;
    setStatusText("等待输入地址");
    elements.pageTitle.textContent = "";
    elements.progress.classList.remove("is-loading");
    updateAddress("about:blank");
    updateLock("");
    updateNavigationState();
  }

  function showError(message, url) {
    clearLoadingFallback();
    loadFailed = true;
    elements.start.hidden = true;
    elements.error.hidden = false;
    elements.errorTitle.textContent = "页面无法打开";
    elements.errorDesc.textContent = message || "请确认目标地址在服务器网络内可达，且 SSH 节点仍保持在线。";
    elements.errorUrl.textContent = url || currentUrl;
    setStatusText(isTunnelOffline() ? "SSH 隧道已断开" : "加载失败");
    elements.progress.classList.remove("is-loading");
  }

  function navigate(raw, options = {}) {
    let url;
    try {
      url = options.exact ? raw : normalizeBrowserInput(raw);
    } catch (error) {
      showError(error.message, raw);
      return false;
    }
    if (!url || !isSupportedUrl(url)) {
      showStart();
      return false;
    }
    lastRequestedUrl = url;
    pendingUrl = url;
    addressDirty = false;
    clearLoadingFallback();
    loadFailed = false;
    elements.start.hidden = true;
    elements.error.hidden = true;
    elements.address.value = url;
    updateLock(url);
    elements.copyUrl.disabled = false;
    setStatusText("正在连接目标页面…");
    if (!webview || !webviewReady) return true;
    elements.progress.classList.add("is-loading");
    Promise.resolve(webview.loadURL(url)).catch((error) => {
      const message = String(error?.message || "");
      if (/ERR_ABORTED|\(-3\)/.test(message)) return;
      showError(error?.message || "无法打开页面", url);
    });
    armLoadingFallback(5000);
    return true;
  }

  function createWebview() {
    if (webview) return webview;
    webview = document.createElement("webview");
    webview.setAttribute("partition", partition);
    webview.setAttribute("webpreferences", "contextIsolation=yes,sandbox=yes,nodeIntegration=no,javascript=yes");
    webview.setAttribute("src", "about:blank");
    webview.setAttribute("aria-label", "远程网页内容");

    webview.addEventListener("dom-ready", () => {
      webviewReady = true;
      if (pendingUrl && isSupportedUrl(pendingUrl)) {
        const url = pendingUrl;
        pendingUrl = "";
        navigate(url, { exact: true });
      } else if (!loadFailed) {
        setDefaultStatus();
      }
      updateNavigationState();
    });
    webview.addEventListener("did-start-loading", () => {
      loadFailed = false;
      elements.error.hidden = true;
      setStatusText("正在通过服务器加载页面…");
      elements.progress.classList.add("is-loading");
      armLoadingFallback(5000);
    });
    webview.addEventListener("did-stop-loading", () => {
      markLoaded();
    });
    webview.addEventListener("did-frame-finish-load", (event) => {
      if (event.isMainFrame) markLoaded();
    });
    webview.addEventListener("did-navigate", (event) => {
      currentUrl = event.url || currentUrl;
      updateAddress(currentUrl);
      updateLock(currentUrl);
      updateNavigationState();
      elements.copyUrl.disabled = !isSupportedUrl(currentUrl);
    });
    webview.addEventListener("did-navigate-in-page", (event) => {
      if (!event.isMainFrame) return;
      currentUrl = event.url || currentUrl;
      updateAddress(currentUrl);
      updateLock(currentUrl);
      updateNavigationState();
    });
    webview.addEventListener("page-title-updated", (event) => {
      const title = safeText(event.title || "远程页面");
      document.title = `${title} · OrbitDesk 浏览器`;
      elements.pageTitle.textContent = title;
      if (!loadFailed) markLoaded();
    });
    webview.addEventListener("did-fail-load", (event) => {
      if (!event.isMainFrame || event.errorCode === -3) return;
      const targetUrl = event.validatedURL || lastRequestedUrl || currentUrl;
      if (targetUrl === "about:blank") return;
      const description = event.errorDescription || `错误代码 ${event.errorCode}`;
      showError(`连接失败：${description}。请检查目标地址、端口与服务器网络。`, targetUrl);
    });
    webview.addEventListener("new-window", (event) => {
      event.preventDefault();
      if (event.url && isSupportedUrl(event.url)) navigate(event.url, { exact: true });
    });

    elements.host.appendChild(webview);
    return webview;
  }

  function bindChrome() {
    elements.form.addEventListener("submit", (event) => {
      event.preventDefault();
      addressDirty = false;
      navigate(elements.address.value);
    });
    elements.address.addEventListener("input", () => {
      addressDirty = true;
    });
    elements.back.addEventListener("click", () => {
      try {
        if (webview?.canGoBack()) webview.goBack();
      } catch {}
    });
    elements.forward.addEventListener("click", () => {
      try {
        if (webview?.canGoForward()) webview.goForward();
      } catch {}
    });
    elements.reload.addEventListener("click", () => {
      if (!webview || !webviewReady || !isSupportedUrl(currentUrl)) {
        elements.address.focus();
        elements.address.select();
        return;
      }
      try {
        if (elements.progress.classList.contains("is-loading")) webview.stop();
        else if (loadFailed && lastRequestedUrl) navigate(lastRequestedUrl, { exact: true });
        else webview.reload();
      } catch {}
    });
    elements.copyUrl.addEventListener("click", async () => {
      if (!isSupportedUrl(currentUrl)) return;
      try {
        await navigator.clipboard.writeText(currentUrl);
        setTransientStatus("地址已复制到剪贴板", 1500);
      } catch {
        setStatusText("无法访问剪贴板");
      }
    });
    elements.openExternal?.addEventListener("click", async () => {
      const bridge = window.orbitBrowserShell;
      if (typeof bridge?.openExternal !== "function") return;
      elements.openExternal.disabled = true;
      try {
        const result = await bridge.openExternal(
          isSupportedUrl(currentUrl) ? currentUrl : ""
        );
        if (result?.ok) {
          setStatusText(result.reused
            ? `本机 ${result.browserName || "Chrome"} 已打开该节点`
            : `已用本机 ${result.browserName || "Chrome"} 打开当前页面`);
        } else {
          setStatusText(result?.error || "无法用本机 Chrome 打开");
        }
      } catch (error) {
        setStatusText(error?.message || "无法用本机 Chrome 打开");
      } finally {
        elements.openExternal.disabled = false;
      }
    });
    elements.startFocus.addEventListener("click", focusAddress);
    elements.errorRetry.addEventListener("click", () => {
      if (lastRequestedUrl) navigate(lastRequestedUrl, { exact: true });
    });
    elements.errorEdit.addEventListener("click", () => {
      elements.error.hidden = true;
      focusAddress();
    });
    elements.address.addEventListener("focus", () => elements.address.select());

    window.addEventListener("keydown", (event) => {
      const modifier = event.metaKey || event.ctrlKey;
      if (modifier && event.key.toLowerCase() === "l") {
        event.preventDefault();
        focusAddress();
      } else if (modifier && event.key.toLowerCase() === "r") {
        event.preventDefault();
        elements.reload.click();
      } else if (event.altKey && event.key === "ArrowLeft") {
        event.preventDefault();
        elements.back.click();
      } else if (event.altKey && event.key === "ArrowRight") {
        event.preventDefault();
        elements.forward.click();
      }
    });

    const bridge = window.orbitBrowserShell;
    if (bridge?.platform) document.body.dataset.platform = bridge.platform;
    elements.minimize?.addEventListener("click", () => bridge?.minimize?.());
    elements.maximize?.addEventListener("click", () => bridge?.toggleMaximize?.());
    elements.close?.addEventListener("click", () => bridge?.close?.());
    if (bridge?.platform === "darwin") {
      document.getElementById("browser-window-controls")?.setAttribute("hidden", "");
    }
    if (typeof bridge?.externalInfo === "function" && elements.openExternal) {
      Promise.resolve(bridge.externalInfo()).then((info) => {
        if (!info?.available || !elements.openExternal) return;
        const fullName = String(info.browser?.name || "Chrome");
        const shortName = fullName === "Google Chrome" ? "Chrome" : fullName;
        elements.openExternal.hidden = false;
        elements.openExternal.title =
          `用本机 ${fullName} 打开当前页面（每节点独立 Profile）`;
        elements.openExternal.setAttribute(
          "aria-label",
          elements.openExternal.title
        );
        const label = elements.openExternal.querySelector?.(".browser-external-label");
        if (label) label.textContent = `本机 ${shortName}`;
      }).catch(() => {});
    }
  }

  function focusAddress() {
    elements.address.focus();
    elements.address.select();
  }

  function setTunnelState(input = {}) {
    const status = String(input.status || "running").toLowerCase();
    const previousTunnelState = tunnelState;
    tunnelState = status;
    const offline = status === "error" || status === "closed";
    const starting = status === "starting";
    const baseLabel = machineName;
    elements.routeBadge.classList.toggle("is-offline", offline);
    elements.routeBadge.classList.toggle("is-warning", starting);
    elements.routeLabel.textContent = offline
      ? `${baseLabel} · 隧道断开`
      : starting
        ? `${baseLabel} · 隧道启动中`
        : baseLabel;
    elements.routeBadge.title = offline
      ? `SSH 隧道已断开${input.error ? `：${input.error}` : ""}`
      : starting
        ? "SSH 隧道正在启动"
        : `经 ${machineName} 的 SSH 隧道转发`;
    if (elements.tunnelAlert) {
      elements.tunnelAlert.hidden = !offline;
    }
    if (offline) {
      if (elements.tunnelAlertTitle) {
        elements.tunnelAlertTitle.textContent = status === "closed"
          ? "SSH 隧道已关闭"
          : "SSH 隧道已断开";
      }
      if (elements.tunnelAlertDesc) {
        elements.tunnelAlertDesc.textContent = input.error
          ? `当前页面无法继续通过服务器网络访问：${input.error}`
          : "当前页面无法继续通过服务器网络访问，请关闭窗口后重新打开服务器浏览器。";
      }
      elements.progress.classList.remove("is-loading");
      setStatusText("SSH 隧道已断开");
    } else if (starting && !loadFailed) {
      setStatusText("SSH 隧道正在启动…");
    } else if (!offline &&
               !starting &&
               !loadFailed &&
               (previousTunnelState === "error" ||
                previousTunnelState === "closed" ||
                previousTunnelState === "starting")) {
      setStatusText(
        elements.progress.classList.contains("is-loading")
          ? "正在通过服务器加载页面…"
          : isSupportedUrl(currentUrl)
            ? "加载完成"
            : "等待输入地址"
      );
    }
  }

  function init() {
    if (window.OrbitIcons?.brand) {
      elements.brand.innerHTML = window.OrbitIcons.brand(30);
    }
    elements.routeLabel.textContent = machineName;
    elements.routeLabel.title = `经 ${machineName} 的 SSH 隧道转发`;
    elements.startDesc.textContent =
      `当前页面流量通过 ${machineName}${target ? ` (${target})` : ""} 的独立 SSH SOCKS5 隧道转发。` +
      "可访问仅服务器可达的内网面板、路由器、Kubernetes 控制台或公网站点。";
    elements.proxyDetail.textContent = target
      ? `${target}${proxyPort ? ` · SOCKS ${proxyPort}` : ""}`
      : `SOCKS ${proxyPort}`;
    bindChrome();
    if (!partition) {
      showError("浏览器会话参数缺失，无法建立隔离会话。", "");
      return;
    }
    showStart();
    createWebview();
    if (initialUrl && isSupportedUrl(initialUrl)) {
      navigate(initialUrl, { exact: true });
    } else {
      focusAddress();
    }
    window.orbitBrowserShell?.onTunnelState?.((state) => {
      setTunnelState(state);
    });
    elements.tunnelAlertClose?.addEventListener("click", () => {
      window.orbitBrowserShell?.close?.();
    });
  }

  window.OrbitServerBrowser = {
    normalizeBrowserInput,
    navigate,
    focusAddress,
    get currentUrl() {
      return currentUrl;
    }
  };

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init, { once: true });
  } else {
    init();
  }
})();
