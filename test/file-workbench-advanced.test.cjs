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

async function waitFor(predicate) {
  for (let attempt = 0; attempt < 200; attempt += 1) {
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

function loadFiles(api, hooks = {}) {
  const context = {
    window: {
      OrbitApi: api,
      localStorage: {
        getItem() { return null; },
        setItem() {},
        removeItem() {}
      }
    },
    document: {
      documentElement: { lang: "zh-CN" },
      getElementById: () => null,
      querySelector: () => null,
      createElement: () => ({ style: {}, select() {}, remove() {} }),
      body: { appendChild() {} }
    },
    navigator: { clipboard: { writeText: async () => {} } },
    console,
    setTimeout,
    clearTimeout,
    TextEncoder,
    Intl,
    URL
  };
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "terminal-files.js" });
  const files = context.window.OrbitTerminalFiles;
  const root = createRoot();
  files.mount(root, {
    api,
    translate: (zh) => zh,
    trashEnabled: true,
    permissionsEnabled: true,
    ...hooks
  });
  files.reset({ id: "machine-a", name: "Node A" }, { path: "/srv" });
  files.state.entries = [
    {
      name: "app",
      path: "/srv/app",
      type: "directory",
      size: 0,
      permissions: "drwxr-xr-x"
    },
    {
      name: "bundle.zip",
      path: "/srv/bundle.zip",
      type: "file",
      size: 2048,
      permissions: "-rw-r--r--"
    }
  ];
  files.state.cache.set("/srv", files.state.entries);
  files.render();
  return { files, root };
}

test("file workbench archive, extract, URL download and properties use safe API payloads", async () => {
  const calls = [];
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path, entries: [] };
      }
      if (route === "/node/files/archive") {
        return { ok: true, archivePath: payload.destination, format: payload.format };
      }
      if (route === "/node/files/extract") {
        return { ok: true, destination: payload.destination, extractedEntries: 2 };
      }
      if (route === "/node/files/downloadUrl") {
        return { ok: true, fileName: "x y.bin", remotePath: "/srv/x y.bin", bytes: 128 };
      }
      if (route === "/node/files/properties") {
        return {
          ok: true,
          path: payload.path,
          type: "file",
          size: 2048,
          mode: "0644",
          permissions: "-rw-r--r--",
          owner: "ops",
          group: "staff",
          modifiedAt: 1798360000000
        };
      }
      return { ok: true };
    }
  };
  const { files } = loadFiles(api);
  files.state.selectedPaths.add("/srv/app");
  files.state.selectedPaths.add("/srv/bundle.zip");
  files.openArchiveDialog();
  assert.equal(files.state.dialog.type, "archive");
  await files.submitDialog({
    elements: {
      value: { value: "release" },
      format: { value: "zip" }
    }
  });
  const archive = calls.find((call) => call.route === "/node/files/archive");
  assert.deepEqual(archive.payload.paths, ["/srv/app", "/srv/bundle.zip"]);
  assert.equal(archive.payload.destination, "/srv/release.zip");
  assert.equal(archive.payload.format, "zip");
  assert.equal(files.state.dialog, null);

  files.openExtractDialog({ path: "/srv/bundle.zip", name: "bundle.zip" });
  assert.equal(files.state.dialog.type, "extract");
  assert.equal(files.state.dialog.value, "bundle");
  await files.submitDialog({ elements: { value: { value: "unpacked" } } });
  const extract = calls.find((call) => call.route === "/node/files/extract");
  assert.equal(extract.payload.path, "/srv/bundle.zip");
  assert.equal(extract.payload.destination, "/srv/unpacked");

  files.openUrlDownloadDialog();
  await files.submitDialog({
    elements: {
      url: { value: "https://example.com/x%20y.bin" },
      value: { value: "" }
    }
  });
  const url = calls.find((call) => call.route === "/node/files/downloadUrl");
  assert.equal(url.payload.url, "https://example.com/x%20y.bin");
  assert.equal(url.payload.directory, "/srv");
  assert.equal(url.payload.fileName, "");
  assert.equal(
    files.state.entries.some((entry) => entry.name === "x y.bin") ||
      files.state.cache.get("/srv") !== undefined,
    true
  );

  await files.openProperties({ path: "/srv/bundle.zip", name: "bundle.zip" });
  assert.equal(files.state.dialog.type, "properties");
  assert.equal(files.state.dialog.loading, false);
  assert.equal(files.state.dialog.data.mode, "0644");
  assert.equal(files.state.dialog.data.owner, "ops");
});

