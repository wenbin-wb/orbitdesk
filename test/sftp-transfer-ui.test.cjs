const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const source = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "terminal-files.js"),
  "utf8"
);

function tick() {
  return new Promise((resolve) => setImmediate(resolve));
}

async function waitFor(predicate, attempts = 400) {
  for (let attempt = 0; attempt < attempts; attempt += 1) {
    if (predicate()) return;
    await tick();
  }
  throw new Error("condition was not met");
}

function createRoot() {
  const listeners = new Map();
  return {
    innerHTML: "",
    listeners,
    addEventListener(type, handler) {
      if (!listeners.has(type)) listeners.set(type, handler);
    },
    removeEventListener() {},
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
    contains() {
      return true;
    }
  };
}

function loadModule(api, storage, options = {}) {
  const context = {
    window: {
      OrbitApi: api,
      localStorage: {
        getItem: (key) => storage.get(key) ?? null,
        setItem: (key, value) => storage.set(key, value),
        removeItem: (key) => storage.delete(key)
      }
    },
    document: {
      documentElement: { lang: "zh-CN" },
      getElementById: () => null,
      querySelector: () => null,
      createElement: () => ({ style: {}, select() {}, remove() {} }),
      body: { appendChild() {} }
    },
    navigator: {},
    console,
    setTimeout,
    clearTimeout,
    URL,
    URLSearchParams,
    TextEncoder,
    Intl
  };
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "terminal-files.js" });
  const files = context.window.OrbitTerminalFiles;
  const root = options.root || createRoot();
  files.mount(root, { api, ...(options.hooks || {}) });
  return options.withHarness ? { files, root, context } : files;
}

test("transfer rate limit setting persists and queue passes resume and limit options", async () => {
  const storage = new Map();
  const calls = [];
  let failFirst = true;
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: "/", entries: [] };
      }
      if (route === "/node/files/upload") {
        if (failFirst) {
          failFirst = false;
          return {
            ok: false,
            error: "connection reset",
            resumable: true,
            partialBytes: 4096,
            totalBytes: 10000
          };
        }
        return { ok: true, bytes: 10000, resumedFrom: 4096 };
      }
      return { ok: true };
    }
  };
  const files = loadModule(api, storage);
  const root = createRoot();
  files.mount(root, { api });
  files.reset({ id: "machine-a", name: "Node A" });

  const change = root.listeners.get("change");
  assert.equal(typeof change, "function");
  change({
    target: {
      matches: (selector) => selector === '[data-tf-input="transfer-rate-limit"]',
      value: "2000"
    }
  });
  assert.equal(files.state.transferRateLimitKbps, 2000);
  assert.equal(storage.get("orbitdesk:files:transfer-rate-limit:v1"), "2000");

  await files.enqueueUploads([{
    filePath: "/tmp/big.bin",
    name: "big.bin",
    size: 10000
  }]);
  await waitFor(() => {
    const queue = files.getTransferQueue("machine-a");
    const item = queue?.items?.[0];
    return item?.status === "failed" && item.resumable === true;
  });
  let queue = files.getTransferQueue("machine-a");
  let item = queue.items[0];
  assert.equal(item.error, "connection reset");
  assert.equal(item.transferredBytes, 4096);
  assert.equal(item.resumable, true);
  assert.equal(item.priority, "normal");
  assert.equal(files.normalizeTransferPriority("HIGH"), "high");
  assert.equal(files.normalizeTransferPriority("unexpected"), "normal");
  const changePriority = root.listeners.get("change");
  changePriority({
    target: {
      matches: (selector) => selector === '[data-tf-input="transfer-priority"]',
      dataset: { transferId: item.id },
      value: "high"
    }
  });
  assert.equal(item.priority, "high");
  assert.equal(
    files.getTransferCenterSnapshot().items.find((entry) =>
      entry.id === item.id
    ).priority,
    "high"
  );
  const firstUpload = calls.find((call) => call.route === "/node/files/upload");
  assert.equal(firstUpload.payload.resume, true);
  assert.equal(firstUpload.payload.rateLimitKbps, 2000);

  files.retryTransfer("machine-a", item.id);
  await waitFor(() => {
    const queue = files.getTransferQueue("machine-a");
    return queue?.items?.[0]?.status === "completed";
  });
  queue = files.getTransferQueue("machine-a");
  item = queue.items[0];
  assert.equal(item.resumable, false);
  assert.equal(item.resumedFrom, 4096);
  assert.equal(item.transferredBytes, 10000);
  assert.equal(item.priority, "high");
  assert.equal(files.setTransferPriority(item.id, "low"), false);
  const uploads = calls.filter((call) => call.route === "/node/files/upload");
  assert.equal(uploads.length, 2);
  assert.equal(uploads[1].payload.resume, true);
  assert.equal(uploads[1].payload.rateLimitKbps, 2000);
  assert.equal(
    calls.some((call) => call.route === "/node/files/uploadChunk/begin"),
    false
  );
});

