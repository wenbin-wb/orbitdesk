const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

let token = "";

async function post(port, route, body = {}) {
  const response = await fetch(`http://127.0.0.1:${port}${route}`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(token ? { "X-Orbit-Token": token } : {})
    },
    body: JSON.stringify(body)
  });
  return response.json();
}

test("recycle policy retains records when remote pruning fails and supports disabling auto trim", async () => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-recycle-policy-"));
  const commands = [];
  const fakeSsh = {
    async moveToTrash(machine, remotePath, trashId) {
      commands.push({ type: "move", remotePath, trashId });
      return { ok: true, stdout: "", stderr: "", durationMs: 1 };
    },
    async emptyTrash(machine, entries) {
      commands.push({ type: "empty", count: entries.length });
      return {
        ok: false,
        error: "remote prune failed",
        succeededEntryIds: [],
        durationMs: 1
      };
    },
    async restoreFromTrash() {
      return { ok: false, error: "not used" };
    },
    async purgeTrashEntry() {
      return { ok: false, error: "not used" };
    }
  };
  const service = createLocalService({ dataDir, sshBackend: fakeSsh });
  const ports = await service.start(0);
  token = ports.accessToken;
  try {
    const added = await post(ports.multiPort, "/node/add", {
      name: "Policy Node",
      ip: "192.0.2.80",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret"
    });
    const id = added.data.id;
    const saved = await post(ports.multiPort, "/node/files/trash/policy/save", {
      maxItems: 10,
      retentionDays: 7,
      autoTrim: true
    });
    assert.equal(saved.code, 200);
    assert.equal(saved.data.ok, true);

    let last = null;
    for (let index = 0; index < 11; index += 1) {
      last = await post(ports.multiPort, "/node/files/trash", {
        id,
        path: `/home/root/policy-fail-${index}.txt`,
        type: "file",
        size: 1
      });
      assert.equal(last.data.ok, true);
    }
    assert.equal(last.data.autoRemoved, 0);
    assert.match(last.data.autoTrimError, /remote prune failed/);
    const afterFailure = await post(ports.multiPort, "/node/files/trash/list", { id });
    assert.equal(afterFailure.data.allTotal, 11);
    const trim = await post(ports.multiPort, "/node/files/trash/trim", {
      id,
      maxItems: 10,
      confirm: true
    });
    assert.equal(trim.data.ok, false);
    assert.equal(trim.data.removed, 0);
    assert.equal(trim.data.failed, 1);
    const stillThere = await post(ports.multiPort, "/node/files/trash/list", { id });
    assert.equal(stillThere.data.allTotal, 11);

    const disabled = await post(ports.multiPort, "/node/files/trash/policy/save", {
      maxItems: 10,
      retentionDays: 7,
      autoTrim: false
    });
    assert.equal(disabled.data.policy.autoTrim, false);
    const moveDisabled = await post(ports.multiPort, "/node/files/trash", {
      id,
      path: "/home/root/policy-no-auto.txt",
      type: "file",
      size: 1
    });
    assert.equal(moveDisabled.data.autoRemoved, 0);
    assert.equal(moveDisabled.data.autoTrimError, "");
    assert.equal(
      commands.filter((entry) => entry.type === "empty").length,
      2
    );
  } finally {
    await ports.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
  }
});

test("recycle policy supports per-node overrides and capacity alerts", async () => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-recycle-node-policy-"));
  let emptyCalls = 0;
  const fakeSsh = {
    async moveToTrash(machine, remotePath, trashId) {
      return { ok: true, remotePath, trashId, durationMs: 1 };
    },
    async emptyTrash() {
      emptyCalls += 1;
      return { ok: true, succeededEntryIds: [], durationMs: 1 };
    },
    async restoreFromTrash() {
      return { ok: false, error: "not used" };
    },
    async purgeTrashEntry() {
      return { ok: false, error: "not used" };
    }
  };
  const service = createLocalService({ dataDir, sshBackend: fakeSsh });
  const ports = await service.start(0);
  token = ports.accessToken;
  try {
    const first = await post(ports.multiPort, "/node/add", {
      name: "Node A",
      ip: "192.0.2.81",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret"
    });
    const second = await post(ports.multiPort, "/node/add", {
      name: "Node B",
      ip: "192.0.2.82",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret"
    });
    const nodeA = first.data.id;
    const nodeB = second.data.id;
    const limit = 16 * 1024 * 1024;
    const saved = await post(ports.multiPort, "/node/files/trash/policy/save", {
      id: nodeA,
      maxItems: 10,
      retentionDays: 7,
      autoTrim: false,
      maxBytes: limit
    });
    assert.equal(saved.code, 200);
    assert.equal(saved.data.perNode, true);
    assert.equal(saved.data.policy.maxBytes, limit);
    assert.equal(saved.data.usage.maxBytes, limit);

    const policyA = await post(ports.multiPort, "/node/files/trash/policy", { id: nodeA });
    const policyB = await post(ports.multiPort, "/node/files/trash/policy", { id: nodeB });
    assert.equal(policyA.data.perNode, true);
    assert.equal(policyA.data.usage.maxBytes, limit);
    assert.equal(policyB.data.perNode, false);
    assert.equal(policyB.data.inherited, true);
    assert.equal(policyB.data.policy.maxBytes, 1024 * 1024 * 1024);

    const warning = await post(ports.multiPort, "/node/files/trash", {
      id: nodeA,
      path: "/home/root/large-a.bin",
      type: "file",
      size: Math.floor(limit * 0.85)
    });
    assert.equal(warning.data.ok, true);
    assert.equal(warning.data.trashUsage.level, "warning");
    assert.equal(warning.data.autoRemoved, 0);

    const over = await post(ports.multiPort, "/node/files/trash", {
      id: nodeA,
      path: "/home/root/large-b.bin",
      type: "file",
      size: Math.floor(limit * 0.2)
    });
    assert.equal(over.data.trashUsage.level, "over");
    const listedA = await post(ports.multiPort, "/node/files/trash/list", { id: nodeA });
    const listedB = await post(ports.multiPort, "/node/files/trash/list", { id: nodeB });
    assert.equal(listedA.data.usage.level, "over");
    assert.equal(listedA.data.usage.maxBytes, limit);
    assert.equal(listedA.data.perNode, true);
    assert.equal(listedA.data.allTotal, 2);
    assert.equal(listedB.data.usage.level, "ok");
    assert.equal(listedB.data.allTotal, 0);
    assert.equal(emptyCalls, 0);
  } finally {
    await ports.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
  }
});