test("file workbench packaged download, folder upload and hooks are wired", async () => {
  const calls = [];
  const api = {
    async chooseSavePath() {
      return { canceled: false, filePath: "/tmp/saved-bundle.tar.gz" };
    },
    async pickUploadFolder() {
      return {
        canceled: false,
        rootName: "release",
        directories: ["config"],
        files: [
          { filePath: "/local/release/README.md", relativePath: "README.md", name: "README.md", size: 10 },
          { filePath: "/local/release/config/app.ini", relativePath: "config/app.ini", name: "app.ini", size: 20 }
        ],
        skippedSymlinks: 1
      };
    },
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return {
          ok: true,
          path: payload.path,
          entries: payload.path === "/srv"
            ? [{ name: "release", path: "/srv/release", type: "directory" }]
            : []
        };
      }
      if (route === "/node/files/downloadArchive") {
        return { ok: true, localPath: payload.localPath, bytes: 256, cleanupOk: true };
      }
      if (route === "/node/files/mkdir" || route === "/node/files/upload") {
        return { ok: true };
      }
      return { ok: true };
    }
  };
  const hooks = {
    openTerminal() {},
    createShortcut() {},
    sendToAi() {}
  };
  const { files, root } = loadFiles(api, hooks);
  files.state.selectedPaths.add("/srv/app");
  files.render();
  assert.match(root.innerHTML, /data-tf-action="download-archive"/);
  assert.match(root.innerHTML, /data-tf-action="archive-selected"/);
  assert.match(root.innerHTML, /data-tf-action="selected-properties"/);
  assert.match(root.innerHTML, /data-tf-action="send-ai"/);
  assert.match(root.innerHTML, /data-tf-action="open-terminal"/);
  assert.match(root.innerHTML, /data-tf-action="create-shortcut"/);
  assert.match(root.innerHTML, /data-tf-action="url-download"/);
  assert.match(root.innerHTML, /data-tf-action="upload-folder"/);

  await files.downloadSelectedArchive();
  const packed = calls.find((call) => call.route === "/node/files/downloadArchive");
  assert.deepEqual(packed.payload.paths, ["/srv/app"]);
  assert.equal(packed.payload.localPath, "/tmp/saved-bundle.tar.gz");
  assert.equal(files.state.busy, "");

  const uploaded = await files.uploadFolderToCurrent();
  assert.equal(uploaded.queued, 2);
  assert.equal(uploaded.uploaded, 0);
  assert.equal(uploaded.skipped, 1);
  await files.waitForTransfersIdle("machine-a");
  const mkdirs = calls
    .filter((call) => call.route === "/node/files/mkdir")
    .map((call) => call.payload.path);
  assert.deepEqual(mkdirs, ["/srv/release", "/srv/release/config"]);
  const uploads = calls
    .filter((call) => call.route === "/node/files/upload")
    .map((call) => call.payload.remotePath);
  assert.deepEqual(uploads, ["/srv/release/README.md", "/srv/release/config/app.ini"]);
  const folderItems = files.getTransferCenterSnapshot().items
    .filter((item) => item.folderName === "release");
  assert.equal(folderItems.length, 2);
  assert.ok(folderItems.every((item) => item.status === "completed"));
  assert.equal(folderItems.reduce((sum, item) => sum + item.transferredBytes, 0), 30);
});

