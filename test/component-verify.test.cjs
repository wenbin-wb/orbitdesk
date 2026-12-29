const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

function loadComponentsModule() {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "components.js"),
    "utf8"
  );
  const context = {
    window: {
      OrbitIcons: { get: () => "" }
    },
    document: {},
    console,
    setTimeout,
    clearTimeout,
    Intl,
    URL
  };
  context.window.window = context.window;
  context.window.document = context.document;
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "components.js" });
  return context.window.OrbitComponents;
}

test("component version comparison and update computation are deterministic", () => {
  const components = loadComponentsModule();
  assert.equal(components.compareVersions("1.2.0", "1.10.0"), -1);
  assert.equal(components.compareVersions("2.0.0", "1.9.9"), 1);
  assert.equal(components.compareVersions("1.2.3", "v1.2.3"), 0);
  assert.equal(components.compareVersions("1.2.3-beta.1", "1.2.3"), 0);

  const updates = components.computeComponentUpdates(
    [
      { key: "browser", installed: true, version: "1.0.0" },
      { key: "web", installed: true, version: "2.0.0" },
      { key: "gs", installed: false, version: "" }
    ],
    [
      { key: "browser", name: "Browser", version: "1.2.0" },
      { key: "web", name: "Web", version: "2.0.0" },
      { key: "gs", name: "GS", version: "1.0.0" }
    ]
  );
  assert.deepEqual(JSON.parse(JSON.stringify(updates)), [{
    key: "browser",
    name: "Browser",
    installedVersion: "1.0.0",
    availableVersion: "1.2.0"
  }]);
});

test("component verification and update check UI/IPC are wired", () => {
  const main = fs.readFileSync(
    path.join(__dirname, "..", "src", "main.cjs"),
    "utf8"
  );
  const preload = fs.readFileSync(
    path.join(__dirname, "..", "src", "preload.cjs"),
    "utf8"
  );
  const renderer = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "components.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "components.css"),
    "utf8"
  );
  assert.match(main, /orbit:components-verify/);
  assert.match(main, /verifyAllInstalled/);
  assert.match(main, /verifyInstalled/);
  assert.match(preload, /verifyInstalled/);
  assert.match(renderer, /data-component-action="verify-all"/);
  assert.match(renderer, /data-component-action="check-updates"/);
  assert.match(renderer, /data-component-verification/);
  assert.match(renderer, /data-component-updates/);
  assert.match(renderer, /data-component-action="install-updates"/);
  assert.match(renderer, /computeComponentUpdates/);
  assert.match(css, /\.component-verify-panel/);
  assert.match(css, /\.component-update-panel/);
  assert.match(css, /\.component-verify-row/);
});
