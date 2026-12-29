const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const { execFileSync, spawnSync } = require("node:child_process");

const projectRoot = path.resolve(__dirname, "..");
if (process.platform !== "darwin") {
  const target = process.platform === "win32" ? "win32" : "linux";
  const result = spawnSync(process.execPath, [
    path.join(__dirname, "package-app.cjs"),
    `--platform=${target}`,
    `--arch=${process.arch}`
  ], { stdio: "inherit" });
  process.exit(result.status ?? 1);
}
const buildRoot = path.join(projectRoot, "build");
const packageVersion = JSON.parse(
  fs.readFileSync(path.join(projectRoot, "package.json"), "utf8")
).version;
const buildVersion = String(process.env.ORBITDESK_VERSION || packageVersion).trim();
const bundleVersion = `${buildVersion.split("-")[0].replace(/[^0-9.]/g, "")}.1`;
const stageRoot = path.join(buildRoot, "asar-stage");
const asarOutput = path.join(buildRoot, "app.asar");
const dmgStage = path.join(buildRoot, "dmg-stage");
const appName = "OrbitDesk.app";
const appOutput = path.join(buildRoot, appName);
const dmgOutput = path.join(
  buildRoot,
  `OrbitDesk-${buildVersion}-${process.arch}.dmg`
);

function removeWithinBuild(target) {
  const resolved = path.resolve(target);
  if (!resolved.startsWith(`${buildRoot}${path.sep}`)) {
    throw new Error(`拒绝清理构建目录之外的路径: ${resolved}`);
  }
  fs.rmSync(resolved, { recursive: true, force: true });
}

function findElectronRuntime() {
  const candidates = [
    process.env.ORBITDESK_ELECTRON_APP,
    path.join(projectRoot, "node_modules/electron/dist/Electron.app")
  ].filter(Boolean);

  for (const candidate of candidates) {
    const executable = path.join(candidate, "Contents/MacOS/OrbitDesk");
    const fallbackExecutable = path.join(candidate, "Contents/MacOS/Electron");
    const framework = path.join(
      candidate,
      "Contents/Frameworks/Electron Framework.framework"
    );
    if (fs.existsSync(framework) &&
        (fs.existsSync(executable) || fs.existsSync(fallbackExecutable))) {
      return {
        path: candidate,
        executableName: fs.existsSync(executable) ? "OrbitDesk" : "Electron"
      };
    }
  }
  throw new Error(
    "未找到 Electron 运行时；先执行 npm install，或通过 ORBITDESK_ELECTRON_APP 指定 Electron.app"
  );
}

function writeAsar(sourceDirectory, outputFile) {
  const chunks = [];
  let offset = 0;

  function walk(directory) {
    const node = { files: {} };
    const names = fs.readdirSync(directory).sort();
    for (const name of names) {
      const absolute = path.join(directory, name);
      const stats = fs.lstatSync(absolute);
      if (stats.isSymbolicLink()) {
        throw new Error(`ASAR 暂不支持符号链接: ${absolute}`);
      }
      if (stats.isDirectory()) {
        node.files[name] = walk(absolute);
        continue;
      }
      if (!stats.isFile()) {
        throw new Error(`ASAR 不支持的特殊文件类型: ${absolute}`);
      }
      const data = fs.readFileSync(absolute);
      node.files[name] = {
        size: data.length,
        offset: String(offset)
      };
      offset += data.length;
      chunks.push(data);
    }
    return node;
  }

  const tree = walk(sourceDirectory);
  const header = Buffer.from(JSON.stringify(tree), "utf8");
  const alignedLength = Math.ceil(header.length / 4) * 4;
  const alignedHeader = Buffer.alloc(alignedLength);
  header.copy(alignedHeader);

  const prefix = Buffer.alloc(16);
  prefix.writeUInt32LE(4, 0);
  prefix.writeUInt32LE(8 + alignedLength, 4);
  prefix.writeUInt32LE(4 + alignedLength, 8);
  prefix.writeUInt32LE(header.length, 12);

  fs.writeFileSync(outputFile, Buffer.concat([prefix, alignedHeader, ...chunks]));
}

function run(file, args) {
  return execFileSync(file, args, {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"]
  });
}

function replacePlistValue(plistPath, key, value) {
  run("/usr/bin/plutil", ["-replace", key, "-string", value, plistPath]);
}