test("file workbench ignores stale property responses after switching nodes", async () => {
  let resolveProperties;
  const api = {
    multiPost(route, payload) {
      if (route === "/node/files/list") {
        return Promise.resolve({ ok: true, path: payload.path, entries: [] });
      }
      if (route === "/node/files/properties") {
        return new Promise((resolve) => {
          resolveProperties = resolve;
        });
      }
      return Promise.resolve({ ok: true });
    }
  };
  const { files } = loadFiles(api);
  const pending = files.openProperties({ path: "/srv/app", name: "app" });
  assert.equal(files.state.dialog.type, "properties");
  assert.equal(files.state.dialog.loading, true);
  files.reset({ id: "machine-b", name: "Node B" }, { path: "/srv" });
  resolveProperties({ ok: true, path: "/srv/app", type: "directory", mode: "0755" });
  await pending;
  assert.equal(files.state.machineId, "machine-b");
  assert.equal(files.state.dialog, null);
});

test("folder uploads run through the retryable per-file transfer queue", async () => {
  const calls = [];
  let firstAttempts = 0;
  const api = {
    async pickUploadFolder() {
      return {
        canceled: false,
        rootName: "bundle",
        directories: ["nested"],
        files: [
          { filePath: "/local/bundle/a.txt", relativePath: "a.txt", name: "a.txt", size: 12 },
          { filePath: "/local/bundle/nested/b.txt", relativePath: "nested/b.txt", name: "b.txt", size: 18 }
        ]
      };
    },
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path, entries: [] };
      }
      if (route === "/node/files/mkdir") return { ok: true };
      if (route === "/node/files/upload") {
        if (payload.remotePath.endsWith("/a.txt")) {
          firstAttempts += 1;
          if (firstAttempts === 1) return { ok: false, error: "temporary link loss" };
          return { ok: true, bytes: 12 };
        }
        return { ok: true, bytes: 18 };
      }
      return { ok: true };
    }
  };
  const { files } = loadFiles(api);
  const result = await files.uploadFolderToCurrent();
  assert.equal(result.queued, 2);
  assert.equal(result.failed, 0);
  await files.waitForTransfersIdle("machine-a");
  let snapshot = files.getTransferCenterSnapshot();
  const failed = snapshot.items.find((item) => item.name === "a.txt");
  const completed = snapshot.items.find((item) => item.name === "b.txt");
  assert.equal(failed.status, "failed");
  assert.match(failed.error, /temporary link loss/);
  assert.equal(failed.folderName, "bundle");
  assert.equal(failed.transferredBytes, 0);
  assert.equal(completed.status, "completed");
  assert.equal(completed.transferredBytes, 18);
  assert.equal(snapshot.failedCount, 1);

  assert.equal(files.retryTransferItem(failed.id), true);
  await files.waitForTransfersIdle("machine-a");
  snapshot = files.getTransferCenterSnapshot();
  const retried = snapshot.items.find((item) => item.id === failed.id);
  assert.equal(retried.status, "completed");
  assert.equal(retried.transferredBytes, 12);
  assert.equal(snapshot.failedCount, 0);
});

test("batch rename plans replace, prefix, suffix, sequence and conflicts safely", () => {
  const { files } = loadFiles({
    async multiPost() {
      return { ok: true };
    }
  });
  files.state.entries = [
    { name: "report.txt", path: "/srv/report.txt", type: "file" },
    { name: "report.md", path: "/srv/report.md", type: "file" },
    { name: "docs", path: "/srv/docs", type: "directory" },
    { name: "summary.txt", path: "/srv/summary.txt", type: "file" }
  ];
  const entries = files.state.entries.slice(0, 3);
  const replace = files.buildBatchRenamePlan({
    entries,
    mode: "replace",
    find: "report",
    replace: "summary"
  });
  assert.equal(replace.items[0].newName, "summary.txt");
  assert.equal(replace.items[0].status, "conflict");
  assert.equal(replace.items[1].newName, "summary.md");
  assert.equal(replace.items[1].status, "ok");
  assert.equal(replace.conflictCount, 1);

  const suffix = files.buildBatchRenamePlan({
    entries,
    mode: "suffix",
    suffix: "-final"
  });
  assert.equal(suffix.items[0].newName, "report-final.txt");
  assert.equal(suffix.items[2].newName, "docs-final");

  const sequence = files.buildBatchRenamePlan({
    entries,
    mode: "sequence",
    prefix: "item",
    start: 3,
    padding: 3
  });
  assert.equal(sequence.items[0].newName, "item-003.txt");
  assert.equal(sequence.items[2].newName, "item-005");

  const invalid = files.buildBatchRenamePlan({
    entries,
    mode: "prefix",
    prefix: "../"
  });
  assert.equal(invalid.items[0].status, "invalid");
  assert.equal(invalid.invalidCount, 3);
});

