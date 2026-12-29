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

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

async function waitFor(predicate, attempts = 300) {
  for (let attempt = 0; attempt < attempts; attempt += 1) {
    if (predicate()) return;
    await tick();
  }
  throw new Error("condition was not met");
}

function createRoot() {
  return {
    innerHTML: "",
    addEventListener() {},
    removeEventListener() {},
    querySelector() { return null; },
    querySelectorAll() { return []; },
    contains() { return true; }
  };
}

function loadModule(api) {
  const context = {
    window: { OrbitApi: api },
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
    TextEncoder,
    Intl
  };
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "terminal-files.js" });
  return context.window.OrbitTerminalFiles;
}

test("terminal file tree ignores stale responses after switching machines", async () => {
  const pending = new Map();
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        return new Promise((resolve) => pending.set(payload.id, resolve));
      }
      return Promise.resolve({ ok: true });
    }
  };
  const files = loadModule(api);
  files.mount(createRoot(), { api });

  files.show({ id: "machine-a", name: "A" });
  await tick();
  files.show({ id: "machine-b", name: "B" });
  await tick();

  pending.get("machine-b")({
    ok: true,
    path: "/",
    entries: [{ name: "b.txt", type: "file", size: 1, path: "/b.txt" }]
  });
  await tick();
  pending.get("machine-a")({
    ok: true,
    path: "/",
    entries: [{ name: "a.txt", type: "file", size: 1, path: "/a.txt" }]
  });
  await tick();

  assert.equal(files.state.machineId, "machine-b");
  assert.equal(files.state.entries[0].name, "b.txt");
  assert.equal(files.state.entries.some((entry) => entry.name === "a.txt"), false);
});

test("terminal file tree ignores out-of-order directory responses", async () => {
  const calls = [];
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        return new Promise((resolve) => calls.push({ payload, resolve }));
      }
      return Promise.resolve({ ok: true });
    }
  };
  const files = loadModule(api);
  files.mount(createRoot(), { api });
  files.reset({ id: "machine-a", name: "A" });

  const first = files.listRemote("/alpha");
  const second = files.listRemote("/beta");
  await tick();
  assert.equal(calls.length, 2);
  calls[1].resolve({
    ok: true,
    path: "/beta",
    entries: [{ name: "beta.txt", type: "file", size: 2, path: "/beta/beta.txt" }]
  });
  await tick();
  calls[0].resolve({
    ok: true,
    path: "/alpha",
    entries: [{ name: "alpha.txt", type: "file", size: 1, path: "/alpha/alpha.txt" }]
  });
  await tick();
  await Promise.all([first, second]);

  assert.equal(files.state.currentPath, "/beta");
  assert.equal(files.state.entries[0].name, "beta.txt");
});

test("terminal file tree blocks oversized previews without remote read", async () => {
  const requests = [];
  const api = {
    multiPost(route, payload) {
      requests.push({ route, payload });
      return Promise.resolve({ ok: true });
    }
  };
  const files = loadModule(api);
  files.mount(createRoot(), { api });
  files.reset({ id: "machine-a", name: "A" });

  await files.openPreview({
    path: "/var/big.log",
    name: "big.log",
    type: "file",
    size: 3 * 1024 * 1024
  });
  assert.equal(files.state.preview.tooLarge, true);
  assert.equal(requests.length, 0);
});

test("terminal file tree asks before overwriting a same-name upload", async () => {
  const requests = [];
  const api = {
    async multiPost(route, payload) {
      requests.push({ route, payload });
      if (route === "/node/files/list") {
        return {
          ok: true,
          path: "/",
          entries: [{ name: "app.log", type: "file", size: 12, path: "/app.log" }]
        };
      }
      return { ok: true };
    },
    async pickFile() {
      return {
        canceled: false,
        filePath: "/tmp/app.log",
        name: "app.log"
      };
    }
  };
  const files = loadModule(api);
  files.mount(createRoot(), { api });
  files.reset({ id: "machine-a", name: "A" });
  await files.listRemote("/");

  const pending = files.uploadToCurrent();
  for (let attempt = 0; attempt < 20 && !files.state.dialog; attempt += 1) {
    await tick();
  }
  assert.equal(files.state.dialog?.type, "overwrite");
  assert.equal(files.state.dialog?.remotePath, "/app.log");
  assert.equal(
    requests.some((entry) => entry.route === "/node/files/upload"),
    false
  );
  files.resolveOverwriteDialog("skip");
  await pending;
});

