const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const {
  createLocalService
} = require("../src/local-service.cjs");
const {
  createSshBackend,
  normalizeSearchFilterOptions
} = require("../src/ssh-backend.cjs");

const DAY_MS = 24 * 60 * 60 * 1000;
const MACHINE = {
  id: "search-machine",
  ip: "192.0.2.240",
  port: 22,
  userName: "Ops",
  authType: "password",
  authValue: "search-secret"
};

let authToken = "";

async function request(port, route, body = {}) {
  const response = await fetch(`http://127.0.0.1:${port}${route}`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "X-Orbit-Token": authToken
    },
    body: JSON.stringify(body)
  });
  return response.json();
}

function remoteSearchLine(type, size, mtimeSeconds, rawPath, link = "") {
  const typeLabel = {
    file: "regular file",
    directory: "directory",
    symlink: "symbolic link"
  }[type] || type;
  return `${typeLabel}|${size}|${mtimeSeconds}|644\t${rawPath}\t${link}\n`;
}

test("search filters normalize strictly and filter parsed results before limits", async () => {
  assert.deepEqual(normalizeSearchFilterOptions({}), {
    type: "all",
    minSizeBytes: null,
    maxSizeBytes: null,
    modifiedWithinDays: 0
  });
  assert.deepEqual(normalizeSearchFilterOptions({
    type: " file ",
    minSizeBytes: "0",
    maxSizeBytes: 10 * 1024 * 1024 * 1024,
    modifiedWithinDays: "3650"
  }), {
    type: "file",
    minSizeBytes: 0,
    maxSizeBytes: 10 * 1024 * 1024 * 1024,
    modifiedWithinDays: 3650
  });
  assert.equal(
    normalizeSearchFilterOptions({ modifiedWithinDays: 0 }).modifiedWithinDays,
    0
  );
  for (const invalid of [
    { type: "fifo" },
    { type: 1 },
    { minSizeBytes: -1 },
    { minSizeBytes: Number.NaN },
    { minSizeBytes: 1.5 },
    { minSizeBytes: 10 * 1024 * 1024 * 1024 + 1 },
    { maxSizeBytes: true },
    { minSizeBytes: 10, maxSizeBytes: 5 },
    { modifiedWithinDays: -1 },
    { modifiedWithinDays: 1.5 },
    { modifiedWithinDays: 3651 }
  ]) {
    assert.throws(
      () => normalizeSearchFilterOptions(invalid),
      { code: "INVALID_ARGUMENT" },
      JSON.stringify(invalid)
    );
  }

  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-search-filter-"));
  const calls = [];
  const now = Date.now();
  const recent = Math.floor((now - DAY_MS) / 1000);
  const older = Math.floor((now - 10 * DAY_MS) / 1000);
  let output = [
    remoteSearchLine("directory", 999999, older, "./report-dir"),
    remoteSearchLine("file", 10, recent, "./report-small.txt"),
    remoteSearchLine("file", 100, recent, "./report-one.txt"),
    remoteSearchLine("file", 150, recent, "./report-two.txt"),
    remoteSearchLine("file", 125, recent, "./report-three.txt"),
    remoteSearchLine("symlink", 120, recent, "./report-link", "./report-one.txt")
  ].join("");
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(_command, args) {
        calls.push(String(args.at(-1) || ""));
        return Promise.resolve({
          ok: true,
          exitCode: 0,
          signal: null,
          stdout: output,
          stderr: "",
          timedOut: false,
          durationMs: 2
        });
      }
    }
  });
  try {
    const filtered = await backend.searchRemoteFiles(
      MACHINE,
      "/srv",
      "report",
      {
        type: "file",
        minSizeBytes: 100,
        maxSizeBytes: 150,
        modifiedWithinDays: 30,
        maxResults: 2
      }
    );
    assert.equal(filtered.ok, true);
    assert.deepEqual(
      filtered.entries.map((entry) => [entry.name, entry.type, entry.size]),
      [
        ["report-one.txt", "file", 100],
        ["report-two.txt", "file", 150]
      ]
    );
    assert.equal(filtered.limited, true, "third matching file exceeds limit");
    assert.equal(filtered.count, 2);
    const command = calls.at(-1);
    assert.match(command, /raw_type=\$\{stats%%\|\*\}/);
    assert.match(command, /if \[ "\$kind" != 'file' \]/);
    assert.match(command, /\[ "\$size" -lt 100 \]/);
    assert.match(command, /\[ "\$size" -gt 150 \]/);
    assert.match(command, /age_ms=\$\(\( \d+ - mtime \* 1000 \)\)/);
    assert.ok(
      command.indexOf("raw_type=") < command.indexOf("count=$((count + 1))")
    );

    output = [
      remoteSearchLine("directory", 1, recent, "./report-dir"),
      remoteSearchLine("file", 10, recent, "./report-small.txt"),
      remoteSearchLine("file", 110, older, "./report-old.txt"),
      remoteSearchLine("file", 120, recent, "./report-mid.txt"),
      remoteSearchLine("file", 150, recent, "./report-new.txt"),
      remoteSearchLine("symlink", 130, recent, "./report-link", "./report-new.txt")
    ].join("");
    const twoMatches = await backend.searchRemoteFiles(
      MACHINE,
      "/srv",
      "report",
      {
        type: "file",
        minSizeBytes: 100,
        maxSizeBytes: 150,
        modifiedWithinDays: 7,
        maxResults: 2
      }
    );
    assert.deepEqual(
      twoMatches.entries.map((entry) => entry.name),
      ["report-mid.txt", "report-new.txt"]
    );
    assert.equal(
      twoMatches.limited,
      false,
      "old file and symlink are filtered before evaluating the limit"
    );

    output = [
      remoteSearchLine("file", 10, recent, "./report-small.txt"),
      remoteSearchLine("file", 100, recent, "./report-one.txt"),
      remoteSearchLine("file", 150, recent, "./report-two.txt")
    ].join("");
    const exactlyTwo = await backend.searchRemoteFiles(
      MACHINE,
      "/srv",
      "report",
      {
        type: "file",
        minSizeBytes: 100,
        maxResults: 2
      }
    );
    assert.equal(exactlyTwo.entries.length, 2);
    assert.equal(
      exactlyTwo.limited,
      false,
      "pre-filter entries must not produce a false limited marker"
    );

    output = [
      remoteSearchLine("file", 10, recent, "./report-small.txt"),
      remoteSearchLine("directory", 2, recent, "./report-dir"),
      remoteSearchLine("symlink", 5, recent, "./report-link", "./report-small.txt")
    ].join("");
    const directorySizeIgnored = await backend.searchRemoteFiles(
      MACHINE,
      "/srv",
      "report",
      {
        type: "directory",
        minSizeBytes: 100000
      }
    );
    assert.deepEqual(
      directorySizeIgnored.entries.map((entry) => entry.name),
      ["report-dir"]
    );
    assert.equal(directorySizeIgnored.limited, false);

    output = [
      remoteSearchLine("file", 10, recent, "./report-small.txt"),
      remoteSearchLine("directory", 999999, recent, "./report-big-dir"),
      remoteSearchLine(
        "symlink",
        5,
        recent,
        "./report-link",
        "./report-small.txt"
      )
    ].join("");
    const directoryMaxIgnored = await backend.searchRemoteFiles(
      MACHINE,
      "/srv",
      "report",
      {
        type: "directory",
        maxSizeBytes: 1,
        maxResults: 1
      }
    );
    assert.deepEqual(
      directoryMaxIgnored.entries.map((entry) => entry.name),
      ["report-big-dir"]
    );
    assert.equal(directoryMaxIgnored.limited, false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("search filters execute correctly against real file sizes, types and mtimes", {
  skip: !["find", "stat", "readlink"].every(
    (name) => spawnSync("/bin/sh", ["-c", `command -v ${name}`]).status === 0
  )
}, async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-search-filter-real-"));
  const workspace = path.join(root, "workspace");
  fs.mkdirSync(workspace, { recursive: true });
  const small = path.join(workspace, "report-small.txt");
  const medium = path.join(workspace, "report-medium.txt");
  const large = path.join(workspace, "report-large.txt");
  const directory = path.join(workspace, "report-dir.txt");
  const symlink = path.join(workspace, "report-link.txt");
  fs.writeFileSync(small, Buffer.alloc(10));
  fs.writeFileSync(medium, Buffer.alloc(100));
  fs.writeFileSync(large, Buffer.alloc(1000));
  fs.mkdirSync(directory);
  fs.symlinkSync("report-medium.txt", symlink);
  const now = Date.now() / 1000;
  fs.utimesSync(small, now - 3600, now - 3600);
  fs.utimesSync(medium, now - 10 * 86400, now - 10 * 86400);
  fs.utimesSync(large, now - 3600, now - 3600);
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(_command, args) {
        const startedAt = Date.now();
        const result = spawnSync(
          "/bin/sh",
          ["-c", String(args.at(-1) || "")],
          {
            encoding: "utf8",
            env: { ...process.env, LC_ALL: "C" },
            timeout: 30_000,
            maxBuffer: 8 * 1024 * 1024
          }
        );
        return Promise.resolve({
          ok: result.status === 0,
          exitCode: result.status,
          signal: result.signal,
          stdout: result.stdout || "",
          stderr: result.stderr || "",
          timedOut: false,
          durationMs: Date.now() - startedAt
        });
      }
    }
  });
  try {
    const bytes = await backend.searchRemoteFiles(
      MACHINE,
      workspace,
      "report",
      {
        type: "file",
        minSizeBytes: 100,
        maxSizeBytes: 150,
        modifiedWithinDays: 30,
        maxResults: 1
      }
    );
    assert.equal(bytes.ok, true, bytes.error);
    assert.deepEqual(bytes.entries.map((entry) => entry.name), [
      "report-medium.txt"
    ]);
    assert.equal(bytes.limited, false);

    const oldExcluded = await backend.searchRemoteFiles(
      MACHINE,
      workspace,
      "report",
      {
        type: "file",
        minSizeBytes: 100,
        maxSizeBytes: 150,
        modifiedWithinDays: 7
      }
    );
    assert.equal(oldExcluded.ok, true, oldExcluded.error);
    assert.equal(oldExcluded.entries.length, 0);
    assert.equal(oldExcluded.limited, false);

    const directories = await backend.searchRemoteFiles(
      MACHINE,
      workspace,
      "report",
      { type: "directory", minSizeBytes: 100000 }
    );
    assert.equal(directories.ok, true, directories.error);
    assert.deepEqual(directories.entries.map((entry) => entry.name), [
      "report-dir.txt"
    ]);

    const links = await backend.searchRemoteFiles(
      MACHINE,
      workspace,
      "report",
      { type: "symlink", minSizeBytes: 0 }
    );
    assert.equal(links.ok, true, links.error);
    assert.deepEqual(links.entries.map((entry) => entry.name), [
      "report-link.txt"
    ]);
    assert.equal(links.entries[0].type, "symlink");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("file search route validates filter bounds and forwards normalized filters", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-search-route-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const calls = [];
  const service = createLocalService({
    dataDir,
    composeScheduler: { autoStart: false },
    transferCleanupIntervalMs: 0,
    sshBackend: {
      async searchRemoteFiles(machine, root, query, options) {
        calls.push({
          machineId: machine.id,
          root,
          query,
          options
        });
        return {
          ok: true,
          root,
          query,
          entries: [],
          count: 0,
          limited: false
        };
      },
      async runCommand() {
        return {
          ok: true,
          exitCode: 0,
          stdout: "",
          stderr: "",
          timedOut: false,
          durationMs: 1
        };
      }
    }
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  authToken = ports.accessToken;
  const added = await request(ports.multiPort, "/node/add", {
    name: "Search Route Node",
    ip: "192.0.2.241",
    port: 22,
    userName: "root",
    authType: "password",
    authValue: "secret"
  });
  assert.equal(added.code, 200);
  const id = added.data.id;

  const searched = await request(ports.multiPort, "/node/files/search", {
    id,
    path: "/srv",
    query: "report",
    type: "file",
    minSizeBytes: 1024,
    maxSizeBytes: 2048,
    modifiedWithinDays: 7,
    maxResults: 50,
    maxDepth: 4
  });
  assert.equal(searched.code, 200, JSON.stringify(searched));
  assert.deepEqual(
    {
      ...calls.at(-1),
      options: { ...calls.at(-1).options }
    },
    {
      machineId: id,
      root: "/srv",
      query: "report",
      options: {
        maxResults: 50,
        maxDepth: 4,
        timeoutMs: undefined,
        type: "file",
        minSizeBytes: 1024,
        maxSizeBytes: 2048,
        modifiedWithinDays: 7
      }
    }
  );

  const defaults = await request(ports.multiPort, "/node/files/search", {
    id,
    path: "/srv",
    query: "report"
  });
  assert.equal(defaults.code, 200);
  assert.equal(calls.at(-1).options.type, "all");
  assert.equal(calls.at(-1).options.minSizeBytes, null);
  assert.equal(calls.at(-1).options.maxSizeBytes, null);
  assert.equal(calls.at(-1).options.modifiedWithinDays, 0);

  const callsBeforeInvalid = calls.length;
  for (const invalid of [
    { type: "fifo" },
    { minSizeBytes: -1 },
    { minSizeBytes: 1.5 },
    { maxSizeBytes: 10 * 1024 * 1024 * 1024 + 1 },
    { minSizeBytes: 100, maxSizeBytes: 99 },
    { modifiedWithinDays: -1 },
    { modifiedWithinDays: 3651 },
    { modifiedWithinDays: 1.5 }
  ]) {
    const result = await request(ports.multiPort, "/node/files/search", {
      id,
      path: "/srv",
      query: "report",
      ...invalid
    });
    assert.equal(result.code, 400, JSON.stringify(invalid));
  }
  assert.equal(calls.length, callsBeforeInvalid);
});

const terminalFilesSource = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "terminal-files.js"),
  "utf8"
);

