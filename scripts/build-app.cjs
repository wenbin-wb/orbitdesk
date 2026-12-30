const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const { execFileSync, spawnSync } = require("node:child_process");

const projectRoot = path.resolve(__dirname, "..");
function argument(name, fallback) {
  const prefix = `--${name}=`;
  const match = process.argv.slice(2).find((value) => value.startsWith(prefix));
  return match ? match.slice(prefix.length) : fallback;
}
const requestedArch = argument("arch", process.arch);
if (process.platform !== "darwin") {
  const target = process.platform === "win32" ? "win32" : "linux";
  const result = spawnSync(process.execPath, [
    path.join(__dirname, "package-app.cjs"),
    `--platform=${target}`,
    `--arch=${requestedArch}`
  ], { stdio: "inherit" });
  process.exit(result.status ?? 1);
}
if (!["arm64", "x64"].includes(requestedArch)) {
  console.error(`不支持的 macOS 架构: ${requestedArch}`);
  process.exit(1);
}
const buildRoot = path.join(projectRoot, "build");
const packageVersion = JSON.parse(
  fs.readFileSync(path.join(projectRoot, "package.json"), "utf8")
).version;
const buildVersion = String(process.env.ORBITDESK_VERSION || packageVersion).trim();
const bundleVersion = `${buildVersion.split("-")[0].replace(/[^0-9.]/g, "")}.1`;
const signingIdentity = String(
  process.env.ORBITDESK_MAC_SIGN_IDENTITY || ""
).trim() || "-";
const stageRoot = path.join(buildRoot, "asar-stage");
const asarOutput = path.join(buildRoot, "app.asar");
const dmgStage = path.join(buildRoot, `dmg-stage-${requestedArch}`);
const appName = "OrbitDesk.app";
const appOutput = path.join(buildRoot, `OrbitDesk-${requestedArch}.app`);
const dmgOutput = path.join(
  buildRoot,
  `OrbitDesk-${buildVersion}-macos-${requestedArch}.dmg`
);
let asarRawHeader = null;

function removeWithinBuild(target) {
  const resolved = path.resolve(target);
  if (!resolved.startsWith(`${buildRoot}${path.sep}`)) {
    throw new Error(`拒绝清理构建目录之外的路径: ${resolved}`);
  }
  fs.rmSync(resolved, { recursive: true, force: true });
}

function describeRuntime(candidate) {
  if (!candidate) return null;
  const executable = path.join(candidate, "Contents/MacOS/OrbitDesk");
  const fallbackExecutable = path.join(candidate, "Contents/MacOS/Electron");
  const framework = path.join(
    candidate,
    "Contents/Frameworks/Electron Framework.framework"
  );
  if (!fs.existsSync(framework) ||
      (!fs.existsSync(executable) && !fs.existsSync(fallbackExecutable))) {
    return null;
  }
  return {
    path: candidate,
    executableName: fs.existsSync(executable) ? "OrbitDesk" : "Electron"
  };
}

