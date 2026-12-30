const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { shellSingleQuote } = require("../src/shared/shell.cjs");
const {
  atomicWriteFile,
  readBoundedText,
  sha256FileNoFollow
} = require("../src/shared/fs-safe.cjs");
const { isPathInside } = require("../src/shared/path-safe.cjs");
const {
  REDACTED,
  redactSensitiveObject,
  redactSecretsInText
} = require("../src/shared/redact.cjs");
const { createAppError } = require("../src/shared/errors.cjs");
const { remoteCommandError } = require("../src/shared/ssh-result.cjs");
const {
  writeIdentityFile
} = require("../src/shared/ssh-askpass.cjs");
const {
  crc32Buffer,
  findEndOfCentralDirectory,
  normalizeZipName
} = require("../src/shared/zip-utils.cjs");
const routeCompare = require("../src/route-compare.cjs");
const routeSummary = require("../src/renderer/route-compare-summary.js");
const utils = require("../src/renderer/utils.js");
const shellIntegration = require("../src/renderer/terminal-shell-integration.js");
const {
  numericFileVersion
} = require("../scripts/package-windows-installer.cjs");
const {
  numericMsiVersion
} = require("../scripts/package-windows-msi.cjs");

test("shared shell quoting rejects control characters and quotes safely", () => {
  assert.equal(shellSingleQuote("a'b"), "'a'\\''b'");
  assert.equal(shellSingleQuote(null), "''");
  assert.throws(() => shellSingleQuote("a\nb"), /非法控制字符/);
  assert.throws(() => shellSingleQuote("a\rb"), /非法控制字符/);
  assert.throws(() => shellSingleQuote("a\0b"), /非法控制字符/);
});

