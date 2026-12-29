const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const test = require("node:test");
const {
  createExternalEditQueue
} = require("../src/renderer/external-edit-queue.js");

function sha256(buffer) {
  return crypto.createHash("sha256").update(buffer).digest("hex");
}

function createChunkHarness(options = {}) {
  let time = 1000;
  let sequence = 0;
  const calls = [];
  const events = [];
  const snapshots = new Map();
  const remoteFiles = new Map();
  const uploads = new Map();
  const appendOffsets = [];
  const beginPayloads = [];
  const cancelPayloads = [];
  const appendFailures = [];
  const finishFailures = [];
  const chunkSize = options.chunkSize || 5;

  function setRemote(remotePath, content, mtime = 100) {
    const buffer = Buffer.from(content);
    remoteFiles.set(remotePath, {
      mtime,
      size: buffer.length,
      content: buffer
    });
  }

  function snapshotForPath(remotePath) {
    return [...snapshots.values()].find((item) => item.remotePath === remotePath);
  }

  function editSnapshot(remotePath, content) {
    const snapshot = snapshotForPath(remotePath);
    assert.ok(snapshot, `snapshot for ${remotePath} not found`);
    const buffer = Buffer.from(content);
    snapshot.changed = true;
    snapshot.contentBase64 = buffer.toString("base64");
    snapshot.sha256 = sha256(buffer);
    snapshot.size = buffer.length;
    return snapshot;
  }

  const api = {
    async prepareExternalCache(payload) {
      calls.push({ route: "prepare", payload });
      sequence += 1;
      const sessionId = `ext_${sequence}`;
      const localPath = `/cache/${payload.machineId}/${sessionId}/${payload.name}`;
      const snapshot = {
        sessionId,
        machineId: payload.machineId,
        remotePath: payload.remotePath,
        name: payload.name,
        localPath,
        changed: false,
        contentBase64: Buffer.from("seeded").toString("base64"),
        sha256: sha256(Buffer.from("seeded")),
        size: 6
      };
      snapshots.set(sessionId, snapshot);
      return { ok: true, sessionId, localPath };
    },
    async inspectExternalCache(payload) {
      calls.push({ route: "inspect", payload });
      const snapshot = snapshots.get(payload.sessionId);
      if (!snapshot) {
        return { ok: false, code: "EXTERNAL_SESSION_EXPIRED", error: "expired" };
      }
      return {
        ok: true,
        sessionId: snapshot.sessionId,
        changed: snapshot.changed,
        sha256: snapshot.sha256,
        size: snapshot.size,
        localPath: snapshot.localPath
      };
    },
    async discardExternalCache(payload) {
      calls.push({ route: "discard", payload });
      snapshots.delete(payload.sessionId);
      return { ok: true };
    },
    async openExternalFile(payload) {
      calls.push({ route: "open", payload });
      return {
        ok: true,
        sessionId: payload.sessionId,
        localPath: payload.localPath,
        app: payload.executable ? "External App" : "Default App"
      };
    },
    async beginExternalUpload(payload) {
      calls.push({ route: "beginUpload", payload: { ...payload } });
      beginPayloads.push({ ...payload });
      const snapshot = snapshots.get(payload.sessionId);
      if (!snapshot) {
        return { ok: false, code: "EXTERNAL_SESSION_EXPIRED", error: "expired" };
      }
      if (payload.uploadId) {
        const existing = uploads.get(payload.uploadId);
        if (!existing) {
          return {
            ok: false,
            code: "UPLOAD_SESSION_LOST",
            error: "upload lost"
          };
        }
        if (existing.sha256 !== snapshot.sha256 ||
            existing.totalBytes !== snapshot.size) {
          return {
            ok: false,
            code: "UPLOAD_SESSION_MISMATCH",
            error: "upload mismatch"
          };
        }
        return {
          ok: true,
          uploadId: existing.uploadId,
          uploadedBytes: existing.uploadedBytes,
          totalBytes: existing.totalBytes,
          chunkSize: existing.chunkSize,
          sha256: existing.sha256,
          resumed: true
        };
      }
      sequence += 1;
      const uploadId = `up_${sequence.toString(16).padStart(24, "0")}`;
      const totalBytes = snapshot.size;
      const upload = {
        uploadId,
        sessionId: snapshot.sessionId,
        sha256: snapshot.sha256,
        totalBytes,
        chunkSize,
        uploadedBytes: 0,
        buffer: Buffer.alloc(totalBytes)
      };
      uploads.set(uploadId, upload);
      return {
        ok: true,
        uploadId,
        uploadedBytes: 0,
        totalBytes,
        chunkSize,
        sha256: snapshot.sha256,
        resumed: false
      };
    },
    async appendExternalUploadChunk(payload) {
      calls.push({ route: "appendUpload", payload: { ...payload } });
      if (appendFailures.length) {
        const failure = appendFailures[0];
        if (failure.offset === undefined || failure.offset === payload.offset) {
          appendFailures.shift();
          if (failure.throwError) throw new Error(failure.throwError);
          return {
            ok: false,
            code: failure.code || "UPLOAD_REMOTE_FAILED",
            error: failure.error || "chunk failed",
            uploadedBytes: failure.uploadedBytes
          };
        }
      }
      const upload = uploads.get(payload.uploadId);
      if (!upload) {
        return { ok: false, code: "UPLOAD_SESSION_LOST", error: "upload lost" };
      }
      if (payload.offset !== upload.uploadedBytes) {
        return {
          ok: false,
          code: "UPLOAD_OFFSET_MISMATCH",
          error: "offset mismatch",
          uploadedBytes: upload.uploadedBytes
        };
      }
      const snapshot = snapshots.get(upload.sessionId);
      const local = Buffer.from(snapshot.contentBase64, "base64");
      const length = Math.min(upload.chunkSize, upload.totalBytes - payload.offset);
      local.copy(upload.buffer, payload.offset, payload.offset, payload.offset + length);
      upload.uploadedBytes += length;
      appendOffsets.push(payload.offset);
      return {
        ok: true,
        uploadId: upload.uploadId,
        uploadedBytes: upload.uploadedBytes,
        totalBytes: upload.totalBytes,
        chunkSize: upload.chunkSize,
        chunkBytes: length
      };
    },
    async finishExternalUpload(payload) {
      calls.push({ route: "finishUpload", payload: { ...payload } });
      if (finishFailures.length) {
        const failure = finishFailures.shift();
        if (failure.throwError) throw new Error(failure.throwError);
        return {
          ok: false,
          code: failure.code || "UPLOAD_REMOTE_FAILED",
          error: failure.error || "finish failed"
        };
      }
      const upload = uploads.get(payload.uploadId);
      if (!upload) {
        return { ok: false, code: "UPLOAD_SESSION_LOST", error: "upload lost" };
      }
      if (upload.uploadedBytes !== upload.totalBytes) {
        return { ok: false, code: "UPLOAD_INCOMPLETE", error: "incomplete" };
      }
      assert.equal(sha256(upload.buffer), upload.sha256);
      const snapshot = snapshots.get(upload.sessionId);
      snapshot.changed = false;
      snapshot.sha256 = upload.sha256;
      snapshot.size = upload.totalBytes;
      snapshot.contentBase64 = upload.buffer.toString("base64");
      const remote = remoteFiles.get(snapshot.remotePath);
      if (remote) {
        remote.mtime += 1;
        remote.size = upload.totalBytes;
        remote.content = Buffer.from(upload.buffer);
      }
      uploads.delete(upload.uploadId);
      return {
        ok: true,
        uploadId: upload.uploadId,
        remotePath: snapshot.remotePath,
        bytes: upload.totalBytes,
        size: upload.totalBytes,
        sha256: upload.sha256,
        mtime: remote?.mtime
      };
    },
    async cancelExternalUpload(payload) {
      calls.push({ route: "cancelUpload", payload: { ...payload } });
      cancelPayloads.push({ ...payload });
      const existed = uploads.delete(payload.uploadId);
      return { ok: true, uploadId: payload.uploadId, canceled: existed };
    },
    async readExternalFileForUpload() {
      throw new Error("legacy read must not be used");
    },
    async commitExternalFile() {
      throw new Error("legacy commit must not be used");
    },
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/download") {
        const remote = remoteFiles.get(payload.remotePath);
        return { ok: true, bytes: remote.size, localPath: payload.localPath };
      }
      if (route === "/node/files/properties") {
        const remote = remoteFiles.get(payload.path);
        return {
          ok: true,
          type: "file",
          mtime: remote.mtime,
          size: remote.size
        };
      }
      throw new Error(`unexpected multiPost route ${route}`);
    }
  };

  const queue = createExternalEditQueue({
    api,
    autoPoll: false,
    now: () => ++time,
    onChange: (event) => events.push(event)
  });

  return {
    api,
    queue,
    calls,
    events,
    snapshots,
    remoteFiles,
    uploads,
    appendOffsets,
    beginPayloads,
    cancelPayloads,
    appendFailures,
    finishFailures,
    setRemote,
    editSnapshot,
    snapshotForPath,
    dispose: () => queue.dispose()
  };
}

