const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const rootDir = path.join(__dirname, "..");
const terminalFilesSource = fs.readFileSync(
  path.join(rootDir, "src", "renderer", "terminal-files.js"),
  "utf8"
);
const terminalFilesCss = fs.readFileSync(
  path.join(rootDir, "src", "renderer", "terminal-files.css"),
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

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

function createRoot() {
  const listeners = new Map();
  return {
    innerHTML: "",
    addEventListener(type, listener) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(listener);
    },
    removeEventListener(type, listener) {
      listeners.get(type)?.delete(listener);
    },
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
    contains() {
      return true;
    },
    clickAction(action, dataset = {}) {
      const button = {
        dataset: {
          tfAction: action,
          ...dataset
        }
      };
      for (const listener of listeners.get("click") || []) {
        listener({
          target: {
            closest(selector) {
              return selector === "[data-tf-action]" ? button : null;
            }
          },
          preventDefault() {},
          stopPropagation() {}
        });
      }
    }
  };
}

function loadFilesModule(api) {
  const storage = new Map();
  const notifications = [];
  const context = {
    window: {
      OrbitApi: api,
      localStorage: {
        getItem: (key) => storage.get(key) ?? null,
        setItem: (key, value) => storage.set(key, String(value)),
        removeItem: (key) => storage.delete(key)
      },
      addEventListener() {},
      removeEventListener() {},
      requestAnimationFrame: (callback) => setTimeout(callback, 0)
    },
    document: {
      documentElement: { lang: "zh-CN" },
      activeElement: null,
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
  context.window.window = context.window;
  context.window.document = context.document;
  vm.createContext(context);
  vm.runInContext(terminalFilesSource, context, {
    filename: "terminal-files.js"
  });
  const root = createRoot();
  const files = context.window.OrbitTerminalFiles;
  files.mount(root, {
    api,
    translate: (zh) => zh,
    toast: (message, kind) => notifications.push({ message, kind })
  });
  return { files, root, notifications };
}

function createArchiveApi(options = {}) {
  const calls = [];
  const pending = new Map();
  const state = {
    brokenFails: options.brokenFails !== false
  };
  const readmeText = "Archive <b>readme</b> & content";
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return {
          ok: true,
          path: payload.path || "/srv",
          entries: [{
            name: "bundle.zip",
            path: "/srv/bundle.zip",
            type: "file",
            size: 2048,
            modified: "Today 09:00"
          }]
        };
      }
      if (route === "/node/files/read") {
        return {
          ok: true,
          binary: true,
          encoding: "base64",
          bytes: 4,
          content: Buffer.from("PK\u0003\u0004").toString("base64")
        };
      }
      if (route === "/node/files/archiveList") {
        return {
          ok: true,
          format: "zip",
          entries: [
            "docs/",
            "docs/readme.txt",
            "bin/app",
            "docs/image.png",
            "docs/guide.pdf",
            "docs/sheet.xlsx",
            "docs/broken.bin",
            "docs/long.txt",
            "docs/empty.txt",
            "docs/evil<img src=x>.txt"
          ],
          count: 10,
          truncated: false
        };
      }
      if (route === "/node/files/archiveEntry") {
        if (pending.has(payload.entry)) {
          return pending.get(payload.entry).promise;
        }
        if (payload.entry === "docs/readme.txt") {
          return {
            ok: true,
            entry: payload.entry,
            name: "readme.txt",
            kind: "text",
            binary: false,
            encoding: "utf8",
            bytes: Buffer.byteLength(readmeText, "utf8"),
            content: readmeText
          };
        }
        if (payload.entry === "bin/app") {
          return {
            ok: true,
            entry: payload.entry,
            name: "app",
            kind: "binary",
            binary: true,
            encoding: "base64",
            bytes: 4,
            content: Buffer.from([0, 1, 2, 255]).toString("base64")
          };
        }
        if (payload.entry === "docs/image.png") {
          return {
            ok: true,
            entry: payload.entry,
            name: "image.png",
            kind: "image",
            binary: true,
            encoding: "base64",
            bytes: 4,
            mime: "image/png",
            content: Buffer.from([137, 80, 78, 71]).toString("base64")
          };
        }
        if (payload.entry === "docs/guide.pdf") {
          return {
            ok: true,
            entry: payload.entry,
            name: "guide.pdf",
            kind: "pdf",
            bytes: 300,
            pageCount: 2,
            text: "PDF archive text",
            truncated: false
          };
        }
        if (payload.entry === "docs/sheet.xlsx") {
          return {
            ok: true,
            entry: payload.entry,
            name: "sheet.xlsx",
            kind: "xlsx",
            bytes: 300,
            text: "Sheet: Archive",
            truncated: false
          };
        }
        if (payload.entry === "docs/broken.bin") {
          if (state.brokenFails) {
            return { ok: false, error: "<script>entry too large</script>" };
          }
          return {
            ok: true,
            entry: payload.entry,
            name: "broken.bin",
            kind: "text",
            binary: false,
            encoding: "utf8",
            bytes: 5,
            content: "fixed"
          };
        }
        if (payload.entry === "docs/long.txt") {
          return {
            ok: true,
            entry: payload.entry,
            name: "long.txt",
            kind: "text",
            binary: false,
            encoding: "utf8",
            bytes: 200005,
            content: "x".repeat(200005)
          };
        }
        if (payload.entry === "docs/empty.txt") {
          return {
            ok: true,
            entry: payload.entry,
            name: "empty.txt",
            kind: "text",
            binary: false,
            encoding: "utf8",
            bytes: 0,
            content: ""
          };
        }
      }
      return { ok: true };
    }
  };
  return { api, calls, pending, state, readmeText };
}

