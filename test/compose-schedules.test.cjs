const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService, setMachineStatus } = require("../src/local-service.cjs");
const remoteSystem = require("../src/remote-system.cjs");

const CONFIG_FILES = ["/srv/orbit/docker-compose.yml"];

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

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

function schedulePayload(overrides = {}) {
  return {
    name: "Nightly stack restart",
    project: "orbit-stack",
    configFiles: CONFIG_FILES,
    action: "restart",
    intervalMinutes: 5,
    maxRetries: 1,
    enabled: true,
    ...overrides
  };
}

function scheduleTarget(nodeId, project, dependsOn = []) {
  return {
    nodeId,
    project,
    configFiles: [`/srv/${project}/docker-compose.yml`],
    dependsOn
  };
}

function createFakeSsh(options = {}) {
  const calls = [];
  const fake = {
    calls,
    async runCommand(machine, command, commandOptions = {}) {
      calls.push({ machine, command, options: commandOptions });
      const result = typeof options.runCommand === "function"
        ? await options.runCommand({ machine, command, commandOptions })
        : { ok: true, stdout: "compose restarted", stderr: "" };
      return {
        ok: result?.ok !== false,
        exitCode: result?.ok === false ? 1 : 0,
        stdout: String(result?.stdout || ""),
        stderr: String(result?.stderr || ""),
        timedOut: Boolean(result?.timedOut),
        durationMs: Number(result?.durationMs) || 2
      };
    }
  };
  return fake;
}

async function addMachine(port, status = "online") {
  const added = await request(port, "/node/add", {
    name: "Compose Schedule Node",
    ip: "192.0.2.40",
    port: 22,
    userName: "root",
    authType: "password",
    authValue: "secret",
    statusState: status,
    lastCheckedAt: Date.now()
  });
  assert.equal(added.code, 200);
  return added.data.id;
}

