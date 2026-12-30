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
    throw new Error(`${path.basename(command)} 执行失败 (${result.status ?? result.signal ?? "unknown"})`);
  }
}

function numericMsiVersion(value) {
  const match = String(value || "").trim().replace(/^v/i, "").match(/^(\d+)\.(\d+)\.(\d+)(?:-([A-Za-z0-9.-]+))?/);
  if (!match) throw new Error(`无法从版本号生成 MSI ProductVersion: ${value}`);
  const major = Number(match[1]);
  const minor = Number(match[2]);
  const patch = Number(match[3]);
  if (major > 255 || minor > 255 || patch > 65535) {
    throw new Error(`MSI ProductVersion 超出范围: ${value}`);
  }
  const prereleaseNumber = /(?:^|[.-])(\d+)$/.exec(match[4] || "");
  const build = prereleaseNumber ? Math.min(65535, Number(prereleaseNumber[1])) : 0;
  return `${major}.${minor}.${patch}.${build}`;
}

function findWixBin() {
  const configured = String(process.env.ORBITDESK_WIX_BIN || "").trim();
  const candidates = [
    configured,
    "C:\\Program Files (x86)\\WiX Toolset v3.14\\bin",
    "C:\\Program Files\\WiX Toolset v3.14\\bin",
    "C:\\Program Files (x86)\\WiX Toolset v3.11\\bin",
    "C:\\Program Files\\WiX Toolset v3.11\\bin"
  ].filter(Boolean);
  for (const directory of candidates) {
    if (fs.existsSync(path.join(directory, "candle.exe")) &&
        fs.existsSync(path.join(directory, "light.exe")) &&
        fs.existsSync(path.join(directory, "heat.exe"))) {
      return directory;
    }
  }
  for (const root of [
    process.env["ProgramFiles(x86)"],
    process.env.ProgramFiles
  ].filter(Boolean)) {
    let entries = [];
    try {
      entries = fs.readdirSync(root, { withFileTypes: true });
    } catch {}
    const match = entries
      .filter((entry) => entry.isDirectory() && /^WiX Toolset v3/i.test(entry.name))
      .map((entry) => path.join(root, entry.name, "bin"))
      .find((directory) => fs.existsSync(path.join(directory, "candle.exe")));
    if (match) return match;
  }
  throw new Error("未找到 WiX Toolset v3（candle/light/heat），请安装 WiX 或设置 ORBITDESK_WIX_BIN");
}

function main() {
  if (process.platform !== "win32") {
    throw new Error("Windows MSI 仅支持在 Windows 上构建");
  }
  const arch = argument("arch", "x64");
  if (arch !== "x64") throw new Error(`暂不支持 Windows ${arch} MSI`);
  const appDirectory = path.resolve(argument("app", path.join(buildRoot, "OrbitDesk-win32-x64")));
  const executable = path.join(appDirectory, "OrbitDesk.exe");
  if (!fs.existsSync(executable)) {
    throw new Error(`Windows 应用目录缺少 OrbitDesk.exe: ${appDirectory}`);
  }
  const output = path.resolve(
    argument("output", path.join(buildRoot, `OrbitDesk-${version}-windows-${arch}.msi`))
  );
  const workDirectory = path.join(buildRoot, `wix-${version}-${arch}`);
  fs.rmSync(workDirectory, { recursive: true, force: true });
  fs.mkdirSync(workDirectory, { recursive: true });
  const filesWxs = path.join(workDirectory, "OrbitDeskFiles.wxs");
  const mainWixobj = path.join(workDirectory, "main.wixobj");
  const filesWixobj = path.join(workDirectory, "files.wixobj");
  const wixBin = findWixBin();
  const heat = path.join(wixBin, "heat.exe");
  const candle = path.join(wixBin, "candle.exe");
  const light = path.join(wixBin, "light.exe");
  const msiVersion = numericMsiVersion(version);

  run(heat, [
    "dir",
    appDirectory,
    "-nologo",
    "-cg",
    "OrbitDeskFiles",
    "-dr",
    "INSTALLFOLDER",
    "-srd",
    "-sreg",
    "-scom",
    "-gg",
    "-var",
    "var.SourceDir",
    "-out",
    filesWxs
  ]);
  run(candle, [
    "-nologo",
    "-arch",
    "x64",
    `-dMsiVersion=${msiVersion}`,
    "-out",
    mainWixobj,
    path.join(__dirname, "windows-msi.wxs")
  ]);
  run(candle, [
    "-nologo",
    "-arch",
    "x64",
    `-dSourceDir=${appDirectory}`,
    "-out",
    filesWixobj,
    filesWxs
  ]);
  fs.rmSync(output, { force: true });
  run(light, [
    "-nologo",
    "-ext",
    "WixUIExtension",
    "-cultures:en-us",
    "-sice:ICE38",
    "-sice:ICE61",
    "-sice:ICE64",
    "-sice:ICE91",
    "-out",
    output,
    mainWixobj,
    filesWixobj
  ]);
  if (!fs.existsSync(output)) {
    throw new Error(`Windows MSI 未生成: ${output}`);
  }
  console.log(JSON.stringify({ platform: "win32", arch, output }, null, 2));
}

if (require.main === module) {
  try {
    main();
  } catch (error) {
    console.error(error?.stack || error);
    process.exit(1);
  }
}

module.exports = { numericMsiVersion, findWixBin };