async function openArchive(files) {
  await files.listRemote("/srv");
  await files.openPreview({
    path: "/srv/bundle.zip",
    name: "bundle.zip",
    type: "file",
    size: 2048
  });
  await files.loadArchivePreview();
}

test("archive entry preview renders safe text, images, PDF/Office and binary hex views", async () => {
  const setup = createArchiveApi();
  const { files, root } = loadFilesModule(setup.api);
  files.reset({ id: "machine-a", name: "Node A" }, { path: "/srv" });
  await openArchive(files);

  assert.match(root.innerHTML, /data-tf-action="preview-archive-entry" data-tf-entry="docs\/readme\.txt"/);
  assert.match(root.innerHTML, /data-tf-action="preview-archive-entry" data-tf-entry="bin\/app"/);
  assert.equal(root.innerHTML.includes('data-tf-entry="docs/"'), false);
  assert.equal(root.innerHTML.includes("<img src=x>"), false);
  assert.match(root.innerHTML, /docs\/evil&lt;img src=x&gt;\.txt/);

  root.clickAction("preview-archive-entry", { tfEntry: "docs/readme.txt" });
  assert.match(root.innerHTML, /正在读取压缩包内文件/);
  await waitFor(() =>
    files.state.preview?.archive?.member?.loading === false &&
    files.state.preview.archive.member.entry === "docs/readme.txt"
  );
  const readmeCall = setup.calls.find((call) =>
    call.route === "/node/files/archiveEntry" &&
    call.payload.entry === "docs/readme.txt"
  );
  assert.equal(readmeCall.payload.path, "/srv/bundle.zip");
  assert.equal(readmeCall.payload.id, "machine-a");
  assert.match(root.innerHTML, /data-tf-action="preview-archive-back"/);
  assert.match(root.innerHTML, /Readme\.txt|readme\.txt/i);
  assert.match(root.innerHTML, /Archive &lt;b&gt;readme&lt;\/b&gt; &amp; content/);
  assert.equal(root.innerHTML.includes("<b>readme</b>"), false);

  root.clickAction("preview-archive-back");
  assert.equal(files.state.preview.archive.member, null);
  assert.match(root.innerHTML, /data-tf-action="preview-archive-entry"/);

  root.clickAction("preview-archive-entry", { tfEntry: "docs/image.png" });
  await waitFor(() =>
    files.state.preview.archive.member?.loading === false &&
    files.state.preview.archive.member?.kind === "image"
  );
  assert.match(root.innerHTML, /<img src="data:image\/png;base64,iVBORw=="/);

  root.clickAction("preview-archive-entry", { tfEntry: "bin/app" });
  await waitFor(() =>
    files.state.preview.archive.member?.loading === false &&
    files.state.preview.archive.member?.entry === "bin/app"
  );
  assert.match(root.innerHTML, /00000000\s+00 01 02 ff/);
  assert.match(root.innerHTML, /二进制预览|Binary preview/);

  root.clickAction("preview-archive-entry", { tfEntry: "docs/guide.pdf" });
  await waitFor(() =>
    files.state.preview.archive.member?.loading === false &&
    files.state.preview.archive.member?.entry === "docs/guide.pdf"
  );
  assert.match(root.innerHTML, /PDF 文本预览（压缩包内）/);
  assert.match(root.innerHTML, /PDF archive text/);
  assert.match(root.innerHTML, /2 页/);

  root.clickAction("preview-archive-entry", { tfEntry: "docs/sheet.xlsx" });
  await waitFor(() =>
    files.state.preview.archive.member?.loading === false &&
    files.state.preview.archive.member?.entry === "docs/sheet.xlsx"
  );
  assert.match(root.innerHTML, /Excel 文本预览（压缩包内）/);
  assert.match(root.innerHTML, /Sheet: Archive/);
  let prevented = false;
  let stopped = false;
  assert.equal(files.handleKeydown({
    key: "Escape",
    target: {},
    isComposing: false,
    preventDefault() {
      prevented = true;
    },
    stopPropagation() {
      stopped = true;
    }
  }), true);
  assert.equal(prevented, true);
  assert.equal(stopped, true);
  assert.equal(files.state.preview.archive.member, null);

  root.clickAction("preview-archive-entry", { tfEntry: "docs/long.txt" });
  await waitFor(() =>
    files.state.preview.archive.member?.loading === false &&
    files.state.preview.archive.member?.entry === "docs/long.txt"
  );
  assert.match(root.innerHTML, /仅显示前 200,000 字符/);
  assert.equal((root.innerHTML.match(/x/g) || []).length >= 200000, true);

  root.clickAction("preview-archive-entry", { tfEntry: "docs/empty.txt" });
  await waitFor(() =>
    files.state.preview.archive.member?.loading === false &&
    files.state.preview.archive.member?.entry === "docs/empty.txt"
  );
  assert.match(root.innerHTML, /空文件/);
  files.reset(null);
});