test("Compose schedule API validates, confirms, persists and recovers plans", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-schedules-"));
  const sshBackend = createFakeSsh();
  let service = createLocalService({
    dataDir: dataDirectory,
    sshBackend,
    composeScheduler: { autoStart: false }
  });
  let ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const id = await addMachine(ports.multiPort);
    const created = await request(ports.multiPort, "/node/system/composeSchedules/create", {
      id,
      confirm: true,
      ...schedulePayload()
    });
    assert.equal(created.code, 200);
    assert.match(created.data.schedule.id, /^compose_schedule_/);
    assert.equal(created.data.schedule.nodeId, id);
    assert.equal(created.data.schedule.project, "orbit-stack");
    assert.deepEqual(created.data.schedule.configFiles, CONFIG_FILES);
    assert.equal(created.data.schedule.enabled, true);
    assert.ok(created.data.schedule.nextRunAt > Date.now());

    const unconfirmedCreate = await request(ports.multiPort, "/node/system/composeSchedules/create", {
      id,
      ...schedulePayload({ name: "No confirmation" })
    });
    assert.equal(unconfirmedCreate.code, 400);
    assert.match(unconfirmedCreate.msg, /确认/);
    assert.equal(sshBackend.calls.length, 0);

    for (const payload of [
      schedulePayload({ intervalMinutes: 4 }),
      schedulePayload({ intervalMinutes: 1441 }),
      schedulePayload({ intervalMinutes: 5.5 }),
      schedulePayload({ maxRetries: -1 }),
      schedulePayload({ maxRetries: 4 }),
      schedulePayload({ action: "down" }),
      schedulePayload({ project: "orbit-stack;rm -rf /" }),
      schedulePayload({ configFiles: ["/srv/orbit/docker-compose.yml;touch /tmp/x"] }),
      schedulePayload({ configFiles: ["/etc/passwd.yml"] }),
      schedulePayload({ enabled: "true" })
    ]) {
      const invalid = await request(ports.multiPort, "/node/system/composeSchedules/create", {
        id,
        confirm: true,
        ...payload
      });
      assert.equal(invalid.code, 400, JSON.stringify(payload));
    }

    const listed = await request(ports.multiPort, "/node/system/composeSchedules/list", { id });
    assert.equal(listed.code, 200);
    assert.equal(listed.data.schedules.length, 1);
    assert.equal(listed.data.retentionLimit, 200);
    const scheduleId = created.data.schedule.id;

    const unconfirmedToggle = await request(ports.multiPort, "/node/system/composeSchedules/toggle", {
      id,
      scheduleId,
      enabled: false
    });
    assert.equal(unconfirmedToggle.code, 400);
    const toggled = await request(ports.multiPort, "/node/system/composeSchedules/toggle", {
      id,
      scheduleId,
      enabled: false,
      confirm: true
    });
    assert.equal(toggled.code, 200);
    assert.equal(toggled.data.schedule.enabled, false);
    assert.equal(toggled.data.schedule.nextRunAt, null);

    const unconfirmedRun = await request(ports.multiPort, "/node/system/composeSchedules/runNow", {
      id,
      scheduleId
    });
    assert.equal(unconfirmedRun.code, 400);
    assert.equal(sshBackend.calls.length, 0);
    const runNow = await request(ports.multiPort, "/node/system/composeSchedules/runNow", {
      id,
      scheduleId,
      confirm: true
    });
    assert.equal(runNow.code, 200);
    assert.equal(runNow.data.ok, true);
    assert.equal(runNow.data.status, "success");
    assert.equal(runNow.data.schedule.lastStatus, "success");
    assert.match(runNow.data.historyId, /^compose_history_/);
    assert.equal(runNow.data.schedule.nextRunAt, null);
    assert.equal(sshBackend.calls.length, 1);
    assert.match(sshBackend.calls[0].command, /docker compose -p 'orbit-stack'/);

    const history = await request(ports.multiPort, "/node/system/composeSchedules/history", {
      id,
      scheduleId
    });
    assert.equal(history.code, 200);
    assert.equal(history.data.history.length, 1);
    assert.equal(history.data.history[0].status, "success");
    assert.equal(history.data.history[0].trigger, "manual");
    assert.equal(history.data.history[0].attempts, 1);
    assert.match(history.data.history[0].outputSummary, /compose restarted/);

    const updated = await request(ports.multiPort, "/node/system/composeSchedules/update", {
      id,
      scheduleId,
      confirm: true,
      ...schedulePayload({
        name: "Updated stack plan",
        action: "recreate",
        intervalMinutes: 10,
        maxRetries: 0,
        enabled: true
      })
    });
    assert.equal(updated.code, 200);
    assert.equal(updated.data.schedule.name, "Updated stack plan");
    assert.equal(updated.data.schedule.action, "recreate");
    assert.equal(updated.data.schedule.intervalMinutes, 10);
    assert.ok(updated.data.schedule.nextRunAt > Date.now());

    await ports.close();
    service = createLocalService({
      dataDir: dataDirectory,
      sshBackend,
      composeScheduler: { autoStart: false }
    });
    ports = await service.start(0);
    authToken = ports.accessToken;
    const recovered = await request(ports.multiPort, "/node/system/composeSchedules/list", { id });
    assert.equal(recovered.code, 200);
    assert.equal(recovered.data.schedules.length, 1);
    assert.equal(recovered.data.schedules[0].name, "Updated stack plan");
    assert.equal(recovered.data.schedules[0].running, false);
    const recoveredHistory = await request(ports.multiPort, "/node/system/composeSchedules/history", {
      id,
      scheduleId
    });
    assert.equal(recoveredHistory.data.history.length, 1);
    assert.equal(sshBackend.calls.length, 1);

    const deletedUnconfirmed = await request(ports.multiPort, "/node/system/composeSchedules/delete", {
      id,
      scheduleId
    });
    assert.equal(deletedUnconfirmed.code, 400);
    const deleted = await request(ports.multiPort, "/node/system/composeSchedules/delete", {
      id,
      scheduleId,
      confirm: true
    });
    assert.equal(deleted.code, 200);
    assert.equal(deleted.data.deleted, true);
    const afterDelete = await request(ports.multiPort, "/node/system/composeSchedules/list", { id });
    assert.equal(afterDelete.data.schedules.length, 0);
  } finally {
    await ports.close();
  }
});

