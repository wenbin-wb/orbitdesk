const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

function read(relativePath) {
  return fs.readFileSync(path.join(__dirname, "..", relativePath), "utf8");
}

test("container terminal wiring validates ids and opens an interactive docker exec PTY", () => {
  const main = read("src/main.cjs");
  const preload = read("src/preload.cjs");
  const desktopSystem = read("src/renderer/desktop-system.js");
  const desktop = read("src/renderer/desktop.js");

  assert.match(main, /payload\.containerId/);
  assert.match(main, /\^\[A-Za-z0-9\]\[A-Za-z0-9_\.-\]\{0,127\}\$/);
  assert.match(main, /docker exec -it/);
  assert.match(main, /remoteCommand/);
  assert.match(preload, /containerId: options\?\.containerId/);
  assert.match(preload, /options = \{\}/);
  assert.match(desktop, /options\.containerId \? \{ containerId: options\.containerId \} : undefined/);
  assert.match(desktop, /openContainerTerminal/);
  assert.match(desktop, /containerName/);
  assert.match(desktopSystem, /data-od-container-terminal/);
  assert.match(desktopSystem, /openContainerTerminal/);
  assert.match(desktopSystem, /当前环境无法打开容器终端/);
});
