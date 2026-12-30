const fs = require("node:fs");
const https = require("node:https");
const path = require("node:path");

const REPO_RAW_BASE =
  "https://raw.githubusercontent.com/wenbin-wb/orbitdesk/main/catalog";
const CATALOGS = {
  commands: "official-commands.json",
  tasks: "official-tasks.json"
};
const MAX_CATALOG_BYTES = 512 * 1024;
const FETCH_TIMEOUT_MS = 5000;
const cache = new Map();

function normalizeCatalogItems(kind, rawItems) {
  const allowedTypes = new Set(["command", "script"]);
  const languages = new Set(["shell", "python", "javascript", "php"]);
  const items = [];
  const seen = new Set();
  for (const raw of Array.isArray(rawItems) ? rawItems : []) {
    if (!raw || typeof raw !== "object") continue;
    const name = String(raw.name || "").trim().slice(0, 80);
    const content = String(raw.content || "").trim();
    if (!name || !content || content.length > 64 * 1024) continue;
    const id = String(raw.id || `${kind}-${name}`).trim().slice(0, 100);
    if (!id || seen.has(id)) continue;
    seen.add(id);
    const type = allowedTypes.has(String(raw.type)) ? String(raw.type) : "command";
    const language = languages.has(String(raw.language))
      ? String(raw.language)
      : (type === "script" ? "python" : "shell");
    const item = {
      id,
      name,
      type,
      language,
      content,
      description: String(raw.description || raw.intro || "").trim().slice(0, 1000),
      tags: Array.isArray(raw.tags)
        ? raw.tags.map((tag) => String(tag).trim()).filter(Boolean).slice(0, 8)
        : []
    };
    if (kind === "tasks") {
      const timeout = Number(raw.timeout);
      const concurrency = Number(raw.concurrency);
      item.timeout = Number.isFinite(timeout)
        ? Math.min(86400, Math.max(0, Math.trunc(timeout)))
        : 60;
      item.concurrency = Number.isFinite(concurrency)
        ? Math.min(32, Math.max(1, Math.trunc(concurrency)))
        : 8;
    }
    items.push(item);
    if (items.length >= 100) break;
  }
  return items;
}

function loadBundledCatalog(kind) {
  const file = CATALOGS[kind];
  if (!file) return [];
  const filePath = path.join(__dirname, "..", "catalog", file);
  return normalizeCatalogItems(kind, JSON.parse(fs.readFileSync(filePath, "utf8")));
}

function fetchOnlineCatalog(kind, options = {}) {
  const file = CATALOGS[kind];
  if (!file) return Promise.reject(new Error("未知官方模板类型"));
  const url = `${options.baseUrl || REPO_RAW_BASE}/${file}`;
  return new Promise((resolve, reject) => {
    let settled = false;
    let timer = null;
    const timeoutMs = Number(options.timeoutMs) > 0
      ? Number(options.timeoutMs)
      : FETCH_TIMEOUT_MS;
    const finish = (callback, value) => {
      if (settled) return;
      settled = true;
      if (timer) {
        clearTimeout(timer);
        timer = null;
      }
      callback(value);
    };
    const getter = typeof options.get === "function" ? options.get : https.get;
    const request = getter(url, {
      timeout: timeoutMs,
      headers: { "User-Agent": "OrbitDesk-OfficialCatalog" }
    }, (response) => {
      if (Number(response.statusCode) !== 200) {
        response.resume();
        finish(reject, new Error(`官方模板请求失败 (${response.statusCode})`));
        return;
      }
      const chunks = [];
      let total = 0;
      response.on("data", (chunk) => {
        total += chunk.length;
        if (total > MAX_CATALOG_BYTES) {
          request.destroy();
          finish(reject, new Error("官方模板响应过大"));
          return;
        }
        chunks.push(chunk);
      });
      response.on("end", () => {
        try {
          const parsed = JSON.parse(Buffer.concat(chunks).toString("utf8"));
          finish(resolve, normalizeCatalogItems(kind, parsed));
        } catch {
          finish(reject, new Error("官方模板格式无效"));
        }
      });
      response.on("error", (error) => finish(reject, error));
    });
    request.on("timeout", () => {
      request.destroy();
      finish(reject, new Error("官方模板请求超时"));
    });
    request.on("error", (error) => finish(reject, error));
    timer = setTimeout(() => {
      try {
        request.destroy?.();
      } catch {}
      finish(reject, new Error("官方模板请求超时"));
    }, timeoutMs);
    if (typeof timer.unref === "function") timer.unref();
  });
}

async function getOfficialCatalog(kindInput, options = {}) {
  const kind = kindInput === "tasks" ? "tasks" : "commands";
  const useCache = options.cache !== false;
  if (useCache && cache.has(kind) && Date.now() - cache.get(kind).at < 5 * 60 * 1000) {
    return cache.get(kind).value;
  }
  const bundled = loadBundledCatalog(kind);
  if (options.online === false || options.offline === true) {
    return {
      ok: true,
      kind,
      source: "builtin",
      items: bundled,
      warning: ""
    };
  }
  try {
    const items = await fetchOnlineCatalog(kind, options);
    if (!items.length) throw new Error("官方模板列表为空");
    const value = { ok: true, kind, source: "github", items, warning: "" };
    if (useCache) cache.set(kind, { at: Date.now(), value });
    return value;
  } catch (error) {
    return {
      ok: true,
      kind,
      source: "builtin",
      items: bundled,
      warning: `在线获取官方模板失败，已使用内置模板：${error?.message || error}`
    };
  }
}

function clearOfficialCatalogCache() {
  cache.clear();
}

module.exports = {
  CATALOGS,
  normalizeCatalogItems,
  loadBundledCatalog,
  fetchOnlineCatalog,
  getOfficialCatalog,
  clearOfficialCatalogCache
};
