const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const {
  createSshBackend,
  shellSingleQuote
} = require("../src/ssh-backend.cjs");
const { createLocalService } = require("../src/local-service.cjs");

const rendererSource = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "terminal-files.js"),
  "utf8"
);

function tick() {
  return new Promise((resolve) => setImmediate(resolve));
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

function createStorage(initial = {}) {
  const data = new Map(Object.entries(initial));
  return {
    data,
    localStorage: {
      getItem(key) { return data.has(key) ? data.get(key) : null; },
      setItem(key, value) { data.set(key, String(value)); },
      removeItem(key) { data.delete(key); }
    }
  };
}

function loadFilesModule(api, storage = createStorage()) {
  const context = {
    window: {
      OrbitApi: api,
      localStorage: storage.localStorage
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
    TextEncoder,
    Intl
  };
  vm.createContext(context);
  vm.runInContext(rendererSource, context, { filename: "terminal-files.js" });
  return {
    files: context.window.OrbitTerminalFiles,
    storage
  };
}

function parentPath(value) {
  const parts = String(value || "").split("/").filter(Boolean);
  parts.pop();
  return parts.length ? `/${parts.join("/")}` : "/";
}

function createRemoteFsApi(initial = {}) {
  const directories = new Map();
  for (const [directory, entries] of Object.entries(initial)) {
    directories.set(directory, entries.map((entry) => ({ ...entry })));
  }
  const routes = [];
  let failurePredicate = null;
  const ensureDirectory = (directory) => {
    if (!directories.has(directory)) directories.set(directory, []);
    return directories.get(directory);
  };
  const api = {
    async multiPost(route, payload) {
      routes.push({ route, payload });
      if (failurePredicate && failurePredicate(route, payload)) {
        return { ok: false, error: "simulated copy failure" };
      }
      if (route === "/node/files/list") {
        const directory = payload.path || "/";
        return {
          ok: true,
          path: directory,
          entries: ensureDirectory(directory).map((entry) => ({ ...entry }))
        };
      }
      if (route === "/node/files/copy" || route === "/node/files/move") {
        const sourceDir = parentPath(payload.from);
        const destinationDir = parentPath(payload.to);
        const sourceEntries = ensureDirectory(sourceDir);
        const source = sourceEntries.find((entry) => entry.path === payload.from);
        if (!source) return { ok: false, error: "source missing" };
        const destinationEntries = ensureDirectory(destinationDir);
        const name = payload.to.split("/").pop();
        if (destinationEntries.some((entry) => entry.name === name)) {
          return { ok: false, error: "target already exists" };
        }
        if (route === "/node/files/move") {
          directories.set(
            sourceDir,
            sourceEntries.filter((entry) => entry.path !== payload.from)
          );
        }
        destinationEntries.push({ ...source, name, path: payload.to });
        return { ok: true, from: payload.from, to: payload.to };
      }
      return { ok: true };
    }
  };
  return {
    api,
    routes,
    directories,
    setFailure(predicate) {
      failurePredicate = predicate;
    }
  };
}

test("remote copy and move quote paths, reject unsafe pairs, and never overwrite", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-copy-move-"));
  const calls = [];
  let conflict = false;
  const okResult = () => ({
    ok: true,
    exitCode: 0,
    signal: null,
    stdout: "",
    stderr: "",
    timedOut: false,
    durationMs: 3
  });
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(_command, args) {
        const remote = String(args.at(-1) || "");
        calls.push(remote);
        if (conflict && remote.includes("target already exists")) {
          return Promise.resolve({
            ...okResult(),
            ok: false,
            exitCode: 17,
            stderr: "OrbitDesk: target already exists"
          });
        }
        return Promise.resolve(okResult());
      }
    }
  });
  const machine = {
    id: "m1",
    ip: "192.0.2.10",
    port: 2222,
    userName: "ops",
    authType: "password",
    authValue: "secret"
  };
  try {
    const from = "/srv/a b/it's report";
    const to = "/srv/archive/it's copy";
    const copied = await backend.copyRemotePath(machine, from, to);
    assert.equal(copied.ok, true);
    assert.equal(copied.from, from);
    assert.equal(copied.to, to);
    assert.equal(copied.targetExists, false);
    const copyCommand = calls.at(-1);
    assert.ok(copyCommand.startsWith(`if [ -e ${shellSingleQuote(to)} ] || [ -L ${shellSingleQuote(to)} ];`));
    assert.ok(copyCommand.endsWith(`cp -Rp -- ${shellSingleQuote(from)} ${shellSingleQuote(to)}`));

    const moved = await backend.moveRemotePath(machine, "/srv/old", "/srv/new");
    assert.equal(moved.ok, true);
    assert.match(calls.at(-1), /mv -- '\/srv\/old' '\/srv\/new'$/);

    conflict = true;
    const blocked = await backend.copyRemotePath(machine, "/srv/source", "/srv/target");
    assert.equal(blocked.ok, false);
    assert.equal(blocked.targetExists, true);
    conflict = false;

    await assert.rejects(
      () => backend.copyRemotePath(machine, "/srv/a", "/srv/a"),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.copyRemotePath(machine, "/srv/a", "/srv/a/child"),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.moveRemotePath(machine, "/", "/srv/moved"),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.moveRemotePath(machine, "/srv/a", "/"),
      { code: "INVALID_ARGUMENT" }
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

function request(port, token, route, body = {}) {
  return fetch(`http://127.0.0.1:${port}${route}`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "X-Orbit-Token": token
    },
    body: JSON.stringify(body)
  }).then((response) => response.json());
}

