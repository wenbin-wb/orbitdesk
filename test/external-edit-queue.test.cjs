const assert = require("node:assert/strict");
const test = require("node:test");
const {
  EXTERNAL_EDIT_LIMIT,
  MAX_SESSIONS_PER_MACHINE,
  createExternalEditQueue
} = require("../src/renderer/external-edit-queue.js");

function tick() {
  return new Promise((resolve) => setImmediate(resolve));
}

async function waitFor(predicate, attempts = 500) {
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

function createHarness(options = {}) {
  let time = 1000;
  let sessionSequence = 0;
  let activeOpen = 0;
  let maxActiveOpen = 0;
  const calls = [];
  const events = [];
  const snapshots = new Map();
  const remoteFiles = new Map();
  const failure = {
    open: new Set(),
    upload: new Set(),
    commit: new Set(),
    check: new Set(),
    unchanged: new Set()
  };

  function setRemote(remotePath, mtime = 100, size = 128) {
    remoteFiles.set(remotePath, { mtime, size });
  }

  function sessionFor(id) {
    return snapshots.get(String(id || ""));
  }

  function snapshotForPath(remotePath) {
    return [...snapshots.values()].find((item) => item.remotePath === remotePath);
  }

  function editSnapshot(remotePath, patch = {}) {
    const snapshot = snapshotForPath(remotePath);
    assert.ok(snapshot, `snapshot for ${remotePath} not found`);
    Object.assign(snapshot, {
      changed: true,
      sha256: "hash-changed",
      contentBase64: Buffer.from("changed").toString("base64"),
      size: 7,
      ...patch
    });
    return snapshot;
  }

  const api = {
    async prepareExternalCache(payload) {
      calls.push({ route: "prepare", payload });
      sessionSequence += 1;
      const sessionId = `ext_${sessionSequence}`;
      const localPath = `/cache/${payload.machineId}/${sessionId}/${payload.name}`;
      snapshots.set(sessionId, {
        sessionId,
        machineId: payload.machineId,
        remotePath: payload.remotePath,
        name: payload.name,
        localPath,
        changed: false,
        sha256: "hash-initial",
        contentBase64: Buffer.from("initial").toString("base64"),
        size: 7
      });
      return {
        ok: true,
        sessionId,
        localPath,
        localName: payload.name
      };
    },
    async discardExternalCache(payload) {
      calls.push({ route: "discard", payload });
      if (!snapshots.has(payload.sessionId)) {
        return { ok: false, code: "EXTERNAL_SESSION_EXPIRED", error: "expired" };
      }
      snapshots.delete(payload.sessionId);
      return { ok: true };
    },
    async inspectExternalCache(payload) {
      calls.push({ route: "inspect", payload });
      if (failure.check.has(payload.sessionId)) {
        return { ok: false, code: "CHECK_TEST_FAILED", error: "inspect failed" };
      }
      const snapshot = sessionFor(payload.sessionId);
      if (!snapshot) {
        return { ok: false, code: "EXTERNAL_SESSION_EXPIRED", error: "expired" };
      }
      return {
        ok: true,
        changed: snapshot.changed,
        sha256: snapshot.sha256,
        size: snapshot.size,
        localPath: snapshot.localPath
      };
    },
    async openExternalFile(payload) {
      calls.push({ route: "open", payload });
      activeOpen += 1;
      maxActiveOpen = Math.max(maxActiveOpen, activeOpen);
      try {
        if (options.openDeferred) {
          await options.openDeferred(payload);
        }
        if (failure.open.has(payload.remotePath)) {
          return { ok: false, error: "open failed" };
        }
        return {
          ok: true,
          sessionId: payload.sessionId,
          localPath: payload.localPath,
          app: payload.executable ? "WPS Office" : "默认应用"
        };
      } finally {
        activeOpen -= 1;
      }
    },
    async readExternalFileForUpload(payload) {
      calls.push({ route: "read", payload });
      const snapshot = sessionFor(payload.sessionId);
      if (!snapshot) {
        return { ok: false, code: "EXTERNAL_SESSION_EXPIRED", error: "expired" };
      }
      if (!snapshot.changed || failure.unchanged.has(snapshot.remotePath)) {
        return {
          ok: false,
          unchanged: true,
          code: "EXTERNAL_FILE_UNCHANGED",
          error: "本地文件尚未修改"
        };
      }
      return {
        ok: true,
        contentBase64: snapshot.contentBase64,
        sha256: snapshot.sha256,
        size: snapshot.size
      };
    },
    async commitExternalFile(payload) {
      calls.push({ route: "commit", payload });
      if (failure.commit.has(payload.remotePath)) {
        return {
          ok: false,
          code: "EXTERNAL_FILE_CHANGED_DURING_UPLOAD",
          error: "本地文件再次发生变化"
        };
      }
      const snapshot = sessionFor(payload.sessionId);
      if (snapshot) {
        snapshot.changed = false;
        snapshot.sha256 = payload.sha256 || snapshot.sha256;
      }
      return { ok: true, sha256: payload.sha256, size: 7 };
    },
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/download") {
        const remote = remoteFiles.get(payload.remotePath) || { size: 128 };
        return { ok: true, bytes: remote.size, localPath: payload.localPath };
      }
      if (route === "/node/files/properties") {
        const remote = remoteFiles.get(payload.path);
        if (!remote) return { ok: false, error: "file missing" };
        return {
          ok: true,
          type: "file",
          mtime: remote.mtime,
          size: remote.size
        };
      }
      if (route === "/node/files/uploadBase64") {
        if (failure.upload.has(payload.remotePath)) {
          return { ok: false, error: "upload failed" };
        }
        const remote = remoteFiles.get(payload.remotePath) || { mtime: 100, size: 0 };
        const bytes = Buffer.from(payload.contentBase64, "base64");
        remote.mtime += 1;
        remote.size = bytes.length;
        remoteFiles.set(payload.remotePath, remote);
        return { ok: true, bytes: bytes.length };
      }
      return { ok: true };
    }
  };

  const queue = createExternalEditQueue({
    api,
    autoPoll: options.autoPoll === true,
    pollMs: options.pollMs || 15,
    now: () => ++time,
    onChange: (event) => {
      events.push(event);
      options.onChange?.(event);
    },
    onSaved: options.onSaved
  });

  return {
    api,
    queue,
    calls,
    events,
    snapshots,
    remoteFiles,
    failure,
    setRemote,
    editSnapshot,
    snapshotForPath,
    sessionFor,
    get maxActiveOpen() {
      return maxActiveOpen;
    }
  };
}