test("Compose schedules cap at 50, scope updates to the node and keep 200 history rows", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-schedule-limits-"));
  const sshBackend = createFakeSsh();
  const service = createLocalService({
    dataDir: dataDirectory,
    sshBackend,
    composeScheduler: { autoStart: false }
  });
  const ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const firstNode = await addMachine(ports.multiPort);
    const secondNode = await addMachine(ports.multiPort);
    const createdIds = [];
    for (let index = 0; index < 50; index += 1) {
      const created = await request(ports.multiPort, "/node/system/composeSchedules/create", {
        id: firstNode,
        confirm: true,
        ...schedulePayload({ name: `Plan ${index}` })
      });
      assert.equal(created.code, 200);
      createdIds.push(created.data.schedule.id);
    }
    const overflow = await request(ports.multiPort, "/node/system/composeSchedules/create", {
      id: firstNode,
      confirm: true,
      ...schedulePayload({ name: "Overflow" })
    });
    assert.equal(overflow.code, 409);

    const wrongNode = await request(ports.multiPort, "/node/system/composeSchedules/update", {
      id: secondNode,
      scheduleId: createdIds[0],
      confirm: true,
      ...schedulePayload({ name: "Wrong node" })
    });
    assert.equal(wrongNode.code, 404);
    const badId = await request(ports.multiPort, "/node/system/composeSchedules/runNow", {
      id: firstNode,
      scheduleId: "../plan",
      confirm: true
    });
    assert.equal(badId.code, 400);

    const current = await request(ports.multiPort, "/node/system/composeSchedules/list", {
      id: firstNode
    });
    for (const schedule of current.data.schedules) {
      await request(ports.multiPort, "/node/system/composeSchedules/delete", {
        id: firstNode,
        scheduleId: schedule.id,
        confirm: true
      });
    }
    const historyPlan = await request(ports.multiPort, "/node/system/composeSchedules/create", {
      id: firstNode,
      confirm: true,
      ...schedulePayload({ name: "History retention" })
    });
    const historyPlanId = historyPlan.data.schedule.id;
    for (let index = 0; index < 205; index += 1) {
      const run = await request(ports.multiPort, "/node/system/composeSchedules/runNow", {
        id: firstNode,
        scheduleId: historyPlanId,
        confirm: true
      });
      assert.equal(run.code, 200);
    }
    const history = await request(ports.multiPort, "/node/system/composeSchedules/history", {
      id: firstNode,
      scheduleId: historyPlanId,
      limit: 200
    });
    assert.equal(history.code, 200);
    assert.equal(history.data.total, 200);
    assert.equal(history.data.history.length, 200);
    const badLimit = await request(ports.multiPort, "/node/system/composeSchedules/history", {
      id: firstNode,
      limit: 201
    });
    assert.equal(badLimit.code, 400);
  } finally {
    await ports.close();
  }
});