test("local service exposes guarded copy and move endpoints", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-file-routes-"));
  const calls = [];
  const service = createLocalService({
    dataDir,
    sshBackend: {
      async copyRemotePath(machine, from, to) {
        calls.push({ kind: "copy", machine, from, to });
        return { ok: true, from, to, error: "", timedOut: false, durationMs: 2 };
      },
      async moveRemotePath(machine, from, to) {
        calls.push({ kind: "move", machine, from, to });
        return { ok: true, from, to, error: "", timedOut: false, durationMs: 2 };
      }
    }
  });
  const ports = await service.start(0);
  context.after(async () => {
    await ports.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
  });
  const token = ports.accessToken;
  const added = await request(ports.multiPort, token, "/node/add", {
    name: "File Workbench Node",
    ip: "192.0.2.30",
    port: 22,
    userName: "ops",
    authType: "password",
    authValue: "secret"
  });
  assert.equal(added.code, 200);
  const id = added.data.id;

  const copied = await request(ports.multiPort, token, "/node/files/copy", {
    id,
    from: "/srv/source/",
    to: "/srv/target/"
  });
  assert.equal(copied.code, 200);
  assert.equal(copied.data.ok, true);
  assert.equal(calls.at(-1).kind, "copy");
  assert.equal(calls.at(-1).from, "/srv/source");
  assert.equal(calls.at(-1).to, "/srv/target");

  const moved = await request(ports.multiPort, token, "/node/files/move", {
    id,
    from: "/srv/source/file.txt",
    to: "/srv/archive/file.txt"
  });
  assert.equal(moved.code, 200);
  assert.equal(moved.data.ok, true);
  assert.equal(calls.at(-1).kind, "move");

  const same = await request(ports.multiPort, token, "/node/files/copy", {
    id,
    from: "/srv/source",
    to: "/srv/source"
  });
  assert.equal(same.code, 400);
  assert.match(same.msg, /不能相同/);

  const nested = await request(ports.multiPort, token, "/node/files/move", {
    id,
    from: "/srv/source",
    to: "/srv/source/child"
  });
  assert.equal(nested.code, 400);
  assert.match(nested.msg, /内部/);

  const rootPath = await request(ports.multiPort, token, "/node/files/copy", {
    id,
    from: "/",
    to: "/srv/target"
  });
  assert.equal(rootPath.code, 400);
});

test("file workbench sorts entries, selects folders, and limits downloads to files", async () => {
  const { api, routes } = createRemoteFsApi({
    "/sort": [
      { name: "zeta", type: "directory", size: 0, modified: "2025-01-01 00:00", path: "/sort/zeta" },
      { name: "alpha", type: "file", size: 5, modified: "2026-01-01 00:00", path: "/sort/alpha" },
      { name: "beta", type: "file", size: 20, modified: "2026-02-01 00:00", path: "/sort/beta" },
      { name: "gamma", type: "file", size: 10, modified: "2026-03-01 00:00", path: "/sort/gamma" }
    ]
  });
  const toasts = [];
  const { files } = loadFilesModule(api);
  const root = createRoot();
  files.mount(root, {
    api,
    toast: (message, kind) => toasts.push({ message, kind }),
    trashEnabled: true,
    permissionsEnabled: true
  });
  files.reset({ id: "machine-a", name: "A" });
  await files.listRemote("/sort");
  const rowPaths = () => [...root.innerHTML.matchAll(/data-entry-path="([^"]+)"/g)]
    .map((match) => match[1]);
  assert.deepEqual(rowPaths(), ["/sort/zeta", "/sort/alpha", "/sort/beta", "/sort/gamma"]);
  assert.match(root.innerHTML, /data-tf-action="sort"/);
  assert.match(root.innerHTML, /data-sort-key="size"/);
  assert.match(root.innerHTML, /data-tf-input="select-row"[^>]*data-path="\/sort\/zeta"/);
  assert.equal(root.innerHTML.includes("tfiles-select-placeholder"), false);

  files.setSort("size");
  assert.deepEqual(rowPaths(), ["/sort/zeta", "/sort/beta", "/sort/gamma", "/sort/alpha"]);
  files.setSort("size");
  assert.deepEqual(rowPaths(), ["/sort/zeta", "/sort/alpha", "/sort/gamma", "/sort/beta"]);
  files.setSort("modified");
  assert.deepEqual(rowPaths(), ["/sort/zeta", "/sort/gamma", "/sort/beta", "/sort/alpha"]);

  files.state.selectedPaths = new Set(["/sort/zeta"]);
  assert.equal(await files.downloadSelected(), 0);
  assert.equal(routes.some((entry) => entry.route === "/node/files/download"), false);
  assert.match(toasts.at(-1).message, /目录不能直接下载/);

  assert.equal(files.selectAllVisible(), 4);
  assert.equal(files.state.selectedPaths.size, 4);
});

