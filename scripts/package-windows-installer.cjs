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

function numericFileVersion(value) {
  const match = String(value || "").trim().replace(/^v/i, "").match(/^(\d+)\.(\d+)\.(\d+)/);
  if (!match) throw new Error(`无法从版本号生成 Windows 文件版本: ${value}`);
  return `${Number(match[1])}.${Number(match[2])}.${Number(match[3])}.0`;
}

function findMakensis() {
  const configured = String(process.env.ORBITDESK_MAKENSIS || "").trim();
  const candidates = [
    configured,
    "C:\\Program Files (x86)\\NSIS\\makensis.exe",
    "C:\\Program Files\\NSIS\\makensis.exe",
    process.platform === "win32" ? "makensis.exe" : "makensis"
  ].filter(Boolean);
  for (const candidate of candidates) {
    if (candidate.includes(path.sep) || /^[A-Za-z]:[\\/]/.test(candidate)) {
      if (fs.existsSync(candidate)) return candidate;
      continue;
    }
    const where = spawnSync(
      process.platform === "win32" ? "where" : "which",
      [candidate],
      { encoding: "utf8" }
    );
    const found = String(where.stdout || "").split(/\r?\n/).map((line) => line.trim()).find(Boolean);
    if (where.status === 0 && found) return found;
  }
  throw new Error("未找到 NSIS makensis，请安装 NSIS 或设置 ORBITDESK_MAKENSIS");
}

function main() {
  if (process.platform !== "win32") {
    throw new Error("Windows 安装包仅支持在 Windows 上构建");
  }
  const arch = argument("arch", "x64");
  if (arch !== "x64") throw new Error(`暂不支持 Windows ${arch} 安装包`);
  const appDirectory = path.resolve(argument("app", path.join(buildRoot, "OrbitDesk-win32-x64")));
  const executable = path.join(appDirectory, "OrbitDesk.exe");
  if (!fs.existsSync(executable)) {
    throw new Error(`Windows 应用目录缺少 OrbitDesk.exe: ${appDirectory}`);
  }
  const output = path.resolve(
    argument("output", path.join(buildRoot, `OrbitDesk-${version}-windows-${arch}-setup.exe`))
  );
  const script = path.join(__dirname, "windows-installer.nsi");
  const makensis = findMakensis();
  const result = spawnSync(makensis, [
    `/DAPP_VERSION=${version}`,
    `/DVI_VERSION=${numericFileVersion(version)}`,
    `/DSOURCE_DIR=${appDirectory}`,
    `/DOUTPUT_FILE=${output}`,
    script
  ], { stdio: "inherit" });
  if (result.status !== 0) {
    throw new Error(`makensis 执行失败 (${result.status ?? result.signal ?? "unknown"})`);
  }
  if (!fs.existsSync(output)) {
    throw new Error(`Windows 安装包未生成: ${output}`);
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

module.exports = { numericFileVersion, findMakensis };