test("archive entry preview handles errors, retry, unsafe names and back navigation", async () => {
  const setup = createArchiveApi();
  const { files, root, notifications } = loadFilesModule(setup.api);
  files.reset({ id: "machine-a", name: "Node A" }, { path: "/srv" });
  await openArchive(files);

  assert.equal(files.archiveEntryPreviewable("../secret.txt"), false);
  assert.equal(files.archiveEntryPreviewable("-flag"), false);
  assert.equal(files.archiveEntryPreviewable("docs/*.txt"), false);
  assert.equal(files.archiveEntryPreviewable("docs/"), false);
  assert.equal(files.archiveEntryPreviewable("docs/a.txt"), true);
  const beforeUnsafe = setup.calls.length;
  assert.equal(await files.loadArchiveEntry("../secret.txt"), false);
  assert.equal(setup.calls.length, beforeUnsafe);
  assert.match(notifications.at(-1).message, /不支持在线预览/);

  root.clickAction("preview-archive-entry", { tfEntry: "docs/broken.bin" });
  await waitFor(() => files.state.preview.archive.member?.error);
  assert.match(root.innerHTML, /&lt;script&gt;entry too large&lt;\/script&gt;/);
  assert.equal(root.innerHTML.includes("<script>entry too large</script>"), false);
  assert.match(root.innerHTML, /data-tf-action="preview-archive-entry-retry"/);
  setup.state.brokenFails = false;
  root.clickAction("preview-archive-entry-retry");
  await waitFor(() =>
    files.state.preview.archive.member?.loading === false &&
    !files.state.preview.archive.member.error
  );
  assert.match(root.innerHTML, /fixed/);
  assert.ok(
    setup.calls.filter((call) =>
      call.route === "/node/files/archiveEntry" &&
      call.payload.entry === "docs/broken.bin"
    ).length >= 2
  );
  files.reset(null);
});

