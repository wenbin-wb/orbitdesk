const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const { createLocalService } = require("../src/local-service.cjs");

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

async function waitFor(predicate, timeoutMs = 2500) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await predicate()) return true;
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
  return false;
}

async function addNode(port, name, ip) {
  const added = await request(port, "/node/add", {
    name,
    ip,
    port: 22,
    userName: "root",
    authType: "password",
    authValue: "secret"
  });
  assert.equal(added.code, 200);
  return added.data.id;
}

function partPaths(localPath) {
  const resolved = path.resolve(localPath);
  const partPath = path.join(
    path.dirname(resolved),
    `.${path.basename(resolved)}.orbitdesk-part`
  );
  return {
    localPath: resolved,
    partPath,
    metadataPath: `${partPath}.json`
  };
}

function createProgressBackend() {
  const calls = [];
  const behaviors = new Map();
  return {
    calls,
    behaviors,
    async downloadFile(machine, remotePath, localPath, options) {
      calls.push({
        machineId: machine.id,
        remotePath,
        localPath,
        options
      });
      const behavior = behaviors.get(path.resolve(localPath)) || {
        bytes: 0,
        defer: false
      };
      const paths = partPaths(localPath);
      fs.mkdirSync(path.dirname(paths.localPath), { recursive: true });
      if (behavior.symlinkTarget) {
        try {
          fs.symlinkSync(behavior.symlinkTarget, paths.partPath, "file");
        } catch (error) {
          behavior.symlinkError = error;
        }
      } else if (behavior.bytes > 0) {
        fs.writeFileSync(paths.partPath, Buffer.alloc(behavior.bytes, 0x61));
      }
      const success = {
        ok: true,
        bytes: behavior.finalBytes ?? 10,
        remotePath,
        localPath: paths.localPath,
        partPath: paths.partPath,
        metadataPath: paths.metadataPath
      };
      if (behavior.throwError) {
        throw new Error(behavior.throwError);
      }
      if (!behavior.defer) return success;
      return new Promise((resolve, reject) => {
        behavior.resolve = resolve;
        behavior.reject = reject;
      });
    }
  };
}

