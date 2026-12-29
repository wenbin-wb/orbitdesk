const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");
const remoteSystem = require("../src/remote-system.cjs");

const SNAPSHOT_ID = "cs-20261225123456-abcdef12";
const BASE_PATH = "/srv/orbit/docker-compose.yml";
const CURRENT_ONLY = "/srv/orbit/current-only.yml";
const SNAPSHOT_ONLY = "/srv/orbit/snapshot-only.yml";

let authToken = "";

async function request(port, route, body = {}) {
  const response = await fetch(`http://127.0.0.1:${port}${route}`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(authToken ? { "X-Orbit-Token": authToken } : {})
    },
    body: JSON.stringify(body)
  });
  return response.json();
}

function base64(value) {
  return Buffer.from(value).toString("base64");
}

function record(entry) {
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

function configOutput(project, entries) {
  const records = entries.map(record);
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
  lines.push(
    `__OD_TOTAL_BYTES__=${records.reduce((sum, item) => sum + Number(item.size), 0)}`,
    "__OD_CONFIG_END__"
  );
  return lines.join("\n");
}

function snapshotBlock({
  id,
  project = "orbit-stack",
  kind = "manual",
  createdAtSeconds = 1798192496,
  entries
}) {
  const records = entries.map(record);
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
  const metas = records.map((item, index) => [
    item.path,
    item.state,
    item.size,
    item.mode,
    item.owner,
    item.sha256,
    ""
  ].join("\n"));
  return { records, manifest, metas };
}

function snapshotListOutput(snapshots) {
  const lines = [
    "__OD_COMPOSE_SNAPSHOT_LIST__",
    "__OD_PROJECT__=orbit-stack"
  ];
  for (const snapshot of snapshots) {
    const block = snapshotBlock(snapshot);
    lines.push(
      `__OD_SNAPSHOT_BEGIN__=${snapshot.id}`,
      `__OD_MANIFEST_B64__=${base64(block.manifest)}`,
      ...block.metas.map((meta, index) => `__OD_META_B64__=${index}:${base64(meta)}`),
      "__OD_SNAPSHOT_END__"
    );
  }
  lines.push("__OD_LIST_END__");
  return lines.join("\n");
}

function snapshotReadOutput(snapshot) {
  const block = snapshotBlock(snapshot);
  return [
    "__OD_COMPOSE_SNAPSHOT_READ__",
    `__OD_MANIFEST_B64__=${base64(block.manifest)}`,
    ...block.metas.flatMap((meta, index) => [
      `__OD_META_B64__=${index}:${base64(meta)}`,
      `__OD_CONTENT_B64__=${index}:${block.records[index].base64}`
    ]),
    "__OD_SNAPSHOT_READ_END__"
  ].join("\n");
}

function restoreOutput({
  project = "orbit-stack",
  snapshotId,
  preRestoreId,
  ok,
  rolledBack,
  createdAtSeconds = 1798192497,
  fileCount = 3
}) {
  return [
    "__OD_COMPOSE_SNAPSHOT_RESTORE__",
    `__OD_RESTORE_OK__=${ok ? 1 : 0}`,
    `__OD_RESTORE_ROLLED_BACK__=${rolledBack ? 1 : 0}`,
    `__OD_RESTORE_PROJECT__=${project}`,
    `__OD_RESTORE_SNAPSHOT_ID__=${snapshotId}`,
    `__OD_RESTORE_PRE_ID__=${preRestoreId}`,
    `__OD_RESTORE_PRE_CREATED_AT__=${createdAtSeconds}`,
    `__OD_RESTORE_FILE_COUNT__=${fileCount}`,
    "__OD_RESTORE_END__"
  ].join("\n");
}

test("Compose snapshot routes enforce confirmation, validate ids and return diffs", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-routes-"));
  const commands = [];
  let failRestore = false;
  const currentEntries = [
    { path: BASE_PATH, state: "present", content: "services:\n  web:\n    image: nginx:new # 中文\n" },
    { path: CURRENT_ONLY, state: "present", content: "only: current\n" },
    { path: SNAPSHOT_ONLY, state: "missing" }
  ];
  const snapshotEntries = [
    { path: BASE_PATH, state: "present", content: "services:\n  web:\n    image: nginx:old # 中文\u001b[31m危险\u001b[0m\n", mode: "640" },
    { path: CURRENT_ONLY, state: "missing" },
    { path: SNAPSHOT_ONLY, state: "present", content: "only: snapshot\n" }
  ];
  const fakeSsh = {
    async runCommand(machine, command, options = {}) {
      commands.push({ command, options });
      let stdout = "";
      let ok = true;
      let stderr = "";
      if (command.includes("printf '__OD_COMPOSE_SNAPSHOT_RESTORE__")) {
        const preRestoreId = command.match(/pre_restore_id='([^']+)'/)?.[1] || "cs-20261225123457-bcdef123";
        if (failRestore) {
          ok = false;
          stderr = "OrbitDesk: Compose 配置恢复失败，已自动回滚到 pre-restore 状态";
          stdout = restoreOutput({
            snapshotId: SNAPSHOT_ID,
            preRestoreId,
            ok: false,
            rolledBack: true
          });
        } else {
          stdout = restoreOutput({
            snapshotId: SNAPSHOT_ID,
            preRestoreId,
            ok: true,
            rolledBack: false
          });
        }
      } else if (command.includes("printf '__OD_COMPOSE_SNAPSHOT_CREATE__")) {
        const snapshotId = command.match(/printf '__OD_SNAPSHOT_ID__=%s\\n' '([^']+)'/)?.[1] || SNAPSHOT_ID;
        const block = snapshotBlock({
          id: snapshotId,
          entries: [{
            path: BASE_PATH,
            state: "present",
            content: "services:\n  web:\n    image: nginx:created\n"
          }]
        });
        stdout = [
          "__OD_COMPOSE_SNAPSHOT_CREATE__",
          `__OD_SNAPSHOT_ID__=${snapshotId}`,
          `__OD_MANIFEST_B64__=${base64(block.manifest)}`,
          ...block.metas.map((meta, index) => `__OD_META_B64__=${index}:${base64(meta)}`),
          "__OD_SNAPSHOT_END__"
        ].join("\n");
      } else if (command.includes("printf '__OD_COMPOSE_SNAPSHOT_LIST__")) {
        stdout = snapshotListOutput([{
          id: SNAPSHOT_ID,
          entries: snapshotEntries
        }]);
      } else if (command.includes("printf '__OD_COMPOSE_SNAPSHOT_READ__")) {
        stdout = snapshotReadOutput({ id: SNAPSHOT_ID, entries: snapshotEntries });
      } else if (command.includes("printf '__OD_COMPOSE_CONFIG_READ__")) {
        stdout = configOutput("orbit-stack", currentEntries);
      }
      return {
        ok,
        exitCode: ok ? 0 : 1,
        stdout,
        stderr,
        timedOut: false,
        durationMs: 4
      };
    }
  };
  const service = createLocalService({ dataDir: dataDirectory, sshBackend: fakeSsh });
  const ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const added = await request(ports.multiPort, "/node/add", {
      name: "Compose Node",
      ip: "192.0.2.20",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret"
    });
    const id = added.data.id;
    const configFiles = [BASE_PATH, CURRENT_ONLY, SNAPSHOT_ONLY];

    const config = await request(ports.multiPort, "/node/system/composeConfig", {
      id,
      project: "orbit-stack",
      configFiles
    });
    assert.equal(config.code, 200);
    assert.equal(config.data.files.length, 3);
    assert.match(config.data.files[0].content, /中文/);
    assert.equal(config.data.files[2].exists, false);

    const pastedCommands = commands.length;
    const unconfirmedCreate = await request(ports.multiPort, "/node/system/composeSnapshotCreate", {
      id,
      project: "orbit-stack",
      configFiles: [BASE_PATH]
    });
    assert.equal(unconfirmedCreate.code, 400);
    assert.match(unconfirmedCreate.msg, /确认/);
    assert.equal(commands.length, pastedCommands);

    const unconfirmedRestore = await request(ports.multiPort, "/node/system/composeSnapshotRestore", {
      id,
      project: "orbit-stack",
      snapshotId: SNAPSHOT_ID
    });
    assert.equal(unconfirmedRestore.code, 400);
    assert.match(unconfirmedRestore.msg, /确认/);
    assert.equal(commands.length, pastedCommands);

    const invalidDiff = await request(ports.multiPort, "/node/system/composeSnapshotDiff", {
      id,
      project: "orbit-stack",
      configFiles: [BASE_PATH],
      snapshotId: "../etc/passwd;rm"
    });
    assert.equal(invalidDiff.code, 400);
    assert.equal(commands.length, pastedCommands);

    const tooMany = await request(ports.multiPort, "/node/system/composeConfig", {
      id,
      project: "orbit-stack",
      configFiles: Array.from({ length: 17 }, (_item, index) => `/srv/p${index}/compose.yml`)
    });
    assert.equal(tooMany.code, 400);
    assert.equal(commands.length, pastedCommands);

    const created = await request(ports.multiPort, "/node/system/composeSnapshotCreate", {
      id,
      project: "orbit-stack",
      configFiles: [BASE_PATH],
      snapshotId: "../../client-controlled",
      confirm: true
    });
    assert.equal(created.code, 200);
    assert.equal(created.data.ok, true);
    assert.equal(created.data.snapshot.kind, "manual");
    assert.match(created.data.snapshotId, /^cs-\d{14}-[0-9a-f]{8}$/);
    assert.notEqual(created.data.snapshotId, "../../client-controlled");
    const createCommand = commands.find((entry) => entry.command.includes("printf '__OD_COMPOSE_SNAPSHOT_CREATE__"));
    assert.ok(createCommand);
    assert.equal(createCommand.command.includes("../../client-controlled"), false);

    const listed = await request(ports.multiPort, "/node/system/composeSnapshotList", {
      id,
      project: "orbit-stack"
    });
    assert.equal(listed.code, 200);
    assert.equal(listed.data.snapshots.length, 1);
    assert.match(listed.data.snapshots[0].hash, /^[0-9a-f]{64}$/);

    const diff = await request(ports.multiPort, "/node/system/composeSnapshotDiff", {
      id,
      project: "orbit-stack",
      configFiles,
      snapshotId: SNAPSHOT_ID
    });
    assert.equal(diff.code, 200);
    assert.equal(diff.data.hasChanges, true);
    assert.deepEqual(
      JSON.parse(JSON.stringify(diff.data.summary)),
      { added: 1, changed: 1, removed: 1, totalFiles: 3 }
    );
    const changed = diff.data.files.find((file) => file.path === BASE_PATH);
    assert.match(changed.diff, /中文/);
    assert.equal(/[\u001b]/.test(changed.diff), false);

    const invalidRestore = await request(ports.multiPort, "/node/system/composeSnapshotRestore", {
      id,
      project: "orbit-stack",
      snapshotId: "cs-20261225123456-abcdef12;touch /tmp/pwn",
      confirm: true
    });
    assert.equal(invalidRestore.code, 400);

    const restored = await request(ports.multiPort, "/node/system/composeSnapshotRestore", {
      id,
      project: "orbit-stack",
      configFiles,
      snapshotId: SNAPSHOT_ID,
      confirm: true
    });
    assert.equal(restored.code, 200);
    assert.equal(restored.data.ok, true);
    assert.equal(restored.data.restored, true);
    assert.equal(restored.data.rolledBack, false);
    assert.match(restored.data.preRestoreSnapshotId, /^cs-\d{14}-[0-9a-f]{8}$/);
    const restoreCommand = commands.find((entry) =>
      entry.command.includes("printf '__OD_COMPOSE_SNAPSHOT_RESTORE__")
    );
    assert.ok(restoreCommand);
    assert.match(restoreCommand.command, /kind=pre-restore/);
    assert.match(restoreCommand.command, /rollback_from_pre_restore/);

    failRestore = true;
    const rolledBack = await request(ports.multiPort, "/node/system/composeSnapshotRestore", {
      id,
      project: "orbit-stack",
      configFiles,
      snapshotId: SNAPSHOT_ID,
      confirm: true
    });
    assert.equal(rolledBack.code, 200);
    assert.equal(rolledBack.data.ok, false);
    assert.equal(rolledBack.data.restored, false);
    assert.equal(rolledBack.data.rolledBack, true);
    assert.match(rolledBack.data.error, /回滚/);
  } finally {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});