test("Compose scheduler runs due plans, skips offline nodes, retries failures and serializes locks", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-schedule-runner-"));
  let failRemaining = 2;
  let releaseFirstRun = null;
  let firstRunStarted = false;
  let releasePorts = null;
  let offlinePorts = null;
  const sshBackend = createFakeSsh({
    runCommand: async () => {
      if (!firstRunStarted) {
        firstRunStarted = true;
        await new Promise((resolve) => {
          releaseFirstRun = resolve;
        });
        return { ok: true, stdout: "first scheduled run" };
      }
      if (failRemaining > 0) {
        failRemaining -= 1;
        return { ok: false, stderr: "temporary compose failure" };
      }
      return { ok: true, stdout: "recovered compose run" };
    }
  });
  const service = createLocalService({
    dataDir: dataDirectory,
    sshBackend,
    composeScheduler: { autoStart: false }
  });
  const ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const id = await addMachine(ports.multiPort);
    const created = await request(ports.multiPort, "/node/system/composeSchedules/create", {
      id,
      confirm: true,
      ...schedulePayload({
        name: "Due plan",
        intervalMinutes: 5,
        maxRetries: 2
      })
    });
    const scheduleId = created.data.schedule.id;
    const dueAt = Date.now() - 1;
    await request(ports.multiPort, "/node/system/composeSchedules/update", {
      id,
      scheduleId,
      confirm: true,
      ...schedulePayload({
        name: "Due plan",
        intervalMinutes: 12,
        maxRetries: 2
      })
    });
    await ports.close();
    const dataFile = path.join(dataDirectory, "orbit-data.json");
    const raw = JSON.parse(fs.readFileSync(dataFile, "utf8"));
    raw.composeSchedules[0].nextRunAt = dueAt;
    fs.writeFileSync(dataFile, JSON.stringify(raw, null, 2));

    const releaseService = createLocalService({
      dataDir: dataDirectory,
      sshBackend,
      composeScheduler: { pollMs: 25 }
    });
    releasePorts = await releaseService.start(0);
    authToken = releasePorts.accessToken;
    const deadline = Date.now() + 3000;
    while (!releaseFirstRun && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    assert.equal(typeof releaseFirstRun, "function");
    const overlapping = await request(releasePorts.multiPort, "/node/system/composeSchedules/runNow", {
      id,
      scheduleId,
      confirm: true
    });
    assert.equal(overlapping.code, 409);
    assert.match(overlapping.msg, /正在执行/);
    releaseFirstRun();
    const deadlineFinished = Date.now() + 3000;
    let history = null;
    while (Date.now() < deadlineFinished) {
      history = await request(releasePorts.multiPort, "/node/system/composeSchedules/history", {
        id,
        scheduleId
      });
      if (history.data.history.length >= 1) break;
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    assert.equal(history.data.history[0].status, "success");
    assert.equal(history.data.history[0].trigger, "schedule");
    assert.equal(history.data.history[0].attempts, 1);
    assert.match(history.data.history[0].outputSummary, /first scheduled run/);

    // Manual runs retry transient failures up to maxRetries + 1 attempts.
    const retryRun = await request(releasePorts.multiPort, "/node/system/composeSchedules/runNow", {
      id,
      scheduleId,
      confirm: true
    });
    assert.equal(retryRun.code, 200);
    assert.equal(retryRun.data.status, "success");
    assert.equal(retryRun.data.attempts, 3);
    assert.equal(retryRun.data.schedule.lastStatus, "success");
    assert.equal(sshBackend.calls.length, 4);

    // Offline nodes are skipped without invoking SSH.
    const offlineNode = await addMachine(releasePorts.multiPort, "offline");
    const offlinePlan = await request(releasePorts.multiPort, "/node/system/composeSchedules/create", {
      id: offlineNode,
      confirm: true,
      ...schedulePayload({ name: "Offline plan" })
    });
    const callsBeforeOffline = sshBackend.calls.length;
    await releasePorts.close();
    const rawOffline = JSON.parse(fs.readFileSync(dataFile, "utf8"));
    rawOffline.composeSchedules.find((item) =>
      item.id === offlinePlan.data.schedule.id
    ).nextRunAt = Date.now() - 1;
    fs.writeFileSync(dataFile, JSON.stringify(rawOffline, null, 2));
    const offlineService = createLocalService({
      dataDir: dataDirectory,
      sshBackend,
      composeScheduler: { pollMs: 25 }
    });
    offlinePorts = await offlineService.start(0);
    authToken = offlinePorts.accessToken;
    const offlineDeadline = Date.now() + 3000;
    let offlineHistory = null;
    while (Date.now() < offlineDeadline) {
      const current = await request(offlinePorts.multiPort, "/node/system/composeSchedules/history", {
        id: offlineNode
      });
      if (current.data.history.length) {
        offlineHistory = current.data.history[0];
        break;
      }
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    assert.ok(offlineHistory);
    assert.equal(offlineHistory.status, "failed");
    assert.equal(offlineHistory.attempts, 0);
    assert.match(offlineHistory.error, /离线/);
    assert.equal(sshBackend.calls.length, callsBeforeOffline);
    await offlinePorts.close();
  } finally {
    releaseFirstRun?.();
    releasePorts?.close?.();
    await ports.close().catch(() => {});
    await offlinePorts?.close?.().catch(() => {});
  }
});

test("Compose scheduler executes due plans through its lifecycle hook without duplicate triggering", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-schedule-hooks-"));
  const sshBackend = createFakeSsh();
  const service = createLocalService({
    dataDir: dataDirectory,
    sshBackend,
    composeScheduler: { autoStart: false, testHooks: true }
  });
  const ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const id = await addMachine(ports.multiPort);
    const created = await request(ports.multiPort, "/node/system/composeSchedules/create", {
      id,
      confirm: true,
      ...schedulePayload({ name: "Hook due plan" })
    });
    const scheduleId = created.data.schedule.id;
    assert.equal(typeof ports.composeScheduleTestHooks.runDue, "function");
    assert.equal(typeof ports.composeScheduleTestHooks.setDue, "function");
    ports.composeScheduleTestHooks.setDue(scheduleId, Date.now() - 1);
    await ports.composeScheduleTestHooks.runDue(Date.now());
    assert.equal(sshBackend.calls.length, 1);
    const history = await request(ports.multiPort, "/node/system/composeSchedules/history", {
      id,
      scheduleId
    });
    assert.equal(history.data.history.length, 1);
    assert.equal(history.data.history[0].trigger, "schedule");
    assert.equal(history.data.history[0].status, "success");
    const listed = await request(ports.multiPort, "/node/system/composeSchedules/list", { id });
    assert.ok(listed.data.schedules[0].nextRunAt > Date.now());
    await ports.composeScheduleTestHooks.runDue(Date.now());
    assert.equal(sshBackend.calls.length, 1);
  } finally {
    await ports.close();
  }
});