test("desktop file tree moves remote entries to recycle bin and refreshes", async () => {
  const requests = [];
  const remoteEntries = new Map([
    ["/", [{ name: "old.txt", type: "file", size: 12, path: "/old.txt" }]]
  ]);
  const api = {
    async multiPost(route, payload) {
      requests.push({ route, payload });
      if (route === "/node/files/list") {
        const entries = [...(remoteEntries.get(payload.path || "/") || [])];
        return { ok: true, path: payload.path || "/", entries };
      }
      if (route === "/node/files/trash") {
        const current = remoteEntries.get("/") || [];
        remoteEntries.set("/", current.filter((entry) => entry.path !== payload.path));
        return { ok: true, id: "trash-1", originalPath: payload.path };
      }
      return { ok: true };
    }
  };
  const files = loadModule(api);
  const root = createRoot();
  files.mount(root, {
    api,
    trashEnabled: true,
    permissionsEnabled: true
  });
  files.show({ id: "machine-a", name: "A", userName: "ops" });
  await files.listRemote("/");
  assert.equal(files.state.entries[0].name, "old.txt");

  await files.moveToTrash(files.state.entries);
  assert.equal(
    requests.some((entry) =>
      entry.route === "/node/files/trash" && entry.payload.path === "/old.txt"
    ),
    true
  );
  assert.equal(files.state.entries.length, 0);
});

test("file permissions convert symbolic modes to safe octal defaults", () => {
  const files = loadModule({ multiPost: async () => ({ ok: true }) });
  assert.equal(files.permissionsToMode("drwxr-xr-x", true), "755");
  assert.equal(files.permissionsToMode("-rw-r--r--", false), "644");
  assert.equal(files.permissionsToMode("-rwsr-xr-x", false), "4755");
  assert.equal(files.permissionsToMode("drwxrwxrwt", true), "1777");
  assert.equal(files.permissionsToMode("", true), "755");
  assert.equal(files.permissionsToMode("invalid", false), "644");
});

test("multi-file uploads run sequentially and auto-rename conflicts", async () => {
  const uploadCalls = [];
  let active = 0;
  let maxActive = 0;
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        return Promise.resolve({
          ok: true,
          path: payload.path || "/",
          entries: [{ name: "report.txt", type: "file", size: 8, path: "/report.txt" }]
        });
      }
      if (route === "/node/files/upload") {
        active += 1;
        maxActive = Math.max(maxActive, active);
        const pending = deferred();
        uploadCalls.push({ payload, pending });
        return pending.promise.finally(() => {
          active -= 1;
        });
      }
      return Promise.resolve({ ok: true });
    }
  };
  const files = loadModule(api);
  files.mount(createRoot(), { api });
  files.reset({ id: "machine-a", name: "A" });
  await files.listRemote("/");
  files.state.transferPolicy = "rename";

  const queued = await files.enqueueUploads([
    { filePath: "/tmp/report.txt", name: "report.txt" },
    { filePath: "/tmp/new.txt", name: "new.txt" },
    { filePath: "/tmp/notes.txt", name: "notes.txt" }
  ]);
  assert.equal(queued, 3);
  await waitFor(() => uploadCalls.length === 1);
  const queue = files.getTransferQueue("machine-a");
  assert.equal(queue.items[0].status, "running");
  assert.equal(queue.items[1].status, "queued");
  assert.equal(queue.items[2].status, "queued");
  assert.equal(uploadCalls[0].payload.remotePath, "/report (1).txt");

  uploadCalls[0].pending.resolve({ ok: true });
  await waitFor(() => uploadCalls.length === 2);
  assert.equal(queue.items[1].status, "running");
  assert.equal(queue.items[2].status, "queued");
  uploadCalls[1].pending.resolve({ ok: true });
  await waitFor(() => uploadCalls.length === 3);
  uploadCalls[2].pending.resolve({ ok: true });
  await files.waitForTransfersIdle("machine-a");

  assert.equal(maxActive, 1);
  assert.deepEqual(
    uploadCalls.map((entry) => entry.payload.remotePath),
    ["/report (1).txt", "/new.txt", "/notes.txt"]
  );
  assert.deepEqual(
    Array.from(queue.items, (item) => item.status),
    ["completed", "completed", "completed"]
  );
});