test("unlimited transfer setting omits rateLimitKbps but keeps resume enabled", async () => {
  const storage = new Map();
  const calls = [];
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: "/", entries: [{ name: "x.bin", type: "file", size: 5, path: "/x.bin" }] };
      }
      return { ok: true, bytes: 5 };
    }
  };
  const files = loadModule(api, storage);
  const root = createRoot();
  files.mount(root, { api });
  files.reset({ id: "machine-a", name: "Node A" });

  await files.enqueueUploads([{
    filePath: "/tmp/x.bin",
    name: "x.bin",
    size: 5
  }]);
  await waitFor(() => {
    const queue = files.getTransferQueue("machine-a");
    return queue?.items?.[0]?.status === "failed" ||
      queue?.items?.[0]?.status === "completed";
  });
  const upload = calls.find((call) => call.route === "/node/files/upload");
  assert.ok(upload);
  assert.equal(upload.payload.resume, true);
  assert.equal(Object.prototype.hasOwnProperty.call(upload.payload, "rateLimitKbps"), false);
});

test("transfer UI exposes rate selector and resumable progress labels", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "terminal-files.js"),
    "utf8"
  );
  assert.match(desktop, /data-tf-input="transfer-rate-limit"/);
  assert.match(desktop, /TRANSFER_RATE_OPTIONS/);
  assert.match(desktop, /resumableLabel/);
  assert.match(desktop, /resumedLabel/);
  assert.match(desktop, /orbitdesk:files:transfer-rate-limit:v1/);
  assert.match(desktop, /data-tf-input="transfer-priority"/);
  assert.match(desktop, /normalizeTransferPriority/);
  assert.match(desktop, /setTransferPriority/);
  assert.match(desktop, /data-tf-action="cleanup-transfer-partials"/);
  assert.match(desktop, /name="proxy"/);
  assert.match(desktop, /data-tf-url-proxy/);
});

test("transfer queue selects queued work globally by priority and preserves FIFO within priority", async () => {
  const storage = new Map();
  const uploads = [];
  const api = {
    async multiPost(route, payload) {
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path, entries: [] };
      }
      if (route === "/node/files/upload") {
        return new Promise((resolve) => {
          uploads.push({ payload, resolve });
        });
      }
      if (route === "/node/files/transferPartials") {
        return { ok: true, partials: [] };
      }
      return { ok: true };
    }
  };
  const files = loadModule(api, storage);
  const root = createRoot();
  files.mount(root, { api });
  files.reset({ id: "machine-a", name: "Node A" });

  await files.enqueueUploads([{
    filePath: "/tmp/blocker.bin",
    name: "blocker.bin",
    size: 1
  }]);
  await waitFor(() => uploads.length === 1);
  const blocker = files.getTransferQueue("machine-a").items[0];
  assert.equal(blocker.status, "running");
  assert.equal(files.setTransferPriority(blocker.id, "high"), false);

  await files.enqueueUploads([
    { filePath: "/tmp/a-low.bin", name: "a-low.bin", size: 1 },
    { filePath: "/tmp/a-normal.bin", name: "a-normal.bin", size: 1 },
    { filePath: "/tmp/a-high.bin", name: "a-high.bin", size: 1 }
  ]);
  const queueA = files.getTransferQueue("machine-a");
  const itemA = (name) => queueA.items.find((item) => item.name === name);

  files.reset({ id: "machine-b", name: "Node B" });
  await files.enqueueUploads([
    { filePath: "/tmp/b-high-1.bin", name: "b-high-1.bin", size: 1 },
    { filePath: "/tmp/b-high-2.bin", name: "b-high-2.bin", size: 1 },
    { filePath: "/tmp/b-normal.bin", name: "b-normal.bin", size: 1 },
    { filePath: "/tmp/b-low.bin", name: "b-low.bin", size: 1 }
  ]);
  const queueB = files.getTransferQueue("machine-b");
  const itemB = (name) => queueB.items.find((item) => item.name === name);
  files.setTransferPriority(itemA("a-low.bin").id, "low");
  files.setTransferPriority(itemA("a-high.bin").id, "high");
  files.setTransferPriority(itemB("b-high-1.bin").id, "high");
  files.setTransferPriority(itemB("b-high-2.bin").id, "high");
  files.setTransferPriority(itemB("b-low.bin").id, "low");

  const expectedOrder = [
    "a-high.bin",
    "b-high-1.bin",
    "b-high-2.bin",
    "a-normal.bin",
    "b-normal.bin",
    "a-low.bin",
    "b-low.bin"
  ];
  uploads[0].resolve({ ok: true, bytes: 1 });
  for (let index = 0; index < expectedOrder.length; index += 1) {
    await waitFor(() => uploads.length >= index + 2);
    assert.equal(
      uploads[index + 1].payload.localPath,
      `/tmp/${expectedOrder[index]}`,
      `unexpected transfer order at ${index}`
    );
    uploads[index + 1].resolve({ ok: true, bytes: 1 });
  }
  await waitFor(() =>
    [...queueA.items, ...queueB.items].every((item) =>
      item.status === "completed"
    )
  );
});

