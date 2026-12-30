const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const projectRoot = path.resolve(__dirname, "..");
const buildRoot = path.join(projectRoot, "build");
const packageJson = JSON.parse(
  fs.readFileSync(path.join(projectRoot, "package.json"), "utf8")
);
const version = String(process.env.ORBITDESK_VERSION || packageJson.version).trim();
const PLATFORM_LABELS = {
  darwin: "macos",
  win32: "windows",
  linux: "linux"
};

function resolveElectronVersion() {
  try {
    const installed = JSON.parse(
      fs.readFileSync(
        path.join(projectRoot, "node_modules", "electron", "package.json"),
        "utf8"
      )
    ).version;
    if (/^\d+\.\d+\.\d+(?:[-+].+)?$/.test(String(installed || ""))) {
      return String(installed);
    }
  } catch {}
  const declared = String(packageJson.devDependencies?.electron || "")
    .trim()
    .replace(/^[^\d]*/, "");
  if (/^\d+\.\d+\.\d+(?:[-+].+)?$/.test(declared)) return declared;
  throw new Error("无法确定 Electron 版本");
}

function argument(name, fallback) {
  const prefix = `--${name}=`;
  const match = process.argv.slice(2).find((value) => value.startsWith(prefix));
  return match ? match.slice(prefix.length) : fallback;
}

function run(command, args, options = {}) {
  const result = spawnSync(command, args, {
    stdio: "inherit",
    ...options
  });
  if (result.status !== 0) {
    throw new Error(`${command} 执行失败 (${result.status ?? result.signal ?? "unknown"})`);
  }
  return result;
}

function archiveApplication(appDirectory, platform, arch) {
  const base = path.basename(appDirectory);
  if (platform === "linux") {
    const archive = path.join(buildRoot, `OrbitDesk-${version}-${platform}-${arch}.tar.gz`);
    run("tar", ["-czf", archive, "-C", buildRoot, base]);
    return archive;
  }
  const archivePath = path.join(
    buildRoot,
    `OrbitDesk-${version}-${PLATFORM_LABELS[platform] || platform}-${arch}.zip`
  );
  if (platform === "win32" && process.platform === "win32") {
    const escapedDirectory = appDirectory.replace(/'/g, "''");
    const escapedArchive = archivePath.replace(/'/g, "''");
    run("powershell.exe", [
      "-NoProfile",
      "-Command",
      `Compress-Archive -Path '${escapedDirectory}' -DestinationPath '${escapedArchive}' -Force`
    ]);
    return archivePath;
  }
  const result = spawnSync("zip", ["-qr", archivePath, base], {
    cwd: buildRoot,
    stdio: "inherit"
  });
  if (result.status !== 0) return null;
  return archivePath;
}

async function main() {
  const requestedPlatform = argument("platform", process.platform);
  const arch = argument("arch", process.arch);
  const platforms = requestedPlatform === "all"
    ? ["darwin", "win32", "linux"]
    : [requestedPlatform];
  const supported = new Set(["darwin", "win32", "linux"]);
  for (const platform of platforms) {
    if (!supported.has(platform)) {
      throw new Error(`不支持的打包平台: ${platform}`);
    }
  }
  const { packager } = await import("@electron/packager");
  const electronZipDir = String(process.env.ORBITDESK_ELECTRON_ZIP_DIR || "").trim();
  fs.mkdirSync(buildRoot, { recursive: true });
  const results = [];
  for (const platform of platforms) {
    const appPaths = await packager({
      dir: projectRoot,
      out: buildRoot,
      name: "OrbitDesk",
      appVersion: version,
      electronVersion: resolveElectronVersion(),
      platform,
      arch,
      asar: true,
      overwrite: true,
      prune: true,
      ...(electronZipDir ? { electronZipDir } : {}),
      appBundleId: "app.orbitdesk.desktop",
      executableName: "OrbitDesk",
      icon: path.join(
        projectRoot,
        "assets",
        platform === "darwin"
          ? "icon.icns"
          : platform === "win32"
            ? "icon.ico"
            : "icon.png"
      ),
      win32metadata: {
        CompanyName: "OrbitDesk",
        FileDescription: "OrbitDesk",
        ProductName: "OrbitDesk",
        InternalName: "OrbitDesk",
        OriginalFilename: "OrbitDesk.exe"
      },
      ignore: [
        /^\/build($|\/)/,
        /^\/docs($|\/)/,
        /^\/test($|\/)/,
        /^\/\.github($|\/)/,
        /^\/\.runtime($|\/)/,
        /^\/scripts($|\/)/,
        /\/__pycache__($|\/)/,
        /\.pyc$/
      ]
    });
    const application = appPaths[0];
    if (!application) {
      throw new Error(`未能生成 ${platform} ${arch} 应用目录`);
    }
    if (platform === "win32") {
      const executable = path.join(application, "OrbitDesk.exe");
      if (!fs.existsSync(executable)) {
        throw new Error(`Windows 应用缺少可执行文件: ${executable}`);
      }
    }
    const archive = archiveApplication(application, platform, arch);
    results.push({
      platform,
      arch,
      application,
      archive,
      archiveReady: Boolean(archive && fs.existsSync(archive))
    });
  }
  console.log(JSON.stringify({ results }, null, 2));
}

main().catch((error) => {
  console.error(error?.stack || error);
  process.exit(1);
});
