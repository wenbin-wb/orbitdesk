const https = require("node:https");

const RELEASES_API =
  "https://api.github.com/repos/wenbin-wb/orbitdesk/releases/latest";
const DEFAULT_TIMEOUT_MS = 10_000;
const MAX_RESPONSE_BYTES = 1024 * 1024;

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

function requestJson(url, options = {}, redirects = 0) {
  return new Promise((resolve, reject) => {
    const getter = options.get || https.get;
    const request = getter(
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
          resolve(requestJson(location, options, redirects + 1));
          return;
        }
        let body = "";
        response.setEncoding("utf8");
        response.on("data", (chunk) => {
          body += chunk;
          if (body.length > MAX_RESPONSE_BYTES) {
            request.destroy(new Error("更新检查响应过大"));
          }
        });
        response.on("end", () => {
          try {
            resolve({ status, data: body ? JSON.parse(body) : null });
          } catch {
            reject(new Error("更新检查响应无法解析"));
          }
        });
        response.on("error", reject);
      }
    );
    const timeoutMs = Number(options.timeoutMs) > 0
      ? Number(options.timeoutMs)
      : DEFAULT_TIMEOUT_MS;
    if (typeof request.setTimeout === "function") {
      request.setTimeout(timeoutMs, () => {
        request.destroy(new Error("检查更新超时"));
      });
    }
    request.on("error", reject);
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
      htmlUrl: String(data.html_url || ""),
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
