const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");
const { removeDownloadPartials } = require("../src/ssh-backend.cjs");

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

async function waitFor(predicate, timeoutMs = 2000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await predicate()) return true;
    await new Promise((resolve) => setTimeout(resolve, 10));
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

function downloadPaths(localPath) {
  const partPath = path.join(
    path.dirname(localPath),
    `.${path.basename(localPath)}.orbitdesk-part`
  );
  return {
    partPath,
    metadataPath: `${partPath}.json`
  };
}

function createFakeBackend(options = {}) {
  const calls = [];
  const state = {
    failUpload: false,
    failDownload: false,
    failCleanupOnce: false,
    alwaysFailCleanup: false
  };
  return {
    calls,
    state,
    async uploadFile(machine, localPath, remotePath) {
      calls.push({ type: "upload", machineId: machine.id, localPath, remotePath });
      const partPath = `/srv/.${path.posix.basename(remotePath)}.orbitdesk-0123456789abcdef.part`;
      if (state.failUpload) {
        return {
          ok: false,
          resumable: true,
          partialBytes: 4,
          totalBytes: 10,
          bytes: 4,
          remotePath,
          localPath: `/resolved${localPath}`,
          partPath,
          metadataPath: "",
          error: "upload interrupted"
        };
      }
      return {
        ok: true,
        bytes: 10,
        remotePath,
        localPath: `/resolved${localPath}`,
        partPath,
        metadataPath: ""
      };
    },
    async downloadFile(machine, remotePath, localPath) {
      calls.push({ type: "download", machineId: machine.id, remotePath, localPath });
      const paths = downloadPaths(localPath);
      if (state.failDownload) {
        fs.mkdirSync(path.dirname(localPath), { recursive: true });
        fs.writeFileSync(paths.partPath, "abcd");
        fs.writeFileSync(paths.metadataPath, JSON.stringify({
          remotePath,
          size: 10,
          modified: "Dec 25 12:00"
        }));
        return {
          ok: false,
          resumable: true,
          partialBytes: 4,
          totalBytes: 10,
          bytes: 4,
          remotePath,
          localPath,
          ...paths,
          error: "download interrupted"
        };
      }
      removeDownloadPartials(paths.partPath, paths.metadataPath);
      return {
        ok: true,
        bytes: 10,
        remotePath,
        localPath,
        ...paths
      };
    },
    async cleanupTransferPartial(machine, entry) {
      calls.push({
        type: "cleanup",
        machineId: machine?.id || "",
        entryId: entry.id,
        kind: entry.kind,
        partPath: entry.partPath
      });
      if (state.alwaysFailCleanup ||
          (state.failCleanupOnce && entry.kind === "upload")) {
        state.failCleanupOnce = false;
        return {
          ok: false,
          removed: false,
          error: "cleanup failed"
        };
      }
      if (entry.kind === "download") {
        return removeDownloadPartials(entry.partPath, entry.metadataPath);
      }
      return { ok: true, removed: true, error: "" };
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
  };
}

test("resumable failures are tracked, sanitized and cleared after success", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-partial-track-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  let clock = Date.now();
  const backend = createFakeBackend();
  let service = createLocalService({
    dataDir,
    sshBackend: backend,
    composeScheduler: { autoStart: false },
    transferPartTtlMs: 60_000,
    transferCleanupIntervalMs: 0,
    transferNow: () => clock
  });
  let ports = await service.start(0);
  context.after(() => ports?.close?.());
  authToken = ports.accessToken;
  const nodeA = await addNode(ports.multiPort, "Partial A", "192.0.2.201");
  const nodeB = await addNode(ports.multiPort, "Partial B", "192.0.2.202");
  const downloadTarget = path.join(dataDir, "downloads", "report.bin");

  backend.state.failDownload = true;
  const downloadFailed = await request(ports.multiPort, "/node/files/download", {
    id: nodeA,
    remotePath: "/srv/report.bin",
    localPath: downloadTarget,
    resume: true
  });
  assert.equal(downloadFailed.data.ok, false);
  assert.equal(downloadFailed.data.resumable, true);

  backend.state.failUpload = true;
  const uploadFailed = await request(ports.multiPort, "/node/files/upload", {
    id: nodeA,
    localPath: "/tmp/local-a.bin",
    remotePath: "/srv/upload-a.bin",
    resume: true
  });
  assert.equal(uploadFailed.data.ok, false);
  assert.equal(uploadFailed.data.resumable, true);

  let listed = await request(ports.multiPort, "/node/files/transferPartials", {
    id: nodeA,
    action: "list"
  });
  assert.equal(listed.code, 200);
  assert.equal(listed.data.ok, true);
  assert.equal(listed.data.count, 2);
  assert.equal(listed.data.expiredCount, 0);
  assert.deepEqual(
    listed.data.partials.map((entry) => [entry.kind, entry.name, entry.size]).sort(),
    [
      ["download", "report.bin", 4],
      ["upload", "upload-a.bin", 4]
    ]
  );
  for (const entry of listed.data.partials) {
    assert.equal(Object.prototype.hasOwnProperty.call(entry, "remotePath"), false);
    assert.equal(Object.prototype.hasOwnProperty.call(entry, "localPath"), false);
    assert.equal(Object.prototype.hasOwnProperty.call(entry, "partPath"), false);
    assert.equal(Object.prototype.hasOwnProperty.call(entry, "metadataPath"), false);
    assert.equal(entry.expired, false);
  }
  assert.equal(JSON.stringify(listed.data).includes(dataDir), false);
  const isolated = await request(ports.multiPort, "/node/files/transferPartials", {
    id: nodeB,
    action: "list"
  });
  assert.equal(isolated.data.count, 0);

  const rawBefore = JSON.parse(
    fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8")
  );
  const uploadRecordBefore = rawBefore.transferPartials.find((entry) =>
    entry.kind === "upload"
  );
  assert.ok(uploadRecordBefore.createdAt);
  clock += 5_000;
  const uploadFailedAgain = await request(ports.multiPort, "/node/files/upload", {
    id: nodeA,
    localPath: "/tmp/local-a.bin",
    remotePath: "/srv/upload-a.bin",
    resume: true
  });
  assert.equal(uploadFailedAgain.data.ok, false);
  const rawUpdated = JSON.parse(
    fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8")
  );
  const uploadRecordUpdated = rawUpdated.transferPartials.find((entry) =>
    entry.kind === "upload"
  );
  assert.equal(uploadRecordUpdated.id, uploadRecordBefore.id);
  assert.equal(uploadRecordUpdated.createdAt, uploadRecordBefore.createdAt);
  assert.equal(uploadRecordUpdated.updatedAt, clock);
  assert.equal(
    rawUpdated.transferPartials.filter((entry) =>
      entry.machineId === nodeA && entry.kind === "upload"
    ).length,
    1
  );

  backend.state.failDownload = false;
  const downloadSucceeded = await request(ports.multiPort, "/node/files/download", {
    id: nodeA,
    remotePath: "/srv/report.bin",
    localPath: downloadTarget,
    resume: true
  });
  assert.equal(downloadSucceeded.data.ok, true);
  listed = await request(ports.multiPort, "/node/files/transferPartials", {
    id: nodeA,
    action: "list"
  });
  assert.deepEqual(
    listed.data.partials.map((entry) => entry.kind),
    ["upload"]
  );
  assert.equal(fs.existsSync(downloadPaths(downloadTarget).partPath), false);
  assert.equal(fs.existsSync(downloadPaths(downloadTarget).metadataPath), false);

  backend.state.failUpload = false;
  const uploadSucceeded = await request(ports.multiPort, "/node/files/upload", {
    id: nodeA,
    localPath: "/tmp/local-a.bin",
    remotePath: "/srv/upload-a.bin",
    resume: true
  });
  assert.equal(uploadSucceeded.data.ok, true);
  listed = await request(ports.multiPort, "/node/files/transferPartials", {
    id: nodeA,
    action: "list"
  });
  assert.equal(listed.data.count, 0);

  await ports.close();
  service = createLocalService({
    dataDir,
    sshBackend: backend,
    composeScheduler: { autoStart: false },
    transferPartTtlMs: 60_000,
    transferCleanupIntervalMs: 0,
    transferNow: () => clock
  });
  ports = await service.start(0);
  authToken = ports.accessToken;
  const recovered = await request(ports.multiPort, "/node/files/transferPartials", {
    id: nodeA,
    action: "list"
  });
  assert.equal(recovered.data.count, 0);
  await ports.close();
});