function entries(count = 2) {
  return Array.from({ length: count }, (_, index) => ({
    path: `/srv/doc-${index + 1}.docx`,
    name: `doc-${index + 1}.docx`,
    type: "file",
    size: 128
  }));
}

test("openFiles batches with bounded concurrency and records baselines", async () => {
  const gates = [];
  const harness = createHarness({
    openDeferred: async (payload) => {
      const gate = deferred();
      gates.push({ payload, gate });
      await gate.promise;
    }
  });
  const input = entries(4);
  harness.setRemote(input[0].path, 10, 128);
  harness.setRemote(input[1].path, 11, 128);
  harness.setRemote(input[2].path, 12, 128);
  harness.setRemote(input[3].path, 13, 128);

  const job = harness.queue.openFiles("m1", input, {
    executable: "/Applications/wpsoffice.app/Contents/MacOS/wpsoffice",
    name: "WPS Office"
  });
  await waitFor(() => gates.length === 2);
  assert.equal(harness.maxActiveOpen, 2);
  assert.equal(harness.queue.sessions("m1").length, 4);
  gates[0].gate.resolve();
  await waitFor(() => gates.length === 3);
  gates[1].gate.resolve();
  await waitFor(() => gates.length === 4);
  gates[2].gate.resolve();
  gates[3].gate.resolve();
  const result = await job;

  assert.equal(result.ok, true);
  assert.equal(result.opened.length, 4);
  assert.equal(harness.maxActiveOpen, 2);
  const sessions = harness.queue.sessions("m1");
  assert.deepEqual(sessions.map((item) => item.status), ["ready", "ready", "ready", "ready"]);
  assert.deepEqual(sessions.map((item) => item.progress), [100, 100, 100, 100]);
  assert.deepEqual(sessions.map((item) => item.remoteMtime), [10, 11, 12, 13]);
  assert.equal(sessions.every((item) => item.appName === "WPS Office"), true);
  assert.equal(sessions.every((item) => item.localPath.includes(item.sessionId)), true);
  assert.equal(harness.queue.summary("m1").total, 4);
  harness.queue.dispose();
});

test("openFiles skips duplicates, oversized files and enforces per-node limits", async () => {
  const harness = createHarness();
  const duplicates = [
    { path: "/srv/a.docx", name: "a.docx", type: "file", size: 10 },
    { path: "/srv/a.docx", name: "a.docx", type: "file", size: 10 },
    { path: "/srv/huge.iso", name: "huge.iso", type: "file", size: EXTERNAL_EDIT_LIMIT + 1 },
    { path: "", name: "bad" }
  ];
  const duplicateResult = await harness.queue.openFiles("m1", duplicates);
  assert.equal(duplicateResult.opened.length, 1);
  assert.deepEqual(
    duplicateResult.skipped.map((item) => item.reason).sort(),
    ["duplicate", "invalid", "too-large"].sort()
  );

  const many = Array.from({ length: MAX_SESSIONS_PER_MACHINE + 2 }, (_, index) => ({
    path: `/srv/file-${index}.txt`,
    name: `file-${index}.txt`,
    type: "file",
    size: 1
  }));
  const limited = await harness.queue.openFiles("m2", many);
  assert.equal(harness.queue.sessions("m2").length, MAX_SESSIONS_PER_MACHINE);
  assert.equal(limited.skipped.filter((item) => item.reason === "limit").length, 2);
  harness.queue.dispose();
});