test("upload conflict policies cover skip, overwrite, rename and ask", async () => {
  const uploads = [];
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        return Promise.resolve({
          ok: true,
          path: payload.path || "/",
          entries: [
            { name: "same.txt", type: "file", size: 4, path: "/same.txt" },
            { name: "two.txt", type: "file", size: 4, path: "/two.txt" }
          ]
        });
      }
      if (route === "/node/files/upload") {
        uploads.push(payload);
        return Promise.resolve({ ok: true });
      }
      return Promise.resolve({ ok: true });
    }
  };
  const files = loadModule(api);
  files.mount(createRoot(), { api });
  files.reset({ id: "machine-a", name: "A" });
  await files.listRemote("/");
  const batch = [
    { filePath: "/tmp/same.txt", name: "same.txt" },
    { filePath: "/tmp/two.txt", name: "two.txt" }
  ];

  files.state.transferPolicy = "skip";
  assert.equal(await files.enqueueUploads(batch), 0);
  assert.equal(uploads.length, 0);
  assert.deepEqual(
    Array.from(files.getTransferQueue("machine-a").items, (item) => item.status),
    ["skipped", "skipped"]
  );
  files.clearFinishedTransfers("machine-a");

  files.state.transferPolicy = "overwrite";
  assert.equal(await files.enqueueUploads(batch), 2);
  await files.waitForTransfersIdle("machine-a");
  assert.deepEqual(uploads.map((entry) => entry.remotePath), ["/same.txt", "/two.txt"]);
  uploads.length = 0;
  files.clearFinishedTransfers("machine-a");

  files.state.transferPolicy = "rename";
  assert.equal(await files.enqueueUploads(batch), 2);
  await files.waitForTransfersIdle("machine-a");
  assert.deepEqual(
    uploads.map((entry) => entry.remotePath),
    ["/same (1).txt", "/two (1).txt"]
  );
  uploads.length = 0;
  files.clearFinishedTransfers("machine-a");

  files.state.transferPolicy = "ask";
  const skipped = files.enqueueUploads([batch[0]]);
  await waitFor(() => files.state.dialog?.type === "overwrite");
  files.resolveOverwriteDialog("skip");
  assert.equal(await skipped, 0);
  const renamed = files.enqueueUploads([batch[1]]);
  await waitFor(() => files.state.dialog?.type === "overwrite");
  files.resolveOverwriteDialog("rename");
  assert.equal(await renamed, 1);
  await files.waitForTransfersIdle("machine-a");
  assert.equal(uploads.length, 1);
  assert.equal(uploads[0].remotePath, "/two (1).txt");
});

test("concurrent overwrite prompts serialize and cancel cleanly on machine switch", async () => {
  const uploads = [];
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        return Promise.resolve({
          ok: true,
          path: payload.path || "/",
          entries: [{ name: "same.txt", type: "file", size: 4, path: "/same.txt" }]
        });
      }
      if (route === "/node/files/upload") {
        uploads.push(payload);
        return Promise.resolve({ ok: true });
      }
      return Promise.resolve({ ok: true });
    }
  };
  const files = loadModule(api);
  files.mount(createRoot(), { api });
  files.reset({ id: "machine-a", name: "A" });
  await files.listRemote("/");
  files.state.transferPolicy = "ask";
  const file = { filePath: "/tmp/same.txt", name: "same.txt" };
  const first = files.enqueueUploads([file]);
  await waitFor(() => files.state.dialog?.type === "overwrite");
  const second = files.enqueueUploads([file]);
  await tick();
  assert.equal(files.state.dialog?.name, "same.txt");
  files.resolveOverwriteDialog("skip");
  assert.equal(await first, 0);
  assert.equal(files.state.dialog?.type, "overwrite");

  files.reset({ id: "machine-b", name: "B" });
  assert.equal(await second, 0);
  assert.equal(files.state.dialog, null);
  assert.equal(uploads.length, 0);
  assert.equal(files.state.machineId, "machine-b");
});

