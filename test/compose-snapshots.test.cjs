const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn, spawnSync } = require("node:child_process");
const test = require("node:test");
const remoteSystem = require("../src/remote-system.cjs");

const SNAPSHOT_ID = "cs-20261225123456-abcdef12";
const PRE_RESTORE_ID = "cs-20261225123457-bcdef123";
const COMPOSE_PATH = "/srv/orbit/docker-compose.yml";

function assertShellSyntax(command) {
  const result = spawnSync("/bin/sh", ["-n"], {
    input: command,
    encoding: "utf8"
  });
  assert.equal(result.status, 0, `shell syntax check failed: ${result.stderr}`);
}

function base64(value) {
  return Buffer.from(value).toString("base64");
}

function fileRecord(entry) {
  if (entry.state === "missing") {
    return {
      path: entry.path,
      state: "missing",
      size: "0",
      mode: "",
      owner: "",
      sha256: "",
      base64: ""
    };
  }
  const data = Buffer.from(entry.content, "utf8");
  return {
    path: entry.path,
    state: "present",
    size: String(data.length),
    mode: entry.mode || "644",
    owner: entry.owner || "0:0",
    sha256: crypto.createHash("sha256").update(data).digest("hex"),
    base64: data.toString("base64")
  };
}

function configReadOutput(project, entries) {
  const records = entries.map(fileRecord);
  const total = records.reduce((sum, item) => sum + Number(item.size), 0);
  const lines = [
    "__OD_COMPOSE_CONFIG_READ__",
    `__OD_PROJECT__=${project}`,
    `__OD_FILE_COUNT__=${records.length}`
  ];
  records.forEach((item, index) => {
    lines.push(
      `__OD_FILE_BEGIN__=${index}`,
      `__OD_FILE_PATH__=${item.path}`,
      `__OD_FILE_STATE__=${item.state}`,
      `__OD_FILE_SIZE__=${item.size}`,
      `__OD_FILE_MODE__=${item.mode}`,
      `__OD_FILE_OWNER__=${item.owner}`,
      `__OD_FILE_SHA256__=${item.sha256}`,
      `__OD_FILE_BASE64__=${item.base64}`,
      `__OD_FILE_END__=${index}`
    );
  });
  lines.push(`__OD_TOTAL_BYTES__=${total}`, "__OD_CONFIG_END__");
  return lines.join("\n");
}

function snapshotParts({
  id = SNAPSHOT_ID,
  project = "orbit-stack",
  kind = "manual",
  createdAtSeconds = 1798192496,
  entries
}) {
  const records = entries.map(fileRecord);
  const total = records.reduce((sum, item) => sum + Number(item.size), 0);
  const manifest = [
    "version=1",
    `id=${id}`,
    `project=${project}`,
    `kind=${kind}`,
    `createdAt=${createdAtSeconds}`,
    `fileCount=${records.length}`,
    `totalBytes=${total}`,
    ""
  ].join("\n");
  const metaEntries = records.map((item, index) => {
    const text = [
      item.path,
      item.state,
      item.size,
      item.mode,
      item.owner,
      item.sha256,
      ""
    ].join("\n");
    return `${index}:${base64(text)}`;
  });
  return { records, total, manifest, metaEntries };
}

function createOutput(parts) {
  return [
    "__OD_COMPOSE_SNAPSHOT_CREATE__",
    `__OD_SNAPSHOT_ID__=${SNAPSHOT_ID}`,
    `__OD_MANIFEST_B64__=${base64(parts.manifest)}`,
    ...parts.metaEntries.map((entry) => `__OD_META_B64__=${entry}`),
    "__OD_SNAPSHOT_END__"
  ].join("\n");
}

