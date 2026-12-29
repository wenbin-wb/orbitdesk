const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const {
  EXTERNAL_CACHE_NAME,
  externalCacheRoot,
  isInsideOrEqual,
  safeLocalName
} = require("../src/external-file-policy.cjs");
const { createExternalFileSessionStore } = require("../src/external-file-sessions.cjs");

function withStore(context) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-external-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return {
    root,
    store: createExternalFileSessionStore({ userDataDirectory: root })
  };
}

test("external cache paths are isolated under the app cache root", (context) => {
  const { root, store } = withStore(context);
  assert.equal(safeLocalName("../../secret.txt"), "secret.txt");
  assert.equal(safeLocalName("CON.txt"), "file-CON.txt");
  assert.equal(safeLocalName("report:final?.docx"), "report_final_.docx");
  assert.equal(safeLocalName("report.docx"), "report.docx");
  const prepared = store.prepareCacheFile({
    machineId: "../machine",
    remotePath: "/srv/report.docx",
    name: "report.docx"
  });
  assert.equal(prepared.ok, false);

  const safe = store.prepareCacheFile({
    machineId: "machine_1",
    remotePath: "/srv/report.docx",
    name: "report.docx"
  });
  assert.equal(safe.ok, true);
  assert.equal(isInsideOrEqual(externalCacheRoot(root), path.dirname(safe.localPath)), true);
  assert.equal(path.basename(path.dirname(path.dirname(path.dirname(safe.localPath)))), EXTERNAL_CACHE_NAME);
  fs.writeFileSync(safe.localPath, "original bytes", { mode: 0o600 });
  const opened = store.registerOpened({
    sessionId: safe.sessionId,
    machineId: safe.machineId,
    remotePath: safe.remotePath,
    localPath: safe.localPath,
    name: safe.localName,
    remoteMtime: 123
  });
  assert.equal(opened.size, 14);
  assert.equal(opened.remoteMtime, 123);
  store.clearAll();
  assert.equal(fs.existsSync(externalCacheRoot(root)), false);
});

test("external cache rejects symlinks, wrong targets, oversized files and unchanged uploads", (context) => {
  const { root, store } = withStore(context);
  const prepared = store.prepareCacheFile({
    machineId: "m1",
    remotePath: "/srv/sheet.xlsx",
    name: "sheet.xlsx"
  });
  assert.equal(prepared.ok, true);
  fs.writeFileSync(prepared.localPath, "initial binary", { mode: 0o600 });
  const session = store.registerOpened({
    sessionId: prepared.sessionId,
    machineId: prepared.machineId,
    remotePath: prepared.remotePath,
    localPath: prepared.localPath,
    name: prepared.localName
  });
  assert.equal(store.verifySession({
    sessionId: prepared.sessionId,
    machineId: "m1",
    remotePath: "/srv/sheet.xlsx"
  }, true).session.remotePath, "/srv/sheet.xlsx");

  assert.throws(
    () => store.getSession({
      sessionId: prepared.sessionId,
      machineId: "m1",
      remotePath: "/srv/other.xlsx"
    }),
    (error) => error.code === "EXTERNAL_SESSION_MISMATCH"
  );
  assert.throws(
    () => store.prepareExternalUpload({
      sessionId: prepared.sessionId,
      machineId: "m1",
      remotePath: "/srv/sheet.xlsx"
    }),
    (error) => error.code === "EXTERNAL_FILE_UNCHANGED"
  );

  fs.writeFileSync(prepared.localPath, "modified binary", { mode: 0o600 });
  const upload = store.prepareExternalUpload({
    sessionId: prepared.sessionId,
    machineId: "m1",
    remotePath: "/srv/sheet.xlsx"
  });
  assert.equal(upload.bytes.toString(), "modified binary");
  const committed = store.commitSession({
    sessionId: prepared.sessionId,
    machineId: "m1",
    remotePath: "/srv/sheet.xlsx"
  }, { sha256: upload.expectedSha256, remoteMtime: 456 });
  assert.equal(committed.remoteMtime, 456);
  assert.equal(committed.sha256, upload.expectedSha256);

  fs.writeFileSync(prepared.localPath, "second change", { mode: 0o600 });
  const second = store.prepareExternalUpload({
    sessionId: prepared.sessionId,
    machineId: "m1",
    remotePath: "/srv/sheet.xlsx"
  });
  fs.writeFileSync(prepared.localPath, "changed during upload", { mode: 0o600 });
  assert.throws(
    () => store.commitSession({
      sessionId: prepared.sessionId,
      machineId: "m1",
      remotePath: "/srv/sheet.xlsx"
    }, { sha256: second.expectedSha256 }),
    (error) => error.code === "EXTERNAL_FILE_CHANGED_DURING_UPLOAD"
  );

  const outside = path.join(root, "outside.txt");
  fs.writeFileSync(outside, "do not open");
  const fake = store.prepareCacheFile({
    machineId: "m1",
    remotePath: "/srv/link.docx",
    name: "link.docx"
  });
  fs.symlinkSync(outside, fake.localPath);
  assert.throws(
    () => store.registerOpened({
      sessionId: fake.sessionId,
      machineId: "m1",
      remotePath: "/srv/link.docx",
      localPath: fake.localPath,
      name: "link.docx"
    }),
    (error) => error.code === "EXTERNAL_FILE_TYPE"
  );

  fs.writeFileSync(prepared.localPath, Buffer.alloc(64 * 1024 * 1024 + 1));
  assert.throws(
    () => store.snapshotSession({
      sessionId: prepared.sessionId,
      machineId: "m1",
      remotePath: "/srv/sheet.xlsx"
    }),
    (error) => error.code === "EXTERNAL_FILE_TOO_LARGE"
  );
  store.discardCache({
    sessionId: prepared.sessionId,
    machineId: "m1",
    remotePath: "/srv/sheet.xlsx"
  });
  assert.equal(fs.existsSync(path.dirname(session.localPath)), false);
});