test("batch rename executes sequentially and reports partial failures", async () => {
  const calls = [];
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path, entries: [] };
      }
      if (route === "/node/files/rename" && payload.from === "/srv/b.txt") {
        return { ok: false, error: "permission denied" };
      }
      return { ok: true };
    }
  };
  const { files } = loadFiles(api);
  files.state.entries = [
    { name: "a.txt", path: "/srv/a.txt", type: "file" },
    { name: "b.txt", path: "/srv/b.txt", type: "file" },
    { name: "c.txt", path: "/srv/c.txt", type: "file" }
  ];
  files.state.selectedPaths = new Set(["/srv/a.txt", "/srv/b.txt", "/srv/c.txt"]);
  files.openBatchRenameDialog();
  assert.equal(files.state.dialog.type, "batch-rename");
  files.state.dialog.mode = "prefix";
  files.state.dialog.prefix = "new-";
  await files.submitDialog({ elements: {} });
  const renames = calls.filter((call) => call.route === "/node/files/rename");
  assert.equal(renames.length, 3);
  assert.equal(renames[0].payload.to, "/srv/new-a.txt");
  assert.equal(renames[1].payload.to, "/srv/new-b.txt");
  assert.equal(renames[2].payload.to, "/srv/new-c.txt");
  assert.equal(files.state.dialog.type, "batch-rename");
  assert.equal(files.state.dialog.entries.length, 1);
  assert.equal(files.state.dialog.entries[0].name, "b.txt");
  assert.match(files.state.dialogError, /成功 2 项/);
  assert.match(files.state.dialogError, /失败 1 项/);
  assert.equal(files.state.selectedPaths.has("/srv/new-a.txt"), true);
  assert.equal(files.state.selectedPaths.has("/srv/new-c.txt"), true);
});

test("preview supports PDF text, media controls and binary hex dump", async () => {
  const calls = [];
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path, entries: [] };
      }
      if (route === "/node/files/preview") {
        return {
          ok: true,
          kind: "pdf",
          text: "Hello PDF",
          pageCount: 2,
          bytes: 120,
          name: "manual.pdf"
        };
      }
      if (route === "/node/files/read" && payload.path.endsWith(".mp3")) {
        return {
          ok: true,
          binary: true,
          encoding: "base64",
          content: Buffer.from("ID3-audio").toString("base64"),
          bytes: 9
        };
      }
      if (route === "/node/files/read" && payload.path.endsWith(".bin")) {
        return {
          ok: true,
          binary: true,
          encoding: "base64",
          content: Buffer.from([0, 1, 2, 65, 66]).toString("base64"),
          bytes: 5
        };
      }
      return { ok: true };
    }
  };
  const { files, root } = loadFiles(api);
  await files.openPreview({ path: "/srv/manual.pdf", name: "manual.pdf", type: "file", size: 120 });
  assert.equal(calls.at(-1).route, "/node/files/preview");
  assert.match(root.innerHTML, /Hello PDF/);
  assert.match(root.innerHTML, /PDF 文本预览/);
  assert.match(root.innerHTML, /2 页/);

  await files.openPreview({ path: "/srv/song.mp3", name: "song.mp3", type: "file", size: 9 });
  assert.match(root.innerHTML, /<audio controls/);
  assert.match(root.innerHTML, /data:audio\/mpeg;base64,/);

  await files.openPreview({ path: "/srv/data.bin", name: "data.bin", type: "file", size: 5 });
  assert.match(root.innerHTML, /tfiles-preview-hex/);
  assert.match(root.innerHTML, /00000000/);
  assert.match(root.innerHTML, /\|\.\.\.AB\|/);
  assert.equal(
    files.formatHexDump(files.decodeBase64Bytes(Buffer.from([0, 1, 2, 65, 66]).toString("base64"), 16)),
    "00000000  00 01 02 41 42                                   |...AB|"
  );
});