test("queued transfers can be cancelled and failed transfers retried", async () => {
  const uploads = [];
  const firstUpload = deferred();
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        return Promise.resolve({ ok: true, path: payload.path || "/", entries: [] });
      }
      if (route === "/node/files/upload") {
        uploads.push(payload);
        if (uploads.length === 1) return firstUpload.promise;
        return Promise.resolve({ ok: true });
      }
      return Promise.resolve({ ok: true });
    }
  };
  const files = loadModule(api);
  files.mount(createRoot(), { api });
  files.reset({ id: "machine-a", name: "A" });
  await files.listRemote("/");
  assert.equal(await files.enqueueUploads([
    { filePath: "/tmp/a.txt", name: "a.txt" },
    { filePath: "/tmp/b.txt", name: "b.txt" },
    { filePath: "/tmp/c.txt", name: "c.txt" }
  ]), 3);
  await waitFor(() => uploads.length === 1);
  const queue = files.getTransferQueue("machine-a");
  assert.deepEqual(
    Array.from(queue.items, (item) => item.status),
    ["running", "queued", "queued"]
  );
  assert.equal(files.cancelTransfer("machine-a", queue.items[0].id), false);
  assert.equal(files.cancelTransfer("machine-a", queue.items[2].id), true);
  assert.equal(queue.items[2].status, "cancelled");

  firstUpload.resolve({ ok: false, error: "disk full" });
  await files.waitForTransfersIdle("machine-a");
  assert.deepEqual(uploads.map((entry) => entry.remotePath), ["/a.txt", "/b.txt"]);
  assert.equal(queue.items[0].status, "failed");
  assert.match(queue.items[0].error, /disk full/);
  assert.equal(queue.items[1].status, "completed");
  assert.equal(files.retryTransfer("machine-a", queue.items[1].id), false);
  assert.equal(files.retryTransfer("machine-a", queue.items[0].id), true);
  await files.waitForTransfersIdle("machine-a");
  assert.equal(queue.items[0].status, "completed");
  assert.equal(uploads.length, 3);
  assert.equal(uploads[2].remotePath, "/a.txt");
  assert.equal(files.removeTransfer("machine-a", queue.items[2].id), true);
  assert.equal(files.clearFinishedTransfers("machine-a"), 2);
  assert.equal(queue.items.length, 0);

  files.render();
  assert.match(files.state.root.innerHTML, /tfiles-transfer-slot/);
});

test("background transfer completion stays isolated from the active machine view", async () => {
  const upload = deferred();
  let uploadStarted = false;
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        if (payload.id === "machine-a") {
          return Promise.resolve({
            ok: true,
            path: "/up",
            entries: [{ name: "old-a.txt", type: "file", size: 1, path: "/up/old-a.txt" }]
          });
        }
        return Promise.resolve({
          ok: true,
          path: "/up",
          entries: [{ name: "b.txt", type: "file", size: 1, path: "/up/b.txt" }]
        });
      }
      if (route === "/node/files/upload") {
        uploadStarted = true;
        return upload.promise;
      }
      return Promise.resolve({ ok: true });
    }
  };
  const root = createRoot();
  const files = loadModule(api);
  files.mount(root, { api });
  files.reset({ id: "machine-a", name: "A" });
  await files.listRemote("/up");
  files.state.transferPolicy = "overwrite";
  assert.equal(await files.enqueueUploads([
    { filePath: "/tmp/new.txt", name: "new.txt" }
  ]), 1);
  await waitFor(() => uploadStarted);

  files.reset({ id: "machine-b", name: "B" });
  await files.listRemote("/up");
  await waitFor(() => files.state.treeLoading.size === 0);
  assert.equal(files.state.cache.has("/up"), true);
  root.innerHTML = "machine-b-view";
  await files.waitForTransfersIdle("machine-b");

  upload.resolve({ ok: true });
  await waitFor(() => files.getTransferQueue("machine-a").items[0].status === "completed");
  await tick();
  assert.equal(files.state.machineId, "machine-b");
  assert.equal(files.state.entries[0].name, "b.txt");
  assert.equal(files.state.cache.has("/up"), true);
  assert.equal(root.innerHTML, "machine-b-view");
});

test("batch download uses resolved local conflict targets", async () => {
  const downloads = [];
  const prepareCalls = [];
  const api = {
    chooseDirectory() {
      return Promise.resolve({ canceled: false, filePath: "/downloads" });
    },
    prepareDownloadTargets(options) {
      prepareCalls.push(options);
      return Promise.resolve({
        ok: true,
        targets: [
          { index: 0, name: "a.txt", localPath: "/downloads/a.txt", skip: false, error: "" },
          { index: 1, name: "b.txt", localPath: "/downloads/b.txt", skip: true, error: "已存在" },
          { index: 2, name: "c (1).txt", localPath: "/downloads/c (1).txt", skip: false, error: "" }
        ]
      });
    },
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        return Promise.resolve({
          ok: true,
          path: "/",
          entries: ["a.txt", "b.txt", "c.txt"].map((name) => ({
            name,
            type: "file",
            size: 10,
            path: `/${name}`
          }))
        });
      }
      if (route === "/node/files/download") {
        downloads.push(payload);
        return Promise.resolve({ ok: true });
      }
      return Promise.resolve({ ok: true });
    }
  };
  const root = createRoot();
  const files = loadModule(api);
  files.mount(root, { api });
  files.reset({ id: "machine-a", name: "A" });
  await files.listRemote("/");
  files.state.transferPolicy = "rename";
  files.state.selectedPaths = new Set(["/a.txt", "/b.txt", "/c.txt"]);
  const planned = await files.downloadSelected();
  assert.equal(planned, 3);
  await files.waitForTransfersIdle("machine-a");
  assert.equal(prepareCalls.length, 1);
  assert.equal(prepareCalls[0].directory, "/downloads");
  assert.equal(prepareCalls[0].policy, "rename");
  assert.deepEqual(
    Array.from(prepareCalls[0].files, (entry) => entry.name),
    ["a.txt", "b.txt", "c.txt"]
  );
  assert.deepEqual(
    downloads.map((entry) => entry.localPath),
    ["/downloads/a.txt", "/downloads/c (1).txt"]
  );
  const items = files.getTransferQueue("machine-a").items;
  assert.deepEqual(
    Array.from(items, (item) => item.status),
    ["completed", "skipped", "completed"]
  );
  assert.equal(items[1].error, "已存在");
  files.render();
  assert.match(root.innerHTML, /tfiles-transfer-panel/);
  assert.match(root.innerHTML, /data-action="clear-finished-transfers"|data-tf-action="clear-finished-transfers"/);
});