test("Compose schedule import validates template formats, rewrites metadata and persists dependencies", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-import-"));
  const sshBackend = createFakeSsh();
  let service = createLocalService({
    dataDir: dataDirectory,
    sshBackend,
    composeScheduler: { autoStart: false }
  });
  let ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const nodeA = await addMachine(ports.multiPort);
    const nodeB = await addMachine(ports.multiPort);
    const importedAtOrAfter = Date.now();
    const oldId = "compose_schedule_00000000-0000-0000-0000-000000000000";
    const dependency = `${nodeA}::database`;
    const firstTemplate = {
      id: oldId,
      name: "Imported deployment",
      action: "restart",
      intervalMinutes: 15,
      maxRetries: 1,
      enabled: true,
      failurePolicy: "continue",
      targets: [
        scheduleTarget(nodeB, "frontend", [dependency]),
        scheduleTarget(nodeA, "database")
      ],
      createdAt: 10,
      updatedAt: 20,
      lastRunAt: 30,
      nextRunAt: 40,
      lastStatus: "failed",
      lastError: "stale error",
      lastDurationMs: 50
    };
    const fromJson = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      {
        id: nodeA,
        confirm: true,
        content: JSON.stringify({ schedules: [firstTemplate] })
      }
    );
    assert.equal(fromJson.code, 200, JSON.stringify(fromJson));
    assert.equal(fromJson.data.ok, true);
    assert.equal(fromJson.data.count, 1);
    assert.equal(fromJson.data.skipped, 0);
    assert.equal(fromJson.data.skippedDuplicates, 0);
    assert.equal(fromJson.data.limit, 50);
    assert.equal(fromJson.data.machineId, nodeA);
    const imported = fromJson.data.created[0];
    assert.match(imported.id, /^compose_schedule_[0-9a-f-]{36}$/);
    assert.notEqual(imported.id, oldId);
    assert.deepEqual(
      imported.targets.map((item) => [item.project, item.dependsOn]),
      [
        ["database", []],
        ["frontend", [dependency]]
      ]
    );
    assert.equal(imported.createdAt >= importedAtOrAfter, true);
    assert.equal(imported.updatedAt, imported.createdAt);
    assert.equal(imported.lastRunAt, null);
    assert.equal(imported.lastStatus, "");
    assert.equal(imported.lastError, "");
    assert.equal(imported.lastDurationMs, 0);
    assert.notEqual(imported.nextRunAt, 40);

    const singleTemplate = {
      id: "compose_schedule_11111111-1111-1111-1111-111111111111",
      name: "Single object import",
      project: "single-stack",
      configFiles: ["/srv/single-stack/docker-compose.yml"],
      nodeId: nodeA,
      action: "up",
      intervalMinutes: 30,
      maxRetries: 0,
      enabled: false,
      failurePolicy: "stop",
      createdAt: 1,
      updatedAt: 2
    };
    const fromObject = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      {
        machineId: nodeA,
        confirm: true,
        template: singleTemplate
      }
    );
    assert.equal(fromObject.code, 200, JSON.stringify(fromObject));
    assert.equal(fromObject.data.created[0].name, "Single object import");
    assert.equal(fromObject.data.created[0].enabled, false);
    assert.equal(fromObject.data.created[0].nextRunAt, null);
    assert.deepEqual(fromObject.data.created[0].targets[0].dependsOn, []);
    assert.notEqual(fromObject.data.created[0].id, singleTemplate.id);

    const fromArray = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      {
        id: nodeA,
        confirm: true,
        templates: [
          {
            ...schedulePayload({ name: "Array import one" }),
            nodeId: nodeA
          },
          {
            ...schedulePayload({ name: "Array import two" }),
            targets: [scheduleTarget(nodeA, "array-two")]
          }
        ]
      }
    );
    assert.equal(fromArray.code, 200, JSON.stringify(fromArray));
    assert.equal(fromArray.data.created.length, 2);
    assert.equal(fromArray.data.count, 2);

    const unconfirmed = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      { id: nodeA, templates: [singleTemplate] }
    );
    assert.equal(unconfirmed.code, 400);
    assert.match(unconfirmed.msg, /确认/);
    const missingContext = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      { confirm: true, templates: [singleTemplate] }
    );
    assert.equal(missingContext.code, 404);
    const invalidJson = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      { id: nodeA, confirm: true, content: "{not-json" }
    );
    assert.equal(invalidJson.code, 400);
    assert.match(invalidJson.msg, /JSON/);
    const withoutCurrentNode = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      {
        id: nodeA,
        confirm: true,
        template: {
          ...schedulePayload({ name: "Other node only" }),
          targets: [scheduleTarget(nodeB, "other-node")]
        }
      }
    );
    assert.equal(withoutCurrentNode.code, 400);
    assert.match(withoutCurrentNode.msg, /当前节点/);
    const atomicValidation = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      {
        id: nodeA,
        confirm: true,
        templates: [
          {
            ...schedulePayload({ name: "Would be valid" }),
            targets: [scheduleTarget(nodeA, "would-be-valid")]
          },
          {
            ...schedulePayload({
              name: "Invalid second plan",
              intervalMinutes: 4
            }),
            targets: [scheduleTarget(nodeA, "invalid-second")]
          }
        ]
      }
    );
    assert.equal(atomicValidation.code, 400);
    assert.match(atomicValidation.msg, /第 2 个/);

    const beforeRestart = await request(
      ports.multiPort,
      "/node/system/composeSchedules/list",
      { id: nodeA }
    );
    assert.equal(beforeRestart.data.schedules.length, 4);
    await ports.close();

    service = createLocalService({
      dataDir: dataDirectory,
      sshBackend,
      composeScheduler: { autoStart: false }
    });
    ports = await service.start(0);
    authToken = ports.accessToken;
    const persisted = await request(
      ports.multiPort,
      "/node/system/composeSchedules/list",
      { id: nodeA }
    );
    assert.equal(persisted.code, 200);
    assert.equal(persisted.data.schedules.length, 4);
    const persistedDependency = persisted.data.schedules.find((item) =>
      item.id === imported.id
    );
    assert.ok(persistedDependency);
    assert.deepEqual(
      persistedDependency.targets.find((item) => item.project === "frontend")
        .dependsOn,
      [dependency]
    );
    const raw = JSON.parse(
      fs.readFileSync(path.join(dataDirectory, "orbit-data.json"), "utf8")
    );
    assert.deepEqual(
      raw.composeSchedules.map((item) => item.id).sort(),
      persisted.data.schedules.map((item) => item.id).sort()
    );
  } finally {
    await ports.close();
  }
});

