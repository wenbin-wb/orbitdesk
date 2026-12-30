const https = require("node:https");

const RELEASES_API =
  "https://api.github.com/repos/wenbin-wb/orbitdesk/releases/latest";
const DEFAULT_TIMEOUT_MS = 10_000;
const MAX_RESPONSE_BYTES = 1024 * 1024;
const ALLOWED_UPDATE_HOSTS = new Set(["api.github.com", "github.com"]);
const PROJECT_RELEASE_PATH = "/wenbin-wb/orbitdesk/releases";

function normalizeVersion(value) {
  const match = String(value || "")
    .trim()
    .replace(/^v/i, "")
    .match(/^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?/);
  if (!match) return null;
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
    prerelease: match[4] || ""
  };
}

function compareVersions(left, right) {
  const a = normalizeVersion(left);
  const b = normalizeVersion(right);
  if (!a || !b) return 0;
  for (const key of ["major", "minor", "patch"]) {
    if (a[key] !== b[key]) return a[key] > b[key] ? 1 : -1;
  }
  if (!a.prerelease && b.prerelease) return 1;
  if (a.prerelease && !b.prerelease) return -1;
  if (a.prerelease === b.prerelease) return 0;
  return a.prerelease.localeCompare(b.prerelease, "en", { numeric: true });
}

function isAllowedReleaseUrl(rawUrl) {
  let parsed;
  try {
    parsed = new URL(String(rawUrl || ""));
  } catch {
    return false;
  }
  if (parsed.protocol !== "https:" ||
      parsed.hostname !== "github.com" ||
      parsed.username ||
      parsed.password) {
    return false;
  }
  return parsed.pathname === PROJECT_RELEASE_PATH ||
    parsed.pathname.startsWith(`${PROJECT_RELEASE_PATH}/`);
}

function validateRedirectTarget(location, currentUrl) {
  let next;
  try {
    next = new URL(String(location), currentUrl);
  } catch {
    throw new Error("更新检查重定向地址无效");
  }
  if (next.protocol !== "https:" ||
      next.username ||
      next.password ||
      !ALLOWED_UPDATE_HOSTS.has(next.hostname)) {
    throw new Error("更新检查重定向目标不受信任");
  }
  return next.toString();
}

function requestJson(url, options = {}, redirects = 0) {
  return new Promise((resolve, reject) => {
    const getter = options.get || https.get;
    const timeoutMs = Number(options.timeoutMs) > 0
      ? Number(options.timeoutMs)
      : DEFAULT_TIMEOUT_MS;
    let settled = false;
    let timer = null;
    const done = (callback) => (value) => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      callback(value);
    };
    const succeed = done(resolve);
    const fail = done(reject);
    let request;
    try {
      request = getter(
        url,
        {
          headers: {
            "User-Agent": "OrbitDesk-UpdateCheck",
            Accept: "application/vnd.github+json"
          }
        },
        (response) => {
          const status = Number(response.statusCode || 0);
          const location = response.headers?.location;
          if (status >= 300 && status < 400 && location && redirects < 2) {
            response.resume?.();
            let nextUrl;
            try {
              nextUrl = validateRedirectTarget(location, url);
            } catch (error) {
              fail(error);
              return;
            }
            succeed(requestJson(nextUrl, options, redirects + 1));
            return;
          }
          let body = "";
          let bytes = 0;
          response.setEncoding("utf8");
          response.on("data", (chunk) => {
            if (settled) return;
            bytes += Buffer.byteLength(String(chunk), "utf8");
            if (bytes > MAX_RESPONSE_BYTES) {
              const error = new Error("更新检查响应过大");
              try {
                request.destroy(error);
              } catch {}
              fail(error);
              return;
            }
            body += chunk;
          });
          response.on("end", () => {
            if (settled) return;
            try {
              succeed({ status, data: body ? JSON.parse(body) : null });
            } catch {
              fail(new Error("更新检查响应无法解析"));
            }
          });
          response.on("error", fail);
        }
      );
    } catch (error) {
      fail(error);
      return;
    }
    timer = setTimeout(() => {
      const error = new Error("检查更新超时");
      try {
        request.destroy?.(error);
      } catch {}
      fail(error);
    }, timeoutMs);
    timer.unref?.();
    if (typeof request.setTimeout === "function") {
      request.setTimeout(timeoutMs, () => {
        const error = new Error("检查更新超时");
        try {
          request.destroy?.(error);
        } catch {}
        fail(error);
      });
    }
    request.on("error", fail);
  });
}

async function checkForUpdates(options = {}) {
  const currentVersion = String(options.currentVersion || "0.0.0");
  const url = String(options.url || RELEASES_API);
  try {
    const { status, data } = await requestJson(url, options);
    if (status === 404) {
      return {
        ok: true,
        hasUpdate: false,
        currentVersion,
        latestVersion: "",
        htmlUrl: "",
        message: "尚未发现已发布版本"
      };
    }
    if (status < 200 || status >= 300) {
      return {
        ok: false,
        code: "UPDATE_CHECK_FAILED",
        currentVersion,
        error: `更新服务返回 ${status}`
      };
    }
    if (!data || data.draft || data.prerelease) {
      return {
        ok: true,
        hasUpdate: false,
        currentVersion,
        latestVersion: "",
        htmlUrl: "",
        message: "当前没有正式发布版本"
      };
    }
    const latestVersion = String(data.tag_name || data.name || "")
      .replace(/^v/i, "")
      .trim();
    const hasUpdate = compareVersions(latestVersion, currentVersion) > 0;
    return {
      ok: true,
      hasUpdate,
      currentVersion,
      latestVersion,
      tagName: String(data.tag_name || ""),
      name: String(data.name || ""),
      htmlUrl: isAllowedReleaseUrl(data.html_url) ? String(data.html_url) : "",
      publishedAt: String(data.published_at || ""),
      notes: String(data.body || "").slice(0, 4000),
      message: hasUpdate
        ? `发现新版本 ${latestVersion}`
        : "当前已是最新正式版本"
    };
  } catch (error) {
    return {
      ok: false,
      code: "UPDATE_CHECK_FAILED",
      currentVersion,
      error: error?.message || "无法检查更新"
    };
  }
}

module.exports = {
  RELEASES_API,
  normalizeVersion,
  compareVersions,
  checkForUpdates
};
