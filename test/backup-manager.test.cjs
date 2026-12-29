const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const {
  ALLOWED_WORKSPACE_FILES,
  MAX_BACKUP_BYTES,
  validateBackupPassword,
  validateWorkspaceFiles,
  encryptBackupFiles,
  decryptBackupFiles,
  readWorkspaceFiles,
  applyWorkspaceFiles,
  readBackupFile,
  exportWorkspaceBackup,
  createSafetyBackup,
  listSafetyBackups,
  readSafetyBackupMetadata,
  deleteSafetyBackup,
  readSafetyBackupFile,
  normalizeSnapshotExportFilename,
  exportSafetyBackup,
  DEFAULT_SAFETY_BACKUP_RETENTION,
  DEFAULT_BACKUP_CAPACITY_BYTES,
  DEFAULT_BACKUP_CAPACITY_COUNT,
  MIN_BACKUP_CAPACITY_BYTES,
  MAX_BACKUP_CAPACITY_BYTES,
  MIN_BACKUP_CAPACITY_COUNT,
  MAX_BACKUP_CAPACITY_COUNT,
  normalizeSafetyBackupRetention,
  normalizeBackupCapacityBytes,
  normalizeBackupCapacityCount,
  calculateBackupStorageUsage,
  evaluateBackupCapacity,
  pruneSafetyBackups
} = require("../src/backup-manager.cjs");

const PASSWORD = "Backup-Pass-2026!";
const DATA_KEY = Buffer.alloc(32, 7);

function workspaceFiles(overrides = {}) {
  return {
    "orbit-data.json": Buffer.from(JSON.stringify({
      schema: 1,
      machines: [{ id: "machine_1", name: "Node One" }],
      groups: [],
      commands: [],
      batchTasks: [],
      providers: [],
      knowledge: [],
      ...overrides
    })),
    "orbit-secret.key": Buffer.from(DATA_KEY),
    "known-hosts": Buffer.from("example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITest\n")
  };
}

test("encrypted backups roundtrip workspace files without leaking secrets", () => {
  const files = workspaceFiles();
  const encrypted = encryptBackupFiles(files, PASSWORD, {
    createdAt: "2026-12-27T12:00:00.000Z",
    appVersion: "2.0.0"
  });
  assert.ok(Buffer.isBuffer(encrypted.buffer));
  assert.equal(encrypted.metadata.createdAt, "2026-12-27T12:00:00.000Z");
  const envelope = JSON.parse(encrypted.buffer.toString("utf8"));
  assert.equal(envelope.format, "orbitdesk-encrypted-backup");
  assert.equal(envelope.version, 1);
  assert.equal(envelope.kdf.algorithm, "scrypt");
  assert.equal(envelope.kdf.N, 16384);
  assert.equal(envelope.cipher.algorithm, "aes-256-gcm");
  assert.equal(envelope.payload.includes(PASSWORD), false);
  assert.equal(encrypted.buffer.toString("utf8").includes("Node One"), false);
  assert.equal(encrypted.buffer.toString("utf8").includes(DATA_KEY.toString("base64")), false);

  const decrypted = decryptBackupFiles(encrypted.buffer, PASSWORD);
  assert.equal(decrypted.metadata.createdAt, "2026-12-27T12:00:00.000Z");
  assert.equal(decrypted.metadata.appVersion, "2.0.0");
  assert.deepEqual(decrypted.files["orbit-data.json"], files["orbit-data.json"]);
  assert.deepEqual(decrypted.files["orbit-secret.key"], files["orbit-secret.key"]);
  assert.deepEqual(decrypted.files["known-hosts"], files["known-hosts"]);
  assert.deepEqual(
    Object.keys(decrypted.files).sort(),
    [...ALLOWED_WORKSPACE_FILES].sort()
  );
});