test("recursive search UI shows loading, cancel, error, empty and result states", async () => {
  const searchCalls = [];
  const pending = [];
  const editorCalls = [];
  const listCalls = [];
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        listCalls.push(payload);
        return Promise.resolve({
          ok: true,
          path: payload.path,
          entries: [{ name: "local.txt", type: "file", size: 1, path: `${payload.path}/local.txt` }]
        });
      }
      if (route === "/node/files/search") {
        searchCalls.push(payload);
        return new Promise((resolve, reject) => {
          pending.push({ payload, resolve, reject });
        });
      }
      return Promise.resolve({ ok: true });
    }
  };
  const root = createRoot();
  const files = loadModule(api);
  files.mount(root, {
    api,
    translate: (zh) => zh,
    openEditor: (value) => editorCalls.push(value)
  });
  files.reset({ id: "machine-a", name: "Node A" }, { path: "/srv" });
  await files.listRemote("/srv");

  files.render();
  assert.match(root.innerHTML, /data-tf-action="toggle-recursive-search"/);
  assert.match(root.innerHTML, /aria-pressed="false"/);
  assert.match(root.innerHTML, /包含子目录/);

  assert.equal(files.toggleRecursiveSearch(true), true);
  assert.equal(searchCalls.length, 0);
  files.render();
  assert.match(root.innerHTML, /aria-pressed="true"/);
  assert.match(root.innerHTML, /搜索当前目录及子目录/);

  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="filter"]',
      value: "report"
    }
  });
  assert.equal(searchCalls.length, 1);
  assert.equal(searchCalls[0].id, "machine-a");
  assert.equal(searchCalls[0].path, "/srv");
  assert.equal(searchCalls[0].query, "report");
  assert.equal(searchCalls[0].maxResults, 200);
  assert.equal(files.state.searchLoading, true);
  files.render();
  assert.match(root.innerHTML, /正在递归搜索/);
  assert.match(root.innerHTML, /data-tf-action="cancel-recursive-search"/);

  assert.equal(files.cancelRecursiveSearch(), true);
  assert.equal(files.state.searchLoading, false);
  assert.equal(files.state.searchCancelled, true);
  files.render();
  assert.match(root.innerHTML, /搜索已取消/);
  assert.match(root.innerHTML, /data-tf-action="retry-recursive-search"/);

  pending[0].resolve({
    ok: true,
    entries: [{ name: "stale.txt", path: "/srv/stale.txt", type: "file", size: 1 }]
  });
  await tick();
  assert.equal(files.state.searchResults.length, 0);
  assert.equal(files.state.searchCancelled, true);

  const retryPromise = files.retryRecursiveSearch();
  await tick();
  assert.equal(searchCalls.length, 2);
  pending[1].resolve({
    ok: true,
    limited: true,
    entries: [
      { name: "reports", path: "/srv/reports", type: "directory", size: 0 },
      { name: "app.log", path: "/srv/app.log", type: "file", size: 128 },
      { name: "ignored.fifo", path: "/srv/ignored.fifo", type: "fifo", size: 0 }
    ]
  });
  assert.equal(await retryPromise, true);
  assert.equal(files.state.searchResults.length, 2);
  assert.equal(files.state.searchLimited, true);
  files.render();
  assert.match(root.innerHTML, /\/srv\/reports/);
  assert.match(root.innerHTML, /目录/);
  assert.match(root.innerHTML, /\/srv\/app\.log/);
  assert.match(root.innerHTML, /仅显示前 200 项/);
  assert.match(root.innerHTML, /data-tf-action="open-search-result"/);

  files.openSearchResult({ path: "/srv/app.log", name: "app.log", type: "file" });
  assert.equal(editorCalls.length, 1);
  assert.equal(editorCalls[0].path, "/srv/app.log");
  assert.equal(editorCalls[0].machine.id, "machine-a");

  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="filter"]',
      value: "boom"
    }
  });
  await tick();
  pending[2].resolve({ ok: false, error: "permission denied" });
  await tick();
  files.render();
  assert.match(root.innerHTML, /递归搜索失败/);
  assert.match(root.innerHTML, /permission denied/);
  assert.match(root.innerHTML, /data-tf-action="retry-recursive-search"/);

  const emptyPromise = files.retryRecursiveSearch();
  await tick();
  pending[3].resolve({ ok: true, entries: [], limited: false });
  assert.equal(await emptyPromise, true);
  files.render();
  assert.match(root.innerHTML, /没有找到匹配项/);

  const opened = files.openSearchResult({
    path: "/srv/reports",
    name: "reports",
    type: "directory"
  });
  assert.equal(opened, true);
  await tick();
  assert.equal(files.state.searchRecursive, false);
  assert.equal(files.state.currentPath, "/srv/reports");
  assert.equal(listCalls.at(-1).path, "/srv/reports");
});

