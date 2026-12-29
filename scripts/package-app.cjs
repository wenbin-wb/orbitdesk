const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const projectRoot = path.resolve(__dirname, "..");
const buildRoot = path.join(projectRoot, "build");
const packageVersion = JSON.parse(
  fs.readFileSync(path.join(projectRoot, "package.json"), "utf8")
).version;
const version = String(process.env.ORBITDESK_VERSION || packageVersion).trim();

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
  const archive = path.join(buildRoot, `OrbitDesk-${version}-${platform}-${arch}.zip`);
  if (platform === "win32" && process.platform === "win32") {
    const escapedDirectory = appDirectory.replace(/'/g, "''");
    const escapedArchive = archive.replace(/'/g, "''");
    run("powershell.exe", [
      "-NoProfile",
      "-Command",
      `Compress-Archive -Path '${escapedDirectory}' -DestinationPath '${escapedArchive}' -Force`
    ]);
    return archive;
  }
  const result = spawnSync("zip", ["-qr", archive, base], {
    cwd: buildRoot,
    stdio: "inherit"
  });
  if (result.status !== 0) return null;
  return archive;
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
      electronVersion: "44.11.5",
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
        /^\/scripts($|\/)/
      ]
    });
    const application = appPaths[0];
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