test("download progress tracks active bytes, isolates nodes and rejects conflicts", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-download-progress-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const backend = createProgressBackend();
  const service = createLocalService({
    dataDir,
    sshBackend: backend,
    composeScheduler: { autoStart: false },
    transferCleanupIntervalMs: 0
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  authToken = ports.accessToken;
  const nodeA = await addNode(ports.multiPort, "Progress A", "192.0.2.231");
  const nodeB = await addNode(ports.multiPort, "Progress B", "192.0.2.232");

  for (const invalidPath of ["", "bad\npath", "/", dataDir]) {
    const rejected = await request(ports.multiPort, "/node/files/download", {
      id: nodeA,
      remotePath: "/srv/report.bin",
      localPath: invalidPath,
      resume: true
    });
    assert.equal(rejected.code, 400, invalidPath);
  }
  assert.equal(backend.calls.length, 0);

  const targetA = path.join(dataDir, "active-a.bin");
  const pathsA = partPaths(targetA);
  const behaviorA = { bytes: 4, defer: true, finalBytes: 12 };
  backend.behaviors.set(pathsA.localPath, behaviorA);
  const pendingA = request(ports.multiPort, "/node/files/download", {
    id: nodeA,
    remotePath: "/srv/report.bin",
    localPath: targetA,
    resume: true
  });
  assert.equal(await waitFor(() => typeof behaviorA.resolve === "function"), true);

  let progress = await request(ports.multiPort, "/node/files/transferProgress", {
    id: nodeA,
    localPath: targetA
  });
  assert.equal(progress.code, 200);
  assert.equal(progress.data.ok, true);
  assert.equal(progress.data.machineId, nodeA);
  assert.equal(progress.data.active.length, 1);
  assert.equal(progress.data.active[0].localPath, pathsA.localPath);
  assert.equal(progress.data.active[0].partPath, pathsA.partPath);
  assert.equal(progress.data.active[0].bytes, 4);
  assert.equal(progress.data.active[0].startedAt > 0, true);
  assert.equal(progress.data.active[0].updatedAt >= progress.data.active[0].startedAt, true);
  assert.equal(
    Object.prototype.hasOwnProperty.call(progress.data.active[0], "error"),
    false
  );

  const isolated = await request(ports.multiPort, "/node/files/transferProgress", {
    id: nodeB
  });
  assert.equal(isolated.data.machineId, nodeB);
  assert.deepEqual(isolated.data.active, []);
  const filteredOut = await request(
    ports.multiPort,
    "/node/files/transferProgress",
    {
      id: nodeA,
      partPath: path.join(dataDir, ".other.orbitdesk-part")
    }
  );
  assert.deepEqual(filteredOut.data.active, []);
  const filteredPart = await request(
    ports.multiPort,
    "/node/files/transferProgress",
    { id: nodeA, partPath: pathsA.partPath }
  );
  assert.equal(filteredPart.data.active.length, 1);

  const duplicate = await request(ports.multiPort, "/node/files/download", {
    id: nodeA,
    remotePath: "/srv/report-again.bin",
    localPath: targetA,
    resume: true
  });
  assert.equal(duplicate.code, 409);
  assert.equal(backend.calls.length, 1);

  fs.writeFileSync(pathsA.partPath, Buffer.alloc(8, 0x62));
  progress = await request(ports.multiPort, "/node/files/transferProgress", {
    id: nodeA,
    localPath: targetA
  });
  assert.equal(progress.data.active[0].bytes, 8);
  behaviorA.resolve({
    ok: true,
    bytes: 12,
    remotePath: "/srv/report.bin",
    localPath: pathsA.localPath,
    partPath: pathsA.partPath,
    metadataPath: pathsA.metadataPath
  });
  const completedA = await pendingA;
  assert.equal(completedA.code, 200);
  assert.equal(completedA.data.ok, true);
  progress = await request(ports.multiPort, "/node/files/transferProgress", {
    id: nodeA
  });
  assert.deepEqual(progress.data.active, []);

  const victim = path.join(dataDir, "victim.txt");
  fs.writeFileSync(victim, "victim-data");
  const targetB = path.join(dataDir, "active-b.bin");
  const pathsB = partPaths(targetB);
  const behaviorB = {
    bytes: 0,
    defer: true,
    symlinkTarget: victim,
    finalBytes: 10
  };
  backend.behaviors.set(pathsB.localPath, behaviorB);
  const pendingB = request(ports.multiPort, "/node/files/download", {
    id: nodeB,
    remotePath: "/srv/report-b.bin",
    localPath: targetB,
    resume: true
  });
  assert.equal(await waitFor(() => typeof behaviorB.resolve === "function"), true);
  if (!behaviorB.symlinkError) {
    progress = await request(ports.multiPort, "/node/files/transferProgress", {
      id: nodeB,
      localPath: targetB
    });
    assert.equal(progress.data.active.length, 1);
    assert.equal(progress.data.active[0].bytes, 0);
    assert.match(progress.data.active[0].error, /普通文件/);
    assert.equal(fs.readFileSync(victim, "utf8"), "victim-data");
  }
  behaviorB.resolve({
    ok: true,
    bytes: 10,
    remotePath: "/srv/report-b.bin",
    localPath: pathsB.localPath,
    partPath: pathsB.partPath,
    metadataPath: pathsB.metadataPath
  });
  assert.equal((await pendingB).data.ok, true);

  const targetC = path.join(dataDir, "missing-part.bin");
  const pathsC = partPaths(targetC);
  const behaviorC = { bytes: 0, defer: true, finalBytes: 10 };
  backend.behaviors.set(pathsC.localPath, behaviorC);
  const pendingC = request(ports.multiPort, "/node/files/download", {
    id: nodeA,
    remotePath: "/srv/report-c.bin",
    localPath: targetC,
    resume: true
  });
  assert.equal(await waitFor(() => typeof behaviorC.resolve === "function"), true);
  progress = await request(ports.multiPort, "/node/files/transferProgress", {
    id: nodeA,
    localPath: targetC
  });
  assert.equal(progress.data.active[0].bytes, 0);
  assert.ok(progress.data.active[0].error);
  behaviorC.resolve({
    ok: true,
    bytes: 10,
    remotePath: "/srv/report-c.bin",
    localPath: pathsC.localPath,
    partPath: pathsC.partPath,
    metadataPath: pathsC.metadataPath
  });
  assert.equal((await pendingC).data.ok, true);

  const targetThrow = path.join(dataDir, "throws.bin");
  backend.behaviors.set(path.resolve(targetThrow), {
    bytes: 0,
    throwError: "download exploded"
  });
  const thrown = await request(ports.multiPort, "/node/files/download", {
    id: nodeA,
    remotePath: "/srv/throws.bin",
    localPath: targetThrow,
    resume: true
  });
  assert.equal(thrown.code, 400);
  progress = await request(ports.multiPort, "/node/files/transferProgress", {
    id: nodeA
  });
  assert.deepEqual(progress.data.active, []);
});

test("download progress responses are capped at 50 active entries per node", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-download-progress-cap-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const backend = createProgressBackend();
  const service = createLocalService({
    dataDir,
    sshBackend: backend,
    composeScheduler: { autoStart: false },
    transferCleanupIntervalMs: 0
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  authToken = ports.accessToken;
  const nodeId = await addNode(ports.multiPort, "Progress Cap", "192.0.2.233");
  const behaviors = [];
  const requests = [];
  for (let index = 0; index < 51; index += 1) {
    const localPath = path.join(dataDir, `bulk-${index}.bin`);
    const behavior = { bytes: 0, defer: true, finalBytes: 1 };
    backend.behaviors.set(path.resolve(localPath), behavior);
    behaviors.push(behavior);
    requests.push(request(ports.multiPort, "/node/files/download", {
      id: nodeId,
      remotePath: `/srv/bulk-${index}.bin`,
      localPath,
      resume: true
    }));
  }
  assert.equal(
    await waitFor(() => behaviors.every((item) => typeof item.resolve === "function")),
    true
  );
  const progress = await request(ports.multiPort, "/node/files/transferProgress", {
    id: nodeId
  });
  assert.equal(progress.data.active.length, 50);
  for (const behavior of behaviors) {
    const localPath = behavior === behaviors[0]
      ? path.join(dataDir, "bulk-0.bin")
      : "";
    behavior.resolve({
      ok: true,
      bytes: 1,
      remotePath: "/srv/bulk.bin",
      localPath,
      partPath: "",
      metadataPath: ""
    });
  }
  await Promise.all(requests);
});

async function waitForUi(predicate, attempts = 500) {
  for (let attempt = 0; attempt < attempts; attempt += 1) {
    if (predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
  throw new Error("condition was not met");
}

function createRoot() {
  return {
    innerHTML: "",
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
    addEventListener() {},
    removeEventListener() {},
    contains() {
      return true;
    }
  };
}

const uiSource = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "terminal-files.js"),
  "utf8"
);

function loadUi(api, options = {}) {
  const context = {
    window: {
      OrbitApi: api,
      localStorage: {
        getItem: () => null,
        setItem: () => {},
        removeItem: () => {}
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
    TextEncoder,
    Intl
  };
  vm.createContext(context);
  vm.runInContext(uiSource, context, { filename: "terminal-files.js" });
  const files = context.window.OrbitTerminalFiles;
  const root = createRoot();
  files.mount(root, { api, ...options });
  files.reset({ id: "machine-progress", name: "Progress Node" });
  return files;
}

test("download transfer polling updates monotonic bytes and stops after completion", async () => {
  const downloads = [];
  const progressPayloads = [];
  let progressCalls = 0;
  const api = {
    async chooseSavePath() {
      return { canceled: false, filePath: "/tmp/ui-progress.bin" };
    },
    async multiPost(route, payload) {
      if (route === "/node/files/download") {
        return new Promise((resolve) => downloads.push(resolve));
      }
      if (route === "/node/files/transferProgress") {
        progressCalls += 1;
        progressPayloads.push(payload);
        return {
          ok: true,
          machineId: payload.id,
          active: [{
            localPath: "/tmp/ui-progress.bin",
            partPath: "/tmp/.ui-progress.bin.orbitdesk-part",
            bytes: progressCalls === 1 ? 40 : 20,
            startedAt: Date.now(),
            updatedAt: Date.now()
          }]
        };
      }
      if (route === "/node/files/transferPartials") {
        return { ok: true, partials: [] };
      }
      return { ok: true };
    }
  };
  const files = loadUi(api, { downloadProgressPollMs: 15 });
  assert.equal(files.TRANSFER_PROGRESS_POLL_MS, 600);
  await files.downloadEntry({
    path: "/srv/big.bin",
    name: "big.bin",
    size: 100
  });
  await waitForUi(() => progressCalls >= 3);
  let item = files.getTransferQueue("machine-progress").items[0];
  assert.equal(item.status, "running");
  assert.equal(item.transferredBytes, 40);
  assert.ok(progressPayloads.every((payload) =>
    payload.id === "machine-progress" &&
    payload.localPath === "/tmp/ui-progress.bin"
  ));
  downloads[0]({ ok: true, bytes: 100 });
  await waitForUi(() =>
    files.getTransferQueue("machine-progress").items[0]?.status === "completed"
  );
  item = files.getTransferQueue("machine-progress").items[0];
  assert.equal(item.transferredBytes, 100);
  const callsAtCompletion = progressCalls;
  await new Promise((resolve) => setTimeout(resolve, 55));
  assert.equal(progressCalls, callsAtCompletion);
  assert.match(uiSource, /setTimeout\(/);
  assert.doesNotMatch(
    uiSource.slice(
      uiSource.indexOf("function startDownloadProgressPolling"),
      uiSource.indexOf("async function executeTransfer")
    ),
    /setInterval/
  );
});

test("download polling stops silently on errors and generation changes", async () => {
  const downloads = [];
  const toasts = [];
  let progressCalls = 0;
  const api = {
    async chooseSavePath() {
      return { canceled: false, filePath: "/tmp/ui-error.bin" };
    },
    async multiPost(route, payload) {
      if (route === "/node/files/download") {
        return new Promise((resolve) => downloads.push(resolve));
      }
      if (route === "/node/files/transferProgress") {
        progressCalls += 1;
        throw new Error("progress endpoint unavailable");
      }
      if (route === "/node/files/transferPartials") {
        return { ok: true, partials: [] };
      }
      return { ok: true };
    }
  };
  const files = loadUi(api, {
    downloadProgressPollMs: 12,
    toast: (message, kind) => toasts.push({ message, kind })
  });
  await files.downloadEntry({
    path: "/srv/error.bin",
    name: "error.bin",
    size: 20
  });
  await waitForUi(() => progressCalls >= 1);
  await new Promise((resolve) => setTimeout(resolve, 45));
  assert.equal(progressCalls, 1);
  assert.equal(toasts.some((entry) => entry.kind === "error"), false);
  downloads[0]({ ok: true, bytes: 20 });
  await waitForUi(() =>
    files.getTransferQueue("machine-progress").items[0]?.status === "completed"
  );

  const generationDownloads = [];
  let generationProgressCalls = 0;
  const generationApi = {
    async chooseSavePath() {
      return { canceled: false, filePath: "/tmp/ui-generation.bin" };
    },
    async multiPost(route, payload) {
      if (route === "/node/files/download") {
        return new Promise((resolve) => generationDownloads.push(resolve));
      }
      if (route === "/node/files/transferProgress") {
        generationProgressCalls += 1;
        return {
          ok: true,
          machineId: payload.id,
          active: [{
            localPath: "/tmp/ui-generation.bin",
            partPath: "/tmp/.ui-generation.bin.orbitdesk-part",
            bytes: 5,
            startedAt: Date.now(),
            updatedAt: Date.now()
          }]
        };
      }
      if (route === "/node/files/transferPartials") {
        return { ok: true, partials: [] };
      }
      return { ok: true };
    }
  };
  const generationFiles = loadUi(generationApi, {
    downloadProgressPollMs: 12
  });
  await generationFiles.downloadEntry({
    path: "/srv/generation.bin",
    name: "generation.bin",
    size: 10
  });
  await waitForUi(() => generationProgressCalls >= 1);
  generationFiles.reset({ id: "other-machine", name: "Other" });
  const callsAfterReset = generationProgressCalls;
  await new Promise((resolve) => setTimeout(resolve, 40));
  assert.equal(generationProgressCalls, callsAfterReset);
  generationDownloads[0]({ ok: true, bytes: 10 });
  await waitForUi(() =>
    generationFiles.getTransferQueue("machine-progress")
      .items[0]?.status === "completed"
  );
});