test("chunked write-back reports byte progress and finishes without legacy commit", async () => {
  const harness = createChunkHarness({ chunkSize: 5 });
  harness.setRemote("/srv/report.txt", "initial-resource", 100);
  const opened = await harness.queue.openFiles("m1", [{
    path: "/srv/report.txt",
    name: "report.txt",
    type: "file",
    size: 17
  }]);
  assert.equal(opened.ok, true);
  const sessionId = opened.opened[0].id;
  harness.editSnapshot("/srv/report.txt", "0123456789ABC");

  const result = await harness.queue.writeBack(sessionId);
  assert.equal(result.ok, true);
  assert.deepEqual(harness.appendOffsets, [0, 5, 10]);
  assert.equal(harness.beginPayloads.length, 1);
  assert.equal(harness.beginPayloads[0].uploadId, undefined);
  assert.equal(harness.beginPayloads[0].sessionId, opened.opened[0].sessionId);
  assert.equal(
    harness.calls.filter((call) => call.route === "finishUpload").length,
    1
  );
  assert.equal(
    harness.calls.some((call) => call.route === "readExternalFileForUpload"),
    false
  );
  assert.equal(
    harness.calls.some((call) => call.route === "commitExternalFile"),
    false
  );
  assert.equal(
    harness.calls.some((call) => call.route === "/node/files/uploadBase64"),
    false
  );
  const uploadProgressEvents = harness.events.filter((event) =>
    event.session?.status === "uploading" &&
    Number(event.session.uploadedBytes) > 0
  );
  assert.deepEqual(
    uploadProgressEvents.map((event) => event.session.uploadedBytes),
    [5, 10, 13]
  );
  const session = harness.queue.getSession(sessionId);
  assert.equal(session.status, "saved");
  assert.equal(session.changed, false);
  assert.equal(session.uploadId, "");
  assert.equal(session.uploadedBytes, 0);
  assert.equal(session.totalBytes, 0);
  assert.equal(session.uploadResumable, false);
  assert.equal(session.sha256, sha256(Buffer.from("0123456789ABC")));
  assert.equal(session.size, 13);
  assert.equal(session.remoteMtime, 101);
  harness.dispose();
});