test("checkAll, silent polling and recoverable check errors keep queue state coherent", async () => {
  const harness = createHarness({ autoPoll: true, pollMs: 15 });
  const input = entries(2);
  harness.setRemote(input[0].path);
  harness.setRemote(input[1].path);
  await harness.queue.openFiles("m1", input);
  const sessions = harness.queue.sessions("m1");
  harness.editSnapshot(input[0].path);

  const checked = await harness.queue.checkAll("m1");
  assert.equal(checked.checked, 2);
  assert.equal(checked.changed, 1);
  assert.equal(checked.failed, 0);
  assert.equal(harness.queue.sessions("m1")[0].status, "changed");
  assert.equal(harness.queue.sessions("m1")[1].status, "ready");

  const secondSession = harness.sessionFor(sessions[1].sessionId);
  harness.failure.check.add(secondSession.sessionId);
  const errorResult = await harness.queue.check(sessions[1].id);
  assert.equal(errorResult.ok, false);
  assert.equal(errorResult.code, "CHECK_TEST_FAILED");
  assert.equal(harness.queue.getSession(sessions[1].id).status, "ready");
  assert.equal(harness.queue.getSession(sessions[1].id).checkError, "inspect failed");
  assert.equal(harness.queue.getSession(sessions[0].id).changed, true);
  harness.failure.check.clear();

  await waitFor(() =>
    harness.events.some((event) => event.type === "changed" && event.silent === true)
  );
  assert.equal(
    harness.events.some((event) => event.type === "checking" && event.silent === true),
    true
  );

  const third = { path: "/srv/poll.docx", name: "poll.docx", type: "file", size: 4 };
  harness.setRemote(third.path);
  await harness.queue.openFiles("m1", [third]);
  const polled = harness.queue.sessions("m1").find((item) => item.remotePath === third.path);
  harness.editSnapshot(third.path, { sha256: "hash-polled" });
  await new Promise((resolve) => setTimeout(resolve, 40));
  await waitFor(() =>
    harness.queue.getSession(polled.id).status === "changed"
  );
  assert.equal(harness.queue.getSession(polled.id).sha256, "hash-polled");
  harness.queue.dispose();
});

test("writeBack blocks remote conflicts, supports empty files and refreshes baseline", async () => {
  const saved = [];
  const harness = createHarness({ onSaved: async (session) => saved.push(session) });
  const input = [
    { path: "/srv/conflict.docx", name: "conflict.docx", type: "file", size: 20 },
    { path: "/srv/empty.txt", name: "empty.txt", type: "file", size: 20 }
  ];
  harness.setRemote(input[0].path, 50, 20);
  harness.setRemote(input[1].path, 60, 20);
  await harness.queue.openFiles("m1", input);
  let sessions = harness.queue.sessions("m1");
  const conflict = sessions.find((item) => item.remotePath === input[0].path);
  const empty = sessions.find((item) => item.remotePath === input[1].path);

  harness.editSnapshot(input[0].path);
  harness.remoteFiles.set(input[0].path, { mtime: 51, size: 20 });
  const blocked = await harness.queue.writeBack(conflict.id);
  assert.equal(blocked.ok, false);
  assert.equal(blocked.code, "REMOTE_FILE_CHANGED");
  assert.equal(harness.queue.getSession(conflict.id).status, "error");
  assert.equal(
    harness.calls.some((call) =>
      call.route === "read" && call.payload.sessionId === conflict.sessionId
    ),
    false
  );

  harness.editSnapshot(input[1].path, {
    contentBase64: "",
    sha256: "hash-empty",
    size: 0
  });
  const written = await harness.queue.writeBack(empty.id);
  assert.equal(written.ok, true);
  assert.equal(harness.queue.getSession(empty.id).status, "saved");
  assert.equal(harness.queue.getSession(empty.id).sha256, "hash-empty");
  assert.equal(harness.queue.getSession(empty.id).remoteMtime, 61);
  assert.equal(saved.length, 1);
  const upload = harness.calls.find((call) => call.route === "/node/files/uploadBase64");
  assert.equal(upload.payload.contentBase64, "");
  assert.equal(upload.payload.remotePath, input[1].path);
  harness.queue.dispose();
});