test("wrong passphrases, tampering and malformed envelopes are rejected", () => {
  const encrypted = encryptBackupFiles(workspaceFiles(), PASSWORD);
  assert.throws(
    () => decryptBackupFiles(encrypted.buffer, "Wrong-Pass-2026!"),
    { code: "BACKUP_AUTH_FAILED" }
  );
  assert.throws(
    () => validateBackupPassword("short"),
    { code: "INVALID_BACKUP_PASSWORD" }
  );
  assert.throws(
    () => decryptBackupFiles(Buffer.from("not-json"), PASSWORD),
    { code: "INVALID_BACKUP_FORMAT" }
  );
  assert.throws(
    () => decryptBackupFiles(encrypted.buffer.subarray(0, 40), PASSWORD),
    { code: "INVALID_BACKUP_FORMAT" }
  );
  const envelope = JSON.parse(encrypted.buffer.toString("utf8"));
  const tamperedPayload = {
    ...envelope,
    payload: `${envelope.payload.slice(0, -4)}AAAA`
  };
  assert.throws(
    () => decryptBackupFiles(Buffer.from(JSON.stringify(tamperedPayload)), PASSWORD),
    { code: "BACKUP_AUTH_FAILED" }
  );
  const tamperedMetadata = {
    ...envelope,
    appVersion: "9.9.9"
  };
  assert.throws(
    () => decryptBackupFiles(Buffer.from(JSON.stringify(tamperedMetadata)), PASSWORD),
    { code: "BACKUP_AUTH_FAILED" }
  );
  const oversized = Buffer.alloc(MAX_BACKUP_BYTES + 1);
  assert.throws(
    () => decryptBackupFiles(oversized, PASSWORD),
    { code: "BACKUP_TOO_LARGE" }
  );
});

test("workspace validation enforces whitelist, data schema, key length and limits", () => {
  const files = workspaceFiles();
  assert.throws(
    () => validateWorkspaceFiles({ ...files, "../escape": Buffer.from("x") }),
    { code: "BACKUP_INVALID_CONTENT" }
  );
  assert.throws(
    () => validateWorkspaceFiles({ "orbit-secret.key": DATA_KEY }),
    { code: "BACKUP_SOURCE_MISSING" }
  );
  assert.throws(
    () => validateWorkspaceFiles({
      ...files,
      "orbit-secret.key": Buffer.alloc(16)
    }),
    { code: "BACKUP_INVALID_CONTENT" }
  );
  assert.throws(
    () => validateWorkspaceFiles({
      ...files,
      "orbit-data.json": Buffer.from("{bad json")
    }),
    { code: "BACKUP_INVALID_CONTENT" }
  );
  assert.throws(
    () => validateWorkspaceFiles({
      ...files,
      "orbit-data.json": Buffer.from(JSON.stringify({ machines: "bad" }))
    }),
    { code: "BACKUP_INVALID_CONTENT" }
  );
  assert.throws(
    () => validateWorkspaceFiles({
      ...files,
      "known-hosts": Buffer.alloc(4 * 1024 * 1024 + 1)
    }),
    { code: "BACKUP_TOO_LARGE" }
  );
  assert.equal(
    Object.keys(validateWorkspaceFiles(files, { requireData: false })).length,
    3
  );
});

test("workspace file reading ignores unrelated files and rejects symlinks", (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-backup-read-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const files = workspaceFiles();
  for (const [name, buffer] of Object.entries(files)) {
    fs.writeFileSync(path.join(root, name), buffer, { mode: 0o600 });
  }
  fs.writeFileSync(path.join(root, "orbit-requests.log"), "ignored");
  fs.writeFileSync(path.join(root, ".orbit-data.json.tmp"), "ignored");

  const loaded = readWorkspaceFiles(root);
  assert.deepEqual(loaded["orbit-data.json"], files["orbit-data.json"]);
  assert.equal(readWorkspaceFiles(root, { requireData: false })["known-hosts"].toString().includes("example.com"), true);

  fs.rmSync(path.join(root, "known-hosts"));
  fs.symlinkSync(path.join(root, "orbit-data.json"), path.join(root, "known-hosts"));
  assert.throws(
    () => readWorkspaceFiles(root),
    { code: "WORKSPACE_FILE_INVALID" }
  );
});

