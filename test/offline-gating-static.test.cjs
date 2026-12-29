const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const root = path.join(__dirname, "..");
const read = (relativePath) => fs.readFileSync(path.join(root, relativePath), "utf8");

test("offline nodes cannot enter remote desktop, terminal, browser or console", () => {
  const app = read("src/renderer/app.js");
  const desktop = read("src/renderer/desktop.js");
  const styles = read("src/renderer/styles.css");
  assert.match(app, /function machineRemoteReady/);
  assert.match(app, /function requireMachineRemote/);
  assert.match(app, /function machineRemoteBlockedMessage/);
  assert.match(app, /if \(!requireMachineRemote\(\s*machine,/);
  assert.match(app, /requireMachineRemote\(machine, l\("打开服务器浏览器"/);
  assert.match(app, /requireMachineRemote\(machine, l\("使用本机 Chrome"/);
  assert.match(app, /requireMachineRemote\(machine, l\("打开端口映射"/);
  assert.match(app, /requireMachineRemote\(machine, l\("打开远程命令面板"/);
  assert.match(app, /const remoteDisabled = remoteReady \? "" : `disabled aria-disabled="true"`/);
  assert.match(app, /server-launch-offline/);
  assert.match(app, /const remoteReady = machineDisplayState\(node\) === "online"/);
  assert.match(app, /请选择至少一台在线节点/);
  assert.match(styles, /\.server-launch-offline\s*\{/);
  assert.match(styles, /\.machine-option\.is-offline\s*\{/);
  assert.match(desktop, /function desktopMachineOnline/);
  assert.match(desktop, /const REMOTE_DESKTOP_APPS/);
  assert.match(desktop, /if \(REMOTE_DESKTOP_APPS\.has\(appId\) && !desktopMachineOnline\(\)\)/);
  assert.match(desktop, /if \(!desktopMachineOnline\(machine\)\) return false/);
  assert.match(desktop, /function switchDesktopMachine/);
  assert.match(desktop, /is-offline/);
});