test("URL download dialog submits optional proxy only when present", async () => {
  const storage = new Map();
  const calls = [];
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path, entries: [] };
      }
      if (route === "/node/files/downloadUrl") {
        return {
          ok: true,
          fileName: payload.fileName || "file.bin",
          remotePath: "/srv/file.bin",
          bytes: 32
        };
      }
      if (route === "/node/files/transferPartials") {
        return { ok: true, partials: [] };
      }
      return { ok: true };
    }
  };
  const files = loadModule(api, storage);
  const root = createRoot();
  files.mount(root, { api });
  files.reset({ id: "machine-a", name: "Node A" }, { path: "/srv" });
  files.openUrlDownloadDialog();
  assert.equal(files.state.dialog.type, "url");
  assert.equal(files.state.dialog.proxy, "");
  assert.match(root.innerHTML, /name="proxy"/);
  assert.match(root.innerHTML, /data-tf-url-proxy/);
  assert.match(root.innerHTML, /socks5h:\/\/127\.0\.0\.1:1080/);
  assert.match(root.innerHTML, /SSH\/ProxyJump/);

  await files.submitDialog({
    elements: {
      url: { value: "https://example.com/file.bin" },
      value: { value: "file.bin" }
    }
  });
  let download = calls.find((call) => call.route === "/node/files/downloadUrl");
  assert.ok(download, JSON.stringify({ calls, dialog: files.state.dialog, error: files.state.dialogError }));
  assert.equal(
    Object.prototype.hasOwnProperty.call(download.payload, "proxy"),
    false
  );

  files.openUrlDownloadDialog();
  await files.submitDialog({
    elements: {
      url: { value: "https://example.com/proxied.bin" },
      value: { value: "proxied.bin" },
      proxy: { value: " socks5h://127.0.0.1:1080 " }
    }
  });
  download = calls.filter((call) =>
    call.route === "/node/files/downloadUrl"
  ).at(-1);
  assert.equal(download.payload.proxy, "socks5h://127.0.0.1:1080");
  assert.equal(download.payload.fileName, "proxied.bin");
});

test("transfer panel lists failed partials and confirms cleanup of expired entries", async () => {
  const storage = new Map();
  const calls = [];
  let cleaned = false;
  let allowConfirm = false;
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path, entries: [] };
      }
      if (route === "/node/files/transferPartials") {
        if (payload.action === "cleanup") {
          cleaned = true;
          return {
            ok: true,
            action: "cleanup",
            removed: 1,
            failed: 0,
            remaining: 1,
            totalRemaining: 1,
            machineId: payload.id
          };
        }
        return {
          ok: true,
          action: "list",
          partials: cleaned
            ? [{
                id: "partial-2",
                kind: "upload",
                name: "fresh.bin",
                size: 20,
                createdAt: Date.now(),
                updatedAt: Date.now(),
                expired: false,
                attempts: 0,
                retryable: true
              }]
            : [
                {
                  id: "partial-1",
                  kind: "download",
                  name: "expired.bin",
                  size: 10,
                  createdAt: Date.now() - 1000,
                  updatedAt: Date.now() - 1000,
                  expired: true,
                  attempts: 0,
                  retryable: true
                },
                {
                  id: "partial-2",
                  kind: "upload",
                  name: "fresh.bin",
                  size: 20,
                  createdAt: Date.now(),
                  updatedAt: Date.now(),
                  expired: false,
                  attempts: 0,
                  retryable: true
                }
              ]
        };
      }
      return { ok: true };
    }
  };
  const { files, root } = loadModule(api, storage, {
    withHarness: true,
    hooks: { confirm: () => allowConfirm }
  });
  files.show({ id: "machine-a", name: "Node A", ip: "192.0.2.9" });
  await waitFor(() =>
    files.state.transferPartials.length === 2 &&
    files.state.transferPartialsLoading === false
  );
  assert.match(root.innerHTML, /data-tf-action="cleanup-transfer-partials"/);
  assert.match(root.innerHTML, /2 个失败分片/);
  const listCall = calls.find((call) =>
    call.route === "/node/files/transferPartials" &&
    call.payload.action === "list"
  );
  assert.deepEqual({ ...listCall.payload }, {
    id: "machine-a",
    action: "list"
  });

  const button = {
    dataset: { tfAction: "cleanup-transfer-partials" },
    closest(selector) {
      return selector === "[data-tf-action]" ? button : null;
    }
  };
  const click = root.listeners.get("click");
  click({ target: button, preventDefault() {} });
  await tick();
  assert.equal(
    calls.some((call) =>
      call.route === "/node/files/transferPartials" &&
      call.payload.action === "cleanup"
    ),
    false
  );

  allowConfirm = true;
  click({ target: button, preventDefault() {} });
  await waitFor(() =>
    files.state.transferPartials.length === 1 &&
    files.state.transferPartialsLoading === false
  );
  const cleanupCall = calls.find((call) =>
    call.route === "/node/files/transferPartials" &&
    call.payload.action === "cleanup"
  );
  assert.ok(cleanupCall);
  assert.deepEqual({ ...cleanupCall.payload }, {
    id: "machine-a",
    action: "cleanup",
    confirm: true
  });
  assert.match(root.innerHTML, /1 个失败分片/);
  assert.equal(
    calls.filter((call) =>
      call.route === "/node/files/transferPartials" &&
      call.payload.action === "list"
    ).length >= 2,
    true
  );
});

