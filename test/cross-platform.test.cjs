const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const root = path.join(__dirname, "..");
const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");

test("desktop runtime resolves platform tools and provides cross-platform window controls", () => {
  const main = read("src/main.cjs");
  const app = read("src/renderer/app.js");
  const desktop = read("src/renderer/desktop.js");
  const styles = read("src/renderer/styles.css");
  const desktopCss = read("src/renderer/desktop.css");
  const terminalHost = read("src/terminal-host.cjs");
  const sshBackend = read("src/ssh-backend.cjs");
  const hostTrust = read("src/host-trust.cjs");
  const componentManager = read("src/component-manager.cjs");

  assert.match(main, /nativeTheme\.themeSource = "dark"/);
  assert.match(main, /titleBarStyle: isMac \? "hiddenInset" : "hidden"/);
  assert.match(main, /process\.platform === "win32" \? "icon\.ico" : "icon\.png"/);
  assert.match(app, /data-action="window-minimize"/);
  assert.match(app, /data-action="window-maximize"/);
  assert.match(app, /data-action="window-close"/);
  assert.match(app, /Api\.windowAction\("minimize"\)/);
  assert.match(desktop, /data-od-app-window-action="minimize"/);
  assert.match(desktop, /window\.orbit\?\.minimize\?\.\(\)/);
  assert.match(desktop, /window\.orbit\?\.toggleMaximize\?\.\(\)/);
  assert.match(styles, /\.window-controls\s*\{/);
  assert.match(desktopCss, /\.od-window-controls\s*\{/);

  assert.match(terminalHost, /resolveRuntimeTools/);
  assert.match(terminalHost, /const directSsh =/);
  assert.match(terminalHost, /windowsHide: true/);
  assert.match(sshBackend, /resolveRuntimeTools/);
  assert.match(hostTrust, /resolveRuntimeTools/);
  assert.match(componentManager, /resolveRuntimeTools/);
});

test("build scripts expose macOS, Windows, Linux and all-platform packaging", () => {
  const packageJson = JSON.parse(read("package.json"));
  const packageLock = JSON.parse(read("package-lock.json"));
  const packageApp = read("scripts/package-app.cjs");
  const buildApp = read("scripts/build-app.cjs");
  const release = read(".github/workflows/release.yml");
  const devBuild = read(".github/workflows/dev-build.yml");
  assert.equal(packageJson.version, packageLock.version);
  assert.equal(packageJson.version, packageLock.packages[""].version);
  assert.match(packageJson.version, /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/);
  assert.equal(
    packageJson.scripts["build:mac"],
    "node scripts/build-app.cjs --arch=arm64 && node scripts/build-app.cjs --arch=x64"
  );
  assert.equal(packageJson.scripts["build:mac:arm64"], "node scripts/build-app.cjs --arch=arm64");
  assert.equal(packageJson.scripts["build:mac:x64"], "node scripts/build-app.cjs --arch=x64");
  assert.equal(packageJson.scripts["build:win"], "node scripts/package-app.cjs --platform=win32 --arch=x64");
  assert.equal(packageJson.scripts["build:linux"], "node scripts/package-app.cjs --platform=linux --arch=x64");
  assert.equal(packageJson.scripts["build:all"], "node scripts/package-app.cjs --platform=all --arch=x64");
  assert.match(packageApp, /@electron\/packager/);
  assert.match(packageApp, /ORBITDESK_VERSION/);
  assert.match(packageApp, /platform === "win32"/);
  assert.match(packageApp, /platform === "linux"/);
  assert.match(buildApp, /process\.platform !== "darwin"/);
  assert.match(buildApp, /ORBITDESK_VERSION/);
  assert.match(buildApp, /--arch=/);
  assert.match(buildApp, /requestedArch/);
  assert.match(buildApp, /OrbitDesk \$\{buildVersion\} \$\{requestedArch\}/);
  assert.match(buildApp, /ElectronAsarIntegrity/);
  assert.match(buildApp, /ORBITDESK_MAC_SIGN_IDENTITY/);
  assert.match(release, /package-app\.cjs --platform=win32/);
  assert.match(release, /npm run build:mac/);
  assert.match(release, /framework.*notarize|notarytool/i);
  assert.match(release, /Verify release tag matches package version/);
  assert.match(release, /ORBITDESK_VERSION/);
  assert.match(release, /SHA256SUMS\.txt/);
  assert.match(release, /workflow_dispatch/);
  assert.match(release, /build\/OrbitDesk-\*\.zip/);
  assert.match(release, /build\/OrbitDesk-\*\.tar\.gz/);
  assert.match(release, /build\/OrbitDesk-\*\.deb/);
  assert.match(release, /build\/OrbitDesk-\*\.AppImage/);
  assert.match(read("scripts/package-linux.cjs"), /dpkg-deb/);
  assert.match(devBuild, /workflow_dispatch/);
  assert.match(devBuild, /schedule/);
  assert.match(devBuild, /ORBITDESK_VERSION/);
  assert.match(devBuild, /upload-artifact/);
});