test("export writes atomic encrypted file and refuses unsafe destinations", (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-backup-export-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const dataDir = path.join(root, "data");
  fs.mkdirSync(dataDir, { recursive: true });
  const files = workspaceFiles();
  for (const [name, buffer] of Object.entries(files)) {
    fs.writeFileSync(path.join(dataDir, name), buffer, { mode: 0o600 });
  }
  const destination = path.join(root, "exports", "workspace.orbitbackup");
  const exported = exportWorkspaceBackup({
    dataDir,
    destination,
    password: PASSWORD,
    appVersion: "2.0.0"
  });
  assert.equal(exported.filePath, destination);
  assert.ok(exported.size > 100);
  assert.equal(fs.statSync(destination).mode & 0o777, 0o600);
  const decrypted = decryptBackupFiles(readBackupFile(destination), PASSWORD);
  assert.deepEqual(decrypted.files["orbit-data.json"], files["orbit-data.json"]);
  assert.ok(fs.readdirSync(path.dirname(destination)).every((name) => !name.includes(".tmp-")));

  assert.throws(
    () => exportWorkspaceBackup({
      dataDir,
      destination: path.join(dataDir, "backup.orbitbackup"),
      password: PASSWORD
    }),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );

  const missingDataDir = path.join(root, "empty");
  fs.mkdirSync(missingDataDir);
  assert.throws(
    () => exportWorkspaceBackup({
      dataDir: missingDataDir,
      destination: path.join(root, "empty.orbitbackup"),
      password: PASSWORD
    }),
    { code: "BACKUP_SOURCE_MISSING" }
  );
});

