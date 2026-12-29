const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const root = path.join(__dirname, "..");
const rendererRoot = path.join(root, "src", "renderer");
const terminalFilesSource = fs.readFileSync(
  path.join(rendererRoot, "terminal-files.js"),
  "utf8"
);
const queueSource = fs.readFileSync(
  path.join(rendererRoot, "external-edit-queue.js"),
  "utf8"
);
const queueViewSource = fs.readFileSync(
  path.join(rendererRoot, "external-edit-queue-view.js"),
  "utf8"
);
const queueCss = fs.readFileSync(
  path.join(rendererRoot, "external-edit-queue.css"),
  "utf8"
);
const terminalFilesCss = fs.readFileSync(
  path.join(rendererRoot, "terminal-files.css"),
  "utf8"
);
const indexSource = fs.readFileSync(
  path.join(rendererRoot, "index.html"),
  "utf8"
);

function tick() {
  return new Promise((resolve) => setImmediate(resolve));
}

async function waitFor(predicate, attempts = 800) {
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
    dispatch(type, event) {
      for (const listener of listeners.get(type) || []) listener(event);
    },
    clickAction(action, dataset = {}) {
      const button = {
        dataset: {
          tfAction: action,
          ...dataset
        }
      };
      this.dispatch("click", {
        target: {
          closest(selector) {
            return selector === "[data-tf-action]" ? button : null;
          }
        },
        preventDefault() {},
        stopPropagation() {}
      });
    },
    keydown(key, options = {}) {
      const {
        target = {},
        metaKey = false,
        ctrlKey = false,
        shiftKey = false,
        altKey = false,
        isComposing = false
      } = options;
      let prevented = false;
      let stopped = false;
      this.dispatch("keydown", {
        key,
        target,
        metaKey,
        ctrlKey,
        shiftKey,
        altKey,
        isComposing,
        preventDefault() {
          prevented = true;
        },
        stopPropagation() {
          stopped = true;
        }
      });
      return { prevented, stopped };
    }
  };
}

function loadFilesModule(api) {
  const storage = new Map();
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
      requestAnimationFrame(callback) {
        return setTimeout(callback, 0);
      }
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
  vm.runInContext(queueSource, context, { filename: "external-edit-queue.js" });
  vm.runInContext(queueViewSource, context, {
    filename: "external-edit-queue-view.js"
  });
  vm.runInContext(terminalFilesSource, context, {
    filename: "terminal-files.js"
  });
  return {
    files: context.window.OrbitTerminalFiles,
    context
  };
}