test("shared atomic writes use unique temporary files and leave no residue", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-atomic-"));
  try {
    const target = path.join(root, "nested", "state.json");
    for (let index = 0; index < 20; index += 1) {
      atomicWriteFile(target, `{"value":${index}}`, { mode: 0o600 });
    }
    assert.equal(fs.readFileSync(target, "utf8"), '{"value":19}');
    assert.equal(fs.statSync(target).mode & 0o777, 0o600);
    const entries = fs.readdirSync(path.dirname(target));
    assert.deepEqual(entries, ["state.json"]);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("shared no-follow readers reject symlinks and hash regular files", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-nofollow-"));
  try {
    const target = path.join(root, "payload.txt");
    const link = path.join(root, "link.txt");
    fs.writeFileSync(target, "payload", { mode: 0o600 });
    fs.symlinkSync(target, link);
    assert.throws(() => readBoundedText(link, 1024), (error) =>
      error.code === "ELOOP" || error.code === "SYMLINK_REJECTED"
    );
    assert.throws(() => sha256FileNoFollow(link), (error) =>
      error.code === "ELOOP" || error.code === "SYMLINK_REJECTED"
    );
    assert.equal(
      sha256FileNoFollow(target),
      crypto.createHash("sha256").update("payload").digest("hex")
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("shared path boundary allows dot-prefixed names and respects allowEqual", () => {
  const root = "/tmp/orbitdesk-root";
  assert.equal(isPathInside(root, `${root}/..foo/file`), true);
  assert.equal(isPathInside(root, root), true);
  assert.equal(isPathInside(root, root, { allowEqual: false }), false);
  assert.equal(isPathInside(root, "/tmp/orbitdesk-root-evil/file"), false);
  assert.equal(isPathInside(root, "/tmp/orbitdesk-root/../escape"), false);
  assert.equal(isPathInside("", "/tmp/file"), false);
  assert.equal(isPathInside(root, ""), false);
});

test("shared redaction uses one placeholder for text and nested objects", () => {
  assert.equal(
    redactSecretsInText("token abcdef and abc", ["abcdef", "abc"]),
    `token ${REDACTED} and ${REDACTED}`
  );
  assert.deepEqual(redactSensitiveObject({
    password: "secret",
    nested: { apiKey: "value", safe: 1 }
  }), {
    password: REDACTED,
    nested: { apiKey: REDACTED, safe: 1 }
  });
});

test("shared errors, ssh result and askpass helpers enforce common contracts", () => {
  const error = createAppError("DEMO", "boom", { status: 409, extra: true });
  assert.equal(error.code, "DEMO");
  assert.equal(error.status, 409);
  assert.equal(remoteCommandError({ ok: false, error: "spawn failed" }, "fallback"), "spawn failed");
  assert.equal(remoteCommandError({ ok: false, timedOut: true }, "fallback"), "远程操作超时");
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-askpass-"));
  try {
    assert.throws(() => writeIdentityFile(root, "x".repeat(64), {
      maxBytes: 16
    }), /私钥内容过大/);
    const file = writeIdentityFile(root, "key", { name: "identity" });
    assert.equal(fs.readFileSync(file, "utf8"), "key\n");
    assert.equal(fs.statSync(file).mode & 0o777, 0o600);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("shared zip helpers normalize safe entry names and locate EOCD", () => {
  assert.equal(normalizeZipName("./docs/a.txt"), "docs/a.txt");
  assert.equal(normalizeZipName("../escape"), null);
  assert.equal(normalizeZipName("/absolute"), null);
  const zip = Buffer.alloc(22);
  zip.writeUInt32LE(0x06054b50, 0);
  assert.equal(findEndOfCentralDirectory(zip), 0);
  assert.equal(crc32Buffer(Buffer.from("123456789")), 0xcbf43926);
});

test("route compare summary is shared and includes optional trend data", () => {
  const result = {
    activeCount: 2,
    nodes: [{
      nodeId: "a",
      name: "A",
      ok: true,
      routeCount: 3,
      vlanCount: 2
    }],
    routes: { common: 1, different: 2, missing: 0 },
    vlans: { common: 0, different: 1, missing: 0 },
    trend: {
      hasPrevious: true,
      changed: true,
      previousAt: 1700000000000,
      addedRoutes: 2,
      removedRoutes: 1,
      addedVlans: 1,
      removedVlans: 0
    }
  };
  const backend = routeCompare.formatRouteCompareSummary(result, {
    formatDate: () => "01-01 00:00:00"
  });
  const renderer = routeSummary.formatRouteCompareSummary(result, {
    formatDate: () => "01-01 00:00:00"
  });
  assert.equal(backend, renderer);
  assert.match(backend, /较上次快照（/);
  assert.match(backend, /路由 \+2 \/ -1/);
  assert.match(routeCompare.formatRouteCompareSummary({
    nodes: [{ nodeId: "a", ok: true }]
  }), /路由 0 · VLAN 0/);
});

test("renderer utils unify escaping, bytes, dates and disk normalization", () => {
  assert.equal(utils.escapeHtml("<'&"), "&lt;&#39;&amp;");
  assert.equal(utils.escapeRegExp(null), "");
  assert.equal(utils.formatBytes(1536), "1.50 KB");
  assert.equal(utils.formatBytes(1024 * 1024), "1.00 MB");
  assert.equal(utils.formatBytes(0), "—");
  assert.equal(utils.formatDateTime(0), "—");
  assert.equal(utils.normalizeRemotePath(" /srv//a/../b "), "/srv/b");
  assert.equal(utils.joinRemotePath("/srv", "/a.log"), "/srv/a.log");
  assert.equal(utils.parentRemotePath("/srv/a.log"), "/srv");
  assert.equal(utils.baseNameRemotePath("/srv/a.log"), "a.log");
  const disks = utils.normalizeDisks({
    online: true,
    disks: [
      { mount: "/", percent: "130", totalBytes: 100, usedBytes: -1 },
      { mount: "/bad", percent: "NaN" }
    ]
  });
  assert.equal(disks.length, 1);
  assert.equal(disks[0].percent, 100);
  assert.equal(disks[0].usedBytes, 0);
  assert.equal(utils.normalizeDisks({ online: false, disk: 0 }).length, 0);
});

test("shared shell integration controller hides bootstrap echo and restores echo", async () => {
  const sent = [];
  const handlers = new Map();
  const term = {
    parser: {
      registerOscHandler(identifier, handler) {
        handlers.set(identifier, handler);
        return { dispose() {} };
      }
    }
  };
  const controller = shellIntegration.createSessionController({
    term,
    machineId: "node-a",
    shellHint: "/bin/bash",
    sendInput(text) {
      sent.push(text);
      return true;
    }
  });
  controller.attach();
  controller.noteReady("/bin/bash");
  assert.equal(await controller.install("/bin/bash", { manual: true }), true);
  assert.equal(sent.length, 1);
  assert.match(sent[0], /stty -echo/);
  const bootstrapLine = sent[0].replace(/\r$/, "");
  assert.equal(controller.filterOutput(`${bootstrapLine}\r`), "");
  const displayedEcho = controller.filterOutput("\n");
  assert.equal(displayedEcho, "\r\x1b[2K");
  assert.equal(controller.isWaitingBootstrap(), true);
  assert.equal(handlers.has(9999), true);
  handlers.get(9999)("OD_READY:0");
  assert.equal(sent.length, 2);
  assert.match(sent[1], /__od_shell_integration_installed/);
  assert.match(sent[1], /stty echo 2>\/dev\/null/);
  assert.equal(controller.isInjected(), true);
  controller.dispose();
});

test("Windows installer file version handles release and prerelease versions", () => {
  assert.equal(numericFileVersion("1.0.0"), "1.0.0.0");
  assert.equal(numericFileVersion("v1.2.3"), "1.2.3.0");
  assert.equal(numericFileVersion("1.0.1-dev.5"), "1.0.1.0");
  assert.throws(() => numericFileVersion("invalid"), /Windows 文件版本/);
  assert.equal(numericMsiVersion("1.0.1-dev.0"), "1.0.1.0");
  assert.equal(numericMsiVersion("1.0.1-dev.12"), "1.0.1.12");
  assert.equal(numericMsiVersion("v1.2.3"), "1.2.3.0");
  assert.throws(() => numericMsiVersion("invalid"), /MSI ProductVersion/);
});
