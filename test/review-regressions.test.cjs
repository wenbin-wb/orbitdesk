const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const root = path.join(__dirname, "..");
const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");
const {
  createAiBackend,
  createPinnedLookup,
  pinnedHttpGet
} = require("../src/ai-backend.cjs");
const { isAllowedProjectUrl } = require("../src/external-url.cjs");
const { readBackupFile } = require("../src/backup-manager.cjs");
const { preparePrivateSocketDirectory } = require("../src/local-service.cjs");
const { updateKnownHostsContent } = require("../src/ssh-backend.cjs");
const { createTerminalHost } = require("../src/terminal-host.cjs");

test("pinned HTTP helper aborts streaming responses over the byte limit", async () => {
  const server = http.createServer((request, response) => {
    response.writeHead(200, { "Content-Type": "text/plain" });
    response.write("a".repeat(70));
    setTimeout(() => response.end("b".repeat(70)), 10);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const port = server.address().port;
    await assert.rejects(
      () => pinnedHttpGet(
        new URL(`http://127.0.0.1:${port}/`),
        ["127.0.0.1"],
        undefined,
        {},
        100
      ),
      (error) => error.code === "KNOWLEDGE_TOO_LARGE"
    );
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});

test("pinned lookup rejects address-family fallback and strips IPv6 brackets", () => {
  return new Promise((resolve) => {
    const lookup = createPinnedLookup(["127.0.0.1"]);
    lookup("example.test", { family: 6 }, (error, address) => {
      assert.ok(error);
      assert.equal(error.code, "ENOTFOUND");
      assert.equal(address, undefined);
      const v6 = createPinnedLookup(["::1"]);
      v6("example.test", { family: 6 }, (v6Error, value, family) => {
        assert.equal(v6Error, null);
        assert.equal(value, "::1");
        assert.equal(family, 6);
        resolve();
      });
    });
  });
});

test("model redirects reject domains resolving to private addresses", async () => {
  const requests = [];
  const backend = createAiBackend({
    fetchImpl: async (url) => {
      requests.push(url);
      return new Response(null, {
        status: 302,
        headers: { Location: "https://internal.example/v1/models" }
      });
    },
    lookupImpl: async () => [{ address: "10.0.0.8", family: 4 }]
  });
  await assert.rejects(
    () => backend.listModels({
      endpoint: "https://api.example.com/v1",
      api_key: "secret"
    }),
    (error) => error.code === "AI_INVALID_REDIRECT"
  );
  assert.equal(requests.length, 1);
});

test("streaming tool call deltas enforce the maximum call count", async () => {
  const chunk = 'data: {"choices":[{"delta":{"tool_calls":[{"id":"x","type":"function","function":{"name":"f","arguments":"{}"}}]}}]}\n\n';
  const backend = createAiBackend({
    fetchImpl: async () => new Response(
      `${chunk.repeat(65)}data: [DONE]\n\n`,
      {
        status: 200,
        headers: { "Content-Type": "text/event-stream" }
      }
    )
  });
  await assert.rejects(
    () => backend.streamChat(
      { endpoint: "http://127.0.0.1:9000/v1", api_key: "k", model: "m" },
      [{ role: "user", content: "hi" }]
    ),
    (error) => error.code === "AI_RESPONSE_ERROR"
  );
});

test("project external URL validation enforces a path segment boundary", () => {
  assert.equal(isAllowedProjectUrl("https://github.com/wenbin-wb/orbitdesk"), true);
  assert.equal(isAllowedProjectUrl("https://github.com/wenbin-wb/orbitdesk/issues/1"), true);
  assert.equal(isAllowedProjectUrl("https://github.com/wenbin-wb/orbitdesk-evil/x"), false);
  assert.equal(isAllowedProjectUrl("https://github.com/wenbin-wb/orbitdesk?x=1"), true);
  assert.equal(isAllowedProjectUrl("http://github.com/wenbin-wb/orbitdesk"), false);
});

test("backup reader rejects symlinks when O_NOFOLLOW is unavailable", () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-backup-link-"));
  try {
    const target = path.join(directory, "backup.orbitbackup");
    const link = path.join(directory, "link.orbitbackup");
    fs.writeFileSync(target, "content");
    fs.symlinkSync(target, link);
    const constants = { ...fs.constants, O_NOFOLLOW: undefined };
    assert.throws(
      () => readBackupFile(link, { fsImpl: { ...fs, constants } }),
      (error) => error.code === "INVALID_BACKUP_FORMAT" && /符号链接/.test(error.message)
    );
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("private socket directory validation rejects symlinks and wrong owners", () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-socket-dir-"));
  try {
    const actual = path.join(directory, "actual");
    const link = path.join(directory, "link");
    fs.mkdirSync(actual);
    fs.symlinkSync(actual, link);
    assert.throws(() => preparePrivateSocketDirectory(link, "user"));
    const uid = typeof process.getuid === "function" ? process.getuid() : null;
    if (uid !== null) {
      assert.throws(() => preparePrivateSocketDirectory(actual, uid + 1));
    }
    assert.equal(preparePrivateSocketDirectory(actual, uid ?? "user"), actual);
    assert.equal(fs.statSync(actual).mode & 0o777, 0o700);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("known_hosts rewrite preserves comma hosts, CRLF and multiple key types", () => {
  const existing = [
    "alpha,host.example ssh-ed25519 AAAAold",
    "other ssh-rsa BBBB",
    "host.example ssh-ed25519 old",
    "host.example ssh-rsa old-rsa"
  ].join("\r\n") + "\r\n";
  const rewritten = updateKnownHostsContent(existing, "host.example", [
    "ssh-ed25519 NEW-ED",
    "ssh-rsa NEW-RSA"
  ]);
  assert.match(rewritten, /^alpha ssh-ed25519 AAAAold$/m);
  assert.match(rewritten, /^other ssh-rsa BBBB$/m);
  assert.doesNotMatch(rewritten, /host\.example\r/);
  assert.match(rewritten, /^host\.example ssh-ed25519 NEW-ED$/m);
  assert.match(rewritten, /^host\.example ssh-rsa NEW-RSA$/m);
  assert.equal(rewritten.includes("\r"), false);
});

test("terminal host boundaries reject relative Python and account for direct SSH timers", () => {
  if (process.platform !== "win32") {
    assert.throws(
      () => createTerminalHost({ pythonCommand: "python3" }),
      /绝对路径/
    );
  }
  const source = read("src/terminal-host.cjs");
  assert.match(source, /session\.readyTimer = setTimeout/);
  assert.match(source, /if \(session\.directSsh\) return false;/);
});

test("review fixes for frontend concurrency, polling and packaging are wired", () => {
  const terminalFiles = read("src/renderer/terminal-files.js");
  const desktop = read("src/renderer/desktop.js");
  const desktopSystem = read("src/renderer/desktop-system.js");
  const terminal = read("src/renderer/terminal.js");
  const portForwards = read("src/renderer/port-forwards.js");
  const api = read("src/renderer/api.js");
  const componentManager = read("src/component-manager.cjs");
  const manifestBundle = read("src/component-manifest-bundle.cjs");
  const utils = read("src/renderer/utils.js");

  assert.match(terminalFiles, /function handleContextMenu/);
  assert.match(terminalFiles, /removeEventListener\("contextmenu", handleContextMenu\)/);
  assert.match(terminalFiles, /button\.closest\?\.\("\.tfiles-floating-menu"\)\) closeRowMenu\(\)/);
  assert.match(terminalFiles, /function resetMachine[\s\S]{0,80}closeRowMenu\(\)/);
  assert.doesNotMatch(desktop, /Boolean\(cached\.shiftKey\) === Boolean\(event\.shiftKey\)/);
  assert.match(desktop, /win\.x = initialRect\.x;[\s\S]{0,320}win\.onResize\?\.\(\);/);
  assert.match(desktop, /showContainerMounts: false/);
  assert.match(desktop, /isContainerMount/);
  assert.match(desktop, /containerMountToggleMarkup/);
  assert.match(desktop, /data-od-toggle-container-mounts/);
  assert.match(desktopSystem, /if \(store\.storageBusy\) return;\s*if \(!await confirmAction/);
  assert.match(desktopSystem, /if \(!await confirmAction\(confirmMessage\)\) return;\s*if \(store\.networkConfigBusy\) return;/);
  assert.match(desktopSystem, /if \(!await confirmAction\(confirmMessage\)\) return;\s*if \(store\.composeBatchBusy \|\| store\.composeActionBusy\) return;/);
  assert.match(desktopSystem, /if \(!await confirmAction\(confirmMessage\)\) return;\s*if \(store\.composeActionBusy\) return;/);
  assert.match(desktopSystem, /if \(!await confirmAction\(`确定批量\$\{label\} \$\{containerIds\.length\} 个 Docker 容器？`\)\) return;\s*if \(store\.containerBatchBusy \|\| store\.serviceActionBusy\) return;/);
  assert.match(desktopSystem, /confirmAction = async[\s\S]{0,160}: false;/);
  assert.match(desktopSystem, /window\.OrbitRouteCompareSummary/);
  assert.match(terminal, /toolbarUpdateTimer = null;[\s\S]{0,120}toolbarUpdateSession = null;/);
  assert.match(portForwards, /preserveRows = options\.preserveRows === true/);
  assert.match(portForwards, /action !== "copy"/);
  assert.match(api, /requestedTimeout >= 0/);
  assert.match(api, /typeof rawTimeout === "number"/);
  assert.match(api, /rawTimeout\.trim\(\) !== ""/);
  const aiBackend = read("src/ai-backend.cjs");
  assert.match(aiBackend, /redactSecretsInText\(text, secret, \{ minLength: 3 \}\)/);
  const releaseWorkflow = read(".github/workflows/release.yml");
  assert.match(releaseWorkflow, /全部发布版本/);
  assert.doesNotMatch(releaseWorkflow, /compare\/\$\{version\}\.\.\.\$\{version\}/);
  assert.match(componentManager, /temporaryArchive/);
  assert.match(componentManager, /fs\.renameSync\(temporaryArchive, localArchive\)/);
  assert.match(componentManager, /sha256FileNoFollow/);
  assert.match(componentManager, /lstatSync/);
  assert.match(manifestBundle, /shared\/fs-safe\.cjs/);
  assert.match(manifestBundle, /readBoundedTextSafe/);
  assert.match(utils, /function storageApi/);
  assert.match(utils, /function downloadText/);
  assert.match(utils, /function createVisibilityPoller/);
  const css = read("src/renderer/desktop.css");
  assert.match(css, /\.od-topbar-left \{\s*flex: 0 1 auto;/);
  assert.match(css, /\.od-topbar-center \{[\s\S]{0,120}overflow: hidden;/);
  assert.match(css, /\.od-exit-btn \{[\s\S]{0,400}white-space: nowrap;/);
  assert.match(css, /\.od-disk-row \{[\s\S]{0,240}min-width: 0;/);
  assert.match(css, /\.od-disk-head strong \{[\s\S]{0,240}text-overflow: ellipsis;/);
  assert.match(css, /\.od-pc-disk \{[\s\S]{0,240}overflow: hidden;/);
});