function createExternalApi(options = {}) {
  const wpsExecutable = "/Applications/wpsoffice.app/Contents/MacOS/wpsoffice";
  const chromeExecutable = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
  const calls = [];
  const order = [];
  const files = new Map();
  const sessions = new Map();
  let sequence = 0;

  function addFile(remotePath, patch = {}) {
    const name = remotePath.split("/").pop();
    const record = {
      remotePath,
      name,
      type: "file",
      size: 1024,
      mtime: 100,
      changed: false,
      sha256: "hash-initial",
      contentBase64: Buffer.from("modified report").toString("base64"),
      openError: "",
      checkError: "",
      uploadError: "",
      commitError: "",
      ...patch
    };
    files.set(remotePath, record);
    return record;
  }

  for (const entry of options.files || [{
    path: "/srv/report.docx",
    name: "report.docx"
  }]) {
    addFile(entry.path, entry);
  }

  const api = {
    listExternalApps: async () => {
      calls.push({ route: "listExternalApps" });
      order.push("apps");
      return {
        ok: true,
        apps: [
          { id: "wps", name: "WPS Office", executable: wpsExecutable },
          { id: "chrome", name: "Google Chrome", executable: chromeExecutable }
        ]
      };
    },
    prepareExternalCache: async (payload) => {
      calls.push({ route: "prepareExternalCache", payload });
      order.push("prepare");
      const record = files.get(payload.remotePath);
      if (!record) {
        return { ok: false, code: "FILE_MISSING", error: "remote file missing" };
      }
      sequence += 1;
      const sessionId = `ext_${sequence}`;
      const localPath = `/tmp/orbitdesk-cache/${payload.machineId}/${sessionId}/${payload.name}`;
      sessions.set(sessionId, { ...record, sessionId, localPath });
      return {
        ok: true,
        sessionId,
        localPath,
        localName: payload.name,
        machineId: payload.machineId,
        remotePath: payload.remotePath
      };
    },
    inspectExternalCache: async (payload) => {
      calls.push({ route: "inspectExternalCache", payload });
      order.push("inspect");
      const file = files.get(sessions.get(payload.sessionId)?.remotePath);
      if (!file) {
        return { ok: false, code: "EXTERNAL_SESSION_EXPIRED", error: "expired" };
      }
      if (file.checkError) {
        return { ok: false, code: "CHECK_FAILED", error: file.checkError };
      }
      return {
        ok: true,
        sessionId: payload.sessionId,
        changed: file.changed,
        sha256: file.sha256,
        size: file.size
      };
    },
    discardExternalCache: async (payload) => {
      calls.push({ route: "discardExternalCache", payload });
      order.push("discard");
      sessions.delete(payload.sessionId);
      return { ok: true };
    },
    openExternalFile: async (payload) => {
      calls.push({ route: "openExternalFile", payload });
      order.push("open");
      const file = files.get(payload.remotePath);
      if (file?.openError) {
        return { ok: false, error: file.openError };
      }
      const app = payload.executable === wpsExecutable
        ? "WPS Office"
        : payload.executable === chromeExecutable
          ? "Google Chrome"
          : "默认应用";
      return {
        ok: true,
        sessionId: payload.sessionId,
        localPath: payload.localPath,
        app
      };
    },
    readExternalFileForUpload: async (payload) => {
      calls.push({ route: "readExternalFileForUpload", payload });
      order.push("read");
      const file = files.get(sessions.get(payload.sessionId)?.remotePath);
      if (!file) {
        return { ok: false, code: "EXTERNAL_SESSION_EXPIRED", error: "expired" };
      }
      if (!file.changed) {
        return {
          ok: false,
          unchanged: true,
          code: "EXTERNAL_FILE_UNCHANGED",
          error: "本地文件尚未修改"
        };
      }
      return {
        ok: true,
        sessionId: payload.sessionId,
        contentBase64: file.contentBase64,
        sha256: file.sha256,
        size: file.size
      };
    },
    commitExternalFile: async (payload) => {
      calls.push({ route: "commitExternalFile", payload });
      order.push("commit");
      const file = files.get(sessions.get(payload.sessionId)?.remotePath);
      if (file?.commitError) {
        return {
          ok: false,
          code: "EXTERNAL_FILE_CHANGED_DURING_UPLOAD",
          error: file.commitError
        };
      }
      if (file) {
        file.changed = false;
        file.sha256 = payload.sha256 || file.sha256;
      }
      return { ok: true, sessionId: payload.sessionId };
    },
    showItemInFolder: async (filePath) => {
      calls.push({ route: "showItemInFolder", filePath });
      return { ok: true };
    },
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        order.push("list");
        return {
          ok: true,
          path: payload.path || "/srv",
          entries: [...files.values()].map((file) => ({
            name: file.name,
            path: file.remotePath,
            type: "file",
            size: file.size,
            modified: "Today 09:00"
          }))
        };
      }
      if (route === "/node/files/download") {
        order.push("download");
        const file = files.get(payload.remotePath);
        if (!file) return { ok: false, error: "remote file missing" };
        return { ok: true, bytes: file.size };
      }
      if (route === "/node/files/properties") {
        order.push("properties");
        const file = files.get(payload.path);
        if (!file) return { ok: false, error: "remote file missing" };
        return {
          ok: true,
          type: "file",
          size: file.size,
          mtime: file.mtime
        };
      }
      if (route === "/node/files/uploadBase64") {
        order.push("uploadBase64");
        const file = files.get(payload.remotePath);
        if (!file) return { ok: false, error: "remote file missing" };
        if (file.uploadError) {
          return { ok: false, error: file.uploadError };
        }
        const bytes = Buffer.from(payload.contentBase64, "base64");
        file.mtime += 1;
        file.size = bytes.length;
        file.uploadedBase64 = payload.contentBase64;
        return { ok: true, bytes: bytes.length };
      }
      return { ok: true };
    }
  };
  return {
    api,
    calls,
    order,
    files,
    sessions,
    addFile,
    wpsExecutable,
    chromeExecutable
  };
}

