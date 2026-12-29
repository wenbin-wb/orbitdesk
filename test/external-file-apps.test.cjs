const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const {
  installedExternalApps,
  buildExternalAppLaunchSpec,
  launchExternalApp,
  trustedExternalApp
} = require("../src/external-file-apps.cjs");

function writeExecutable(filePath) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, "#!/bin/sh\n", { mode: 0o700 });
  return fs.realpathSync(filePath);
}

test("installedExternalApps finds WPS and browsers in macOS and Windows paths", (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-apps-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const realRoot = fs.realpathSync(root);
  const wps = writeExecutable(
    path.join(realRoot, "Applications", "wpsoffice.app", "Contents", "MacOS", "wpsoffice")
  );
  const chrome = writeExecutable(
    path.join(realRoot, "Applications", "Google Chrome.app", "Contents", "MacOS", "Google Chrome")
  );
  const macApps = installedExternalApps({
    platform: "darwin",
    darwinRoots: [path.join(realRoot, "Applications")],
    fsImpl: fs
  });
  assert.equal(macApps.some((app) => app.id === "wps" && app.name === "WPS Office" && app.executable === wps), true);
  assert.equal(macApps.some((app) => app.id === "chrome" && app.executable === chrome), true);
  const wpsApp = macApps.find((app) => app.id === "wps");
  const spec = buildExternalAppLaunchSpec(wpsApp, "/tmp/report.docx", "darwin");
  assert.equal(spec.command, "/usr/bin/open");
  assert.deepEqual(spec.args, ["-a", wpsApp.bundlePath, "/tmp/report.docx"]);

  const winRoot = path.join(realRoot, "ProgramFiles");
  const winWps = writeExecutable(
    path.join(winRoot, "Kingsoft", "WPS Office", "ksolaunch.exe")
  );
  const winApps = installedExternalApps({
    platform: "win32",
    windowsRoots: [winRoot],
    fsImpl: fs
  });
  const winApp = winApps.find((app) => app.id === "wps");
  assert.ok(winApp);
  assert.equal(winApp.executable, winWps);
  const winSpec = buildExternalAppLaunchSpec(winApp, "/tmp/report.docx", "win32");
  assert.equal(winSpec.command, winWps);
  assert.deepEqual(winSpec.args, ["/tmp/report.docx"]);
});

test("external app list deduplicates ids, honors overrides and rejects untrusted executables", (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-app-override-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const realRoot = fs.realpathSync(root);
  const first = writeExecutable(path.join(realRoot, "usr", "bin", "wps"));
  const second = writeExecutable(path.join(realRoot, "opt", "libreoffice"));
  const apps = installedExternalApps({
    env: { ORBITDESK_EXTERNAL_APPS: `${first}|${second}|relative/path` },
    fsImpl: fs
  });
  assert.equal(apps.length, 2);
  assert.equal(apps.some((app) => app.executable === first), true);
  assert.equal(apps.some((app) => app.executable === second), true);
  assert.equal(
    trustedExternalApp(first, {
      env: { ORBITDESK_EXTERNAL_APPS: first },
      fsImpl: fs
    })?.executable,
    first
  );
  assert.equal(
    trustedExternalApp(path.join(root, "usr", "bin", "evil"), {
      env: { ORBITDESK_EXTERNAL_APPS: first },
      fsImpl: fs
    }),
    null
  );
  assert.throws(
    () => buildExternalAppLaunchSpec({ executable: "relative/app" }, "/tmp/file.txt", "linux"),
    (error) => error.code === "EXTERNAL_APP_INVALID"
  );
  assert.throws(
    () => buildExternalAppLaunchSpec({ executable: first }, "relative.txt", "linux"),
    (error) => error.code === "EXTERNAL_APP_FILE_INVALID"
  );
});

test("launchExternalApp uses shell-free direct GUI invocation and reports errors", async () => {
  const calls = [];
  class FakeChild extends EventEmitter {
    constructor() {
      super();
      this.unrefCount = 0;
    }

    unref() {
      this.unrefCount += 1;
    }
  }
  const spawnImpl = (command, args, options) => {
    const child = new FakeChild();
    calls.push({ command, args, options, child });
    setImmediate(() => child.emit("spawn"));
    return child;
  };
  await launchExternalApp(
    {
      executable: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
      bundlePath: "/Applications/Google Chrome.app"
    },
    "/tmp/index.html",
    { platform: "darwin", spawnImpl }
  );
  assert.equal(calls.length, 1);
  assert.equal(calls[0].command, "/usr/bin/open");
  assert.deepEqual(calls[0].args, ["-a", "/Applications/Google Chrome.app", "/tmp/index.html"]);
  assert.equal(calls[0].options.shell, false);
  assert.equal(calls[0].options.detached, true);
  assert.equal(calls[0].child.unrefCount >= 1, true);

  const failingSpawn = () => {
    const child = new FakeChild();
    setImmediate(() => child.emit("error", new Error("ENOENT")));
    return child;
  };
  await assert.rejects(
    () => launchExternalApp({ executable: "/usr/bin/missing" }, "/tmp/file.txt", {
      platform: "linux",
      spawnImpl: failingSpawn
    }),
    /ENOENT/
  );
});