test("interrupted chunk upload keeps offset and resumes from the last acknowledged chunk", async () => {
  const harness = createChunkHarness({ chunkSize: 5 });
  harness.setRemote("/srv/resume.txt", "initial", 100);
  await harness.queue.openFiles("m1", [{
    path: "/srv/resume.txt",
    name: "resume.txt",
    type: "file",
    size: 7
  }]);
  const sessionId = harness.queue.sessions("m1")[0].id;
  harness.editSnapshot("/srv/resume.txt", "abcdefghijklm");
  harness.appendFailures.push({
    offset: 5,
    code: "UPLOAD_REMOTE_FAILED",
    error: "network interrupted"
  });

  const interrupted = await harness.queue.writeBack(sessionId);
  assert.equal(interrupted.ok, false);
  assert.equal(interrupted.code, "UPLOAD_REMOTE_FAILED");
  let session = harness.queue.getSession(sessionId);
  assert.equal(session.status, "error");
  assert.equal(session.uploadResumable, true);
  assert.match(session.uploadId, /^up_[a-f0-9]{24}$/);
  assert.equal(session.uploadedBytes, 5);
  assert.equal(session.totalBytes, 13);
  const firstUploadId = session.uploadId;
  assert.equal(harness.uploads.has(firstUploadId), true);
  assert.equal(harness.events.some((event) =>
    event.type === "error" && event.session?.status === "error"
  ), true);

  const resumed = await harness.queue.writeBack(sessionId);
  assert.equal(resumed.ok, true);
  assert.equal(harness.beginPayloads.length, 2);
  assert.equal(harness.beginPayloads[1].uploadId, firstUploadId);
  assert.deepEqual(harness.appendOffsets, [0, 5, 10]);
  session = harness.queue.getSession(sessionId);
  assert.equal(session.status, "saved");
  assert.equal(session.uploadId, "");
  harness.dispose();
});

