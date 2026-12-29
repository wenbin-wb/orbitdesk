const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const projectRoot = path.join(__dirname, "..");
const migrationScript = fs.readFileSync(
  path.join(projectRoot, "src", "renderer", "storage-migrate.js"),
  "utf8"
);

function runMigrationScript(consume, initial = {}) {
  const data = new Map(Object.entries(initial));
  let consumeCalls = 0;
  const localStorage = {
    get length() {
      return data.size;
    },
    setItem(key, value) {
      data.set(String(key), String(value));
    },
    getItem(key) {
      return data.has(String(key)) ? data.get(String(key)) : null;
    },
    key(index) {
      return [...data.keys()][index] ?? null;
    }
  };
  const context = {
    window: {
      localStorage,
      __orbitdeskConsumeLegacyStorage: () => {
        consumeCalls += 1;
        return typeof consume === "function" ? consume() : consume;
      }
    }
  };
  vm.createContext(context);
  vm.runInContext(migrationScript, context, {
    filename: "storage-migrate.js"
  });
  return { data, consumeCalls };
}

test("renderer origin migration copies only OrbitDesk storage keys and skips oversized values", () => {
  const { data, consumeCalls } = runMigrationScript({
    "orbitdesk:desktop:prefs:v1": "{\"wallpaper\":\"dusk\"}",
    "orbitdesk:desktop:tabs:v1": "[\"node-a\"]",
    "other:key": "ignored",
    "orbitdesk:huge": "x".repeat(4_500_001)
  });
  assert.equal(consumeCalls, 1);
  assert.deepEqual(
    Object.fromEntries(data),
    {
      "orbitdesk:desktop:prefs:v1": "{\"wallpaper\":\"dusk\"}",
      "orbitdesk:desktop:tabs:v1": "[\"node-a\"]"
    }
  );
});

test("renderer origin migration never overwrites an already populated new origin", () => {
  const { data, consumeCalls } = runMigrationScript(
    {
      "orbitdesk:desktop:prefs:v1": "legacy"
    },
    {
      "orbitdesk:desktop:prefs:v1": "current"
    }
  );
  assert.equal(consumeCalls, 1);
  assert.equal(data.get("orbitdesk:desktop:prefs:v1"), "current");
});

test("custom renderer origin and one-shot legacy storage bridge are wired safely", () => {
  const main = fs.readFileSync(
    path.join(projectRoot, "src", "main.cjs"),
    "utf8"
  );
  const preload = fs.readFileSync(
    path.join(projectRoot, "src", "preload.cjs"),
    "utf8"
  );
  const indexHtml = fs.readFileSync(
    path.join(projectRoot, "src", "renderer", "index.html"),
    "utf8"
  );
  assert.match(main, /protocol\.registerSchemesAsPrivileged/);
  assert.match(main, /protocol\.handle\(RENDERER_SCHEME/);
  assert.match(main, /captureLegacyFileStorage/);
  assert.match(main, /legacy-storage\.html/);
  assert.match(main, /orbit:legacy-storage-get/);
  assert.match(main, /pendingLegacyStorage = null/);
  assert.match(preload, /__orbitdeskConsumeLegacyStorage/);
  assert.match(preload, /ipcRenderer\.sendSync\("orbit:legacy-storage-get"\)/);
  assert.match(
    indexHtml,
    /storage-migrate\.js[\s\S]*icons\.js[\s\S]*api\.js[\s\S]*desktop\.js/
  );
});