test("applyWorkspaceFiles restores exact file set and rolls back on write failure", (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-backup-apply-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const dataDir = path.join(root, "data");
  fs.mkdirSync(dataDir, { recursive: true });
  fs.writeFileSync(path.join(dataDir, "orbit-data.json"), JSON.stringify({
    schema: 1,
    machines: [{ id: "old" }]
  }));
  fs.writeFileSync(path.join(dataDir, "orbit-secret.key"), DATA_KEY);
  fs.writeFileSync(path.join(dataDir, "known-hosts"), "old host\n");
  fs.writeFileSync(path.join(dataDir, "orbit-requests.log"), "keep me");

  const restoredFiles = workspaceFiles({
    machines: [{ id: "restored" }]
  });
  delete restoredFiles["orbit-secret.key"];
  delete restoredFiles["known-hosts"];
  const result = applyWorkspaceFiles(dataDir, restoredFiles);
  assert.equal(result.restored, true);
  assert.equal(fs.existsSync(path.join(dataDir, "orbit-secret.key")), false);
  assert.equal(fs.existsSync(path.join(dataDir, "known-hosts")), false);
  assert.match(fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8"), /restored/);
  assert.equal(fs.readFileSync(path.join(dataDir, "orbit-requests.log"), "utf8"), "keep me");

  let renameCount = 0;
  const failingFs = Object.create(fs);
  failingFs.renameSync = (...args) => {
    renameCount += 1;
    if (renameCount === 2) throw new Error("simulated disk failure");
    return fs.renameSync(...args);
  };
  assert.throws(
    () => applyWorkspaceFiles(dataDir, workspaceFiles({ machines: [{ id: "next" }] }), {
      fsImpl: failingFs
    }),
    { code: "BACKUP_RESTORE_FAILED" }
  );
  assert.match(fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8"), /restored/);
  assert.equal(fs.existsSync(path.join(dataDir, "orbit-secret.key")), false);
});

test("safety snapshots are encrypted with 0600 permissions", (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-backup-snapshot-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const backupDir = path.join(root, "backups");
  const files = workspaceFiles();
  const snapshot = createSafetyBackup(files, backupDir, PASSWORD, {
    appVersion: "2.0.0"
  });
  assert.ok(fs.existsSync(snapshot.filePath));
  assert.equal(fs.statSync(snapshot.filePath).mode & 0o777, 0o600);
  assert.equal(fs.statSync(backupDir).mode & 0o777, 0o700);
  const decrypted = decryptBackupFiles(readBackupFile(snapshot.filePath), PASSWORD);
  assert.deepEqual(decrypted.files["orbit-data.json"], files["orbit-data.json"]);
});

test("safety snapshot management lists metadata, deletes safely and rejects traversal or symlinks", (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-backup-manage-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const backupDir = path.join(root, "backups");
  const files = workspaceFiles();
  const first = createSafetyBackup(files, backupDir, PASSWORD, { appVersion: "1.0.0" });
  const second = createSafetyBackup(files, backupDir, PASSWORD, { appVersion: "1.0.0" });
  fs.writeFileSync(path.join(backupDir, "unrelated.orbitbackup"), "ignored");
  fs.symlinkSync(first.filePath, path.join(backupDir, "pre-restore-link.orbitbackup"));

  const list = listSafetyBackups(backupDir);
  assert.equal(list.length, 2);
  assert.ok(list.every((item) => item.id.startsWith("pre-restore-")));
  assert.ok(list.every((item) => item.size > 100 && item.createdAt && item.appVersion === "1.0.0"));
  assert.equal(JSON.stringify(list).includes("payload"), false);

  const firstId = path.basename(first.filePath);
  const metadata = readSafetyBackupMetadata(backupDir, firstId);
  assert.equal(metadata.id, firstId);
  assert.equal(metadata.appVersion, "1.0.0");
  const buffer = readSafetyBackupFile(backupDir, firstId);
  assert.deepEqual(
    decryptBackupFiles(buffer, PASSWORD).files["orbit-data.json"],
    files["orbit-data.json"]
  );

  assert.throws(
    () => readSafetyBackupMetadata(backupDir, "../outside.orbitbackup"),
    { code: "INVALID_BACKUP_ID" }
  );
  assert.throws(
    () => deleteSafetyBackup(backupDir, "pre-restore-link.orbitbackup"),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );
  assert.throws(
    () => readSafetyBackupFile(backupDir, "unrelated.orbitbackup"),
    { code: "INVALID_BACKUP_ID" }
  );

  const removed = deleteSafetyBackup(backupDir, firstId);
  assert.equal(removed.deleted, true);
  assert.equal(fs.existsSync(first.filePath), false);
  assert.equal(listSafetyBackups(backupDir).length, 1);
  assert.equal(fs.existsSync(second.filePath), true);
});

test("safety snapshot retention prunes oldest snapshots and ignores unrelated or symlink entries", (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-backup-prune-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const backupDir = path.join(root, "backups");
  fs.mkdirSync(backupDir, { recursive: true, mode: 0o700 });
  const files = workspaceFiles();
  const ids = [];
  for (let index = 0; index < 5; index += 1) {
    const createdAt = `2026-12-2${index}T12:00:00.000Z`;
    const encrypted = encryptBackupFiles(files, PASSWORD, {
      createdAt,
      appVersion: "1.0.0"
    });
    const id = `pre-restore-2026122${index}-120000-00000${index}.orbitbackup`;
    fs.writeFileSync(path.join(backupDir, id), encrypted.buffer, { mode: 0o600 });
    ids.push(id);
  }
  fs.writeFileSync(path.join(backupDir, "unrelated.orbitbackup"), "ignored");
  fs.symlinkSync(
    path.join(backupDir, ids[0]),
    path.join(backupDir, "pre-restore-link.orbitbackup")
  );

  assert.equal(DEFAULT_SAFETY_BACKUP_RETENTION, 20);
  assert.equal(normalizeSafetyBackupRetention("10"), 10);
  assert.throws(() => normalizeSafetyBackupRetention(0), {
    code: "INVALID_BACKUP_RETENTION"
  });
  assert.throws(() => normalizeSafetyBackupRetention(101), {
    code: "INVALID_BACKUP_RETENTION"
  });
  assert.throws(() => normalizeSafetyBackupRetention("2.5"), {
    code: "INVALID_BACKUP_RETENTION"
  });

  const pruned = pruneSafetyBackups(backupDir, 2);
  assert.equal(pruned.ok, true);
  assert.equal(pruned.retentionCount, 2);
  assert.equal(pruned.kept, 2);
  assert.equal(pruned.deleted, 3);
  assert.deepEqual(
    [...pruned.deletedIds].sort(),
    ids.slice(0, 3).sort()
  );
  assert.equal(fs.existsSync(path.join(backupDir, ids[0])), false);
  assert.equal(fs.existsSync(path.join(backupDir, ids[1])), false);
  assert.equal(fs.existsSync(path.join(backupDir, ids[2])), false);
  assert.equal(fs.existsSync(path.join(backupDir, ids[3])), true);
  assert.equal(fs.existsSync(path.join(backupDir, ids[4])), true);
  assert.equal(fs.existsSync(path.join(backupDir, "unrelated.orbitbackup")), true);
  assert.equal(fs.lstatSync(path.join(backupDir, "pre-restore-link.orbitbackup")).isSymbolicLink(), true);
  assert.equal(listSafetyBackups(backupDir).length, 2);

  const missing = pruneSafetyBackups(path.join(root, "missing"), 5);
  assert.deepEqual(missing, {
    ok: true,
    retentionCount: 5,
    kept: 0,
    deleted: 0,
    deletedIds: []
  });
  assert.throws(() => pruneSafetyBackups(backupDir, 0), {
    code: "INVALID_BACKUP_RETENTION"
  });
});

test("safety snapshot export writes an atomic encrypted copy with hash metadata and stays restorable", (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-backup-snapshot-export-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const backupDir = path.join(root, "backups");
  const files = workspaceFiles();
  const snapshot = createSafetyBackup(files, backupDir, PASSWORD, {
    appVersion: "2.0.0"
  });
  const id = path.basename(snapshot.filePath);
  const destination = path.join(root, "exports", id);
  const exported = exportSafetyBackup(backupDir, id, destination, {
    appVersion: "9.9.9"
  });

  assert.equal(exported.id, id);
  assert.equal(exported.name, id);
  assert.equal(exported.filePath, destination);
  assert.equal(exported.size, snapshot.size);
  assert.equal(exported.createdAt, snapshot.createdAt);
  assert.equal(exported.appVersion, "2.0.0");
  assert.equal(fs.statSync(destination).mode & 0o777, 0o600);
  const sourceBytes = fs.readFileSync(snapshot.filePath);
  const exportedBytes = fs.readFileSync(destination);
  assert.deepEqual(exportedBytes, sourceBytes);
  assert.equal(
    exported.sha256,
    crypto.createHash("sha256").update(exportedBytes).digest("hex")
  );
  assert.equal(exported.hash, exported.sha256);
  assert.equal(JSON.stringify(exported).includes(PASSWORD), false);
  assert.equal(exportedBytes.toString("utf8").includes("Node One"), false);
  assert.equal(exportedBytes.toString("utf8").includes(PASSWORD), false);
  assert.equal(
    fs.readdirSync(path.dirname(destination)).some((name) => name.includes(".tmp-")),
    false
  );

  const imported = decryptBackupFiles(readBackupFile(destination), PASSWORD);
  assert.deepEqual(imported.files["orbit-data.json"], files["orbit-data.json"]);
  assert.deepEqual(imported.files["orbit-secret.key"], files["orbit-secret.key"]);
  assert.deepEqual(imported.metadata, {
    format: "orbitdesk-encrypted-backup",
    version: 1,
    createdAt: snapshot.createdAt,
    appVersion: "2.0.0"
  });
});

test("safety snapshot export rejects unsafe names, symlinks, overwrites and protected directories", (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-backup-snapshot-unsafe-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const backupDir = path.join(root, "backups");
  const files = workspaceFiles();
  const snapshot = createSafetyBackup(files, backupDir, PASSWORD, {
    appVersion: "2.0.0"
  });
  const id = path.basename(snapshot.filePath);
  const exportDir = path.join(root, "exports");
  fs.mkdirSync(exportDir, { recursive: true });

  assert.equal(normalizeSnapshotExportFilename(id), id);
  for (const invalidName of [
    "",
    "../escape.orbitbackup",
    "bad name.orbitbackup",
    "snapshot.txt",
    ".hidden.orbitbackup",
    `pre..restore.orbitbackup`
  ]) {
    assert.throws(
      () => normalizeSnapshotExportFilename(invalidName),
      { code: "BACKUP_DESTINATION_UNSAFE" }
    );
  }

  const existing = path.join(exportDir, "existing.orbitbackup");
  fs.writeFileSync(existing, "keep-existing");
  assert.throws(
    () => exportSafetyBackup(backupDir, id, existing),
    { code: "BACKUP_DESTINATION_EXISTS" }
  );
  assert.equal(fs.readFileSync(existing, "utf8"), "keep-existing");

  const victim = path.join(root, "victim.txt");
  fs.writeFileSync(victim, "do-not-touch");
  const linkedDestination = path.join(exportDir, "linked.orbitbackup");
  fs.symlinkSync(victim, linkedDestination);
  assert.throws(
    () => exportSafetyBackup(backupDir, id, linkedDestination),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );
  assert.equal(fs.readFileSync(victim, "utf8"), "do-not-touch");
  assert.equal(fs.lstatSync(linkedDestination).isSymbolicLink(), true);

  const directoryDestination = path.join(exportDir, "folder.orbitbackup");
  fs.mkdirSync(directoryDestination);
  assert.throws(
    () => exportSafetyBackup(backupDir, id, directoryDestination),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );

  assert.throws(
    () => exportSafetyBackup(
      backupDir,
      id,
      [root, "exports", "..", id].join(path.sep)
    ),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );
  assert.throws(
    () => exportSafetyBackup(
      backupDir,
      id,
      `${path.join(exportDir, "folder.orbitbackup")}${path.sep}`
    ),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );
  assert.throws(
    () => exportSafetyBackup(backupDir, id, path.join(backupDir, id)),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );
  const dataDir = path.join(root, "workspace-data");
  fs.mkdirSync(dataDir);
  assert.throws(
    () => exportSafetyBackup(
      backupDir,
      id,
      path.join(dataDir, "copy.orbitbackup"),
      { dataDir }
    ),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );
  assert.throws(
    () => exportSafetyBackup(
      backupDir,
      "../outside.orbitbackup",
      path.join(exportDir, "valid-name.orbitbackup")
    ),
    { code: "INVALID_BACKUP_ID" }
  );

  const sourceLink = path.join(backupDir, "pre-restore-symlink.orbitbackup");
  fs.symlinkSync(snapshot.filePath, sourceLink);
  assert.throws(
    () => exportSafetyBackup(
      backupDir,
      path.basename(sourceLink),
      path.join(exportDir, "from-link.orbitbackup")
    ),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );

  const backupAlias = path.join(root, "backup-alias");
  fs.symlinkSync(backupDir, backupAlias);
  assert.throws(
    () => exportSafetyBackup(
      backupDir,
      id,
      path.join(backupAlias, "aliased.orbitbackup")
    ),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );
  const dataAlias = path.join(root, "data-alias");
  fs.symlinkSync(dataDir, dataAlias);
  assert.throws(
    () => exportSafetyBackup(
      backupDir,
      id,
      path.join(dataAlias, "aliased.orbitbackup"),
      { dataDir }
    ),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );

  const failedDestination = path.join(exportDir, "write-failure.orbitbackup");
  const failingFs = Object.create(fs);
  failingFs.linkSync = () => {
    const error = new Error("simulated link failure");
    error.code = "EIO";
    throw error;
  };
  assert.throws(
    () => exportSafetyBackup(
      backupDir,
      id,
      failedDestination,
      { fsImpl: failingFs }
    ),
    { code: "BACKUP_EXPORT_FAILED" }
  );
  assert.equal(fs.existsSync(failedDestination), false);
  assert.equal(
    fs.readdirSync(exportDir).some((name) => name.includes(".tmp-")),
    false
  );
});

test("backup storage usage ignores symlinks and capacity thresholds only warn", (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-backup-capacity-"));
  context.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const backupDir = path.join(root, "backups");
  fs.mkdirSync(backupDir, { recursive: true, mode: 0o700 });
  const snapshotId = "pre-restore-20261225-120000-0000aaaa.orbitbackup";
  fs.writeFileSync(path.join(backupDir, snapshotId), Buffer.alloc(120, 1), {
    mode: 0o600
  });
  fs.writeFileSync(path.join(backupDir, "unrelated.tmp"), Buffer.alloc(80, 2));
  fs.mkdirSync(path.join(backupDir, "nested"));
  fs.writeFileSync(path.join(backupDir, "nested", "extra.bin"), Buffer.alloc(40, 3));
  const outside = path.join(root, "outside.bin");
  fs.writeFileSync(outside, Buffer.alloc(512, 4));
  fs.symlinkSync(outside, path.join(backupDir, "linked.bin"));
  const outsideDir = path.join(root, "outside-dir");
  fs.mkdirSync(outsideDir);
  fs.writeFileSync(path.join(outsideDir, "ignored.bin"), Buffer.alloc(256, 5));
  fs.symlinkSync(outsideDir, path.join(backupDir, "linked-dir"));

  const usage = calculateBackupStorageUsage(backupDir);
  assert.deepEqual(usage, {
    totalBytes: 240,
    totalCount: 3,
    snapshotBytes: 120,
    snapshotCount: 1,
    otherBytes: 120,
    otherCount: 2
  });
  assert.deepEqual(calculateBackupStorageUsage(path.join(root, "missing")), {
    totalBytes: 0,
    totalCount: 0,
    snapshotBytes: 0,
    snapshotCount: 0,
    otherBytes: 0,
    otherCount: 0
  });
  const backupAlias = path.join(root, "backup-alias");
  fs.symlinkSync(backupDir, backupAlias);
  assert.throws(
    () => calculateBackupStorageUsage(backupAlias),
    { code: "BACKUP_DESTINATION_UNSAFE" }
  );

  assert.equal(DEFAULT_BACKUP_CAPACITY_BYTES, 500 * 1024 * 1024);
  assert.equal(DEFAULT_BACKUP_CAPACITY_COUNT, 1000);
  assert.equal(normalizeBackupCapacityBytes("524288000"), 524288000);
  assert.equal(normalizeBackupCapacityBytes(MIN_BACKUP_CAPACITY_BYTES), 1);
  assert.equal(normalizeBackupCapacityCount("1000"), 1000);
  assert.equal(normalizeBackupCapacityCount(MAX_BACKUP_CAPACITY_COUNT), 100000);
  for (const invalid of [
    0,
    -1,
    MIN_BACKUP_CAPACITY_BYTES - 1,
    MAX_BACKUP_CAPACITY_BYTES + 1,
    1234.5,
    Number.NaN,
    Number.POSITIVE_INFINITY,
    true,
    null,
    "123.5",
    " 1024 "
  ]) {
    assert.throws(
      () => normalizeBackupCapacityBytes(invalid),
      { code: "INVALID_BACKUP_CAPACITY_THRESHOLD" }
    );
  }
  for (const invalid of [
    0,
    -1,
    MAX_BACKUP_CAPACITY_COUNT + 1,
    2.5,
    true,
    null,
    "2.5"
  ]) {
    assert.throws(
      () => normalizeBackupCapacityCount(invalid),
      { code: "INVALID_BACKUP_CAPACITY_THRESHOLD" }
    );
  }

  const atLimit = evaluateBackupCapacity(usage, {
    capacityBytes: 240,
    capacityCount: 3
  });
  assert.equal(atLimit.totalBytes, 240);
  assert.equal(atLimit.totalCount, 3);
  assert.equal(atLimit.bytesAtLimit, true);
  assert.equal(atLimit.countAtLimit, true);
  assert.equal(atLimit.alert, true);
  const belowLimit = evaluateBackupCapacity(usage, {
    capacityBytes: 241,
    capacityCount: 4
  });
  assert.equal(belowLimit.bytesAtLimit, false);
  assert.equal(belowLimit.countAtLimit, false);
  assert.equal(belowLimit.alert, false);
  const defaults = evaluateBackupCapacity(usage);
  assert.equal(defaults.capacityBytes, DEFAULT_BACKUP_CAPACITY_BYTES);
  assert.equal(defaults.capacityCount, DEFAULT_BACKUP_CAPACITY_COUNT);
  assert.equal(defaults.alert, false);
  assert.throws(
    () => evaluateBackupCapacity(usage, { capacityBytes: 0 }),
    { code: "INVALID_BACKUP_CAPACITY_THRESHOLD" }
  );
  assert.equal(fs.readdirSync(backupDir).includes(snapshotId), true);
  assert.equal(fs.existsSync(outside), true);
});