test("recursive search discards stale input, directory and machine responses", async () => {
  const pending = [];
  const searchCalls = [];
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        return Promise.resolve({
          ok: true,
          path: payload.path,
          entries: [
            { name: "alpha.txt", type: "file", size: 1, path: `${payload.path}/alpha.txt` },
            { name: "beta.txt", type: "file", size: 2, path: `${payload.path}/beta.txt` }
          ]
        });
      }
      if (route === "/node/files/search") {
        searchCalls.push(payload);
        return new Promise((resolve, reject) => pending.push({ payload, resolve, reject }));
      }
      return Promise.resolve({ ok: true });
    }
  };
  const files = loadModule(api);
  const root = createRoot();
  files.mount(root, { api, translate: (zh) => zh });
  files.reset({ id: "machine-a", name: "Node A" }, { path: "/srv" });
  await files.listRemote("/srv");

  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="filter"]',
      value: "alpha"
    }
  });
  assert.equal(searchCalls.length, 0);
  files.render();
  assert.match(root.innerHTML, /data-entry-path="\/srv\/alpha\.txt"/);
  assert.doesNotMatch(root.innerHTML, /data-entry-path="\/srv\/beta\.txt"/);

  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="filter"]',
      value: ""
    }
  });
  files.toggleRecursiveSearch(true);
  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="filter"]',
      value: "alpha"
    }
  });
  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="filter"]',
      value: "beta"
    }
  });
  await tick();
  assert.equal(searchCalls.length, 2);
  pending[1].resolve({
    ok: true,
    entries: [{ name: "beta-new.txt", path: "/srv/beta-new.txt", type: "file", size: 2 }]
  });
  await tick();
  pending[0].resolve({
    ok: true,
    entries: [{ name: "alpha-old.txt", path: "/srv/alpha-old.txt", type: "file", size: 1 }]
  });
  await tick();
  assert.deepEqual(
    Array.from(files.state.searchResults, (entry) => entry.name),
    ["beta-new.txt"]
  );

  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="filter"]',
      value: "gamma"
    }
  });
  await tick();
  assert.equal(searchCalls.length, 3);
  await files.listRemote("/other");
  pending[2].resolve({
    ok: true,
    entries: [{ name: "gamma-old.txt", path: "/srv/gamma-old.txt", type: "file", size: 3 }]
  });
  await tick();
  assert.equal(files.state.currentPath, "/other");
  assert.equal(files.state.searchResults.length, 0);
  assert.equal(files.state.searchLoading, false);

  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="filter"]',
      value: "delta"
    }
  });
  await tick();
  assert.equal(searchCalls.length, 4);
  files.reset({ id: "machine-b", name: "Node B" }, { path: "/work" });
  pending[3].resolve({
    ok: true,
    entries: [{ name: "delta-old.txt", path: "/other/delta-old.txt", type: "file", size: 4 }]
  });
  await tick();
  assert.equal(files.state.machineId, "machine-b");
  assert.equal(files.state.searchRecursive, false);
  assert.equal(files.state.searchResults.length, 0);
});

