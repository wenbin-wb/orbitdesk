const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { execFileSync } = require("node:child_process");
const {
  createComponentManager,
  normalizeManifest,
  sanitizeRelativePath
} = require("../src/component-manager.cjs");

function buildZip(directory, name, entries) {
  const workspace = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-zip-"));
  try {
    for (const [relative, content] of Object.entries(entries)) {
      const target = path.join(workspace, relative);
      fs.mkdirSync(path.dirname(target), { recursive: true });
      fs.writeFileSync(target, content);
    }
    const output = path.join(directory, name);
    execFileSync("/usr/bin/zip", ["-q", "-r", output, "."], {
      cwd: workspace,
      stdio: ["ignore", "pipe", "pipe"]
    });
    return output;
  } finally {
    fs.rmSync(workspace, { recursive: true, force: true });
  }
}

test("manifest and paths only accept managed components without traversal", () => {
  assert.equal(sanitizeRelativePath("serve/modules/demo"), "serve/modules/demo");
  assert.throws(() => sanitizeRelativePath("../escape"), /目录穿越/);
  assert.throws(() => sanitizeRelativePath("/absolute"), /非法/);
  assert.throws(() => sanitizeRelativePath("C:\\escape"), /非法/);
  assert.throws(() => normalizeManifest({ unknown: { archive: "a.zip" } }), /不包含/);
  assert.throws(() => normalizeManifest({
    semver: {
      archive: "a.zip",
      target: "serve/a",
      version: "1.0.0",
      sha256: "0".repeat(64)
    }
  }), /不包含/);
  const normalized = normalizeManifest({
    source: "offline",
    components: {
      browser: {
        archive: "browser.zip",
        target: "serve/browser",
        version: "1.0.0",
        sha256: "a".repeat(64)
      }
    }
  });
  assert.deepEqual(normalizeManifest(normalized), normalized);
  assert.throws(() => normalizeManifest({
    components: [normalized.components[0], normalized.components[0]]
  }), /重复资源/);
});