test("writeBack handles unchanged files, partial batch failures and retry after open errors", async () => {
  const harness = createHarness();
  const first = { path: "/srv/first.txt", name: "first.txt", type: "file", size: 3 };
  const second = { path: "/srv/second.txt", name: "second.txt", type: "file", size: 3 };
  const third = { path: "/srv/third.txt", name: "third.txt", type: "file", size: 3 };
  harness.setRemote(first.path);
  harness.setRemote(second.path);
  harness.setRemote(third.path);
  harness.failure.open.add(first.path);
  const failedOpen = await harness.queue.openFiles("m1", [first]);
  assert.deepEqual(failedOpen.opened, []);
  let firstSession = harness.queue.sessions("m1")[0];
  assert.equal(firstSession.status, "error");
  assert.equal(firstSession.retryable, true);
  harness.failure.open.clear();
  const retry = await harness.queue.retryOpen(firstSession.id);
  assert.equal(retry.ok, true);
  assert.equal(harness.queue.getSession(firstSession.id).status, "ready");

  await harness.queue.openFiles("m1", [second, third]);
  const sessions = harness.queue.sessions("m1");
  firstSession = sessions.find((item) => item.remotePath === first.path);
  const secondSession = sessions.find((item) => item.remotePath === second.path);
  const thirdSession = sessions.find((item) => item.remotePath === third.path);

  const unchanged = await harness.queue.writeBack(firstSession.id);
  assert.equal(unchanged.ok, false);
  assert.equal(unchanged.unchanged, true);
  assert.equal(harness.queue.getSession(firstSession.id).status, "ready");

  harness.editSnapshot(second.path);
  harness.editSnapshot(third.path);
  harness.failure.upload.add(second.path);
  const batch = await harness.queue.writeBackMany([secondSession.id, thirdSession.id]);
  assert.equal(batch.total, 2);
  assert.equal(batch.completed, 1);
  assert.equal(batch.failed, 1);
  assert.equal(harness.queue.getSession(secondSession.id).status, "error");
  assert.equal(harness.queue.getSession(thirdSession.id).status, "saved");

  harness.failure.commit.add(first.path);
  harness.editSnapshot(first.path);
  const commitFailure = await harness.queue.writeBack(firstSession.id);
  assert.equal(commitFailure.ok, false);
  assert.equal(commitFailure.code, "EXTERNAL_FILE_CHANGED_DURING_UPLOAD");
  assert.equal(harness.queue.getSession(firstSession.id).status, "error");
  harness.queue.dispose();
});

test("dismiss, discard and clearMachine clean state and stale in-flight opens", async () => {
  const harness = createHarness();
  const input = entries(2);
  harness.setRemote(input[0].path);
  harness.setRemote(input[1].path);
  await harness.queue.openFiles("m1", input);
  const sessions = harness.queue.sessions("m1");

  const dismissed = await harness.queue.dismiss(sessions[0].id);
  assert.equal(dismissed.ok, true);
  assert.equal(harness.queue.sessions("m1").length, 1);
  assert.equal(
    harness.calls.some((call) =>
      call.route === "discard" && call.payload.sessionId === sessions[0].sessionId
    ),
    false
  );
  const discarded = await harness.queue.discard(sessions[1].id);
  assert.equal(discarded.ok, true);
  assert.equal(harness.queue.sessions("m1").length, 0);
  assert.equal(
    harness.calls.some((call) =>
      call.route === "discard" && call.payload.sessionId === sessions[1].sessionId
    ),
    true
  );

  const gate = deferred();
  harness.api.prepareExternalCache = async (payload) => {
    harness.calls.push({ route: "prepare", payload });
    return gate.promise;
  };
  const pending = harness.queue.openFiles("m2", [{
    path: "/srv/pending.docx",
    name: "pending.docx",
    type: "file",
    size: 2
  }]);
  await waitFor(() => harness.calls.some((call) =>
    call.route === "prepare" && call.payload.machineId === "m2"
  ));
  const cleared = await harness.queue.clearMachine("m2");
  assert.equal(cleared.removed, 1);
  gate.resolve({
    ok: true,
    sessionId: "ext_stale",
    localPath: "/cache/m2/ext_stale/pending.docx"
  });
  await pending;
  assert.equal(harness.queue.sessions("m2").length, 0);
  assert.equal(
    harness.calls.some((call) =>
      call.route === "discard" && call.payload.sessionId === "ext_stale"
    ),
    true
  );
  assert.equal(
    harness.calls.some((call) =>
      call.route === "open" && call.payload.sessionId === "ext_stale"
    ),
    false
  );
  harness.queue.dispose();
});