test("archive entry preview discards stale entry, back and node-switch responses", async () => {
  const setup = createArchiveApi();
  const { files, root } = loadFilesModule(setup.api);
  files.reset({ id: "machine-a", name: "Node A" }, { path: "/srv" });
  await openArchive(files);

  const first = deferred();
  const second = deferred();
  setup.pending.set("docs/readme.txt", first);
  setup.pending.set("bin/app", second);
  root.clickAction("preview-archive-entry", { tfEntry: "docs/readme.txt" });
  root.clickAction("preview-archive-entry", { tfEntry: "bin/app" });
  second.resolve({
    ok: true,
    entry: "bin/app",
    name: "app",
    kind: "text",
    binary: false,
    encoding: "utf8",
    bytes: 6,
    content: "latest"
  });
  await waitFor(() => files.state.preview.archive.member?.entry === "bin/app");
  first.resolve({
    ok: true,
    entry: "docs/readme.txt",
    name: "readme.txt",
    kind: "text",
    binary: false,
    encoding: "utf8",
    bytes: 5,
    content: "stale"
  });
  await tick();
  await tick();
  assert.equal(files.state.preview.archive.member.entry, "bin/app");
  assert.match(root.innerHTML, /latest/);
  assert.equal(root.innerHTML.includes("stale"), false);

  const pendingAfterBack = deferred();
  setup.pending.set("docs/readme.txt", pendingAfterBack);
  root.clickAction("preview-archive-entry", { tfEntry: "docs/readme.txt" });
  root.clickAction("preview-archive-back");
  assert.equal(files.state.preview.archive.member, null);
  pendingAfterBack.resolve({
    ok: true,
    entry: "docs/readme.txt",
    name: "readme.txt",
    kind: "text",
    binary: false,
    encoding: "utf8",
    bytes: 5,
    content: "late"
  });
  await tick();
  await tick();
  assert.equal(files.state.preview.archive.member, null);
  assert.match(root.innerHTML, /data-tf-action="preview-archive-entry"/);

  const pendingAfterSwitch = deferred();
  setup.pending.set("docs/readme.txt", pendingAfterSwitch);
  root.clickAction("preview-archive-entry", { tfEntry: "docs/readme.txt" });
  files.reset({ id: "machine-b", name: "Node B" }, { path: "/" });
  pendingAfterSwitch.resolve({
    ok: true,
    entry: "docs/readme.txt",
    name: "readme.txt",
    kind: "text",
    content: "wrong node"
  });
  await tick();
  await tick();
  assert.equal(files.state.machineId, "machine-b");
  assert.equal(files.state.preview, null);
  assert.equal(root.innerHTML.includes("wrong node"), false);
  files.reset(null);
});

test("archive member preview backend and UI are statically wired with strict limits", () => {
  const backend = fs.readFileSync(
    path.join(rootDir, "src", "ssh-backend.cjs"),
    "utf8"
  );
  const localService = fs.readFileSync(
    path.join(rootDir, "src", "local-service.cjs"),
    "utf8"
  );
  assert.match(backend, /ARCHIVE_PREVIEW_MAX_BYTES = 2 \* 1024 \* 1024/);
  assert.match(backend, /ARCHIVE_PREVIEW_MAX_ARCHIVE_BYTES = 512 \* 1024 \* 1024/);
  assert.match(backend, /function normalizeArchiveEntryTarget/);
  assert.match(backend, /async function readArchiveEntry/);
  assert.match(backend, /orbitdesk-archive-preview\.XXXXXX/);
  assert.match(backend, /trap cleanup EXIT HUP INT TERM/);
  assert.match(backend, /head -c \$\{ARCHIVE_PREVIEW_MAX_BYTES \+ 1\}/);
  assert.match(backend, /__OD_ARCHIVE_ENTRY_BYTES__/);
  assert.match(localService, /\/node\/files\/archiveEntry/);
  assert.match(localService, /sshBackend\.readArchiveEntry/);
  assert.match(localService, /ARCHIVE_PREVIEW_IMAGE_MIME_TYPES/);
  assert.match(terminalFilesSource, /\/node\/files\/archiveEntry/);
  assert.match(terminalFilesSource, /data-tf-action="preview-archive-entry"/);
  assert.match(terminalFilesSource, /data-tf-action="preview-archive-back"/);
  assert.match(terminalFilesSource, /data-tf-action="preview-archive-entry-retry"/);
  assert.match(terminalFilesCss, /\.tfiles-archive-entry/);
  assert.match(terminalFilesCss, /\.tfiles-archive-member-head/);
  assert.match(terminalFilesCss, /\.tfiles-archive-member-image/);
});