function createUiRoot() {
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

function createDownloadEnvironment() {
  const state = {
    blobs: [],
    urls: [],
    revoked: [],
    appended: [],
    clicked: [],
    removed: [],
    failCreate: false
  };
  class FakeBlob {
    constructor(parts, options = {}) {
      this.parts = parts;
      this.type = options.type || "";
    }
  }
  const urlApi = {
    createObjectURL(blob) {
      if (state.failCreate) throw new Error("blob unavailable");
      state.blobs.push(blob);
      const url = `blob:orbitdesk-test/${state.blobs.length}`;
      state.urls.push(url);
      return url;
    },
    revokeObjectURL(url) {
      state.revoked.push(url);
    }
  };
  const document = {
    documentElement: { lang: "zh-CN" },
    getElementById: () => null,
    querySelector: () => null,
    createElement(tagName) {
      if (tagName === "a") {
        return {
          tagName: "A",
          href: "",
          download: "",
          style: {},
          click() {
            state.clicked.push({
              href: this.href,
              download: this.download
            });
          },
          remove() {
            state.removed.push(this);
          }
        };
      }
      return { style: {}, select() {}, remove() {} };
    },
    body: {
      appendChild(element) {
        state.appended.push(element);
      }
    }
  };
  return {
    state,
    Blob: FakeBlob,
    URL: urlApi,
    document
  };
}

function loadSearchFiles(api, options = {}) {
  const downloads = options.downloadEnvironment || null;
  const context = {
    window: {
      OrbitApi: api,
      OrbitIcons: null,
      OrbitTerminalIcons: null,
      URL: downloads?.URL || URL,
      Blob: downloads?.Blob,
      localStorage: {
        getItem: () => null,
        setItem() {},
        removeItem() {}
      }
    },
    document: downloads?.document || {
      documentElement: { lang: "zh-CN" },
      getElementById: () => null,
      querySelector: () => null,
      createElement: () => ({ style: {}, select() {}, remove() {} }),
      body: { appendChild() {} }
    },
    navigator: { clipboard: { writeText: async () => {} } },
    Blob: downloads?.Blob || globalThis.Blob,
    URL: downloads?.URL || URL,
    console,
    setTimeout,
    clearTimeout,
    TextEncoder,
    Intl
  };
  vm.createContext(context);
  vm.runInContext(terminalFilesSource, context, {
    filename: "terminal-files.js"
  });
  const files = context.window.OrbitTerminalFiles;
  const root = createUiRoot();
  files.mount(root, {
    api,
    translate: (zh) => zh,
    toast: options.toast || (() => {})
  });
  files.reset({ id: "machine-search", name: "Search Node" }, { path: "/srv" });
  return { files, root };
}

async function settleUi() {
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
}

test("recursive search filters auto-query, isolate stale responses and distinguish empty states", async () => {
  const searchCalls = [];
  const pending = [];
  const api = {
    async multiPost(route, payload) {
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path, entries: [] };
      }
      if (route === "/node/files/search") {
        searchCalls.push({ ...payload });
        return new Promise((resolve, reject) => {
          pending.push({ resolve, reject });
        });
      }
      return { ok: true };
    }
  };
  const { files, root } = loadSearchFiles(api);
  files.toggleRecursiveSearch(true);
  files.render();
  assert.match(root.innerHTML, /data-tf-search-filter="type"/);
  assert.match(root.innerHTML, /data-tf-search-filter="minSizeKb"/);
  assert.match(root.innerHTML, /data-tf-search-filter="maxSizeKb"/);
  assert.match(root.innerHTML, /data-tf-search-filter="modifiedWithinDays"/);
  assert.match(root.innerHTML, /最小大小（KB）/);
  assert.match(root.innerHTML, /最大大小（KB）/);
  assert.match(root.innerHTML, /data-tf-action="export-search-json"/);
  assert.match(root.innerHTML, /data-tf-action="export-search-csv"/);
  assert.match(root.innerHTML, /export-search-json" disabled/);
  assert.match(root.innerHTML, /value="365"/);

  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="filter"]',
      closest: () => null,
      value: "report"
    }
  });
  assert.equal(searchCalls.length, 1);
  assert.deepEqual(Object.keys(searchCalls[0]).sort(), [
    "id",
    "maxResults",
    "path",
    "query"
  ]);

  const changeFilter = (field, value) => {
    const target = {
      dataset: { tfSearchFilter: field },
      closest(selector) {
        return selector === "[data-tf-search-filter]" ? target : null;
      },
      matches: () => false,
      value
    };
    root.listeners.get("change")({ target });
  };
  changeFilter("type", "file");
  assert.equal(searchCalls.length, 2);
  assert.equal(searchCalls[1].type, "file");
  assert.equal("minSizeBytes" in searchCalls[1], false);
  assert.equal("maxSizeBytes" in searchCalls[1], false);
  assert.equal("modifiedWithinDays" in searchCalls[1], false);

  pending[0].resolve({
    ok: true,
    entries: [{
      name: "stale.txt",
      path: "/srv/stale.txt",
      type: "file",
      size: 1
    }]
  });
  await settleUi();
  assert.equal(files.state.searchResults.length, 0);
  assert.equal(files.state.searchLoading, true);
  pending[1].resolve({
    ok: true,
    entries: [{
      name: "report.pdf",
      path: "/srv/report.pdf",
      type: "file",
      size: 2048,
      modified: "2026-01-02T03:04:05.000Z",
      modifiedAt: Date.parse("2026-01-02T03:04:05.000Z")
    }]
  });
  await settleUi();
  assert.equal(files.state.searchResults.length, 1);

  changeFilter("minSizeKb", "1");
  changeFilter("maxSizeKb", "2");
  changeFilter("modifiedWithinDays", "7");
  assert.equal(searchCalls.length, 5);
  assert.equal(searchCalls[2].minSizeBytes, 1024);
  assert.equal(searchCalls[3].maxSizeBytes, 2048);
  assert.equal(searchCalls[4].minSizeBytes, 1024);
  assert.equal(searchCalls[4].maxSizeBytes, 2048);
  assert.equal(searchCalls[4].type, "file");
  assert.equal(searchCalls[4].modifiedWithinDays, 7);
  pending[4].resolve({
    ok: true,
    entries: [{
      name: "report.pdf",
      path: "/srv/report.pdf",
      type: "file",
      size: 2048,
      modified: "2026-01-02T03:04:05.000Z"
    }]
  });
  await settleUi();
  files.render();
  assert.match(root.innerHTML, /筛选：类型：文件 · 最小 1 KB · 最大 2 KB · 修改时间：最近 7 天/);
  const jsonButton = root.innerHTML.match(
    /<button[^>]*data-tf-action="export-search-json"[^>]*>/
  )?.[0] || "";
  assert.equal(jsonButton.includes("disabled"), false);

  changeFilter("maxSizeKb", "3");
  assert.equal(searchCalls.length, 6);
  pending[5].resolve({ ok: true, entries: [], limited: false });
  await settleUi();
  files.render();
  assert.match(root.innerHTML, /没有符合筛选条件的条目/);
  assert.doesNotMatch(root.innerHTML, /没有找到匹配项/);
  assert.match(root.innerHTML, /export-search-json" disabled/);

  const clearButton = {
    dataset: { tfAction: "clear-search-filters" },
    closest(selector) {
      return selector === "[data-tf-action]" ? clearButton : null;
    }
  };
  root.listeners.get("click")({
    target: clearButton,
    preventDefault() {}
  });
  assert.equal(searchCalls.length, 7);
  assert.equal("type" in searchCalls[6], false);
  assert.equal("minSizeBytes" in searchCalls[6], false);
  assert.equal("maxSizeBytes" in searchCalls[6], false);
  assert.equal("modifiedWithinDays" in searchCalls[6], false);
  pending[6].resolve({ ok: true, entries: [], limited: false });
  await settleUi();
  files.render();
  assert.match(root.innerHTML, /没有找到匹配项/);
  assert.equal(files.state.searchType, "all");
  assert.equal(files.state.searchMinSizeKb, "");
  assert.equal(files.state.searchMaxSizeKb, "");
  assert.equal(files.state.searchModifiedWithinDays, 0);

  for (const entry of pending.slice(2, 4)) {
    entry.resolve({ ok: true, entries: [{ name: "late.txt", path: "/srv/late.txt", type: "file", size: 1 }] });
  }
  await settleUi();
  assert.equal(files.state.searchResults.length, 0);
});