test("manual partial cleanup requires confirmation and isolates nodes with force support", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-partial-manual-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  let clock = Date.now();
  const backend = createFakeBackend();
  const service = createLocalService({
    dataDir,
    sshBackend: backend,
    composeScheduler: { autoStart: false },
    transferPartTtlMs: 60_000,
    transferCleanupIntervalMs: 0,
    transferNow: () => clock
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  authToken = ports.accessToken;
  const nodeA = await addNode(ports.multiPort, "Cleanup A", "192.0.2.211");
  const nodeB = await addNode(ports.multiPort, "Cleanup B", "192.0.2.212");
  const targetA = path.join(dataDir, "cleanup-a.bin");
  const targetB = path.join(dataDir, "cleanup-b.bin");

  backend.state.failDownload = true;
  backend.state.failUpload = true;
  await request(ports.multiPort, "/node/files/download", {
    id: nodeA,
    remotePath: "/srv/cleanup-a.bin",
    localPath: targetA,
    resume: true
  });
  await request(ports.multiPort, "/node/files/upload", {
    id: nodeA,
    localPath: "/tmp/cleanup-a-upload.bin",
    remotePath: "/srv/cleanup-a-upload.bin",
    resume: true
  });
  await request(ports.multiPort, "/node/files/upload", {
    id: nodeB,
    localPath: "/tmp/cleanup-b-upload.bin",
    remotePath: "/srv/cleanup-b-upload.bin",
    resume: true
  });
  clock += 60_000;

  const cleanupCallsBefore = backend.calls.filter((call) =>
    call.type === "cleanup"
  ).length;
  const unconfirmed = await request(ports.multiPort, "/node/files/transferPartials", {
    id: nodeA,
    action: "cleanup"
  });
  assert.equal(unconfirmed.code, 400);
  assert.match(unconfirmed.msg, /确认/);
  assert.equal(
    backend.calls.filter((call) => call.type === "cleanup").length,
    cleanupCallsBefore
  );

  backend.state.failCleanupOnce = true;
  const partialFailure = await request(
    ports.multiPort,
    "/node/files/transferPartials",
    { id: nodeA, action: "cleanup", confirm: true }
  );
  assert.equal(partialFailure.code, 200);
  assert.equal(partialFailure.data.ok, false);
  assert.equal(partialFailure.data.removed, 1);
  assert.equal(partialFailure.data.failed, 1);
  assert.equal(partialFailure.data.remaining, 1);
  assert.equal(partialFailure.data.totalRemaining, 2);
  assert.equal(fs.existsSync(downloadPaths(targetA).partPath), false);
  assert.equal(fs.existsSync(downloadPaths(targetA).metadataPath), false);
  const cleanupForA = backend.calls.filter((call) =>
    call.type === "cleanup" &&
    (call.partPath.includes("cleanup-a") || call.partPath.includes("cleanup-b"))
  );
  assert.equal(cleanupForA.some((call) => call.partPath.includes("cleanup-b")), false);

  const persistedFailure = JSON.parse(
    fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8")
  );
  const failedEntry = persistedFailure.transferPartials.find((entry) =>
    entry.machineId === nodeA
  );
  assert.equal(failedEntry.attempts, 1);
  assert.match(failedEntry.lastError, /cleanup failed/);
  const listedAfterFailure = await request(
    ports.multiPort,
    "/node/files/transferPartials",
    { id: nodeA, action: "list" }
  );
  assert.equal(listedAfterFailure.data.partials[0].attempts, 1);

  const retriedCleanup = await request(
    ports.multiPort,
    "/node/files/transferPartials",
    { id: nodeA, action: "cleanup", confirm: true }
  );
  assert.equal(retriedCleanup.data.ok, true);
  assert.equal(retriedCleanup.data.removed, 1);
  assert.equal(retriedCleanup.data.failed, 0);
  assert.equal(retriedCleanup.data.remaining, 0);
  assert.equal(retriedCleanup.data.totalRemaining, 1);

  await request(ports.multiPort, "/node/files/download", {
    id: nodeB,
    remotePath: "/srv/cleanup-b.bin",
    localPath: targetB,
    resume: true
  });
  const listedB = await request(ports.multiPort, "/node/files/transferPartials", {
    id: nodeB,
    action: "list"
  });
  assert.equal(listedB.data.count, 2);
  assert.equal(listedB.data.expiredCount, 1);

  const expiredB = await request(ports.multiPort, "/node/files/transferPartials", {
    id: nodeB,
    action: "cleanup",
    confirm: true
  });
  assert.equal(expiredB.data.removed, 1);
  assert.equal(expiredB.data.remaining, 1);
  assert.equal(fs.existsSync(downloadPaths(targetB).partPath), true);

  const forcedB = await request(ports.multiPort, "/node/files/transferPartials", {
    id: nodeB,
    action: "cleanup",
    confirm: true,
    force: true
  });
  assert.equal(forcedB.data.ok, true);
  assert.equal(forcedB.data.removed, 1);
  assert.equal(forcedB.data.remaining, 0);
  assert.equal(forcedB.data.totalRemaining, 0);
  assert.equal(fs.existsSync(downloadPaths(targetB).partPath), false);
  assert.equal(fs.existsSync(downloadPaths(targetB).metadataPath), false);
});

test("startup cleanup runs once when interval is zero and timed cleanup retries finitely", async (context) => {
  const startupDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-partial-startup-"));
  const timerDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-partial-timer-"));
  context.after(() => fs.rmSync(startupDir, { recursive: true, force: true }));
  context.after(() => fs.rmSync(timerDir, { recursive: true, force: true }));
  assert.throws(
    () => createLocalService({
      dataDir: startupDir,
      transferPartTtlMs: 1_000
    }),
    /1 分钟/
  );
  assert.throws(
    () => createLocalService({
      dataDir: startupDir,
      transferCleanupIntervalMs: -1
    }),
    /清理间隔/
  );

  let clock = Date.now();
  const startupBackend = createFakeBackend();
  let service = createLocalService({
    dataDir: startupDir,
    sshBackend: startupBackend,
    composeScheduler: { autoStart: false },
    transferPartTtlMs: 60_000,
    transferCleanupIntervalMs: 0,
    transferNow: () => clock
  });
  let ports = await service.start(0);
  context.after(() => ports?.close?.());
  authToken = ports.accessToken;
  const startupNode = await addNode(ports.multiPort, "Startup", "192.0.2.221");
  startupBackend.state.failUpload = true;
  await request(ports.multiPort, "/node/files/upload", {
    id: startupNode,
    localPath: "/tmp/startup.bin",
    remotePath: "/srv/startup.bin",
    resume: true
  });
  await ports.close();
  clock += 60_000;

  service = createLocalService({
    dataDir: startupDir,
    sshBackend: startupBackend,
    composeScheduler: { autoStart: false },
    transferPartTtlMs: 60_000,
    transferCleanupIntervalMs: 0,
    transferNow: () => clock
  });
  ports = await service.start(0);
  context.after(() => ports?.close?.());
  authToken = ports.accessToken;
  const startupCleaned = await waitFor(async () => {
    const listed = await request(ports.multiPort, "/node/files/transferPartials", {
      id: startupNode,
      action: "list"
    });
    return listed.data.count === 0;
  });
  assert.equal(startupCleaned, true);
  const startupCleanupCalls = startupBackend.calls.filter((call) =>
    call.type === "cleanup"
  ).length;
  assert.equal(startupCleanupCalls, 1);
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert.equal(
    startupBackend.calls.filter((call) => call.type === "cleanup").length,
    1
  );
  await ports.close();

  clock = Date.now();
  const timerBackend = createFakeBackend();
  timerBackend.state.alwaysFailCleanup = true;
  const timerService = createLocalService({
    dataDir: timerDir,
    sshBackend: timerBackend,
    composeScheduler: { autoStart: false },
    transferPartTtlMs: 60_000,
    transferCleanupIntervalMs: 20,
    transferNow: () => clock
  });
  const timerPorts = await timerService.start(0);
  context.after(() => timerPorts.close());
  authToken = timerPorts.accessToken;
  const timerNode = await addNode(timerPorts.multiPort, "Timer", "192.0.2.222");
  timerBackend.state.failUpload = true;
  await request(timerPorts.multiPort, "/node/files/upload", {
    id: timerNode,
    localPath: "/tmp/timer.bin",
    remotePath: "/srv/timer.bin",
    resume: true
  });
  clock += 60_000;
  const retried = await waitFor(async () => {
    const listed = await request(timerPorts.multiPort, "/node/files/transferPartials", {
      id: timerNode,
      action: "list"
    });
    return listed.data.partials[0]?.attempts >= 3;
  });
  assert.equal(retried, true);
  const retryCalls = timerBackend.calls.filter((call) =>
    call.type === "cleanup"
  ).length;
  assert.equal(retryCalls, 3);
  await new Promise((resolve) => setTimeout(resolve, 90));
  assert.equal(
    timerBackend.calls.filter((call) => call.type === "cleanup").length,
    3
  );
  const persistedTimer = JSON.parse(
    fs.readFileSync(path.join(timerDir, "orbit-data.json"), "utf8")
  );
  assert.equal(persistedTimer.transferPartials.length, 1);
  assert.equal(persistedTimer.transferPartials[0].attempts, 3);
  assert.match(persistedTimer.transferPartials[0].lastError, /cleanup failed/);
});