test("component manager verifies archive digest and rejects traversal or symlink", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-component-test-"));
  try {
    const manager = createComponentManager({ rootDirectory: root });
    const archive = buildZip(root, "demo.zip", {
      "serve/demo/README.txt": "demo"
    });
    const digest = crypto.createHash("sha256").update(fs.readFileSync(archive)).digest("hex");
    const result = manager.verify(archive, digest, "serve/demo");
    assert.equal(result.sha256, digest);
    assert.ok(result.entries >= 1);
    assert.ok(result.expandedBytes > 0);
    assert.throws(() => manager.verify(archive, "0".repeat(64), "serve/demo"), /SHA-256/);

    const slashWorkspace = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-zip-symlink-"));
    try {
      fs.writeFileSync(path.join(slashWorkspace, "payload.txt"), "x");
      fs.symlinkSync("payload.txt", path.join(slashWorkspace, "link.txt"));
      const symlinkArchive = path.join(root, "symlink.zip");
      execFileSync("/usr/bin/zip", ["-q", "-r", "-y", symlinkArchive, "."], {
        cwd: slashWorkspace,
        stdio: ["ignore", "pipe", "pipe"]
      });
      const symlinkDigest = crypto.createHash("sha256")
        .update(fs.readFileSync(symlinkArchive))
        .digest("hex");
      assert.throws(() => manager.verify(symlinkArchive, symlinkDigest, "."));
    } finally {
      fs.rmSync(slashWorkspace, { recursive: true, force: true });
    }
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("component manager installs transactionally, lists state, rolls back and removes", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-component-state-"));
  try {
    const manager = createComponentManager({ rootDirectory: root });
    const sourceRoot = path.join(root, "source");
    fs.mkdirSync(sourceRoot, { recursive: true });
    const first = buildZip(sourceRoot, "browser-v1.zip", {
      "serve/browser/version.txt": "v1"
    });
    const second = buildZip(sourceRoot, "browser-v2.zip", {
      "serve/browser/version.txt": "v2"
    });
    const manifestV1 = {
      source: "offline",
      components: {
        browser: {
          version: "1.0.0",
          archive: path.basename(first),
          target: "serve/browser",
          sha256: crypto.createHash("sha256").update(fs.readFileSync(first)).digest("hex")
        }
      }
    };
    const installed = manager.install(manifestV1, { archiveRoot: sourceRoot });
    assert.equal(installed.ok, true);
    assert.equal(
      fs.readFileSync(path.join(manager.paths.modulesDirectory, "browser/version.txt"), "utf8"),
      "v1"
    );
    assert.equal(manager.list().components.find((item) => item.key === "browser").version, "1.0.0");

    const manifestV2 = {
      source: "offline",
      components: {
        browser: {
          version: "2.0.0",
          archive: path.basename(second),
          target: "serve/browser",
          sha256: crypto.createHash("sha256").update(fs.readFileSync(second)).digest("hex")
        }
      }
    };
    const upgraded = manager.install(manifestV2, { archiveRoot: sourceRoot });
    assert.equal(upgraded.rollbackAvailable, true);
    assert.equal(
      fs.readFileSync(path.join(manager.paths.modulesDirectory, "browser/version.txt"), "utf8"),
      "v2"
    );
    assert.equal(manager.rollback("browser").ok, true);
    assert.equal(
      fs.readFileSync(path.join(manager.paths.modulesDirectory, "browser/version.txt"), "utf8"),
      "v1"
    );
    assert.equal(manager.remove("browser").ok, true);
    assert.equal(manager.list().components.find((item) => item.key === "browser").installed, false);
    assert.equal(manager.runtimeStatus().checks.length >= 3, true);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("component manager verifies installed archives, hashes and legacy state", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-component-verify-"));
  try {
    const manager = createComponentManager({ rootDirectory: root });
    const sourceRoot = path.join(root, "source");
    fs.mkdirSync(sourceRoot, { recursive: true });
    const archive = buildZip(sourceRoot, "browser-verify.zip", {
      "serve/browser/version.txt": "v1"
    });
    const digest = crypto.createHash("sha256")
      .update(fs.readFileSync(archive))
      .digest("hex");
    const manifest = {
      source: "offline",
      components: {
        browser: {
          version: "1.0.0",
          archive: path.basename(archive),
          target: "serve/browser",
          sha256: digest
        }
      }
    };
    manager.install(manifest, { archiveRoot: sourceRoot });
    const verified = manager.verifyAllInstalled();
    assert.equal(verified.ok, true);
    assert.equal(verified.total, 1);
    assert.equal(verified.verified, 1);
    assert.equal(verified.failed, 0);
    const first = verified.results[0];
    assert.equal(first.key, "browser");
    assert.equal(first.ok, true);
    assert.equal(first.modulePresent, true);
    assert.equal(first.archivePresent, true);
    assert.equal(first.hashVerified, true);
    assert.equal(first.expectedSha256, digest);
    assert.equal(first.actualSha256, digest);
    assert.ok(first.archiveBytes > 0);
    assert.throws(() => manager.verifyInstalled("unknown"), /不支持/);
    assert.equal(manager.verifyInstalled("gs").ok, false);

    const packagePath = path.join(manager.paths.packagesDirectory, "browser.zip");
    fs.appendFileSync(packagePath, "tampered");
    const tampered = manager.verifyAllInstalled();
    assert.equal(tampered.ok, false);
    assert.equal(tampered.failed, 1);
    assert.equal(tampered.results[0].hashVerified, false);
    assert.match(tampered.results[0].error, /SHA-256/);

    manager.install(manifest, { archiveRoot: sourceRoot });
    const statePath = manager.paths.stateFile;
    const legacyState = JSON.parse(fs.readFileSync(statePath, "utf8"));
    delete legacyState.installed.browser.sha256;
    fs.writeFileSync(statePath, JSON.stringify(legacyState, null, 2));
    const legacy = manager.verifyAllInstalled();
    assert.equal(legacy.ok, true);
    assert.equal(legacy.results[0].hashVerified, false);
    assert.equal(legacy.results[0].legacyHash, true);
    assert.match(legacy.results[0].warning, /旧安装/);

    manager.install(manifest, { archiveRoot: sourceRoot });
    fs.rmSync(packagePath, { force: true });
    const missingArchive = manager.verifyAllInstalled();
    assert.equal(missingArchive.ok, false);
    assert.equal(missingArchive.results[0].archivePresent, false);
    assert.match(missingArchive.results[0].error, /资源包/);

    manager.install(manifest, { archiveRoot: sourceRoot });
    fs.rmSync(path.join(manager.paths.modulesDirectory, "browser"), {
      recursive: true,
      force: true
    });
    const missingModule = manager.verifyAllInstalled();
    assert.equal(missingModule.ok, false);
    assert.equal(missingModule.results[0].modulePresent, false);
    assert.match(missingModule.results[0].error, /模块目录/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("component manager keeps the previous valid cached archive when verification fails", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-component-cache-"));
  try {
    const manager = createComponentManager({ rootDirectory: root });
    const sourceRoot = path.join(root, "source");
    fs.mkdirSync(sourceRoot, { recursive: true });
    const valid = buildZip(sourceRoot, "browser-v1.zip", {
      "serve/browser/version.txt": "v1"
    });
    const invalid = buildZip(sourceRoot, "browser-bad.zip", {
      "serve/browser/version.txt": "bad"
    });
    const digest = crypto.createHash("sha256")
      .update(fs.readFileSync(valid))
      .digest("hex");
    const manifest = (archive, sha256, version) => ({
      source: "offline",
      components: {
        browser: {
          version,
          archive: path.basename(archive),
          target: "serve/browser",
          sha256
        }
      }
    });
    assert.equal(manager.install(manifest(valid, digest, "1.0.0"), {
      archiveRoot: sourceRoot
    }).ok, true);
    const cached = path.join(manager.paths.packagesDirectory, "browser.zip");
    const cachedBefore = fs.readFileSync(cached);
    assert.throws(() => manager.install(
      manifest(invalid, "0".repeat(64), "1.0.1"),
      { archiveRoot: sourceRoot }
    ), /SHA-256/);
    assert.deepEqual(fs.readFileSync(cached), cachedBefore);
    assert.equal(
      fs.readdirSync(manager.paths.packagesDirectory)
        .filter((name) => name.endsWith(".tmp")).length,
      0
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