test("external cache cleanup refuses paths outside its root", (context) => {
  const { root, store } = withStore(context);
  const prepared = store.prepareCacheFile({
    machineId: "m1",
    remotePath: "/srv/file.bin",
    name: "file.bin"
  });
  fs.writeFileSync(prepared.localPath, "data", { mode: 0o600 });
  store.registerOpened({
    sessionId: prepared.sessionId,
    machineId: prepared.machineId,
    remotePath: prepared.remotePath,
    localPath: prepared.localPath,
    name: prepared.localName
  });
  const session = store.getSession({
    sessionId: prepared.sessionId,
    machineId: prepared.machineId,
    remotePath: prepared.remotePath
  });
  session.localPath = path.join(root, "outside.bin");
  fs.writeFileSync(session.localPath, "outside");
  assert.throws(
    () => store.discardCache({
      sessionId: prepared.sessionId,
      machineId: prepared.machineId,
      remotePath: prepared.remotePath
    }),
    (error) => error.code === "EXTERNAL_CACHE_INVALID"
  );
  assert.equal(fs.existsSync(session.localPath), true);
});

test("prepared cache sessions bind machine, remote path and local path before opening", (context) => {
  const { root, store } = withStore(context);
  const prepared = store.prepareCacheFile({
    machineId: "m1",
    remotePath: "/srv/notes.docx",
    name: "notes.docx"
  });
  assert.equal(prepared.ok, true);
  assert.throws(
    () => store.snapshotSession({
      sessionId: prepared.sessionId,
      machineId: "m1",
      remotePath: "/srv/notes.docx"
    }),
    (error) => error.code === "EXTERNAL_SESSION_EXPIRED"
  );
  fs.writeFileSync(prepared.localPath, "docx", { mode: 0o600 });
  const otherPath = path.join(prepared.cacheDirectory, "other.docx");
  fs.writeFileSync(otherPath, "other", { mode: 0o600 });
  assert.throws(
    () => store.registerOpened({
      sessionId: prepared.sessionId,
      machineId: "m1",
      remotePath: "/srv/notes.docx",
      localPath: otherPath
    }),
    (error) => error.code === "EXTERNAL_FILE_PATH_CHANGED"
  );
  assert.throws(
    () => store.registerOpened({
      sessionId: prepared.sessionId,
      machineId: "m1",
      remotePath: "/srv/other.docx",
      localPath: prepared.localPath
    }),
    (error) => error.code === "EXTERNAL_SESSION_MISMATCH"
  );
  const opened = store.registerOpened({
    sessionId: prepared.sessionId,
    machineId: "m1",
    remotePath: "/srv/notes.docx",
    localPath: prepared.localPath
  });
  assert.equal(opened.localPath, prepared.localPath);
  assert.throws(
    () => store.registerOpened({
      sessionId: prepared.sessionId,
      machineId: "m1",
      remotePath: "/srv/notes.docx",
      localPath: prepared.localPath
    }),
    (error) => error.code === "EXTERNAL_SESSION_INVALID"
  );

  const pending = store.prepareCacheFile({
    machineId: "m1",
    remotePath: "/srv/pending.docx",
    name: "pending.docx"
  });
  assert.equal(store.discardCache({
    sessionId: pending.sessionId,
    machineId: "m1",
    remotePath: "/srv/pending.docx"
  }).ok, true);
  assert.equal(fs.existsSync(pending.cacheDirectory), false);

  const blockedRoot = fs.mkdtempSync(path.join(root, "blocked-"));
  const outside = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-outside-"));
  context.after(() => fs.rmSync(outside, { recursive: true, force: true }));
  fs.symlinkSync(outside, path.join(blockedRoot, EXTERNAL_CACHE_NAME));
  const blockedStore = createExternalFileSessionStore({
    userDataDirectory: blockedRoot
  });
  assert.throws(
    () => blockedStore.prepareCacheFile({
      machineId: "m1",
      remotePath: "/srv/bad.docx",
      name: "bad.docx"
    }),
    (error) => error.code === "EXTERNAL_CACHE_INVALID"
  );
  const blockedMachineRoot = fs.mkdtempSync(path.join(root, "blocked-machine-"));
  fs.mkdirSync(path.join(blockedMachineRoot, EXTERNAL_CACHE_NAME));
  fs.symlinkSync(outside, path.join(blockedMachineRoot, EXTERNAL_CACHE_NAME, "m1"));
  const blockedMachineStore = createExternalFileSessionStore({
    userDataDirectory: blockedMachineRoot
  });
  assert.throws(
    () => blockedMachineStore.prepareCacheFile({
      machineId: "m1",
      remotePath: "/srv/bad.docx",
      name: "bad.docx"
    }),
    (error) => error.code === "EXTERNAL_CACHE_INVALID"
  );
});
