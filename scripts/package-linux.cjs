const fs = require("node:fs");
const path = require("node:path");
const { execFileSync, spawnSync } = require("node:child_process");

const projectRoot = path.resolve(__dirname, "..");
const buildRoot = path.join(projectRoot, "build");
const packageJson = JSON.parse(
  fs.readFileSync(path.join(projectRoot, "package.json"), "utf8")
);
const version = String(process.env.ORBITDESK_VERSION || packageJson.version).trim();

function argument(name, fallback) {
  const prefix = `--${name}=`;
  const match = process.argv.slice(2).find((value) => value.startsWith(prefix));
  return match ? match.slice(prefix.length) : fallback;
}

function commandExists(command) {
  return spawnSync("sh", ["-c", `command -v ${command}`], {
    stdio: "ignore"
  }).status === 0;
}

const arch = argument("arch", "x64");
const appDir = path.join(buildRoot, `OrbitDesk-linux-${arch}`);
const desktopEntryBody = (exec) => `[Desktop Entry]
Name=OrbitDesk
Comment=Offline-first SSH, SFTP and server operations workspace
Exec=${exec}
Icon=orbitdesk
Terminal=false
Type=Application
Categories=Network;Development;
StartupWMClass=OrbitDesk
`;
const debDesktopEntry = desktopEntryBody("/opt/OrbitDesk/OrbitDesk %U");
const appImageDesktopEntry = desktopEntryBody("OrbitDesk %U");

function createDeb() {
  if (!commandExists("dpkg-deb")) {
    console.log("skip deb: dpkg-deb is not available");
    return null;
  }
  const stage = path.join(buildRoot, `deb-stage-${arch}`);
  fs.rmSync(stage, { recursive: true, force: true });
  const optDir = path.join(stage, "opt", "OrbitDesk");
  fs.mkdirSync(optDir, { recursive: true });
  fs.cpSync(appDir, optDir, { recursive: true, verbatimSymlinks: true });
  const binDir = path.join(stage, "usr", "bin");
  fs.mkdirSync(binDir, { recursive: true });
  fs.symlinkSync("/opt/OrbitDesk/OrbitDesk", path.join(binDir, "orbitdesk"));
  const appsDir = path.join(stage, "usr", "share", "applications");
  fs.mkdirSync(appsDir, { recursive: true });
  fs.writeFileSync(path.join(appsDir, "orbitdesk.desktop"), debDesktopEntry);
  const iconDir = path.join(
    stage,
    "usr",
    "share",
    "icons",
    "hicolor",
    "512x512",
    "apps"
  );
  fs.mkdirSync(iconDir, { recursive: true });
  fs.copyFileSync(
    path.join(projectRoot, "assets", "icon.png"),
    path.join(iconDir, "orbitdesk.png")
  );
  const appDataDir = path.join(stage, "usr", "share", "metainfo");
  fs.mkdirSync(appDataDir, { recursive: true });
  fs.copyFileSync(
    path.join(projectRoot, "assets", "app.orbitdesk.desktop.appdata.xml"),
    path.join(appDataDir, "app.orbitdesk.desktop.appdata.xml")
  );
  const debianDir = path.join(stage, "DEBIAN");
  fs.mkdirSync(debianDir, { recursive: true });
  const installedSizeKb = Math.ceil(
    Number(
      execFileSync("du", ["-sk", optDir], { encoding: "utf8" }).split(/\s+/)[0]
    ) || 0
  );
  fs.writeFileSync(
    path.join(debianDir, "control"),
    `Package: orbitdesk
Version: ${version}
Section: net
Priority: optional
Architecture: ${arch === "arm64" ? "arm64" : "amd64"}
Maintainer: wenbin-wb <wenbin_hyp@163.com>
Installed-Size: ${installedSizeKb}
Depends: libgtk-3-0, libnotify4, libnss3, libxss1, libxtst6, xdg-utils, libatspi2.0-0, libuuid1, libsecret-1-0
Description: Offline-first SSH, SFTP and server operations workspace
 OrbitDesk is a cross-platform desktop workspace for SSH, SFTP, terminal,
 remote monitoring and AI-assisted operations.
`
  );
  const output = path.join(
    buildRoot,
    `OrbitDesk-${version}-linux-${arch}.deb`
  );
  fs.rmSync(output, { force: true });
  execFileSync("dpkg-deb", ["--root-owner-group", "--build", stage, output], {
    stdio: "inherit"
  });
  fs.rmSync(stage, { recursive: true, force: true });
  return output;
}

function createAppImage() {
  const tool = String(process.env.ORBITDESK_APPIMAGETOOL || "").trim();
  if (!tool || !fs.existsSync(tool)) {
    console.log("skip AppImage: ORBITDESK_APPIMAGETOOL is not provided");
    return null;
  }
  const appImageDir = path.join(
    buildRoot,
    `OrbitDesk-${version}-linux-${arch}.AppDir`
  );
  fs.rmSync(appImageDir, { recursive: true, force: true });
  fs.cpSync(appDir, appImageDir, { recursive: true, verbatimSymlinks: true });
  fs.symlinkSync("OrbitDesk", path.join(appImageDir, "AppRun"));
  fs.writeFileSync(path.join(appImageDir, "orbitdesk.desktop"), appImageDesktopEntry);
  fs.copyFileSync(
    path.join(projectRoot, "assets", "icon.png"),
    path.join(appImageDir, "orbitdesk.png")
  );
  const shareApps = path.join(appImageDir, "usr", "share", "applications");
  fs.mkdirSync(shareApps, { recursive: true });
  fs.writeFileSync(path.join(shareApps, "orbitdesk.desktop"), appImageDesktopEntry);
  const shareMeta = path.join(appImageDir, "usr", "share", "metainfo");
  fs.mkdirSync(shareMeta, { recursive: true });
  fs.copyFileSync(
    path.join(projectRoot, "assets", "app.orbitdesk.desktop.appdata.xml"),
    path.join(shareMeta, "app.orbitdesk.desktop.appdata.xml")
  );
  const output = path.join(
    buildRoot,
    `OrbitDesk-${version}-linux-${arch}.AppImage`
  );
  fs.rmSync(output, { force: true });
  const args = /\.AppImage$/i.test(tool)
    ? ["--appimage-extract-and-run", appImageDir, output]
    : [appImageDir, output];
  execFileSync(tool, args, {
    stdio: "inherit",
    env: {
      ...process.env,
      ARCH: arch === "arm64" ? "aarch64" : "x86_64"
    }
  });
  fs.rmSync(appImageDir, { recursive: true, force: true });
  return output;
}

function main() {
  if (process.platform !== "linux") {
    console.log("Linux native packages can only be built on Linux runners.");
    return;
  }
  if (!fs.existsSync(appDir)) {
    throw new Error(`未找到 Linux 打包目录: ${appDir}`);
  }
  const deb = createDeb();
  const appImage = createAppImage();
  console.log(JSON.stringify({ deb, appImage }, null, 2));
}

try {
  main();
} catch (error) {
  console.error(error?.stack || error);
  process.exit(1);
}