async function mountFiles(api, machine = { id: "m1", name: "Node 1" }) {
  const rootElement = createRoot();
  const { files } = loadFilesModule(api);
  files.mount(rootElement, { api });
  files.reset(machine);
  await files.listRemote("/srv");
  return { rootElement, files };
}

async function openThroughDialog(fixture, options = {}) {
  const { rootElement, files } = fixture;
  if (options.scope === "selection") {
    rootElement.clickAction("external-open", { scope: "selection" });
  } else {
    rootElement.clickAction("external-open", {
      path: options.path || "/srv/report.docx"
    });
  }
  await waitFor(() => Boolean(files.state.externalDialog));
  const appId = options.appId || "wps";
  const appIndex = options.appIndex || "1";
  rootElement.clickAction("external-app", {
    tfExternalApp: appId,
    tfExternalIndex: appIndex
  });
  const expected = options.expectedCount || 1;
  rootElement.clickAction("external-confirm");
  await waitFor(() => {
    const sessions = files.getExternalQueue().sessions("m1");
    return sessions.length >= expected &&
      sessions.slice(0, expected).every((session) =>
        !["queued", "preparing", "downloading", "opening"].includes(session.status)
      );
  });
}

function cleanup(files) {
  files.getExternalQueue()?.dispose();
  files.reset(null);
}

test("single-file queue opens WPS, detects edits and writes back safely", async () => {
  const setup = createExternalApi();
  const fixture = await mountFiles(setup.api);
  const { rootElement, files } = fixture;

  assert.match(rootElement.innerHTML, /data-tf-action="external-open"/);
  assert.match(rootElement.innerHTML, /data-tf-action="download-entry"/);
  setup.order.length = 0;
  await openThroughDialog(fixture);

  assert.deepEqual(setup.order.slice(0, 5), [
    "apps",
    "prepare",
    "download",
    "properties",
    "open"
  ]);
  const opened = setup.calls.find((call) => call.route === "openExternalFile");
  assert.equal(opened.payload.remotePath, "/srv/report.docx");
  assert.equal(opened.payload.machineId, "m1");
  assert.equal(opened.payload.executable, setup.wpsExecutable);
  assert.equal(opened.payload.remoteMtime, 100);
  const controller = files.getExternalQueue();
  let session = controller.sessions("m1")[0];
  assert.equal(session.status, "ready");
  assert.equal(session.appName, "WPS Office");
  assert.match(rootElement.innerHTML, /本机编辑队列/);
  assert.match(rootElement.innerHTML, /WPS Office/);
  assert.match(rootElement.innerHTML, /data-tf-action="external-writeback-changed"[^>]*disabled/);

  rootElement.clickAction("external-reveal", { sessionId: session.id });
  await waitFor(() =>
    setup.calls.some((call) => call.route === "showItemInFolder")
  );
  assert.equal(
    setup.calls.find((call) => call.route === "showItemInFolder").filePath,
    session.localPath
  );

  const file = setup.files.get("/srv/report.docx");
  file.changed = true;
  file.sha256 = "hash-modified";
  rootElement.clickAction("external-check", { sessionId: session.id });
  await waitFor(() => controller.getSession(session.id).status === "changed");
  assert.match(rootElement.innerHTML, /已修改 1/);
  assert.match(rootElement.innerHTML, /data-tf-action="external-writeback-one"/);
  assert.doesNotMatch(
    rootElement.innerHTML,
    /data-tf-action="external-writeback-changed"[^>]*disabled/
  );

  rootElement.clickAction("external-writeback-changed");
  assert.equal(files.state.externalDialog?.confirm, true);
  assert.match(rootElement.innerHTML, /确认回写远程文件/);
  assert.match(rootElement.innerHTML, /\/srv\/report\.docx/);
  setup.order.length = 0;
  rootElement.clickAction("external-writeback-confirm");
  await waitFor(() =>
    controller.getSession(session.id).status === "saved" &&
    !files.state.externalDialog
  );
  assert.deepEqual(setup.order, [
    "properties",
    "read",
    "uploadBase64",
    "commit",
    "properties",
    "list"
  ]);
  const upload = setup.calls.find((call) => call.route === "/node/files/uploadBase64");
  assert.equal(upload.payload.remotePath, "/srv/report.docx");
  assert.equal(upload.payload.contentBase64, file.contentBase64);
  const commit = setup.calls.find((call) => call.route === "commitExternalFile");
  assert.equal(commit.payload.sha256, "hash-modified");
  session = controller.getSession(session.id);
  assert.equal(session.changed, false);
  assert.equal(session.remoteMtime, 101);
  assert.match(rootElement.innerHTML, /已回写 1/);
  cleanup(files);
});