test("favorites and recent paths persist per machine without cross-contamination", async () => {
  const storage = createStorage();
  const { api } = createRemoteFsApi({
    "/": [],
    "/home": [],
    "/etc": [],
    "/work": []
  });
  const first = loadFilesModule(api, storage);
  const root = createRoot();
  first.files.mount(root, { api, toast() {} });
  first.files.reset({ id: "machine-a", name: "A" });
  await first.files.listRemote("/home");
  await first.files.listRemote("/etc");
  await first.files.listRemote("/work");
  assert.deepEqual(
    Array.from(first.files.state.recent),
    ["/work", "/etc", "/home"]
  );
  assert.equal(first.files.toggleFavorite("/etc"), true);
  assert.equal(first.files.state.favorites.has("/etc"), true);
  assert.match(root.innerHTML, /tfiles-quick-groups/);
  assert.match(root.innerHTML, /data-tf-action="favorite-open"/);
  assert.match(root.innerHTML, /data-tf-action="recent-open"/);
  assert.match(root.innerHTML, /data-tf-action="recent-clear"/);

  const storedKey = first.files.navigationStorageKey("machine-a");
  assert.ok(storage.data.has(storedKey));
  assert.equal(JSON.parse(storage.data.get(storedKey)).favorites[0], "/etc");

  const second = loadFilesModule(api, storage);
  second.files.mount(createRoot(), { api, toast() {} });
  second.files.reset({ id: "machine-a", name: "A" });
  assert.equal(second.files.state.favorites.has("/etc"), true);
  assert.deepEqual(Array.from(second.files.state.recent), ["/work", "/etc", "/home"]);

  second.files.reset({ id: "machine-b", name: "B" });
  assert.equal(second.files.state.favorites.size, 0);
  assert.equal(second.files.state.recent.length, 0);
  second.files.reset({ id: "machine-a", name: "A" });
  assert.equal(second.files.state.favorites.has("/etc"), true);
  assert.equal(second.files.removeFavorite("/etc"), true);
  assert.equal(second.files.state.favorites.has("/etc"), false);
  assert.equal(second.files.clearRecent(), true);
  assert.equal(second.files.state.recent.length, 0);

  for (let index = 0; index < 10; index += 1) {
    await second.files.listRemote(`/recent-${index}`);
  }
  assert.equal(second.files.state.recent.length, 8);
  assert.equal(second.files.state.recent[0], "/recent-9");
  assert.equal(second.files.state.recent.at(-1), "/recent-2");
});