test("preview supports DOCX text and archive content listing", async () => {
  const calls = [];
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path, entries: [] };
      }
      if (route === "/node/files/preview" && payload.path.endsWith(".docx")) {
        return {
          ok: true,
          kind: "docx",
          text: "OrbitDesk Word Preview",
          bytes: 256,
          name: "manual.docx"
        };
      }
      if (route === "/node/files/read" && payload.path.endsWith(".zip")) {
        return {
          ok: true,
          binary: true,
          encoding: "base64",
          content: Buffer.from("PK\u0003\u0004").toString("base64"),
          bytes: 4
        };
      }
      if (route === "/node/files/archiveList") {
        if (payload.path.endsWith("bad.zip")) {
          return { ok: false, error: "archive is corrupt" };
        }
        return {
          ok: true,
          format: "zip",
          entries: ["docs/", "docs/readme.txt", "bin/app"],
          count: 3,
          truncated: false
        };
      }
      return { ok: true };
    }
  };
  const { files, root } = loadFiles(api);
  await files.openPreview({ path: "/srv/manual.docx", name: "manual.docx", type: "file", size: 256 });
  assert.equal(calls.at(-1).route, "/node/files/preview");
  assert.match(root.innerHTML, /Word 文本预览/);
  assert.match(root.innerHTML, /OrbitDesk Word Preview/);
  assert.match(root.innerHTML, /DOCX/);

  await files.openPreview({ path: "/srv/bundle.zip", name: "bundle.zip", type: "file", size: 4 });
  assert.match(root.innerHTML, /data-tf-action="preview-archive-list"/);
  await files.loadArchivePreview();
  assert.equal(calls.at(-1).route, "/node/files/archiveList");
  assert.match(root.innerHTML, /tfiles-archive-list/);
  assert.match(root.innerHTML, /docs\/readme\.txt/);
  assert.match(root.innerHTML, /3 项/);

  await files.openPreview({ path: "/srv/bad.zip", name: "bad.zip", type: "file", size: 4 });
  await files.loadArchivePreview();
  assert.match(root.innerHTML, /archive is corrupt/);
  assert.match(root.innerHTML, /data-tf-action="preview-archive-list"/);
});

test("preview supports XLSX and PPTX text through the structured preview API", async () => {
  const calls = [];
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path, entries: [] };
      }
      if (route === "/node/files/preview" && payload.path.endsWith(".xlsx")) {
        return {
          ok: true,
          kind: "xlsx",
          text: "Sheet: Sales\nA1: Apple | B1: 12",
          bytes: 1024,
          name: "sales.xlsx"
        };
      }
      if (route === "/node/files/preview" && payload.path.endsWith(".pptx")) {
        return {
          ok: true,
          kind: "pptx",
          text: "Slide 1\nHello World",
          bytes: 2048,
          name: "deck.pptx"
        };
      }
      return { ok: true };
    }
  };
  const { files, root } = loadFiles(api);
  await files.openPreview({ path: "/srv/sales.xlsx", name: "sales.xlsx", type: "file", size: 1024 });
  assert.equal(calls.at(-1).route, "/node/files/preview");
  assert.match(root.innerHTML, /Excel 文本预览/);
  assert.match(root.innerHTML, /Sheet: Sales/);
  assert.match(root.innerHTML, /data-tf-action="preview-copy"/);
  assert.equal(files.isSpreadsheetFile({ name: "sales.xlsx" }), true);
  assert.equal(files.isOfficeFile({ name: "sales.xlsx" }), true);

  await files.openPreview({ path: "/srv/deck.pptx", name: "deck.pptx", type: "file", size: 2048 });
  assert.equal(calls.at(-1).route, "/node/files/preview");
  assert.match(root.innerHTML, /PowerPoint 文本预览/);
  assert.match(root.innerHTML, /Slide 1/);
  assert.match(root.innerHTML, /PowerPoint/);
  assert.equal(files.isPresentationFile({ name: "deck.pptx" }), true);
  assert.equal(files.renderArchivePreview({ loading: false, entries: [] }).includes("压缩包为空"), true);
});