test("multi-file selection opens a queue, checks all and batch writes back", async () => {
  const setup = createExternalApi({
    files: [
      { path: "/srv/a.docx", name: "a.docx" },
      { path: "/srv/b.docx", name: "b.docx" },
      { path: "/srv/c.docx", name: "c.docx" }
    ]
  });
  const fixture = await mountFiles(setup.api);
  const { rootElement, files } = fixture;
  files.state.selectedPaths = new Set(["/srv/a.docx", "/srv/b.docx", "/srv/c.docx"]);
  files.render();
  assert.match(rootElement.innerHTML, /本机应用打开 \(3\)/);
  assert.match(rootElement.innerHTML, /data-scope="selection"/);

  rootElement.clickAction("external-open", { scope: "selection" });
  await waitFor(() => Boolean(files.state.externalDialog));
  assert.match(rootElement.innerHTML, /批量用本机应用打开 \(3\)/);
  assert.match(rootElement.innerHTML, /a\.docx/);
  assert.match(rootElement.innerHTML, /\+[^<]*|b\.docx/);
  rootElement.clickAction("external-app", {
    tfExternalApp: "chrome",
    tfExternalIndex: "2"
  });
  rootElement.clickAction("external-confirm");
  await waitFor(() => {
    const sessions = files.getExternalQueue().sessions("m1");
    return sessions.length === 3 &&
      sessions.every((session) => session.status === "ready");
  });
  const controller = files.getExternalQueue();
  const sessions = controller.sessions("m1");
  assert.equal(
    setup.calls.filter((call) =>
      call.route === "openExternalFile" &&
      call.payload.executable === setup.chromeExecutable
    ).length,
    3
  );
  assert.equal((rootElement.innerHTML.match(/data-ext-session-id=/g) || []).length, 3);
  assert.match(rootElement.innerHTML, /3 个文件/);

  setup.files.get("/srv/a.docx").changed = true;
  setup.files.get("/srv/a.docx").sha256 = "hash-a";
  setup.files.get("/srv/c.docx").changed = true;
  setup.files.get("/srv/c.docx").sha256 = "hash-c";
  rootElement.clickAction("external-check-all");
  await waitFor(() => {
    const current = controller.sessions("m1");
    return current.filter((session) => session.status === "changed").length === 2;
  });
  assert.match(rootElement.innerHTML, /已修改 2/);

  rootElement.clickAction("external-writeback-changed");
  assert.equal(files.state.externalDialog?.sessions.length, 2);
  assert.match(rootElement.innerHTML, /确认回写 2 个远程文件/);
  setup.order.length = 0;
  rootElement.clickAction("external-writeback-confirm");
  await waitFor(() =>
    controller.sessions("m1").filter((session) => session.status === "saved").length === 2
  );
  assert.equal(setup.order.filter((item) => item === "uploadBase64").length, 2);
  assert.equal(setup.order.filter((item) => item === "commit").length, 2);
  assert.match(rootElement.innerHTML, /已回写 2/);
  assert.equal(
    setup.calls.some((call) =>
      call.route === "inspectExternalCache" &&
      call.payload.sessionId === sessions[0].sessionId
    ),
    true
  );
  cleanup(files);
});

