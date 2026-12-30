const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const source = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "port-forwards.js"),
  "utf8"
);

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function loadModule(options = {}) {
  const window = {
    OrbitIcons: { get: () => "" },
    OrbitApi: {
      async multiPost() {
        return {};
      }
    },
    orbit: {
      tunnels: {
        list: options.list || (async () => []),
        async start() {
          return { ok: true };
        },
        async stop() {
          return { ok: true };
        }
      }
    }
  };
  const context = {
    window,
    document: { documentElement: { lang: "zh-CN" } },
    navigator: {},
    setInterval,
    clearInterval,
    setTimeout,
    clearTimeout,
    console
  };
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "port-forwards.js" });
  return window.OrbitPortForwards;
}

test("runtime snapshots only mark running forwards as active", () => {
  const module = loadModule();
  module.applyRuntimeSnapshot([
    { id: "forward:running", status: "running" },
    { id: "forward:starting", status: "starting" },
    { id: "forward:failed", status: "error", error: "remote port forwarding failed" }
  ]);
  const base = { localPort: 18080, remoteHost: "127.0.0.1", remotePort: 80 };
  assert.equal(module.isRunning({ ...base, id: "running" }), true);
  assert.equal(module.isRunning({ ...base, id: "starting" }), false);
  assert.equal(module.isRunning({ ...base, id: "failed" }), false);
  assert.equal(module.tunnelRuntimeStatus({ ...base, id: "starting" }), "starting");
  assert.equal(module.tunnelRuntimeStatus({ ...base, id: "failed" }), "error");
  assert.equal(
    module.state.runtime.get("forward:failed").error,
    "remote port forwarding failed"
  );
});

test("failed runtime tunnel renders as failed and never as running", async () => {
  const module = loadModule({
    list: async () => [{
      id: "forward:broken",
      status: "error",
      error: "remote port forwarding failed"
    }]
  });
  const root = { innerHTML: "", onclick: null, oninput: null, onsubmit: null };
  const api = {
    async multiPost(route) {
      if (route === "/tunnel/list") {
        return {
          list: [{
            id: "broken",
            machineId: "machine-a",
            name: "Broken forward",
            localPort: 18082,
            remoteHost: "127.0.0.1",
            remotePort: 8080,
            running: true
          }]
        };
      }
      return {};
    }
  };
  module.mount(root, { id: "machine-a", name: "A" }, { api });
  await new Promise((resolve) => setImmediate(resolve));
  assert.match(root.innerHTML, /启动失败/);
  assert.match(root.innerHTML, /remote port forwarding failed/);
  assert.equal(module.state.active.size, 0);
  assert.equal(module.state.tunnels[0].running, false);
  module.close();
});

test("slow refresh responses cannot overwrite a newly opened machine modal", async () => {
  const module = loadModule();
  const requests = [];
  const root = {
    innerHTML: "",
    onclick: null,
    oninput: null,
    onsubmit: null
  };
  const api = {
    multiPost(route, body) {
      if (route === "/tunnel/list") {
        const request = deferred();
        request.machineId = body.machineId;
        requests.push(request);
        return request.promise;
      }
      return Promise.resolve({});
    }
  };
  // Replace the module's API hook via mount arguments.
  module.mount(root, { id: "machine-a", name: "A" }, { api });
  module.mount(root, { id: "machine-b", name: "B" }, { api });
  assert.ok(module.state.pollTimer, "polling should start while mounted");
  assert.equal(requests.length, 2);
  const requestA = requests.find((request) => request.machineId === "machine-a");
  const requestB = requests.find((request) => request.machineId === "machine-b");
  requestB.resolve({
    list: [{
      id: "tunnel-b",
      machineId: "machine-b",
      name: "B tunnel",
      localPort: 18080,
      remoteHost: "127.0.0.1",
      remotePort: 3000,
      running: false
    }]
  });
  await new Promise((resolve) => setImmediate(resolve));
  requestA.resolve({
    list: [{
      id: "tunnel-a",
      machineId: "machine-a",
      name: "A tunnel",
      localPort: 18081,
      remoteHost: "127.0.0.1",
      remotePort: 3001,
      running: false
    }]
  });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(module.state.machine.id, "machine-b");
  assert.equal(module.state.tunnels.length, 1);
  assert.equal(module.state.tunnels[0].id, "tunnel-b");
  module.close();
  assert.equal(module.state.pollTimer, null);
});

test("global busy and starting states disable every row while only the active row shows progress", async () => {
  const module = loadModule({
    list: async () => [{
      id: "forward:starting",
      status: "starting"
    }]
  });
  const root = {
    innerHTML: "",
    onclick: null,
    oninput: null,
    onsubmit: null
  };
  const api = {
    async multiPost(route) {
      if (route === "/tunnel/list") {
        return {
          list: [
            {
              id: "idle",
              machineId: "machine-a",
              name: "Idle forward",
              localPort: 18080,
              remoteHost: "127.0.0.1",
              remotePort: 3000,
              running: false
            },
            {
              id: "starting",
              machineId: "machine-a",
              name: "Starting forward",
              localPort: 18081,
              remoteHost: "127.0.0.1",
              remotePort: 3001,
              running: false
            }
          ]
        };
      }
      return {};
    }
  };
  module.mount(root, { id: "machine-a", name: "A" }, { api });
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));

  const rows = root.innerHTML
    .split("<article")
    .filter((part) => part.includes("data-tunnel-id="));
  assert.equal(rows.length, 2);
  const idleRow = rows.find((row) => row.includes("Idle forward"));
  const startingRow = rows.find((row) => row.includes("Starting forward"));
  assert.ok(idleRow && startingRow);
  assert.match(idleRow, /data-tunnel-action="start"[^>]*disabled/);
  assert.match(startingRow, /data-tunnel-action="start"[^>]*disabled/);
  assert.doesNotMatch(idleRow, /data-tunnel-action="copy"[^>]*disabled/);
  assert.match(startingRow, /data-tunnel-action="delete"[^>]*disabled/);
  assert.doesNotMatch(idleRow, /处理中…/);
  assert.match(startingRow, /处理中…/);
  assert.match(root.innerHTML, /data-port-forward-form[\s\S]*port-forward-create[^>]*disabled/);
  module.close();
});