test("Compose snapshot routes reject concurrent project writes and truncated protocol output", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-locks-"));
  let releaseFirst = null;
  let commandCount = 0;
  const fakeSsh = {
    async runCommand(_machine, command) {
      if (command.includes("printf '__OD_COMPOSE_CONFIG_READ__")) {
        return {
          ok: true,
          exitCode: 0,
          stdout: configOutput("orbit-stack", [{
            path: BASE_PATH,
            state: "present",
            content: "services: {}\n"
          }]),
          stderr: "",
          timedOut: false,
          durationMs: 1
        };
      }
      if (command.includes("printf '__OD_COMPOSE_SNAPSHOT_CREATE__")) {
        commandCount += 1;
        if (commandCount === 1) {
          await new Promise((resolve) => {
            releaseFirst = resolve;
          });
        }
        const block = snapshotBlock({
          id: SNAPSHOT_ID,
          entries: [{
            path: BASE_PATH,
            state: "present",
            content: "services: {}\n"
          }]
        });
        return {
          ok: true,
          exitCode: 0,
          stdout: [
            "__OD_COMPOSE_SNAPSHOT_CREATE__",
            `__OD_SNAPSHOT_ID__=${SNAPSHOT_ID}`,
            `__OD_MANIFEST_B64__=${base64(block.manifest)}`,
            ...block.metas.map((meta, index) => `__OD_META_B64__=${index}:${base64(meta)}`),
            "__OD_SNAPSHOT_END__"
          ].join("\n"),
          stderr: "",
          timedOut: false,
          durationMs: 1
        };
      }
      if (command.includes("printf '__OD_COMPOSE_SNAPSHOT_RESTORE__")) {
        return {
          ok: true,
          exitCode: 0,
          stdout: "__OD_COMPOSE_SNAPSHOT_RESTORE__\n__OD_RESTORE_OK__=1\n",
          stderr: "",
          stdoutTruncated: true,
          timedOut: false,
          durationMs: 1
        };
      }
      if (command.includes("printf '__OD_COMPOSE_SNAPSHOT_LIST__")) {
        return {
          ok: true,
          exitCode: 0,
          stdout: "__OD_COMPOSE_SNAPSHOT_LIST__\n",
          stderr: "",
          stdoutTruncated: true,
          timedOut: false,
          durationMs: 1
        };
      }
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
  const service = createLocalService({ dataDir: dataDirectory, sshBackend: fakeSsh });
  const ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const added = await request(ports.multiPort, "/node/add", {
      name: "Compose Lock Node",
      ip: "192.0.2.21",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret"
    });
    const id = added.data.id;
    const firstCreate = request(ports.multiPort, "/node/system/composeSnapshotCreate", {
      id,
      project: "orbit-stack",
      configFiles: [BASE_PATH],
      confirm: true
    });
    const deadline = Date.now() + 3000;
    while (!releaseFirst && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    assert.equal(typeof releaseFirst, "function");
    const overlapping = await request(ports.multiPort, "/node/system/composeSnapshotCreate", {
      id,
      project: "orbit-stack",
      configFiles: [BASE_PATH],
      confirm: true
    });
    assert.equal(overlapping.code, 409);
    assert.match(overlapping.msg, /正在执行/);
    releaseFirst();
    const firstResult = await firstCreate;
    assert.equal(firstResult.code, 200);
    assert.equal(firstResult.data.ok, true);

    const truncatedList = await request(ports.multiPort, "/node/system/composeSnapshotList", {
      id,
      project: "orbit-stack"
    });
    assert.equal(truncatedList.code, 502);
    assert.match(truncatedList.msg, /截断/);

    const truncatedRestore = await request(ports.multiPort, "/node/system/composeSnapshotRestore", {
      id,
      project: "orbit-stack",
      configFiles: [BASE_PATH],
      snapshotId: SNAPSHOT_ID,
      confirm: true
    });
    assert.equal(truncatedRestore.code, 200);
    assert.equal(truncatedRestore.data.ok, false);
    assert.equal(truncatedRestore.data.restored, false);
    assert.match(truncatedRestore.data.error, /截断|结果未知/);
  } finally {
    releaseFirst?.();
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});