function listOutput(project, snapshots) {
  const lines = [
    "__OD_COMPOSE_SNAPSHOT_LIST__",
    `__OD_PROJECT__=${project}`
  ];
  for (const snapshot of snapshots) {
    const parts = snapshotParts(snapshot);
    lines.push(
      `__OD_SNAPSHOT_BEGIN__=${snapshot.id || SNAPSHOT_ID}`,
      `__OD_MANIFEST_B64__=${base64(parts.manifest)}`,
      ...parts.metaEntries.map((entry) => `__OD_META_B64__=${entry}`),
      "__OD_SNAPSHOT_END__"
    );
  }
  lines.push("__OD_LIST_END__");
  return lines.join("\n");
}

function readOutput(parts) {
  return [
    "__OD_COMPOSE_SNAPSHOT_READ__",
    `__OD_MANIFEST_B64__=${base64(parts.manifest)}`,
    ...parts.metaEntries.flatMap((entry, index) => [
      `__OD_META_B64__=${entry}`,
      `__OD_CONTENT_B64__=${index}:${parts.records[index].base64}`
    ]),
    "__OD_SNAPSHOT_READ_END__"
  ].join("\n");
}

function rewriteControlledRoots(command, stateRoot) {
  const snapshotRoot = path.join(stateRoot, "compose-snapshots");
  return command
    .split(remoteSystem.COMPOSE_SNAPSHOT_ROOT)
    .join(snapshotRoot)
    .split("/var/lib/orbitdesk")
    .join(stateRoot);
}

test("Compose snapshot inputs enforce safe paths, server ids and 1-16 file limits", () => {
  const generated = remoteSystem.createComposeSnapshotId();
  assert.equal(remoteSystem.normalizeComposeSnapshotId(generated), generated);
  assert.equal(remoteSystem.normalizeComposeSnapshotId(SNAPSHOT_ID), SNAPSHOT_ID);
  for (const invalid of [
    "../snapshot",
    "/var/lib/orbitdesk/compose-snapshots/p/x",
    "cs-20261225123456-abcdef12; rm -rf /",
    "cs-20261325123456-abcdef12",
    "cs-20261225123456-ABCDEF12",
    "$(touch /tmp/pwn)"
  ]) {
    assert.throws(() => remoteSystem.normalizeComposeSnapshotId(invalid));
  }

  const sixteen = Array.from(
    { length: 16 },
    (_item, index) => `/srv/orbit/compose-${index}.yml`
  );
  assert.equal(remoteSystem.normalizeComposeConfigFiles(sixteen).length, 16);
  assert.throws(() =>
    remoteSystem.normalizeComposeConfigFiles([...sixteen, "/srv/orbit/extra.yml"])
  );
  for (const invalid of [
    [],
    ["relative.yml"],
    ["/srv/orbit/../etc/passwd"],
    ["/srv/./orbit/compose.yml"],
    ["/etc/netplan/90-test.yml"],
    ["/var/lib/orbitdesk/compose-snapshots/p/evil.yml"],
    ["/srv/orbit/compose.yml;rm -rf /"],
    ["/srv/orbit/compose.yml\n/bin/sh"],
    ["/srv/orbit/compose.txt"]
  ]) {
    assert.throws(() => remoteSystem.normalizeComposeConfigFiles(invalid));
  }

  assert.throws(() => remoteSystem.buildComposeSnapshotCreateCommand({
    project: "../bad",
    configFiles: [COMPOSE_PATH]
  }));
  assert.throws(() => remoteSystem.buildComposeSnapshotReadCommand({
    project: "orbit-stack",
    snapshotId: "../../etc/passwd"
  }));
  assert.throws(() => remoteSystem.buildComposeSnapshotRestoreCommand({
    project: "orbit-stack",
    snapshotId: "$(id)"
  }));
  assert.throws(() => remoteSystem.buildComposeConfigDiffCommand({
    project: "orbit-stack",
    configFiles: [COMPOSE_PATH],
    snapshotId: "cs-20261225123456-abcdef12/../../x"
  }));
});