test("recursive search export builds escaped JSON/CSV and downloads via temporary anchor", () => {
  const downloadEnvironment = createDownloadEnvironment();
  const toasts = [];
  let listCalls = 0;
  const api = {
    async multiPost(route) {
      if (route === "/node/files/list") listCalls += 1;
      return { ok: true, entries: [] };
    }
  };
  const { files, root } = loadSearchFiles(api, {
    downloadEnvironment,
    toast: (message, kind) => toasts.push({ message, kind })
  });
  files.state.searchRecursive = true;
  files.state.query = "";
  files.state.filter = "report";
  files.state.searchQuery = "report";
  files.state.searchType = "file";
  files.state.searchMinSizeKb = "1";
  files.state.searchModifiedWithinDays = 7;
  files.state.searchResults = [
    {
      name: "=SUM(A1)",
      path: '/srv/reports, "Q1"\nline.txt',
      type: "file",
      size: 123,
      modified: "2026-01-02T03:04:05.000Z",
      modifiedAt: Date.parse("2026-01-02T03:04:05.000Z")
    },
    {
      name: "+cmd",
      path: "/srv/+cmd",
      type: "file",
      size: 1,
      modified: ""
    },
    {
      name: "-option",
      path: "/srv/-option",
      type: "file",
      size: 2,
      modified: ""
    },
    {
      name: "@formula",
      path: "/srv/@formula",
      type: "symlink",
      size: 3,
      modified: "",
      linkTarget: "-target"
    }
  ];
  files.render();
  const fixedDate = new Date("2026-12-29T12:34:56.000Z");
  const json = JSON.parse(files.buildSearchExportContent("json", fixedDate));
  assert.equal(json.app, "OrbitDesk");
  assert.equal(json.exportedAt, "2026-12-29T12:34:56.000Z");
  assert.equal(json.query, "report");
  assert.deepEqual(json.filters, {
    type: "file",
    minSizeBytes: 1024,
    maxSizeBytes: null,
    modifiedWithinDays: 7
  });
  assert.equal(json.count, 4);
  assert.equal(json.entries[0].path, '/srv/reports, "Q1"\nline.txt');
  assert.equal(json.entries[0].modified, "2026-01-02T03:04:05.000Z");
  assert.equal("symlinkTarget" in json.entries[0], false);
  assert.equal(json.entries[3].symlinkTarget, "-target");
  assert.equal("linkTarget" in json.entries[3], false);

  const csv = files.buildSearchExportContent("csv", fixedDate);
  assert.equal(csv.startsWith("\uFEFFname,type,size,modified,path,symlinkTarget\r\n"), true);
  assert.match(csv, /'=SUM\(A1\),file,123,2026-01-02T03:04:05\.000Z,"\/srv\/reports, ""Q1""\nline\.txt",/);
  assert.match(csv, /'\+cmd,file,1,,\/srv\/\+cmd,/);
  assert.match(csv, /'-option,file,2,,\/srv\/-option,/);
  assert.match(csv, /'@formula,symlink,3,,\/srv\/@formula,'-target\r\n$/);

  const callsBeforeExport = listCalls;
  assert.equal(files.exportRecursiveSearch("json"), true);
  assert.equal(downloadEnvironment.state.blobs.length, 1);
  assert.equal(downloadEnvironment.state.blobs[0].type, "application/json;charset=utf-8");
  assert.match(
    downloadEnvironment.state.appended[0].download,
    /^orbitdesk-search-\d{8}-\d{6}\.json$/
  );
  assert.equal(downloadEnvironment.state.clicked.length, 1);
  assert.equal(downloadEnvironment.state.removed.length, 1);
  assert.equal(downloadEnvironment.state.revoked.length, 1);
  const downloadedJson = JSON.parse(downloadEnvironment.state.blobs[0].parts[0]);
  assert.equal(downloadedJson.count, 4);
  assert.equal(toasts.at(-1).kind, "success");

  assert.equal(files.exportRecursiveSearch("csv"), true);
  assert.equal(downloadEnvironment.state.blobs.length, 2);
  assert.equal(downloadEnvironment.state.blobs[1].type, "text/csv;charset=utf-8");
  assert.equal(downloadEnvironment.state.blobs[1].parts[0].startsWith("\uFEFF"), true);
  assert.match(
    downloadEnvironment.state.clicked[1].download,
    /^orbitdesk-search-\d{8}-\d{6}\.csv$/
  );
  assert.equal(listCalls, callsBeforeExport, "export must not refresh the page/list");

  downloadEnvironment.state.failCreate = true;
  assert.equal(files.exportRecursiveSearch("json"), false);
  assert.equal(toasts.at(-1).kind, "error");
  assert.match(toasts.at(-1).message, /导出搜索失败/);
  assert.equal(listCalls, callsBeforeExport);

  files.state.searchResults = [];
  assert.equal(files.exportRecursiveSearch("json"), false);
  files.render();
  assert.match(root.innerHTML, /export-search-json" disabled/);
  assert.match(root.innerHTML, /export-search-csv" disabled/);

  assert.match(terminalFilesSource, /data-tf-search-filter="type"/);
  assert.match(terminalFilesSource, /data-tf-search-filter="minSizeKb"/);
  assert.match(terminalFilesSource, /data-tf-search-filter="maxSizeKb"/);
  assert.match(terminalFilesSource, /data-tf-search-filter="modifiedWithinDays"/);
  assert.match(terminalFilesSource, /data-tf-action="export-search-json"/);
  assert.match(terminalFilesSource, /data-tf-action="export-search-csv"/);
  assert.match(terminalFilesSource, /createObjectURL/);
  assert.match(terminalFilesSource, /\/\^\[=\+\\-@\\t\\r\]\//);
});