test("transfer center aggregates queues and supports cross-machine retry", async () => {
  let machineAAttempts = 0;
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        return Promise.resolve({ ok: true, path: payload.path || "/", entries: [] });
      }
      if (route === "/node/files/upload") {
        if (payload.id === "machine-a") {
          machineAAttempts += 1;
          if (machineAAttempts === 1) {
            return Promise.resolve({ ok: false, error: "link lost" });
          }
          return Promise.resolve({ ok: true, bytes: 42 });
        }
        if (payload.id === "machine-b") {
          return Promise.resolve({ ok: true, bytes: 17 });
        }
      }
      return Promise.resolve({ ok: true });
    }
  };
  const files = loadModule(api);
  files.mount(createRoot(), { api, translate: (zh) => zh });
  files.reset({ id: "machine-a", name: "Node A" }, { path: "/" });
  await files.listRemote("/");
  files.state.transferPolicy = "overwrite";

  const notifications = [];
  const unsubscribe = files.subscribeTransferCenter((snapshot) => {
    notifications.push(snapshot);
  });
  assert.equal(files.getTransferCenterSnapshot().revision, 0);
  assert.equal(notifications.length, 0);

  assert.equal(await files.enqueueUploads([
    { filePath: "/tmp/a.txt", name: "a.txt", size: 42 }
  ]), 1);
  await files.waitForTransfersIdle("machine-a");
  const afterFailure = files.getTransferCenterSnapshot();
  const failedItem = afterFailure.items[0];
  assert.equal(afterFailure.items.length, 1);
  assert.equal(failedItem.machineId, "machine-a");
  assert.equal(failedItem.machineName, "Node A");
  assert.equal(failedItem.name, "a.txt");
  assert.equal(failedItem.direction, "upload");
  assert.equal(failedItem.status, "failed");
  assert.match(failedItem.error, /link lost/);
  assert.equal(failedItem.bytes, 42);
  assert.equal(failedItem.retryable, true);
  assert.equal(afterFailure.failedCount, 1);
  assert.equal(afterFailure.counts.failed, 1);
  assert.equal(afterFailure.events.length, 1);
  assert.equal(afterFailure.events[0].status, "failed");
  assert.equal(afterFailure.events[0].itemId, failedItem.id);
  assert.equal(afterFailure.events[0].machineId, "machine-a");
  assert.ok(notifications.length >= 3);
  assert.equal(
    notifications.every((snapshot, index) =>
      index === 0 || snapshot.revision >= notifications[index - 1].revision
    ),
    true
  );

  files.reset({ id: "machine-b", name: "Node B" }, { path: "/" });
  await files.listRemote("/");
  files.state.transferPolicy = "overwrite";
  assert.equal(await files.enqueueUploads([
    { filePath: "/tmp/b.txt", name: "b.txt", size: 17 }
  ]), 1);
  await files.waitForTransfersIdle("machine-b");
  let mixed = files.getTransferCenterSnapshot();
  assert.equal(mixed.items.length, 2);
  assert.deepEqual(
    Array.from(mixed.items, (item) => item.machineId).sort(),
    ["machine-a", "machine-b"]
  );
  const completedB = mixed.items.find((item) => item.machineId === "machine-b");
  assert.equal(completedB.status, "completed");
  assert.equal(completedB.bytes, 17);

  const notificationCount = notifications.length;
  files.getTransferCenterSnapshot();
  assert.equal(notifications.length, notificationCount);
  const refreshed = files.refreshTransferCenter();
  assert.equal(notifications.length, notificationCount + 1);
  assert.equal(refreshed.revision, notifications.at(-1).revision);

  assert.equal(files.retryTransferItem(failedItem.id), true);
  await files.waitForTransfersIdle("machine-a");
  const retried = files.getTransferCenterSnapshot();
  const retriedItem = retried.items.find((item) => item.id === failedItem.id);
  assert.equal(retriedItem.status, "completed");
  assert.equal(retriedItem.bytes, 42);
  assert.equal(retried.events[0].status, "completed");
  assert.equal(retried.events[0].itemId, failedItem.id);
  assert.equal(files.state.machineId, "machine-b");

  const failedEvent = retried.events.find((event) =>
    event.status === "failed" && event.itemId === failedItem.id
  );
  assert.ok(failedEvent);
  const beforeDismiss = notifications.length;
  assert.equal(files.dismissTransferEvent(failedEvent.id), true);
  assert.ok(notifications.length > beforeDismiss);
  assert.equal(
    files.getTransferCenterSnapshot().events.some((event) => event.id === failedEvent.id),
    false
  );
  assert.equal(files.dismissTransferEvent(failedEvent.id), false);

  const beforeClear = notifications.length;
  assert.equal(files.clearFinishedTransfers("machine-a"), 1);
  assert.ok(notifications.length > beforeClear);
  files.clearMachine("machine-a");
  assert.equal(files.state.machineId, "machine-b");
  assert.equal(files.retryTransferItem(failedItem.id), false);
  assert.equal(
    files.getTransferCenterSnapshot().queues.some((queue) => queue.machineId === "machine-a"),
    false
  );

  files.clearMachine("machine-b");
  const cleared = files.getTransferCenterSnapshot();
  assert.equal(cleared.items.length, 0);
  assert.equal(files.state.machineId, "");
  assert.equal(cleared.events.every((event) => event.machineExists === false), true);

  unsubscribe();
  const afterUnsubscribe = notifications.length;
  files.refreshTransferCenter();
  assert.equal(notifications.length, afterUnsubscribe);
});