test("changed local content cancels the old upload, and empty files skip chunks", async () => {
  const harness = createChunkHarness({ chunkSize: 4 });
  harness.setRemote("/srv/change.txt", "initial", 100);
  harness.setRemote("/srv/empty.txt", "initial empty", 110);
  await harness.queue.openFiles("m1", [
    { path: "/srv/change.txt", name: "change.txt", type: "file", size: 7 },
    { path: "/srv/empty.txt", name: "empty.txt", type: "file", size: 13 }
  ]);
  const sessions = harness.queue.sessions("m1");
  const changeSession = sessions.find((item) => item.remotePath === "/srv/change.txt");
  const emptySession = sessions.find((item) => item.remotePath === "/srv/empty.txt");

  harness.editSnapshot("/srv/change.txt", "first version");
  harness.appendFailures.push({
    offset: 4,
    code: "UPLOAD_REMOTE_FAILED",
    error: "temporary"
  });
  await harness.queue.writeBack(changeSession.id);
  const oldUploadId = harness.queue.getSession(changeSession.id).uploadId;
  assert.ok(oldUploadId);

  harness.editSnapshot("/srv/change.txt", "second version changed");
  const written = await harness.queue.writeBack(changeSession.id);
  assert.equal(written.ok, true);
  assert.equal(
    harness.cancelPayloads.some((payload) => payload.uploadId === oldUploadId),
    true
  );
  assert.equal(harness.beginPayloads[1].uploadId, undefined);
  assert.equal(
    harness.uploads.has(oldUploadId),
    false
  );

  harness.editSnapshot("/srv/empty.txt", "");
  const beforeAppendCalls = harness.calls.filter((call) =>
    call.route === "appendUpload"
  ).length;
  const emptyWritten = await harness.queue.writeBack(emptySession.id);
  assert.equal(emptyWritten.ok, true);
  const afterAppendCalls = harness.calls.filter((call) =>
    call.route === "appendUpload"
  ).length;
  assert.equal(afterAppendCalls, beforeAppendCalls);
  const emptyState = harness.queue.getSession(emptySession.id);
  assert.equal(emptyState.status, "saved");
  assert.equal(emptyState.size, 0);
  assert.equal(emptyState.sha256, sha256(Buffer.alloc(0)));
  harness.dispose();
});