test("Compose snapshot builders use controlled permissions and transactional restore commands", () => {
  const create = remoteSystem.buildComposeSnapshotCreateCommand({
    project: "orbit-stack",
    configFiles: [COMPOSE_PATH],
    snapshotId: SNAPSHOT_ID
  });
  assertShellSyntax(create.command);
  assert.equal(create.snapshotDirectory, `/var/lib/orbitdesk/compose-snapshots/orbit-stack/${SNAPSHOT_ID}`);
  assert.match(create.command, /umask 077/);
  assert.match(create.command, /chmod 700 "\$root" "\$project_dir"/);
  assert.match(create.command, /chmod 600 "\$work\/content-/);
  assert.match(create.command, /if \[ -L "\$source" \]/);
  assert.match(create.command, /orbit_safe_compose_path "\$source"/);
  assert.match(create.command, /printf 'configPaths=/);
  assert.match(create.command, /COMPOSE_CONFIG_MAX_FILE_BYTES|131072/);

  const list = remoteSystem.buildComposeSnapshotListCommand({ project: "orbit-stack" });
  assertShellSyntax(list.command);
  assert.match(list.command, /__OD_COMPOSE_SNAPSHOT_LIST__/);

  const read = remoteSystem.buildComposeSnapshotReadCommand({
    project: "orbit-stack",
    snapshotId: SNAPSHOT_ID
  });
  assertShellSyntax(read.command);
  assert.match(read.command, /__OD_COMPOSE_SNAPSHOT_READ__/);

  const diff = remoteSystem.buildComposeConfigDiffCommand({
    project: "orbit-stack",
    configFiles: [COMPOSE_PATH],
    snapshotId: SNAPSHOT_ID
  });
  assertShellSyntax(diff.currentCommand);
  assertShellSyntax(diff.snapshotCommand);

  const restore = remoteSystem.buildComposeSnapshotRestoreCommand({
    project: "orbit-stack",
    configFiles: [COMPOSE_PATH],
    snapshotId: SNAPSHOT_ID,
    preRestoreSnapshotId: PRE_RESTORE_ID
  });
  assertShellSyntax(restore.command);
  assert.equal(restore.preRestoreSnapshotId, PRE_RESTORE_ID);
  assert.match(restore.command, /kind=pre-restore/);
  assert.match(restore.command, /cp -a "\$target" "\$work\/content-/);
  assert.match(restore.command, /mktemp "\$target_dir\/\.orbitdesk-compose\.XXXXXX"/);
  assert.match(restore.command, /chmod "\$target_mode"/);
  assert.match(restore.command, /chown "\$target_owner"/);
  assert.match(restore.command, /mv -f "\$temp_file" "\$target_file"/);
  assert.match(restore.command, /cp -p "\$content_file"/);
  assert.match(restore.command, /orbit_safe_compose_path "\$target_file"/);
  assert.match(restore.command, /rollback_from_pre_restore/);
  assert.match(restore.command, /trap 'on_restore_exit' 0/);
  assert.match(restore.command, /trap 'exit 143' 15/);
  assert.match(restore.command, /snapshot_config_paths/);
  assert.match(restore.command, /__OD_RESTORE_ROLLED_BACK__/);
  assert.match(restore.command, /validate_compose_target/);
});

test("Compose configuration parsers and diff preserve Chinese and clean control characters", () => {
  const currentBase = "services:\n  web:\n    image: nginx:new # 中文\n";
  const snapshotBase = "services:\n  web:\n    image: nginx:old # 中文\u001b[31m危险\u001b[0m\u0007\r尾\n";
  const currentFiles = [
    { path: COMPOSE_PATH, state: "present", content: currentBase },
    { path: "/srv/orbit/current-only.yml", state: "present", content: "secret: 当前\n" },
    { path: "/srv/orbit/snapshot-only.yml", state: "missing" }
  ];
  const snapshotFiles = [
    { path: COMPOSE_PATH, state: "present", content: snapshotBase },
    { path: "/srv/orbit/current-only.yml", state: "missing" },
    { path: "/srv/orbit/snapshot-only.yml", state: "present", content: "restored: 快照\n" }
  ];

  const current = remoteSystem.parseComposeConfigRead(
    configReadOutput("orbit-stack", currentFiles),
    { project: "orbit-stack", configFiles: currentFiles.map((item) => item.path) }
  );
  assert.equal(current.files[0].content, currentBase);
  assert.equal(current.files[2].exists, false);

  const snapshot = remoteSystem.parseComposeSnapshotRead(
    readOutput(snapshotParts({ entries: snapshotFiles })),
    { project: "orbit-stack", snapshotId: SNAPSHOT_ID }
  );
  assert.equal(snapshot.snapshot.snapshotId, SNAPSHOT_ID);
  assert.equal(snapshot.snapshot.createdAt, 1798192496000);
  assert.match(snapshot.snapshot.hash, /^[0-9a-f]{64}$/);
  assert.equal(snapshot.files[0].content, snapshotBase);

  const diff = remoteSystem.buildComposeConfigDiff(current, snapshot, {
    project: "orbit-stack",
    snapshotId: SNAPSHOT_ID
  });
  assert.equal(diff.hasChanges, true);
  assert.equal(diff.noChanges, false);
  assert.equal(diff.direction, "current-to-snapshot");
  assert.deepEqual(
    JSON.parse(JSON.stringify(diff.summary)),
    { added: 1, changed: 1, removed: 1, totalFiles: 3 }
  );
  const byPath = new Map(diff.files.map((file) => [file.path, file]));
  assert.equal(byPath.get(COMPOSE_PATH).status, "changed");
  assert.equal(byPath.get("/srv/orbit/current-only.yml").status, "removed");
  assert.equal(byPath.get("/srv/orbit/current-only.yml").snapshotTracked, true);
  assert.equal(byPath.get("/srv/orbit/snapshot-only.yml").status, "added");
  const changedDiff = byPath.get(COMPOSE_PATH).diff;
  assert.match(changedDiff, /^--- a\/srv\/orbit\/docker-compose\.yml/m);
  assert.match(changedDiff, /^\+\+\+ b\/srv\/orbit\/docker-compose\.yml/m);
  assert.match(changedDiff, /@@ -1,3 \+1,3 @@/);
  assert.match(changedDiff, /-    image: nginx:new # 中文/);
  assert.match(changedDiff, /\+    image: nginx:old # 中文危险/);
  assert.equal(/[\u001b\u0007\r]/.test(changedDiff), false);
  assert.match(changedDiff, /中文/);

  const same = remoteSystem.buildComposeConfigDiff(current, current, {
    project: "orbit-stack",
    snapshotId: SNAPSHOT_ID
  });
  assert.equal(same.hasChanges, false);
  assert.equal(same.noChanges, true);
  assert.equal(same.files.length, 0);
  assert.match(same.message, /一致/);

  const malformed = configReadOutput("orbit-stack", [currentFiles[0]])
    .replace(/__OD_FILE_SHA256__=[0-9a-f]{64}/, `__OD_FILE_SHA256__=${"0".repeat(64)}`);
  assert.throws(() =>
    remoteSystem.parseComposeConfigRead(malformed, {
      project: "orbit-stack",
      configFiles: [COMPOSE_PATH]
    })
  );
});

test("Compose diff enforces byte and line bounds for large changes", () => {
  const before = Array.from({ length: 900 }, (_item, index) => `before-${index}`).join("\n");
  const after = Array.from({ length: 900 }, (_item, index) => `after-${index}`).join("\n");
  const current = [{
    path: COMPOSE_PATH,
    exists: true,
    content: before,
    mode: "644",
    owner: "0:0",
    sha256: crypto.createHash("sha256").update(before).digest("hex")
  }];
  const snapshot = [{
    path: COMPOSE_PATH,
    exists: true,
    content: after,
    mode: "644",
    owner: "0:0",
    sha256: crypto.createHash("sha256").update(after).digest("hex")
  }];
  const diff = remoteSystem.buildComposeConfigDiff(current, snapshot, {
    project: "orbit-stack",
    snapshotId: SNAPSHOT_ID
  });
  assert.equal(diff.truncated, true);
  assert.equal(diff.files[0].truncated, true);
  assert.equal(diff.files[0].diffLines <= remoteSystem.COMPOSE_CONFIG_LIMITS.maxDiffFileLines, true);
  assert.equal(diff.files[0].diffBytes <= remoteSystem.COMPOSE_CONFIG_LIMITS.maxDiffFileBytes, true);
  assert.match(diff.files[0].diff, /\[OrbitDesk diff truncated\]/);
});

test("Compose snapshot metadata parsing round-trips create and list output", () => {
  const parts = snapshotParts({
    entries: [{
      path: COMPOSE_PATH,
      state: "present",
      content: "services:\n  web:\n    image: nginx # 中文\n",
      mode: "640",
      owner: "1000:1000"
    }]
  });
  const created = remoteSystem.parseComposeSnapshotCreate(createOutput(parts), {
    project: "orbit-stack",
    snapshotId: SNAPSHOT_ID
  });
  assert.equal(created.snapshot.kind, "manual");
  assert.equal(created.snapshot.files[0].mode, "640");
  assert.equal(created.snapshot.files[0].owner, "1000:1000");
  const listed = remoteSystem.parseComposeSnapshotList(
    listOutput("orbit-stack", [
      {
        id: SNAPSHOT_ID,
        entries: [{
          path: COMPOSE_PATH,
          state: "present",
          content: "services:\n  web:\n    image: nginx # 中文\n",
          mode: "640",
          owner: "1000:1000"
        }]
      },
      {
        id: PRE_RESTORE_ID,
        kind: "pre-restore",
        createdAtSeconds: 1798192497,
        entries: [{
          path: COMPOSE_PATH,
          state: "missing"
        }]
      }
    ]),
    { project: "orbit-stack" }
  );
  assert.equal(listed.snapshots.length, 2);
  assert.equal(listed.snapshots[0].snapshotId, PRE_RESTORE_ID);
  assert.equal(listed.snapshots[0].files[0].exists, false);
  assert.match(listed.snapshots[1].hash, /^[0-9a-f]{64}$/);

  const empty = remoteSystem.parseComposeSnapshotList(
    "__OD_COMPOSE_SNAPSHOT_LIST__\n__OD_PROJECT__=orbit-stack\n__OD_LIST_END__",
    { project: "orbit-stack" }
  );
  assert.equal(empty.empty, true);
  assert.deepEqual(empty.snapshots, []);
});

test("Compose restore snapshots current permissions and restores snapshot content", {
  skip: process.platform === "win32"
}, () => {
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-restore-"));
  try {
    const stateRoot = path.join(tempRoot, "state");
    const configPath = path.join(tempRoot, "docker-compose.yml");
    const original = "services:\n  web:\n    image: nginx:snapshot # 中文\n";
    fs.writeFileSync(configPath, original, { mode: 0o640 });
    fs.chmodSync(configPath, 0o640);

    const createCommand = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotCreateCommand({
        project: "orbit-stack",
        configFiles: [configPath],
        snapshotId: SNAPSHOT_ID
      }).command,
      stateRoot
    );
    const created = spawnSync("/bin/sh", ["-c", createCommand], { encoding: "utf8" });
    assert.equal(created.status, 0, created.stderr);

    fs.writeFileSync(configPath, "services:\n  web:\n    image: nginx:changed\n");
    fs.chmodSync(configPath, 0o600);
    const restoreCommand = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotRestoreCommand({
        project: "orbit-stack",
        snapshotId: SNAPSHOT_ID,
        preRestoreSnapshotId: PRE_RESTORE_ID
      }).command,
      stateRoot
    );
    const restored = spawnSync("/bin/sh", ["-c", restoreCommand], { encoding: "utf8" });
    assert.equal(restored.status, 0, restored.stderr);
    const restoreResult = remoteSystem.parseComposeSnapshotRestore(restored.stdout, {
      project: "orbit-stack",
      snapshotId: SNAPSHOT_ID,
      preRestoreSnapshotId: PRE_RESTORE_ID
    });
    assert.equal(restoreResult.ok, true);
    assert.equal(fs.readFileSync(configPath, "utf8"), original);
    assert.equal(fs.statSync(configPath).mode & 0o777, 0o640);

    const listCommand = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotListCommand({ project: "orbit-stack" }).command,
      stateRoot
    );
    const listedOutput = spawnSync("/bin/sh", ["-c", listCommand], { encoding: "utf8" });
    assert.equal(listedOutput.status, 0, listedOutput.stderr);
    const listed = remoteSystem.parseComposeSnapshotList(listedOutput.stdout, {
      project: "orbit-stack"
    });
    assert.deepEqual(
      listed.snapshots.map((item) => item.kind).sort(),
      ["manual", "pre-restore"]
    );
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("Compose restore rolls back already-written files when a later write fails", {
  skip: process.platform === "win32"
}, () => {
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-rollback-"));
  try {
    const stateRoot = path.join(tempRoot, "state");
    const firstPath = path.join(tempRoot, "a.yml");
    const secondPath = path.join(tempRoot, "b.yml");
    fs.writeFileSync(firstPath, "first: snapshot\n", { mode: 0o640 });
    fs.writeFileSync(secondPath, "second: snapshot\n", { mode: 0o600 });
    fs.chmodSync(firstPath, 0o640);
    fs.chmodSync(secondPath, 0o600);

    const createCommand = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotCreateCommand({
        project: "orbit-stack",
        configFiles: [firstPath, secondPath],
        snapshotId: SNAPSHOT_ID
      }).command,
      stateRoot
    );
    const created = spawnSync("/bin/sh", ["-c", createCommand], { encoding: "utf8" });
    assert.equal(created.status, 0, created.stderr);

    fs.writeFileSync(firstPath, "first: current\n");
    fs.writeFileSync(secondPath, "second: current\n");
    let restoreCommand = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotRestoreCommand({
        project: "orbit-stack",
        snapshotId: SNAPSHOT_ID,
        preRestoreSnapshotId: PRE_RESTORE_ID
      }).command,
      stateRoot
    );
    const sentinel = "trap - 0 1 2 15";
    assert.equal(restoreCommand.includes(sentinel), true);
    restoreCommand = restoreCommand.replace(
      sentinel,
      `${sentinel}\nrm -f "$snapshot_dir/content-1"`
    );
    const failed = spawnSync("/bin/sh", ["-c", restoreCommand], { encoding: "utf8" });
    assert.notEqual(failed.status, 0);
    assert.equal(fs.readFileSync(firstPath, "utf8"), "first: current\n");
    assert.equal(fs.readFileSync(secondPath, "utf8"), "second: current\n");
    assert.equal(fs.statSync(firstPath).mode & 0o777, 0o640);
    assert.equal(fs.statSync(secondPath).mode & 0o777, 0o600);
    const result = remoteSystem.parseComposeSnapshotRestore(failed.stdout, {
      project: "orbit-stack",
      snapshotId: SNAPSHOT_ID,
      preRestoreSnapshotId: PRE_RESTORE_ID
    });
    assert.equal(result.ok, false);
    assert.equal(result.rolledBack, true);
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("Compose config commands reject symlinked parent directories", {
  skip: process.platform === "win32"
}, () => {
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-symlink-"));
  try {
    const stateRoot = path.join(tempRoot, "state");
    const realDirectory = path.join(tempRoot, "real");
    const linkDirectory = path.join(tempRoot, "link");
    fs.mkdirSync(realDirectory);
    fs.symlinkSync(realDirectory, linkDirectory);
    const configPath = path.join(linkDirectory, "docker-compose.yml");
    fs.writeFileSync(path.join(realDirectory, "docker-compose.yml"), "services: {}\n");

    const readCommand = remoteSystem.buildComposeConfigReadCommand({
      project: "orbit-stack",
      configFiles: [configPath]
    }).command;
    const readResult = spawnSync("/bin/sh", ["-c", readCommand], {
      encoding: "utf8"
    });
    assert.notEqual(readResult.status, 0);
    assert.match(readResult.stderr, /符号链接/);

    const createCommand = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotCreateCommand({
        project: "orbit-stack",
        configFiles: [configPath],
        snapshotId: SNAPSHOT_ID
      }).command,
      stateRoot
    );
    const createResult = spawnSync("/bin/sh", ["-c", createCommand], {
      encoding: "utf8"
    });
    assert.notEqual(createResult.status, 0);
    assert.match(createResult.stderr, /符号链接/);
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("Compose restore enforces config path set and accepts mixed-case YAML extensions", {
  skip: process.platform === "win32"
}, () => {
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-paths-"));
  try {
    const stateRoot = path.join(tempRoot, "state");
    const firstPath = path.join(tempRoot, "first.yml");
    const secondPath = path.join(tempRoot, "second.yml");
    fs.writeFileSync(firstPath, "first: snapshot\n");
    fs.writeFileSync(secondPath, "second: current\n");
    const createCommand = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotCreateCommand({
        project: "orbit-stack",
        configFiles: [firstPath],
        snapshotId: SNAPSHOT_ID
      }).command,
      stateRoot
    );
    const created = spawnSync("/bin/sh", ["-c", createCommand], { encoding: "utf8" });
    assert.equal(created.status, 0, created.stderr);
    fs.writeFileSync(firstPath, "first: changed\n");

    const mismatched = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotRestoreCommand({
        project: "orbit-stack",
        configFiles: [secondPath],
        snapshotId: SNAPSHOT_ID,
        preRestoreSnapshotId: PRE_RESTORE_ID
      }).command,
      stateRoot
    );
    const mismatchResult = spawnSync("/bin/sh", ["-c", mismatched], {
      encoding: "utf8"
    });
    assert.notEqual(mismatchResult.status, 0);
    assert.match(mismatchResult.stderr, /配置路径与当前项目不一致/);
    assert.equal(fs.readFileSync(firstPath, "utf8"), "first: changed\n");

    const mixedPath = path.join(tempRoot, "Compose.Yml");
    const mixedSnapshotId = "cs-20261225123458-abcdef34";
    fs.writeFileSync(mixedPath, "mixed: snapshot\n");
    const mixedCreate = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotCreateCommand({
        project: "mixed-stack",
        configFiles: [mixedPath],
        snapshotId: mixedSnapshotId
      }).command,
      stateRoot
    );
    const mixedCreated = spawnSync("/bin/sh", ["-c", mixedCreate], {
      encoding: "utf8"
    });
    assert.equal(mixedCreated.status, 0, mixedCreated.stderr);
    fs.writeFileSync(mixedPath, "mixed: changed\n");
    const mixedRestore = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotRestoreCommand({
        project: "mixed-stack",
        configFiles: [mixedPath],
        snapshotId: mixedSnapshotId
      }).command,
      stateRoot
    );
    const mixedRestored = spawnSync("/bin/sh", ["-c", mixedRestore], {
      encoding: "utf8"
    });
    assert.equal(mixedRestored.status, 0, mixedRestored.stderr);
    assert.equal(fs.readFileSync(mixedPath, "utf8"), "mixed: snapshot\n");
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("Compose restore rolls back when interrupted by SIGTERM", {
  skip: process.platform === "win32"
}, async () => {
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-signal-"));
  try {
    const stateRoot = path.join(tempRoot, "state");
    const firstPath = path.join(tempRoot, "a.yml");
    const secondPath = path.join(tempRoot, "b.yml");
    fs.writeFileSync(firstPath, "first: snapshot\n");
    fs.writeFileSync(secondPath, "second: snapshot\n");
    const createCommand = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotCreateCommand({
        project: "orbit-stack",
        configFiles: [firstPath, secondPath],
        snapshotId: SNAPSHOT_ID
      }).command,
      stateRoot
    );
    const created = spawnSync("/bin/sh", ["-c", createCommand], { encoding: "utf8" });
    assert.equal(created.status, 0, created.stderr);
    fs.writeFileSync(firstPath, "first: current\n");
    fs.writeFileSync(secondPath, "second: current\n");
    const restoreCommand = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotRestoreCommand({
        project: "orbit-stack",
        configFiles: [firstPath, secondPath],
        snapshotId: SNAPSHOT_ID,
        preRestoreSnapshotId: PRE_RESTORE_ID
      }).command,
      stateRoot
    ).replace(
      "    apply_index=$((apply_index + 1))",
      "    apply_index=$((apply_index + 1))\n    if [ \"$apply_index\" -eq 1 ]; then printf 'APPLIED_FIRST\\n'; wait_count=0; while [ \"$wait_count\" -lt 100 ]; do wait_count=$((wait_count + 1)); sleep 0.05; done; fi"
    );
    const child = spawn("/bin/sh", ["-c", restoreCommand], {
      detached: true,
      stdio: ["ignore", "pipe", "pipe"]
    });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    const exitPromise = new Promise((resolve) => {
      child.once("exit", (code, signal) => resolve({ code, signal }));
    });
    const deadline = Date.now() + 5000;
    while (!stdout.includes("APPLIED_FIRST") && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    assert.match(stdout, /APPLIED_FIRST/);
    process.kill(-child.pid, "SIGTERM");
    const exited = await Promise.race([
      exitPromise,
      new Promise((resolve) => setTimeout(() => resolve(null), 4000))
    ]);
    if (!exited) {
      process.kill(-child.pid, "SIGKILL");
      throw new Error("interrupted Compose restore did not exit in time");
    }
    assert.notEqual(exited.code, 0);
    const result = remoteSystem.parseComposeSnapshotRestore(stdout, {
      project: "orbit-stack",
      snapshotId: SNAPSHOT_ID,
      preRestoreSnapshotId: PRE_RESTORE_ID
    });
    assert.equal(result.ok, false);
    assert.equal(result.rolledBack, true);
    assert.equal(fs.readFileSync(firstPath, "utf8"), "first: current\n");
    assert.equal(fs.readFileSync(secondPath, "utf8"), "second: current\n");
    assert.match(stderr, /已自动回滚|rollback/i);
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("Compose restore preserves extended attributes on macOS when available", {
  skip: process.platform !== "darwin" || !fs.existsSync("/usr/bin/xattr")
}, () => {
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-xattr-"));
  try {
    const stateRoot = path.join(tempRoot, "state");
    const configPath = path.join(tempRoot, "docker-compose.yml");
    fs.writeFileSync(configPath, "services:\n  web:\n    image: nginx:one\n");
    const wrote = spawnSync("/usr/bin/xattr", [
      "-w",
      "orbitdesk.review",
      "keep-me",
      configPath
    ], { encoding: "utf8" });
    if (wrote.status !== 0) return;
    const createCommand = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotCreateCommand({
        project: "orbit-stack",
        configFiles: [configPath],
        snapshotId: SNAPSHOT_ID
      }).command,
      stateRoot
    );
    const created = spawnSync("/bin/sh", ["-c", createCommand], { encoding: "utf8" });
    assert.equal(created.status, 0, created.stderr);
    fs.writeFileSync(configPath, "services:\n  web:\n    image: nginx:two\n");
    spawnSync("/usr/bin/xattr", [
      "-w",
      "orbitdesk.review",
      "changed",
      configPath
    ], { encoding: "utf8" });
    const restoreCommand = rewriteControlledRoots(
      remoteSystem.buildComposeSnapshotRestoreCommand({
        project: "orbit-stack",
        configFiles: [configPath],
        snapshotId: SNAPSHOT_ID
      }).command,
      stateRoot
    );
    const restored = spawnSync("/bin/sh", ["-c", restoreCommand], {
      encoding: "utf8"
    });
    assert.equal(restored.status, 0, restored.stderr);
    const attribute = spawnSync("/usr/bin/xattr", [
      "-p",
      "orbitdesk.review",
      configPath
    ], { encoding: "utf8" });
    assert.equal(attribute.status, 0);
    assert.match(attribute.stdout, /keep-me/);
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});