test("keyboard shortcut opens all selected supported files and remote conflicts block overwrite", async () => {
  const setup = createExternalApi({
    files: [
      { path: "/srv/one.docx", name: "one.docx" },
      { path: "/srv/two.docx", name: "two.docx" }
    ]
  });
  const fixture = await mountFiles(setup.api);
  const { rootElement, files } = fixture;
  files.state.selectedPaths = new Set(["/srv/one.docx", "/srv/two.docx"]);
  const shortcut = rootElement.keydown("E", {
    ctrlKey: true,
    shiftKey: true
  });
  assert.equal(shortcut.prevented, true);
  await waitFor(() => Boolean(files.state.externalDialog));
  assert.equal(files.state.externalDialog.entries.length, 2);
  rootElement.clickAction("external-cancel");
  assert.equal(files.state.externalDialog, null);

  files.state.selectedPaths = new Set(["/srv/one.docx"]);
  await openThroughDialog(fixture, { path: "/srv/one.docx" });
  const controller = files.getExternalQueue();
  const session = controller.sessions("m1")[0];
  const file = setup.files.get("/srv/one.docx");
  file.changed = true;
  file.sha256 = "hash-conflict";
  file.mtime = 130;
  rootElement.clickAction("external-writeback-one", { sessionId: session.id });
  rootElement.clickAction("external-writeback-confirm");
  await waitFor(() => controller.getSession(session.id).status === "error");
  assert.match(controller.getSession(session.id).error, /远程文件在打开后已被修改/);
  assert.match(rootElement.innerHTML, /失败 1/);
  assert.match(rootElement.innerHTML, /远程文件在打开后已被修改/);
  assert.equal(
    setup.calls.some((call) =>
      call.route === "readExternalFileForUpload" &&
      call.payload.sessionId === session.sessionId
    ),
    false
  );
  rootElement.clickAction("external-dismiss", { sessionId: session.id });
  await waitFor(() => controller.sessions("m1").length === 0);
  assert.doesNotMatch(rootElement.innerHTML, /本机编辑队列/);
  cleanup(files);
});

test("failed local open supports retry, queue persists across nodes and node deletion clears it", async () => {
  const setup = createExternalApi({
    files: [
      {
        path: "/srv/report.docx",
        name: "report.docx",
        openError: "应用启动失败"
      }
    ]
  });
  const fixture = await mountFiles(setup.api);
  const { rootElement, files } = fixture;
  await openThroughDialog(fixture);
  const controller = files.getExternalQueue();
  let session = controller.sessions("m1")[0];
  assert.equal(session.status, "error");
  assert.match(rootElement.innerHTML, /data-tf-action="external-retry-open"/);
  assert.match(rootElement.innerHTML, /应用启动失败/);
  assert.equal(
    setup.calls.some((call) => call.route === "discardExternalCache"),
    true
  );

  setup.files.get("/srv/report.docx").openError = "";
  rootElement.clickAction("external-retry-open", { sessionId: session.id });
  await waitFor(() => controller.getSession(session.id).status === "ready");
  session = controller.getSession(session.id);
  assert.equal(session.changed, false);

  files.show({ id: "m2", name: "Node 2" });
  await files.listRemote("/srv/two");
  assert.equal(controller.sessions("m1").length, 1);
  assert.doesNotMatch(rootElement.innerHTML, /本机编辑队列/);
  files.show({ id: "m1", name: "Node 1" });
  await files.listRemote("/srv");
  assert.match(rootElement.innerHTML, /本机编辑队列/);
  assert.match(rootElement.innerHTML, /report\.docx/);

  files.clearMachine("m1");
  await waitFor(() => controller.sessions("m1").length === 0);
  cleanup(files);
});