test("transfer priority reorders queued work and is retained in transfer snapshots", async () => {
  const storage = new Map();
  const calls = [];
  let resolveBlocker;
  const blocker = new Promise((resolve) => {
    resolveBlocker = resolve;
  });
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: "/", entries: [] };
      }
      if (route === "/node/files/upload") {
        if (String(payload.localPath).endsWith("/blocker.bin")) {
          return blocker;
        }
        return { ok: true, bytes: 10 };
      }
      return { ok: true };
    }
  };
  const files = loadModule(api, storage);
  const root = createRoot();
  files.mount(root, { api });
  files.reset({ id: "machine-a", name: "Node A" });

  await files.enqueueUploads([{
    filePath: "/tmp/blocker.bin",
    name: "blocker.bin",
    size: 10
  }]);
  await waitFor(() => calls.some((call) =>
    call.route === "/node/files/upload" &&
    call.payload.localPath === "/tmp/blocker.bin"
  ));

  for (const name of ["low.bin", "normal.bin", "high.bin"]) {
    await files.enqueueUploads([{
      filePath: `/tmp/${name}`,
      name,
      size: 10
    }]);
  }
  const queue = files.getTransferQueue("machine-a");
  const byName = (name) => queue.items.find((item) => item.name === name);
  files.setTransferPriority(byName("low.bin").id, "low");
  files.setTransferPriority(byName("normal.bin").id, "normal");
  files.setTransferPriority(byName("high.bin").id, "high");
  assert.equal(files.normalizeTransferPriority("HIGH"), "high");
  assert.equal(files.normalizeTransferPriority("invalid"), "normal");

  const pendingSnapshot = files.getTransferCenterSnapshot();
  const highSnapshot = pendingSnapshot.items.find((item) => item.name === "high.bin");
  assert.equal(highSnapshot.priority, "high");

  resolveBlocker({ ok: true, bytes: 10 });
  await waitFor(() => queue.items.every((item) => item.status === "completed"));
  const order = calls
    .filter((call) => call.route === "/node/files/upload")
    .map((call) => call.payload.localPath.split("/").pop());
  assert.deepEqual(order, [
    "blocker.bin",
    "high.bin",
    "normal.bin",
    "low.bin"
  ]);
  const finalSnapshot = files.getTransferCenterSnapshot();
  assert.equal(
    finalSnapshot.items.find((item) => item.name === "low.bin").priority,
    "low"
  );
  assert.equal(
    finalSnapshot.items.find((item) => item.name === "high.bin").priority,
    "high"
  );
});

test("transfer UI exposes priority, URL proxy and failed partial cleanup controls", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "terminal-files.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "terminal-files.css"),
    "utf8"
  );
  assert.match(desktop, /data-tf-input="transfer-priority"/);
  assert.match(desktop, /TRANSFER_PRIORITIES/);
  assert.match(desktop, /data-tf-url-proxy/);
  assert.match(desktop, /name="proxy"/);
  assert.match(desktop, /proxy: dialog\.proxy/);
  assert.match(desktop, /\/node\/files\/transferPartials/);
  assert.match(desktop, /cleanup-transfer-partials/);
  assert.match(desktop, /清理过期分片/);
  assert.match(css, /\.tfiles-priority-select\s*\{/);
  assert.match(css, /\.tfiles-transfer-partials\s*\{/);
});