function removePlistValue(plistPath, key) {
  try {
    run("/usr/bin/plutil", ["-remove", key, plistPath]);
  } catch {}
}

function prepareAsarStage() {
  fs.mkdirSync(stageRoot, { recursive: true });
  fs.copyFileSync(path.join(projectRoot, "package.json"), path.join(stageRoot, "package.json"));
  fs.cpSync(path.join(projectRoot, "src"), path.join(stageRoot, "src"), {
    recursive: true
  });
  fs.cpSync(path.join(projectRoot, "assets"), path.join(stageRoot, "assets"), {
    recursive: true
  });
}

function assembleApplication(runtime) {
  removeWithinBuild(appOutput);
  fs.cpSync(runtime.path, appOutput, {
    recursive: true,
    verbatimSymlinks: true
  });

  const resources = path.join(appOutput, "Contents/Resources");
  const oldAsar = path.join(resources, "app.asar");
  if (fs.existsSync(oldAsar)) fs.unlinkSync(oldAsar);
  fs.copyFileSync(asarOutput, oldAsar);
  fs.copyFileSync(
    path.join(projectRoot, "assets/icon.icns"),
    path.join(resources, "icon.icns")
  );

  const updateConfig = path.join(resources, "app-update.yml");
  if (fs.existsSync(updateConfig)) fs.unlinkSync(updateConfig);

  const legacyNotarizationTicket = path.join(appOutput, "Contents/CodeResources");
  if (fs.existsSync(legacyNotarizationTicket)) {
    fs.unlinkSync(legacyNotarizationTicket);
  }

  const plistPath = path.join(appOutput, "Contents/Info.plist");
  replacePlistValue(plistPath, "CFBundleIdentifier", "app.orbitdesk.desktop");
  replacePlistValue(plistPath, "CFBundleDisplayName", "OrbitDesk");
  replacePlistValue(plistPath, "CFBundleName", "OrbitDesk");
  replacePlistValue(plistPath, "CFBundleExecutable", runtime.executableName);
  replacePlistValue(plistPath, "CFBundleShortVersionString", buildVersion);
  replacePlistValue(plistPath, "CFBundleVersion", bundleVersion);
  replacePlistValue(
    plistPath,
    "NSHumanReadableCopyright",
    "Copyright © 2026 OrbitDesk"
  );
  removePlistValue(plistPath, "CFBundleAlternateNames");
  removePlistValue(plistPath, "CFBundleURLTypes");
  removePlistValue(plistPath, "MDItemKeywords");
  removePlistValue(plistPath, "ElectronAsarIntegrity");
  removePlistValue(plistPath, "TeamIdentifier");

  const executable = path.join(
    appOutput,
    "Contents/MacOS",
    runtime.executableName
  );
  if (!fs.existsSync(executable)) {
    throw new Error(`运行时缺少主可执行文件: ${executable}`);
  }

  run("/usr/bin/codesign", [
    "--force",
    "--deep",
    "--sign",
    "-",
    appOutput
  ]);
}

function buildDmg() {
  removeWithinBuild(dmgStage);
  fs.mkdirSync(dmgStage, { recursive: true });
  fs.cpSync(appOutput, path.join(dmgStage, appName), {
    recursive: true,
    verbatimSymlinks: true
  });
  fs.symlinkSync("/Applications", path.join(dmgStage, "Applications"));
  removeWithinBuild(dmgOutput);
  run("/usr/bin/hdiutil", [
    "create",
    "-volname",
    `OrbitDesk ${buildVersion}`,
    "-srcfolder",
    dmgStage,
    "-ov",
    "-format",
    "UDZO",
    dmgOutput
  ]);
  removeWithinBuild(dmgStage);
}

function digestFile(filePath) {
  return crypto
    .createHash("sha256")
    .update(fs.readFileSync(filePath))
    .digest("hex");
}

fs.mkdirSync(buildRoot, { recursive: true });
removeWithinBuild(stageRoot);
prepareAsarStage();
writeAsar(stageRoot, asarOutput);
removeWithinBuild(stageRoot);

const runtime = findElectronRuntime();
assembleApplication(runtime);
buildDmg();

const result = {
  runtime: runtime.path,
  runtimeExecutable: runtime.executableName,
  asar: asarOutput,
  application: appOutput,
  dmg: dmgOutput,
  sha256: {
    asar: digestFile(asarOutput),
    dmg: digestFile(dmgOutput)
  }
};

console.log(JSON.stringify(result, null, 2));