test("files over 64 MB do not expose external-open actions", async () => {
  const setup = createExternalApi({
    files: [{
      path: "/srv/huge.iso",
      name: "huge.iso",
      size: 64 * 1024 * 1024 + 1
    }]
  });
  const { rootElement, files } = await mountFiles(setup.api);
  assert.equal(rootElement.innerHTML.includes('data-tf-action="external-open"'), false);
  await files.openPreview({
    path: "/srv/huge.iso",
    name: "huge.iso",
    type: "file",
    size: 64 * 1024 * 1024 + 1
  });
  assert.equal(files.state.preview?.tooLarge, true);
  assert.equal(rootElement.innerHTML.includes('data-tf-action="external-open"'), false);
  cleanup(files);
});

test("external queue UI, bridge, IPC and styles are wired through dedicated modules", () => {
  const main = fs.readFileSync(path.join(root, "src", "main.cjs"), "utf8");
  const preload = fs.readFileSync(path.join(root, "src", "preload.cjs"), "utf8");
  const api = fs.readFileSync(path.join(rendererRoot, "api.js"), "utf8");
  const backend = fs.readFileSync(path.join(root, "src", "ssh-backend.cjs"), "utf8");
  const localService = fs.readFileSync(path.join(root, "src", "local-service.cjs"), "utf8");

  assert.match(main, /orbit:external-file-open/);
  assert.match(main, /orbit:external-cache-prepare/);
  assert.match(main, /orbit:external-upload-begin/);
  assert.match(main, /orbit:external-upload-chunk/);
  assert.match(main, /orbit:external-upload-status/);
  assert.match(main, /orbit:external-upload-finish/);
  assert.match(main, /orbit:external-upload-cancel/);
  assert.match(main, /externalUploadCoordinator\.cancelAll/);
  assert.match(main, /trustedSender\(event\)/);
  assert.match(preload, /prepareExternalCache:/);
  assert.match(preload, /commitExternalFile:/);
  assert.match(preload, /beginExternalUpload:/);
  assert.match(preload, /appendExternalUploadChunk:/);
  assert.match(preload, /inspectExternalUpload:/);
  assert.match(preload, /finishExternalUpload:/);
  assert.match(preload, /cancelExternalUpload:/);
  assert.match(api, /openExternalFile\(/);
  assert.match(api, /beginExternalUpload\(/);
  assert.match(backend, /uploadBuffer/);
  assert.match(localService, /uploadBase64/);
  assert.match(localService, /uploadChunk\/begin/);
  assert.match(indexSource, /external-edit-queue\.js/);
  assert.match(indexSource, /external-edit-queue-view\.js/);
  assert.match(indexSource, /external-edit-queue\.css/);
  assert.match(terminalFilesSource, /OrbitExternalEditQueue/);
  assert.match(terminalFilesSource, /OrbitExternalQueueView/);
  assert.match(terminalFilesSource, /beginExternalUpload/);
  assert.match(terminalFilesSource, /appendExternalUploadChunk/);
  assert.match(terminalFilesSource, /inspectExternalUpload/);
  assert.match(terminalFilesSource, /finishExternalUpload/);
  assert.match(terminalFilesSource, /cancelExternalUpload/);
  assert.match(terminalFilesSource, /data-scope="selection"/);
  assert.match(terminalFilesSource, /external-check-all/);
  assert.match(terminalFilesSource, /external-writeback-confirm/);
  assert.match(queueSource, /openFiles/);
  assert.match(queueSource, /writeBackMany/);
  assert.match(queueViewSource, /data-tf-action="external-check"/);
  assert.match(queueViewSource, /data-tf-action="external-writeback-changed"/);
  assert.match(queueCss, /\.tfiles-external-panel/);
  assert.match(queueCss, /\.tfiles-ext-item/);
  assert.match(terminalFilesCss, /\.tfiles-external-dialog/);
});
