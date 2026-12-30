const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const root = path.join(__dirname, "..");
const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");
const {
  getOfficialCatalog,
  loadBundledCatalog,
  normalizeCatalogItems,
  clearOfficialCatalogCache
} = require("../src/official-catalog.cjs");
const { lookupIpLocation } = require("../src/ip-geo.cjs");
const remoteSystem = require("../src/remote-system.cjs");
const { createLocalService } = require("../src/local-service.cjs");

function fakeHttpsResponse(statusCode, body) {
  return (url, options, callback) => {
    const request = new EventEmitter();
    request.destroy = () => {};
    queueMicrotask(() => {
      const response = new EventEmitter();
      response.statusCode = statusCode;
      response.resume = () => {};
      callback(response);
      queueMicrotask(() => {
        if (body !== undefined) response.emit("data", Buffer.from(body));
        response.emit("end");
      });
    });
    return request;
  };
}

test("official catalog ships bundled commands and tasks with online fetch fallback", async () => {
  const commands = loadBundledCatalog("commands");
  const tasks = loadBundledCatalog("tasks");
  assert.ok(commands.length >= 24);
  assert.ok(tasks.length >= 14);
  assert.ok(commands.some((item) => item.type === "script" && item.language === "python"));
  assert.ok(commands.some((item) => item.type === "command" && item.language === "shell"));
  assert.ok(tasks.every((item) => Number.isInteger(item.timeout) && Number.isInteger(item.concurrency)));
  assert.equal(normalizeCatalogItems("commands", [
    { name: "", content: "bad" },
    { id: "ok", name: "Valid", content: "uptime", tags: ["a", "b"] }
  ]).length, 1);
  assert.equal(normalizeCatalogItems("commands", [
    { id: "same", name: "A", content: "a" },
    { id: "same", name: "B", content: "b" }
  ]).length, 1);

  clearOfficialCatalogCache();
  const offline = await getOfficialCatalog("commands", { online: false, cache: false });
  assert.equal(offline.source, "builtin");
  assert.ok(offline.items.length >= 24);

  const online = await getOfficialCatalog("tasks", {
    cache: false,
    get: fakeHttpsResponse(200, JSON.stringify([
      { id: "remote", name: "Remote", content: "uptime", type: "command", timeout: 30, concurrency: 2 }
    ]))
  });
  assert.equal(online.source, "github");
  assert.equal(online.items[0].name, "Remote");
  assert.equal(online.items[0].timeout, 30);

  const fallback = await getOfficialCatalog("commands", {
    cache: false,
    get: fakeHttpsResponse(500, "error")
  });
  assert.equal(fallback.source, "builtin");
  assert.match(fallback.warning, /在线获取官方模板失败/);

  const stalled = await getOfficialCatalog("commands", {
    cache: false,
    timeoutMs: 25,
    get: () => {
      const request = new EventEmitter();
      request.destroy = () => {};
      return request;
    }
  });
  assert.equal(stalled.source, "builtin");
  assert.match(stalled.warning, /超时/);
});

test("IP geolocation handles private, invalid and injected public lookups", async () => {
  const local = await lookupIpLocation("192.168.1.10");
  assert.equal(local.ok, true);
  assert.equal(local.private, true);
  assert.match(local.label, /内网|private/);
  const invalid = await lookupIpLocation("not-an-ip");
  assert.equal(invalid.label, "");
  const publicResult = await lookupIpLocation("8.8.8.8", {
    get: async (ip) => ({ ok: true, ip, label: "中国 广东" })
  });
  assert.equal(publicResult.label, "中国 广东");
});

test("logs support access scope and login sessions include source addresses", () => {
  const accessCommand = remoteSystem.buildLogsCommand("access");
  assert.match(accessCommand, /\/var\/log\/nginx\/access\.log/);
  assert.match(accessCommand, /\/var\/log\/apache2\/access\.log/);
  const parsed = remoteSystem.parseLogs(
    '# /var/log/nginx/access.log\n1.2.3.4 - - [30/Dec/2026] "GET / HTTP/1.1" 200 12 "-" "Mozilla/5.0"',
    "access"
  );
  assert.equal(parsed.scope, "access");
  assert.equal(parsed.sections[0].key, "access");
  const loginCommand = remoteSystem.buildLogsCommand("login");
  assert.match(loginCommand, /last -n 80 -F -i/);
});