test("remote clipboard copies, cuts, blocks conflicts, and reports partial failures", async () => {
  const remote = createRemoteFsApi({
    "/src": [
      { name: "alpha.txt", type: "file", size: 10, path: "/src/alpha.txt" },
      { name: "docs", type: "directory", size: 0, path: "/src/docs" }
    ],
    "/dst": [],
    "/new": [],
    "/partial-src": [
      { name: "p1.txt", type: "file", size: 2, path: "/partial-src/p1.txt" },
      { name: "p2.txt", type: "file", size: 3, path: "/partial-src/p2.txt" }
    ],
    "/partial": []
  });
  const toasts = [];
  const { files } = loadFilesModule(remote.api);
  files.mount(createRoot(), {
    api: remote.api,
    toast: (message, kind) => toasts.push({ message, kind }),
    trashEnabled: true
  });
  files.reset({ id: "machine-a", name: "A" });
  await files.listRemote("/src");
  assert.equal(files.selectAllVisible(), 2);
  assert.equal(files.copySelected(), true);
  assert.equal(files.state.clipboard?.mode, "copy");
  assert.equal(files.state.clipboard?.entries.length, 2);
  assert.equal(files.state.clipboard?.entries.some((entry) => entry.type === "directory"), true);
  assert.match(files.state.root.innerHTML, /tfiles-clipboard-bar is-visible/);
  assert.match(files.state.root.innerHTML, /粘贴到当前目录/);
  assert.match(files.state.root.innerHTML, /已复制 2 项/);

  await files.listRemote("/dst");
  assert.equal(await files.pasteClipboard(), 2);
  assert.equal(
    remote.routes.filter((entry) => entry.route === "/node/files/copy").length,
    2
  );
  assert.equal(remote.directories.get("/dst").length, 2);
  assert.equal(files.state.clipboard?.mode, "copy");

  await files.listRemote("/src");
  assert.equal(files.state.entries.some((entry) => entry.name === "alpha.txt"), true);
  files.state.selectedPaths = new Set(["/src/alpha.txt"]);
  assert.equal(files.cutSelected(), true);
  assert.equal(files.state.clipboard?.mode, "cut");
  assert.match(files.state.root.innerHTML, /已剪切 1 项/);
  assert.match(files.state.root.innerHTML, /tfiles-row[^"]*is-cut|is-cut/);

  await files.listRemote("/dst");
  const beforeConflict = remote.routes.length;
  assert.equal(await files.pasteClipboard(), 0);
  assert.equal(remote.routes.length, beforeConflict);
  assert.equal(files.state.clipboard?.mode, "cut");
  assert.match(toasts.at(-1).message, /同名项目/);

  await files.listRemote("/new");
  assert.equal(await files.pasteClipboard(), 1);
  assert.equal(
    remote.routes.filter((entry) => entry.route === "/node/files/move").length,
    1
  );
  assert.equal(files.state.clipboard, null);
  assert.equal(remote.directories.get("/new").length, 1);

  await files.listRemote("/partial-src");
  files.selectAllVisible();
  files.cutSelected();
  await files.listRemote("/partial");
  remote.setFailure((_route, payload) => payload.from === "/partial-src/p2.txt");
  const partial = await files.pasteClipboard();
  assert.equal(partial, 1);
  assert.equal(files.state.clipboard?.mode, "cut");
  assert.deepEqual(
    Array.from(files.state.clipboard?.entries || [], (entry) => entry.name),
    ["p2.txt"]
  );
  assert.match(toasts.at(-1).message, /已完成 1 项/);
});

test("keyboard shortcuts copy, cut, paste, and select all outside editable fields", async () => {
  const remote = createRemoteFsApi({
    "/src": [
      { name: "one.txt", type: "file", size: 4, path: "/src/one.txt" },
      { name: "two.txt", type: "file", size: 8, path: "/src/two.txt" }
    ],
    "/dst": []
  });
  const { files } = loadFilesModule(remote.api);
  files.mount(createRoot(), { api: remote.api, toast() {} });
  files.reset({ id: "machine-a", name: "A" });
  await files.listRemote("/src");
  files.state.selectedPaths = new Set(["/src/one.txt"]);

  const keyEvent = (key, target = { matches: () => false, closest: () => null }) => ({
    key,
    metaKey: true,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    isComposing: false,
    target,
    prevented: false,
    stopPropagation() {},
    preventDefault() { this.prevented = true; }
  });

  const copyEvent = keyEvent("c");
  assert.equal(files.handleKeydown(copyEvent), true);
  assert.equal(copyEvent.prevented, true);
  assert.equal(files.state.clipboard?.mode, "copy");
  assert.equal(files.state.clipboard?.entries[0].name, "one.txt");

  const cutEvent = keyEvent("x");
  assert.equal(files.handleKeydown(cutEvent), true);
  assert.equal(files.state.clipboard?.mode, "cut");

  await files.listRemote("/dst");
  const pasteEvent = keyEvent("v");
  assert.equal(files.handleKeydown(pasteEvent), true);
  await waitFor(() => remote.routes.some((entry) => entry.route === "/node/files/move"));
  await waitFor(() => files.state.busy === "");

  const selectEvent = keyEvent("a");
  assert.equal(files.handleKeydown(selectEvent), true);
  assert.equal(selectEvent.prevented, true);
  assert.equal(files.state.selectedPaths.size, remote.directories.get("/dst").length);

  const editableEvent = keyEvent("c", {
    matches: (selector) => selector.includes("input"),
    closest: () => null
  });
  assert.equal(files.handleKeydown(editableEvent), false);
  assert.equal(editableEvent.prevented, false);
});
