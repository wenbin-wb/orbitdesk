const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const {
  createExternalUploadCoordinator,
  readLocalChunk
} = require("../src/external-upload-coordinator.cjs");
const {
  createExternalFileSessionStore
} = require("../src/external-file-sessions.cjs");

function sha256(buffer) {
  return crypto.createHash("sha256").update(buffer).digest("hex");
}

function createFixture(options = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-upload-coordinator-"));
  const store = createExternalFileSessionStore({
    userDataDirectory: root
  });
  const calls = [];
  const remoteUploads = new Map();
  const failures = {
    chunk: []
  };
  let sequence = 0;
  let canceled = 0;

  function addSession(remotePath, initial, modified) {
    const name = path.posix.basename(remotePath);
    const prepared = store.prepareCacheFile({
      machineId: "m1",
      remotePath,
      name
    });
    fs.writeFileSync(prepared.localPath, initial);
    const record = store.registerOpened({
      sessionId: prepared.sessionId,
      machineId: "m1",
      remotePath,
      localPath: prepared.localPath,
      name,
      remoteMtime: 123456
    });
    if (modified !== undefined) {
      fs.writeFileSync(record.localPath, modified);
      const future = new Date(Date.now() + 1500);
      fs.utimesSync(record.localPath, future, future);
    }
    return {
      sessionId: record.id,
      machineId: record.machineId,
      remotePath: record.remotePath,
      localPath: record.localPath
    };
  }

  async function callLocalService(route, payload) {
    calls.push({ route, payload: { ...payload } });
    if (route.endsWith("/begin")) {
      if (payload.uploadId) {
        const existing = remoteUploads.get(payload.uploadId);
        if (!existing) {
          return {
            ok: false,
            code: "UPLOAD_SESSION_LOST",
            error: "upload session missing"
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
      const totalBytes = Number(payload.totalBytes);
      const chunkSize = Number(payload.chunkSize) || 2 * 1024 * 1024;
      const upload = {
        uploadId,
        machineId: payload.id,
        remotePath: payload.remotePath,
        totalBytes,
        chunkSize,
        uploadedBytes: 0,
        sha256: payload.expectedSha256,
        buffer: Buffer.alloc(totalBytes),
        finished: false
      };
      remoteUploads.set(uploadId, upload);
      return {
        ok: true,
        uploadId,
        uploadedBytes: 0,
        totalBytes,
        chunkSize,
        sha256: upload.sha256,
        resumed: false
      };
    }
    if (route.endsWith("/chunk")) {
      if (failures.chunk.length) {
        const failure = failures.chunk.shift();
        if (failure.throwError) throw new Error(failure.throwError);
        return {
          ok: false,
          code: failure.code || "UPLOAD_REMOTE_FAILED",
          error: failure.error || "remote chunk failed"
        };
      }
      const upload = remoteUploads.get(payload.uploadId);
      if (!upload) {
        return {
          ok: false,
          code: "UPLOAD_SESSION_LOST",
          error: "upload session missing"
        };
      }
      if (payload.offset !== upload.uploadedBytes) {
        return {
          ok: false,
          code: "UPLOAD_OFFSET_MISMATCH",
          error: "offset mismatch",
          uploadedBytes: upload.uploadedBytes,
          totalBytes: upload.totalBytes
        };
      }
      const bytes = Buffer.from(payload.contentBase64, "base64");
      bytes.copy(upload.buffer, payload.offset);
      upload.uploadedBytes += bytes.length;
      return {
        ok: true,
        uploadId: upload.uploadId,
        uploadedBytes: upload.uploadedBytes,
        totalBytes: upload.totalBytes,
        chunkSize: upload.chunkSize
      };
    }
    if (route.endsWith("/status")) {
      const upload = remoteUploads.get(payload.uploadId);
      if (!upload) {
        return {
          ok: false,
          code: "UPLOAD_SESSION_LOST",
          error: "upload session missing"
        };
      }
      return {
        ok: true,
        uploadId: upload.uploadId,
        uploadedBytes: upload.uploadedBytes,
        totalBytes: upload.totalBytes,
        chunkSize: upload.chunkSize,
        resumable: true
      };
    }
    if (route.endsWith("/finish")) {
      const upload = remoteUploads.get(payload.uploadId);
      if (!upload) {
        return {
          ok: false,
          code: "UPLOAD_SESSION_LOST",
          error: "upload session missing"
        };
      }
      if (upload.uploadedBytes !== upload.totalBytes ||
          sha256(upload.buffer) !== upload.sha256) {
        return {
          ok: false,
          code: "UPLOAD_HASH_MISMATCH",
          error: "hash mismatch"
        };
      }
      upload.finished = true;
      remoteUploads.delete(upload.uploadId);
      return {
        ok: true,
        uploadId: upload.uploadId,
        bytes: upload.totalBytes,
        size: upload.totalBytes,
        mtime: 654321,
        sha256: upload.sha256
      };
    }
    if (route.endsWith("/cancel")) {
      canceled += 1;
      const existed = remoteUploads.delete(payload.uploadId);
      return {
        ok: true,
        uploadId: payload.uploadId,
        canceled: existed
      };
    }
    return { ok: false, code: "NOT_FOUND", error: "unknown route" };
  }

  const coordinator = createExternalUploadCoordinator({
    externalFileSessions: store,
    callLocalService
  });

  return {
    root,
    store,
    coordinator,
    calls,
    remoteUploads,
    failures,
    addSession,
    get canceled() {
      return canceled;
    },
    dispose() {
      fs.rmSync(root, { recursive: true, force: true });
    }
  };
}

test("coordinator uploads contiguous exact chunks and commits the external session", async (context) => {
  const fixture = createFixture();
  context.after(() => fixture.dispose());
  const initial = Buffer.from("old");
  const modified = Buffer.alloc(512 * 1024 * 2 + 137);
  for (let index = 0; index < modified.length; index += 1) {
    modified[index] = index % 251;
  }
  const session = fixture.addSession(
    "/srv/report.bin",
    initial,
    modified
  );
  const chunkSize = 512 * 1024;
  const begun = await fixture.coordinator.begin({
    ...session,
    chunkSize
  });
  assert.equal(begun.ok, true);
  assert.equal(begun.totalBytes, modified.length);
  assert.equal(begun.chunkSize, chunkSize);
  assert.equal(begun.uploadedBytes, 0);

  const offsets = [];
  for (;;) {
    const current = await fixture.coordinator.status({
      ...session,
      uploadId: begun.uploadId
    });
    assert.equal(current.ok, true);
    if (current.uploadedBytes >= current.totalBytes) break;
    offsets.push(current.uploadedBytes);
    const appended = await fixture.coordinator.appendChunk({
      ...session,
      uploadId: begun.uploadId,
      offset: current.uploadedBytes
    });
    assert.equal(appended.ok, true);
  }
  assert.deepEqual(offsets, [0, chunkSize, chunkSize * 2]);
  const chunkCalls = fixture.calls.filter((call) =>
    call.route.endsWith("/chunk")
  );
  assert.deepEqual(
    chunkCalls.map((call) => call.payload.offset),
    offsets
  );
  const reconstructed = Buffer.concat(chunkCalls.map((call) =>
    Buffer.from(call.payload.contentBase64, "base64")
  ));
  assert.deepEqual(reconstructed, modified);
  assert.equal(
    fixture.calls.some((call) =>
      Object.prototype.hasOwnProperty.call(call.payload, "localPath")
    ),
    false
  );

  const finished = await fixture.coordinator.finish({
    ...session,
    uploadId: begun.uploadId
  });
  assert.equal(finished.ok, true);
  assert.equal(finished.bytes, modified.length);
  assert.equal(finished.sha256, sha256(modified));
  assert.equal(finished.mtime, 654321);
  const snapshot = fixture.store.snapshotSession(session);
  assert.equal(snapshot.changed, false);
  assert.equal(snapshot.sha256, sha256(modified));
  const repeated = await fixture.coordinator.begin(session);
  assert.equal(repeated.ok, false);
  assert.equal(repeated.code, "EXTERNAL_FILE_UNCHANGED");
});

test("coordinator binds identity, preserves retryable progress and resets changed files", async (context) => {
  const fixture = createFixture();
  context.after(() => fixture.dispose());
  const original = Buffer.alloc(512 * 1024 + 50, 7);
  const edited = Buffer.alloc(original.length + 10, 9);
  const session = fixture.addSession(
    "/srv/identity.bin",
    original,
    edited
  );
  const begun = await fixture.coordinator.begin({
    ...session,
    chunkSize: 512 * 1024
  });
  assert.equal(begun.ok, true);
  const uploadId = begun.uploadId;

  const forgedSession = await fixture.coordinator.appendChunk({
    ...session,
    sessionId: "ext_forged",
    uploadId,
    offset: 0
  });
  assert.equal(forgedSession.code, "UPLOAD_SESSION_MISMATCH");
  const forgedMachine = await fixture.coordinator.appendChunk({
    ...session,
    machineId: "m9",
    uploadId,
    offset: 0
  });
  assert.equal(forgedMachine.code, "UPLOAD_SESSION_MISMATCH");
  const forgedPath = await fixture.coordinator.appendChunk({
    ...session,
    remotePath: "/srv/other.bin",
    uploadId,
    offset: 0
  });
  assert.equal(forgedPath.code, "UPLOAD_SESSION_MISMATCH");
  const wrongOffset = await fixture.coordinator.appendChunk({
    ...session,
    uploadId,
    offset: 4096
  });
  assert.equal(wrongOffset.code, "UPLOAD_OFFSET_MISMATCH");
  assert.equal(wrongOffset.uploadedBytes, 0);

  fixture.failures.chunk.push({
    throwError: "network interrupted"
  });
  const interrupted = await fixture.coordinator.appendChunk({
    ...session,
    uploadId,
    offset: 0
  });
  assert.equal(interrupted.ok, false);
  const stored = await fixture.coordinator.status({
    ...session,
    uploadId
  });
  assert.equal(stored.ok, true);
  assert.equal(stored.uploadedBytes, 0);
  const retried = await fixture.coordinator.appendChunk({
    ...session,
    uploadId,
    offset: 0
  });
  assert.equal(retried.ok, true);
  assert.equal(retried.uploadedBytes, 512 * 1024);

  fs.appendFileSync(session.localPath, Buffer.from([1]));
  const changedDuring = await fixture.coordinator.appendChunk({
    ...session,
    uploadId,
    offset: retried.uploadedBytes
  });
  assert.equal(changedDuring.ok, false);
  assert.equal(changedDuring.code, "EXTERNAL_FILE_CHANGED_DURING_UPLOAD");
  assert.equal(fixture.remoteUploads.has(uploadId), false);
  const lost = await fixture.coordinator.status({
    ...session,
    uploadId
  });
  assert.equal(lost.code, "UPLOAD_SESSION_LOST");
});

test("coordinator cancels stale sessions on file changes, supports empty files and cancelAll", async (context) => {
  const fixture = createFixture();
  context.after(() => fixture.dispose());
  const first = fixture.addSession(
    "/srv/empty.txt",
    Buffer.from("before"),
    Buffer.alloc(0)
  );
  const emptyUpload = await fixture.coordinator.begin(first);
  assert.equal(emptyUpload.ok, true);
  assert.equal(emptyUpload.totalBytes, 0);
  const finished = await fixture.coordinator.finish({
    ...first,
    uploadId: emptyUpload.uploadId
  });
  assert.equal(finished.ok, true);
  assert.equal(finished.bytes, 0);

  fs.writeFileSync(first.localPath, Buffer.from("second version"));
  const future = new Date(Date.now() + 2000);
  fs.utimesSync(first.localPath, future, future);
  const second = await fixture.coordinator.begin(first);
  assert.equal(second.ok, true);
  const canceled = await fixture.coordinator.cancel({
    ...first,
    uploadId: second.uploadId
  });
  assert.equal(canceled.ok, true);
  assert.equal(fixture.canceled, 1);

  fs.writeFileSync(first.localPath, Buffer.from("third version"));
  fs.utimesSync(first.localPath, new Date(Date.now() + 3000), new Date(Date.now() + 3000));
  const third = await fixture.coordinator.begin(first);
  assert.equal(third.ok, true);
  const secondFile = fixture.addSession(
    "/srv/second.txt",
    Buffer.from("old"),
    Buffer.from("changed content")
  );
  const other = await fixture.coordinator.begin(secondFile);
  assert.equal(other.ok, true);
  assert.equal(fixture.coordinator.listBindings().length, 2);
  assert.equal(await fixture.coordinator.cancelAll(), 2);
  assert.equal(fixture.remoteUploads.size, 0);

  fs.writeFileSync(first.localPath, Buffer.from("fourth version"));
  fs.utimesSync(first.localPath, new Date(Date.now() + 4000), new Date(Date.now() + 4000));
  const changedBeforeResume = await fixture.coordinator.begin(first);
  assert.equal(changedBeforeResume.ok, true);
  const oldId = changedBeforeResume.uploadId;
  fs.writeFileSync(first.localPath, Buffer.from("fifth version"));
  fs.utimesSync(first.localPath, new Date(Date.now() + 5000), new Date(Date.now() + 5000));
  const replaced = await fixture.coordinator.begin({
    ...first,
    uploadId: oldId
  });
  assert.equal(replaced.ok, true);
  assert.notEqual(replaced.uploadId, oldId);
  assert.equal(fixture.remoteUploads.has(oldId), false);
  await fixture.coordinator.cancelAll();
});

test("readLocalChunk rejects symlinks and short reads", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-local-chunk-"));
  try {
    const target = path.join(root, "target");
    const link = path.join(root, "link");
    fs.writeFileSync(target, "abcd");
    fs.symlinkSync(target, link);
    assert.throws(
      () => readLocalChunk(link, 0, 4, 4),
      { code: "EXTERNAL_FILE_CHANGED_DURING_UPLOAD" }
    );
    assert.throws(
      () => readLocalChunk(target, 2, 4, 4),
      { code: "EXTERNAL_FILE_CHANGED_DURING_UPLOAD" }
    );
    assert.deepEqual(readLocalChunk(target, 1, 2, 4), Buffer.from("bc"));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