test("provider model discovery normalizes context, output limits and capabilities", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-provider-models-"));
  const fakeAi = {
    async listModels() {
      return {
        models: ["demo-model"],
        details: [{
          id: "demo-model",
          ownedBy: "demo",
          raw: {
            id: "demo-model",
            name: "Demo Model",
            context_length: 131072,
            max_output_tokens: 8192,
            supports_tools: true,
            architecture: { input_modalities: ["text", "image"] }
          }
        }],
        raw: {}
      };
    }
  };
  const service = createLocalService({ dataDir: dataDirectory, aiBackend: fakeAi });
  const ports = await service.start(0);
  const token = ports.accessToken;
  let addedId = 0;
  try {
    const request = async (route, body = {}, method = "POST") => {
      const response = await fetch(`http://127.0.0.1:${ports.gmPort}${route}`, {
        method,
        headers: {
          "Content-Type": "application/json",
          "X-Orbit-Token": token
        },
        body: method === "GET" ? undefined : JSON.stringify(body)
      });
      return response.json();
    };
    const added = await request("/api/gmai/provider_add", {
      name: "Demo",
      provider: "openai-compatible",
      endpoint: "https://example.invalid/v1",
      api_key: "secret-key",
      models: []
    });
    addedId = added.data.id;
    const models = await request("/api/gmai/provider_models", {
      id: addedId,
      provider: "openai-compatible",
      endpoint: "https://example.invalid/v1"
    });
    assert.equal(models.code, 200);
    assert.equal(models.data.models.length, 1);
    const model = models.data.models[0];
    assert.equal(model.model_id, "demo-model");
    assert.equal(model.model_name, "Demo Model");
    assert.equal(model.context_len, 128);
    assert.equal(model.max_tokens, 8192);
    assert.ok(model.capabilities.includes("工具调用"));
    assert.ok(model.capabilities.includes("视觉"));
  } finally {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});

test("terminal clipboard bridge and UI copy/paste are wired end to end", () => {
  const main = read("src/main.cjs");
  const preload = read("src/preload.cjs");
  const utils = read("src/renderer/utils.js");
  const terminal = read("src/renderer/terminal.js");
  const desktop = read("src/renderer/desktop.js");
  assert.match(main, /orbit:clipboard-write/);
  assert.match(main, /orbit:clipboard-read/);
  assert.match(preload, /clipboardRead/);
  assert.match(preload, /clipboardWrite/);
  assert.match(utils, /async function readText/);
  assert.match(desktop, /Utils\.readText/);
  assert.match(desktop, /event\.stopPropagation\(\);\s*if \(term\.hasSelection/);
  assert.match(terminal, /data-terminal-action="paste"/);
  assert.match(terminal, /handleRootContextMenu/);
  assert.match(terminal, /async function pasteActive/);
});

test("visual polish and AI provider flow are wired", () => {
  const desktopCss = read("src/renderer/desktop.css");
  const systemCss = read("src/renderer/desktop-system.css");
  const styles = read("src/renderer/styles.css");
  const filesCss = read("src/renderer/terminal-files.css");
  const app = read("src/renderer/app.js");
  const desktopSystem = read("src/renderer/desktop-system.js");
  const main = read("src/main.cjs");
  const preload = read("src/preload.cjs");
  const components = read("src/renderer/components.js");

  // Windows font clarity and balanced editor/docker layouts.
  assert.match(main, /zoomFactor: process\.platform === "win32" \? 1\.1 : 1/);
  assert.match(preload, /defaultZoomFactor = process\.platform === "win32" \? 1\.1 : 1/);
  assert.match(styles, /html\[data-platform="win32"\] body/);
  assert.match(desktopCss, /\.od-editor-toolbar \{[\s\S]{0,160}flex-wrap: wrap;/);
  assert.match(systemCss, /\.od-container-grid \{[\s\S]{0,120}minmax\(300px, 1fr\)/);
  assert.match(systemCss, /\.od-container-card \.od-row-actions \{[\s\S]{0,160}flex-wrap: nowrap;/);
  assert.match(systemCss, /\.od-compose-actions \{[\s\S]{0,160}grid-template-columns: repeat\(3/);

  // File fallback, recursive search button and log cards.
  assert.match(read("src/renderer/terminal-files.js"), /options\.fallbackRoot === true/);
  assert.match(filesCss, /\.tfiles-subbar > \.tfiles-mini-btn \{[\s\S]{0,200}white-space: nowrap;/);
  assert.match(desktopSystem, /data-od-service-detail/);
  assert.match(desktopSystem, /data-od-listener-detail/);
  assert.match(desktopSystem, /data-od-log-scope="access"/);
  assert.match(desktopSystem, /od-log-tags/);
  assert.match(systemCss, /\.od-log-tag \{/);

  // Provider-centric AI setup and official templates.
  assert.match(app, /data-action="fetch-provider-models"/);
  assert.match(app, /data-provider-model-option/);
  assert.match(app, /filteredOfficialCommands/);
  assert.match(app, /filteredOfficialTasks/);
  assert.doesNotMatch(app, /data-action="import-official-commands"/);
  assert.doesNotMatch(app, /data-action="open-official-task-templates"/);
  assert.match(app, /data-action="use-official-task-template"/);
  assert.match(app, /copy-official-command/);
  assert.match(app, /官方模板/);
  assert.match(app, /我的命令/);
  assert.match(app, /官方任务模板/);
  assert.match(app, /我的批量任务/);
  assert.match(app, /\/api\/official_catalog/);
  assert.match(read("src/local-service.cjs"), /\/api\/official_catalog/);

  // Component center clarifies that optional extensions are not core dependencies.
  assert.match(components, /离线扩展组件（可选）/);
  assert.match(components, /默认全部为未安装是正常状态/);
});