async function ensureElectronRuntime(targetArch) {
  const envRuntime = String(process.env.ORBITDESK_ELECTRON_APP || "").trim();
  if (envRuntime) {
    const described = describeRuntime(envRuntime);
    if (!described) {
      throw new Error(`ORBITDESK_ELECTRON_APP 不是有效的 Electron 运行时: ${envRuntime}`);
    }
    return described;
  }
  const localRuntime = path.join(
    projectRoot,
    "node_modules/electron/dist/Electron.app"
  );
  if (targetArch === process.arch) {
    const describedLocal = describeRuntime(localRuntime);
    if (describedLocal) return describedLocal;
  }
  const electronVersion = JSON.parse(
    fs.readFileSync(
      path.join(projectRoot, "node_modules/electron/package.json"),
      "utf8"
    )
  ).version;
  const cacheDir = path.join(
    buildRoot,
    ".electron-runtime",
    `electron-v${electronVersion}-darwin-${targetArch}`
  );
  const cachedApp = path.join(cacheDir, "Electron.app");
  const describedCached = describeRuntime(cachedApp);
  if (describedCached) return describedCached;

  fs.mkdirSync(cacheDir, { recursive: true });
  const { downloadArtifact } = require("@electron/get");
  const zipPath = await downloadArtifact({
    version: electronVersion,
    artifactName: "electron",
    platform: "darwin",
    arch: targetArch
  });
  const extractDir = path.join(cacheDir, `extract-${Date.now()}`);
  fs.mkdirSync(extractDir, { recursive: true });
  try {
    run("/usr/bin/ditto", ["-x", "-k", zipPath, extractDir]);
    const extractedApp = path.join(extractDir, "Electron.app");
    const describedExtracted = describeRuntime(extractedApp);
    if (!describedExtracted) {
      throw new Error(`下载的 Electron 运行时不完整 (${targetArch})`);
    }
    fs.rmSync(cachedApp, { recursive: true, force: true });
    fs.renameSync(extractedApp, cachedApp);
  } finally {
    fs.rmSync(extractDir, { recursive: true, force: true });
  }
  const described = describeRuntime(cachedApp);
  if (!described) {
    throw new Error(`Electron 运行时缓存不可用 (${targetArch})`);
  }
  return described;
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
  return Buffer.concat([prefix.subarray(8), alignedHeader]);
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
  const packageJson = JSON.parse(
    fs.readFileSync(path.join(projectRoot, "package.json"), "utf8")
  );
  packageJson.version = buildVersion;
  fs.writeFileSync(
    path.join(stageRoot, "package.json"),
    `${JSON.stringify(packageJson, null, 2)}\n`
  );
  fs.cpSync(path.join(projectRoot, "src"), path.join(stageRoot, "src"), {
    recursive: true,
    filter(source) {
      const name = path.basename(source);
      return name !== "__pycache__" && !name.endsWith(".pyc");
    }
  });
  fs.cpSync(path.join(projectRoot, "assets"), path.join(stageRoot, "assets"), {
    recursive: true
  });
  fs.cpSync(path.join(projectRoot, "catalog"), path.join(stageRoot, "catalog"), {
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
  const asarIntegrityHash = crypto
    .createHash("sha256")
    .update(asarRawHeader || Buffer.alloc(0))
    .digest("hex");
  run("/usr/bin/plutil", [
    "-replace",
    "ElectronAsarIntegrity",
    "-json",
    JSON.stringify({
      "Resources/app.asar": {
        algorithm: "SHA256",
        hash: asarIntegrityHash
      }
    }),
    plistPath
  ]);
  removePlistValue(plistPath, "TeamIdentifier");

  const executable = path.join(
    appOutput,
    "Contents/MacOS",
    runtime.executableName
  );
  if (!fs.existsSync(executable)) {
    throw new Error(`运行时缺少主可执行文件: ${executable}`);
  }

  const codesignArgs = ["--force", "--deep", "--sign", signingIdentity];
  if (signingIdentity !== "-") {
    codesignArgs.push("--options", "runtime", "--timestamp");
  }
  codesignArgs.push(appOutput);
  run("/usr/bin/codesign", codesignArgs);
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
    `OrbitDesk ${buildVersion} ${requestedArch}`,
    "-srcfolder",
    dmgStage,
    "-ov",
    "-format",
    "UDZO",
    dmgOutput
  ]);
  if (signingIdentity !== "-") {
    run("/usr/bin/codesign", [
      "--force",
      "--timestamp",
      "--sign",
      signingIdentity,
      dmgOutput
    ]);
  }
  removeWithinBuild(dmgStage);
}

function digestFile(filePath) {
  return crypto
    .createHash("sha256")
    .update(fs.readFileSync(filePath))
    .digest("hex");
}

async function main() {
  fs.mkdirSync(buildRoot, { recursive: true });
  removeWithinBuild(stageRoot);
  prepareAsarStage();
  asarRawHeader = writeAsar(stageRoot, asarOutput);
  removeWithinBuild(stageRoot);

  const runtime = await ensureElectronRuntime(requestedArch);
  assembleApplication(runtime);
  buildDmg();

  const result = {
    arch: requestedArch,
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
}

main().catch((error) => {
  console.error(error?.stack || error);
  process.exit(1);
});
