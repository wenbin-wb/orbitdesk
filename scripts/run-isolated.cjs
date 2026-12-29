const fs = require("node:fs");
const path = require("node:path");
const { spawn } = require("node:child_process");

const projectRoot = path.resolve(__dirname, "..");
const builtExecutable = process.platform === "darwin"
  ? [
      path.join(projectRoot, "build/OrbitDesk.app/Contents/MacOS/OrbitDesk"),
      path.join(projectRoot, "build/OrbitDesk.app/Contents/MacOS/Electron")
    ].find((candidate) => fs.existsSync(candidate))
  : path.join(
      projectRoot,
      `build/OrbitDesk-${process.platform}-${process.arch}`,
      process.platform === "win32" ? "OrbitDesk.exe" : "OrbitDesk"
    );
const localElectron = process.platform === "darwin"
  ? path.join(projectRoot, "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron")
  : path.join(
      projectRoot,
      "node_modules/electron/dist",
      process.platform === "win32" ? "electron.exe" : "electron"
    );

let command;
let args;
if (builtExecutable && fs.existsSync(builtExecutable)) {
  command = builtExecutable;
  args = [];
} else {
  const runtimeCandidates = [
    process.env.ORBITDESK_ELECTRON_BIN,
    localElectron
  ].filter(Boolean);
  const runtime = runtimeCandidates.find((candidate) => fs.existsSync(candidate));
  if (!runtime) {
    throw new Error("未找到 Electron 运行时；请先执行 npm install 或 npm run build:app");
  }
  command = runtime;
  args = [projectRoot];
}

const stamp = new Date().toISOString().replace(/[:.]/g, "-");
const runtimeRoot = path.join(projectRoot, ".runtime", `isolated-${stamp}`);
const home = path.join(runtimeRoot, "home");
const temp = path.join(runtimeRoot, "tmp");
const userData = path.join(runtimeRoot, "user-data");
for (const directory of [home, temp, userData]) {
  fs.mkdirSync(directory, { recursive: true });
}

const child = spawn(command, [
  ...args,
  `--user-data-dir=${userData}`,
  "--proxy-server=http://127.0.0.1:9",
  "--proxy-bypass-list=127.0.0.1;localhost",
  "--host-resolver-rules=MAP * 0.0.0.0, EXCLUDE localhost",
  "--disable-background-networking",
  "--disable-component-update",
  "--disable-domain-reliability",
  "--disable-sync",
  "--no-first-run",
  "--no-default-browser-check"
], {
  env: {
    ...process.env,
    HOME: home,
    TMPDIR: temp,
    ORBITDESK_DEBUG: process.env.ORBITDESK_DEBUG || "0"
  },
  stdio: "inherit"
});

console.log(`OrbitDesk runtime: ${runtimeRoot}`);
child.on("exit", (code, signal) => {
  if (signal) process.kill(process.pid, signal);
  else process.exit(code ?? 0);
});