test("Compose schedule import deduplicates normalized signatures, allows duplicates and enforces atomic capacity", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-import-limit-"));
  const sshBackend = createFakeSsh();
  const service = createLocalService({
    dataDir: dataDirectory,
    sshBackend,
    composeScheduler: { autoStart: false }
  });
  const ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const nodeA = await addMachine(ports.multiPort);
    const nodeB = await addMachine(ports.multiPort);
    const duplicatePlan = {
      name: "Duplicate plan",
      action: "restart",
      intervalMinutes: 5,
      maxRetries: 0,
      enabled: true,
      failurePolicy: "stop",
      targets: [scheduleTarget(nodeA, "duplicate-stack")]
    };
    const initial = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      {
        id: nodeA,
        confirm: true,
        templates: [duplicatePlan, { ...duplicatePlan }]
      }
    );
    assert.equal(initial.code, 200, JSON.stringify(initial));
    assert.equal(initial.data.created.length, 1);
    assert.equal(initial.data.count, 1);
    assert.equal(initial.data.skipped, 1);
    assert.equal(initial.data.skippedDuplicates, 1);

    const repeated = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      {
        id: nodeA,
        confirm: true,
        template: duplicatePlan
      }
    );
    assert.equal(repeated.code, 200);
    assert.equal(repeated.data.created.length, 0);
    assert.equal(repeated.data.count, 0);
    assert.equal(repeated.data.skipped, 1);
    assert.equal(repeated.data.skippedDuplicates, 1);

    const allowed = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      {
        id: nodeA,
        confirm: true,
        allowDuplicates: true,
        template: duplicatePlan
      }
    );
    assert.equal(allowed.code, 200);
    assert.equal(allowed.data.created.length, 1);
    assert.equal(allowed.data.skipped, 0);
    assert.equal(allowed.data.skippedDuplicates, 0);

    const dependencyVariant = `${nodeA}::api`;
    const independent = {
      name: "Dependency signature",
      action: "restart",
      intervalMinutes: 10,
      maxRetries: 0,
      enabled: true,
      failurePolicy: "continue",
      targets: [
        scheduleTarget(nodeA, "api"),
        scheduleTarget(nodeB, "worker")
      ]
    };
    const dependent = {
      ...independent,
      targets: [
        scheduleTarget(nodeA, "api"),
        scheduleTarget(nodeB, "worker", [dependencyVariant])
      ]
    };
    const signatureImport = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      {
        id: nodeA,
        confirm: true,
        templates: [independent, dependent]
      }
    );
    assert.equal(signatureImport.code, 200, JSON.stringify(signatureImport));
    assert.equal(signatureImport.data.created.length, 2);
    assert.equal(signatureImport.data.skippedDuplicates, 0);

    const beforeBulk = await request(
      ports.multiPort,
      "/node/system/composeSchedules/list",
      { id: nodeA }
    );
    assert.equal(beforeBulk.data.schedules.length, 4);
    const bulkTemplates = Array.from({ length: 46 }, (_, index) => ({
      name: `Bulk imported plan ${index}`,
      action: "restart",
      intervalMinutes: 5,
      maxRetries: 0,
      enabled: true,
      failurePolicy: "stop",
      targets: [scheduleTarget(nodeA, `bulk-${index}`)]
    }));
    const bulk = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      {
        id: nodeA,
        confirm: true,
        templates: bulkTemplates
      }
    );
    assert.equal(bulk.code, 200, JSON.stringify(bulk));
    assert.equal(bulk.data.created.length, 46);
    assert.equal(bulk.data.count, 46);

    const overflow = await request(
      ports.multiPort,
      "/node/system/composeSchedules/import",
      {
        id: nodeA,
        confirm: true,
        template: {
          ...duplicatePlan,
          name: "Overflow plan",
          targets: [scheduleTarget(nodeA, "overflow-stack")]
        }
      }
    );
    assert.equal(overflow.code, 409);
    const finalList = await request(
      ports.multiPort,
      "/node/system/composeSchedules/list",
      { id: nodeA }
    );
    assert.equal(finalList.data.schedules.length, 50);
    const raw = JSON.parse(
      fs.readFileSync(path.join(dataDirectory, "orbit-data.json"), "utf8")
    );
    assert.equal(raw.composeSchedules.length, 50);
  } finally {
    await ports.close();
  }
});

test("Compose scheduler API persists job metadata without remote cron", async () => {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "local-service.cjs"),
    "utf8"
  );
  assert.match(source, /COMPOSE_SCHEDULE_LIMIT = 50/);
  assert.match(source, /COMPOSE_SCHEDULE_HISTORY_LIMIT = 200/);
  assert.match(source, /composeSchedules/);
  assert.match(source, /startComposeScheduleScheduler/);
  assert.match(source, /stopComposeScheduleScheduler/);
  assert.match(source, /runDueComposeSchedules/);
  assert.match(source, /activeComposeProjectLocks/);
  assert.equal(remoteSystem.buildComposeActionCommand({
    project: "orbit-stack",
    configFiles: CONFIG_FILES,
    action: "restart"
  }).command.includes("crontab"), false);
});