test("transfer center caps terminal events and exposes cancel, dismiss and listener safety", async () => {
  const pending = deferred();
  let uploadCalls = 0;
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        return Promise.resolve({
          ok: true,
          path: payload.path || "/",
          entries: Array.from({ length: 105 }, (_, index) => ({
            name: `skip-${index}.txt`,
            path: `/skip-${index}.txt`,
            type: "file",
            size: 1
          }))
        });
      }
      if (route === "/node/files/upload") {
        uploadCalls += 1;
        if (payload.remotePath === "/new-1.txt") return pending.promise;
        return Promise.resolve({ ok: true, bytes: 5 });
      }
      return Promise.resolve({ ok: true });
    }
  };
  const files = loadModule(api);
  files.mount(createRoot(), { api, translate: (zh) => zh });
  files.reset({ id: "machine-a", name: "Node A" }, { path: "/" });
  await files.listRemote("/");
  files.state.transferPolicy = "skip";

  const notifications = [];
  files.subscribeTransferCenter((snapshot) => notifications.push(snapshot));
  files.subscribeTransferCenter(() => {
    throw new Error("listener failure must stay isolated");
  });
  assert.equal(await files.enqueueUploads(
    Array.from({ length: 105 }, (_, index) => ({
      filePath: `/tmp/skip-${index}.txt`,
      name: `skip-${index}.txt`
    }))
  ), 0);
  const capped = files.getTransferCenterSnapshot();
  assert.equal(capped.items.length, 105);
  assert.equal(capped.events.length, 100);
  assert.equal(capped.skippedCount, 105);
  assert.equal(capped.events.every((event) => event.status === "skipped"), true);
  assert.ok(notifications.length >= 1);

  assert.equal(files.clearFinishedTransfers("machine-a"), 105);
  files.state.entries = [];
  files.state.transferPolicy = "overwrite";
  assert.equal(await files.enqueueUploads([
    { filePath: "/tmp/new-1.txt", name: "new-1.txt", size: 9 },
    { filePath: "/tmp/new-2.txt", name: "new-2.txt", size: 5 }
  ]), 2);
  await waitFor(() => uploadCalls === 1);
  const queue = files.getTransferQueue("machine-a");
  assert.deepEqual(
    Array.from(queue.items, (item) => item.status),
    ["running", "queued"]
  );
  const queued = queue.items[1];
  const beforeCancel = notifications.length;
  assert.equal(files.cancelTransferItem(queued.id), true);
  assert.equal(queued.status, "cancelled");
  assert.equal(files.getTransferCenterSnapshot().events[0].status, "cancelled");
  assert.ok(notifications.length > beforeCancel);

  const cancelledEvent = files.getTransferCenterSnapshot().events[0];
  const beforeDismiss = notifications.length;
  assert.equal(files.dismissTransferEvent(cancelledEvent.id), true);
  assert.ok(notifications.length > beforeDismiss);
  assert.equal(files.dismissTransferEvent(cancelledEvent.id), false);

  pending.resolve({ ok: true, bytes: 9 });
  await files.waitForTransfersIdle("machine-a");
  const final = files.getTransferCenterSnapshot();
  assert.equal(final.items.find((item) => item.name === "new-1.txt").status, "completed");
  assert.equal(final.items.find((item) => item.name === "new-1.txt").bytes, 9);
  assert.equal(final.items.find((item) => item.name === "new-2.txt").status, "cancelled");
  assert.equal(files.retryTransferItem(queued.id), false);
});
