const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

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

async function addNode(port, name, ip, status = "online") {
  const added = await request(port, "/node/add", {
    name,
    ip,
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

function target(nodeId, project, file, dependsOn = []) {
  return {
    nodeId,
    project,
    configFiles: [file || `/srv/${project}/docker-compose.yml`],
    dependsOn
  };
}

function basePayload(overrides = {}) {
  return {
    name: "Cross-node deployment",
    action: "restart",
    intervalMinutes: 15,
    maxRetries: 1,
    enabled: true,
    failurePolicy: "continue",
    ...overrides
  };
}

test("Compose schedule orchestration runs multi-node targets, honors failure policy and aggregates history", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-orchestration-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const calls = [];
  let failNodeA = true;
  const service = createLocalService({
    dataDir,
    composeScheduler: { autoStart: false },
    sshBackend: {
      async runCommand(machine, command) {
        calls.push({ name: machine.name, command });
        if (machine.name === "Node A" && failNodeA) {
          return {
            ok: false,
            exitCode: 1,
            stdout: "",
            stderr: "node A compose restart failed",
            timedOut: false,
            durationMs: 3
          };
        }
        return {
          ok: true,
          exitCode: 0,
          stdout: `${machine.name} compose restarted`,
          stderr: "",
          timedOut: false,
          durationMs: 2
        };
      }
    }
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  authToken = ports.accessToken;
  const nodeA = await addNode(ports.multiPort, "Node A", "192.0.2.141");
  const nodeB = await addNode(ports.multiPort, "Node B", "192.0.2.142");

  const created = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeA,
    confirm: true,
    ...basePayload({
      name: "Continue across nodes",
      targets: [
        target(nodeA, "stack-a"),
        target(nodeB, "stack-b")
      ]
    })
  });
  assert.equal(created.code, 200, JSON.stringify(created));
  const schedule = created.data.schedule;
  assert.equal(schedule.targetCount, 2);
  assert.equal(schedule.failurePolicy, "continue");
  assert.equal(schedule.targets.length, 2);
  assert.equal(schedule.targets[0].nodeId, nodeA);
  assert.equal(schedule.targets[0].nodeName, "Node A");
  assert.equal(schedule.nodeId, nodeA);
  assert.equal(schedule.project, "stack-a");

  const listedFromB = await request(ports.multiPort, "/node/system/composeSchedules/list", {
    id: nodeB
  });
  assert.equal(listedFromB.code, 200);
  assert.equal(listedFromB.data.schedules.some((item) => item.id === schedule.id), true);

  const duplicate = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeA,
    confirm: true,
    ...basePayload({
      targets: [target(nodeA, "stack-a"), target(nodeA, "stack-a")]
    })
  });
  assert.equal(duplicate.code, 400);
  assert.match(duplicate.msg, /重复/);

  const runContinue = await request(ports.multiPort, "/node/system/composeSchedules/runNow", {
    id: nodeA,
    scheduleId: schedule.id,
    confirm: true
  });
  assert.equal(runContinue.code, 200);
  assert.equal(runContinue.data.ok, false);
  assert.equal(runContinue.data.status, "failed");
  assert.equal(runContinue.data.targetCount, 2);
  assert.equal(runContinue.data.succeededCount, 1);
  assert.equal(runContinue.data.failedCount, 1);
  assert.equal(runContinue.data.targets[0].status, "failed");
  assert.equal(runContinue.data.targets[0].attempts, 2);
  assert.equal(runContinue.data.targets[1].status, "success");
  assert.equal(runContinue.data.targets[1].attempts, 1);
  assert.equal(runContinue.data.attempts, 3);
  assert.match(runContinue.data.outputSummary, /Node B\/stack-b/);
  assert.equal(calls.some((call) => call.name === "Node B" && call.command.includes("stack-b")), true);

  const history = await request(ports.multiPort, "/node/system/composeSchedules/history", {
    id: nodeB,
    scheduleId: schedule.id
  });
  assert.equal(history.code, 200);
  assert.equal(history.data.history.length, 1);
  assert.equal(history.data.history[0].targets.length, 2);
  assert.equal(history.data.history[0].succeededCount, 1);
  assert.equal(history.data.history[0].failedCount, 1);

  const stopPlan = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeA,
    confirm: true,
    ...basePayload({
      name: "Stop on first failure",
      failurePolicy: "stop",
      targets: [
        target(nodeA, "stop-a"),
        target(nodeB, "stop-b")
      ]
    })
  });
  assert.equal(stopPlan.code, 200);
  const callsBeforeStop = calls.length;
  const runStop = await request(ports.multiPort, "/node/system/composeSchedules/runNow", {
    id: nodeA,
    scheduleId: stopPlan.data.schedule.id,
    confirm: true
  });
  assert.equal(runStop.code, 200);
  assert.equal(runStop.data.status, "failed");
  assert.equal(runStop.data.targets[0].status, "failed");
  assert.equal(runStop.data.targets[1].status, "skipped");
  assert.equal(runStop.data.targets[1].attempts, 0);
  assert.equal(
    calls.slice(callsBeforeStop).some((call) => call.command.includes("stop-b")),
    false
  );

  failNodeA = false;
  const updated = await request(ports.multiPort, "/node/system/composeSchedules/update", {
    id: nodeB,
    scheduleId: schedule.id,
    confirm: true,
    ...basePayload({
      name: "Updated cross-node plan",
      targets: [
        target(nodeB, "stack-b"),
        target(nodeA, "stack-a")
      ]
    })
  });
  assert.equal(updated.code, 200);
  assert.equal(updated.data.schedule.targets[0].nodeId, nodeB);
  assert.equal(updated.data.schedule.targets[1].nodeId, nodeA);
});

test("Compose schedule export supports JSON and formula-safe CSV with multi-target rows", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-export-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const service = createLocalService({
    dataDir,
    composeScheduler: { autoStart: false },
    sshBackend: {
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
    }
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  authToken = ports.accessToken;
  const nodeA = await addNode(ports.multiPort, "Export A", "192.0.2.151");
  const nodeB = await addNode(ports.multiPort, "Export B", "192.0.2.152");

  const created = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeA,
    confirm: true,
    ...basePayload({
      name: '=SUM(1,2), "quoted" plan',
      targets: [
        target(
          nodeB,
          "beta",
          "/srv/beta,compose/docker-compose.yml",
          [`${nodeA}::alpha`]
        ),
        target(nodeA, "alpha")
      ]
    })
  });
  assert.equal(created.code, 200, JSON.stringify(created));

  const jsonExport = await request(ports.multiPort, "/node/system/composeSchedules/export", {
    id: nodeA,
    format: "json"
  });
  assert.equal(jsonExport.code, 200);
  assert.equal(jsonExport.data.ok, true);
  assert.equal(jsonExport.data.format, "json");
  assert.match(jsonExport.data.filename, /^orbitdesk-compose-schedules-\d{4}-\d{2}-\d{2}\.json$/);
  const parsed = JSON.parse(jsonExport.data.content);
  assert.equal(parsed.exportVersion, 1);
  assert.equal(parsed.scheduleCount, 1);
  assert.equal(parsed.schedules[0].targets.length, 2);
  assert.deepEqual(
    parsed.schedules[0].targets.map((item) => [item.project, item.dependsOn]),
    [
      ["alpha", []],
      ["beta", [`${nodeA}::alpha`]]
    ]
  );
  assert.equal(parsed.schedules[0].failurePolicy, "continue");
  assert.equal(JSON.stringify(parsed).includes("secret"), false);

  const csvExport = await request(ports.multiPort, "/node/system/composeSchedules/export", {
    id: nodeB,
    format: "csv"
  });
  assert.equal(csvExport.code, 200);
  assert.equal(csvExport.data.format, "csv");
  assert.equal(csvExport.data.mimeType, "text/csv;charset=utf-8");
  assert.equal(csvExport.data.content.startsWith("\uFEFFscheduleId,name,"), true);
  const lines = csvExport.data.content.replace(/^\uFEFF/, "").trim().split("\r\n");
  assert.equal(lines.length, 3);
  assert.equal(
    lines[0],
    "scheduleId,name,action,intervalMinutes,maxRetries,failurePolicy,enabled,targetIndex,nodeId,nodeName,project,configFiles,dependsOn"
  );
  assert.match(lines[1], /,"'=SUM\(1,2\), ""quoted"" plan",/);
  assert.match(lines[1], /,alpha,\/srv\/alpha\/docker-compose\.yml,$/);
  assert.match(
    lines[2],
    new RegExp(
      `,"/srv/beta,compose/docker-compose.yml",${nodeA.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}::alpha$`
    )
  );

  const invalidFormat = await request(ports.multiPort, "/node/system/composeSchedules/export", {
    id: nodeA,
    format: "xml"
  });
  assert.equal(invalidFormat.code, 400);
  const invalidIds = await request(ports.multiPort, "/node/system/composeSchedules/export", {
    id: nodeA,
    ids: ["bad-id"]
  });
  assert.equal(invalidIds.code, 400);
});

test("legacy single-target Compose schedules migrate to targets on load", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-migrate-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const sshBackend = {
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
  let service = createLocalService({
    dataDir,
    sshBackend,
    composeScheduler: { autoStart: false }
  });
  let ports = await service.start(0);
  authToken = ports.accessToken;
  const nodeId = await addNode(ports.multiPort, "Legacy Node", "192.0.2.160");
  const created = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeId,
    confirm: true,
    ...basePayload({
      name: "Legacy plan",
      project: "legacy-stack",
      configFiles: ["/srv/legacy/docker-compose.yml"]
    })
  });
  assert.equal(created.code, 200);
  await ports.close();

  const dataFile = path.join(dataDir, "orbit-data.json");
  const raw = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  const stored = raw.composeSchedules[0];
  delete stored.targets;
  delete stored.targetCount;
  delete stored.failurePolicy;
  fs.writeFileSync(dataFile, JSON.stringify(raw, null, 2));

  service = createLocalService({
    dataDir,
    sshBackend,
    composeScheduler: { autoStart: false }
  });
  ports = await service.start(0);
  authToken = ports.accessToken;
  const listed = await request(ports.multiPort, "/node/system/composeSchedules/list", {
    id: nodeId
  });
  assert.equal(listed.code, 200);
  assert.equal(listed.data.schedules.length, 1);
  assert.equal(listed.data.schedules[0].targets.length, 1);
  assert.equal(listed.data.schedules[0].targets[0].nodeId, nodeId);
  assert.equal(listed.data.schedules[0].targets[0].project, "legacy-stack");
  assert.deepEqual(listed.data.schedules[0].targets[0].dependsOn, []);
  assert.equal(listed.data.schedules[0].failurePolicy, "stop");
  await ports.close();
});

test("Compose targets topologically sort stable dependencies and reject invalid graphs", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-topology-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const service = createLocalService({
    dataDir,
    composeScheduler: { autoStart: false },
    sshBackend: {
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
    }
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  authToken = ports.accessToken;
  const nodeA = await addNode(ports.multiPort, "Topology A", "192.0.2.171");
  const nodeB = await addNode(ports.multiPort, "Topology B", "192.0.2.172");
  const nodeC = await addNode(ports.multiPort, "Topology C", "192.0.2.173");

  const created = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeA,
    confirm: true,
    ...basePayload({
      name: "Stable dependency order",
      targets: [
        target(nodeC, "frontend", null, [
          `${nodeA}::api`,
          `${nodeA}:api`,
          { nodeId: nodeA, project: "api" }
        ]),
        target(nodeB, "worker"),
        target(nodeA, "api")
      ]
    })
  });
  assert.equal(created.code, 200, JSON.stringify(created));
  assert.deepEqual(
    created.data.schedule.targets.map((item) => item.project),
    ["worker", "api", "frontend"]
  );
  assert.deepEqual(created.data.schedule.targets[0].dependsOn, []);
  assert.deepEqual(created.data.schedule.targets[1].dependsOn, []);
  assert.deepEqual(
    created.data.schedule.targets[2].dependsOn,
    [`${nodeA}::api`]
  );
  assert.deepEqual(
    created.data.schedule.targets.map((item) => item.nodeId),
    [nodeB, nodeA, nodeC]
  );

  const missing = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeA,
    confirm: true,
    ...basePayload({
      name: "Missing dependency",
      targets: [
        target(nodeA, "api", null, ["missing-node::database"])
      ]
    })
  });
  assert.equal(missing.code, 400);
  assert.match(missing.msg, /依赖不存在/);

  const selfDependency = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeA,
    confirm: true,
    ...basePayload({
      name: "Self dependency",
      targets: [
        target(nodeA, "api", null, [`${nodeA}::api`])
      ]
    })
  });
  assert.equal(selfDependency.code, 400);
  assert.match(selfDependency.msg, /自身/);

  const cycle = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeA,
    confirm: true,
    ...basePayload({
      name: "Dependency cycle",
      targets: [
        target(nodeA, "api", null, [`${nodeB}::worker`]),
        target(nodeB, "worker", null, [`${nodeA}::api`])
      ]
    })
  });
  assert.equal(cycle.code, 400);
  assert.match(cycle.msg, /循环/);
});

test("Compose dependencies skip failed and preflight-blocked targets while continue runs independents", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-deps-run-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const calls = [];
  const service = createLocalService({
    dataDir,
    composeScheduler: { autoStart: false },
    sshBackend: {
      async runCommand(machine, command) {
        calls.push({ name: machine.name, command });
        if (machine.name === "Runtime A") {
          return {
            ok: false,
            exitCode: 1,
            stdout: "",
            stderr: "runtime dependency failure",
            timedOut: false,
            durationMs: 2
          };
        }
        return {
          ok: true,
          exitCode: 0,
          stdout: `${machine.name} ok`,
          stderr: "",
          timedOut: false,
          durationMs: 1
        };
      }
    }
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  authToken = ports.accessToken;
  const nodeA = await addNode(ports.multiPort, "Runtime A", "192.0.2.181");
  const nodeB = await addNode(ports.multiPort, "Runtime B", "192.0.2.182");
  const nodeC = await addNode(ports.multiPort, "Runtime C", "192.0.2.183");

  const runtimePlan = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeA,
    confirm: true,
    ...basePayload({
      name: "Runtime dependency skip",
      maxRetries: 1,
      failurePolicy: "continue",
      targets: [
        target(nodeA, "api"),
        target(nodeB, "worker", null, [`${nodeA}::api`]),
        target(nodeC, "frontend")
      ]
    })
  });
  assert.equal(runtimePlan.code, 200, JSON.stringify(runtimePlan));
  const runtimeRun = await request(ports.multiPort, "/node/system/composeSchedules/runNow", {
    id: nodeA,
    scheduleId: runtimePlan.data.schedule.id,
    confirm: true
  });
  assert.equal(runtimeRun.code, 200);
  assert.equal(runtimeRun.data.status, "failed");
  assert.deepEqual(
    runtimeRun.data.targets.map((item) => [item.project, item.status, item.attempts]),
    [
      ["api", "failed", 2],
      ["worker", "skipped", 0],
      ["frontend", "success", 1]
    ]
  );
  assert.equal(runtimeRun.data.targets[1].error, "依赖目标未成功，已跳过");
  assert.equal(runtimeRun.data.attempts, 3);
  assert.equal(calls.some((call) => call.command.includes("-p 'worker'")), false);
  assert.equal(calls.some((call) => call.command.includes("-p 'frontend'")), true);

  const offlineNode = await addNode(
    ports.multiPort,
    "Preflight Offline",
    "192.0.2.184",
    "offline"
  );
  const callsBeforePreflight = calls.length;
  const preflightPlan = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeB,
    confirm: true,
    ...basePayload({
      name: "Preflight dependency skip",
      maxRetries: 2,
      failurePolicy: "continue",
      targets: [
        target(offlineNode, "database"),
        target(nodeB, "worker", null, [`${offlineNode}::database`]),
        target(nodeC, "frontend")
      ]
    })
  });
  assert.equal(preflightPlan.code, 200, JSON.stringify(preflightPlan));
  const preflightRun = await request(ports.multiPort, "/node/system/composeSchedules/runNow", {
    id: nodeB,
    scheduleId: preflightPlan.data.schedule.id,
    confirm: true
  });
  assert.equal(preflightRun.code, 200);
  assert.equal(preflightRun.data.status, "failed");
  assert.deepEqual(
    preflightRun.data.targets.map((item) => [item.project, item.status, item.attempts]),
    [
      ["database", "failed", 0],
      ["worker", "skipped", 0],
      ["frontend", "success", 1]
    ]
  );
  assert.match(preflightRun.data.targets[0].error, /离线/);
  assert.equal(preflightRun.data.targets[1].error, "依赖目标未成功，已跳过");
  assert.equal(
    calls.slice(callsBeforePreflight).some((call) =>
      call.command.includes("-p 'database'") ||
      call.command.includes("-p 'worker'")
    ),
    false
  );
  assert.equal(
    calls.slice(callsBeforePreflight).some((call) =>
      call.command.includes("-p 'frontend'")
    ),
    true
  );
});

test("stored Compose targets migrate legacy dependencies and discard cyclic schedules", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-compose-deps-migrate-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const sshBackend = {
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
  let service = createLocalService({
    dataDir,
    sshBackend,
    composeScheduler: { autoStart: false }
  });
  let ports = await service.start(0);
  authToken = ports.accessToken;
  const nodeA = await addNode(ports.multiPort, "Migrate A", "192.0.2.191");
  const nodeB = await addNode(ports.multiPort, "Migrate B", "192.0.2.192");
  const nodeC = await addNode(ports.multiPort, "Migrate C", "192.0.2.193");

  const valid = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeA,
    confirm: true,
    ...basePayload({
      name: "Migrate dependencies",
      targets: [target(nodeA, "seed")]
    })
  });
  const cyclic = await request(ports.multiPort, "/node/system/composeSchedules/create", {
    id: nodeA,
    confirm: true,
    ...basePayload({
      name: "Discard stored cycle",
      targets: [target(nodeA, "loop-a")]
    })
  });
  assert.equal(valid.code, 200);
  assert.equal(cyclic.code, 200);
  await ports.close();

  const dataFile = path.join(dataDir, "orbit-data.json");
  const raw = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  const storedValid = raw.composeSchedules.find((item) =>
    item.id === valid.data.schedule.id
  );
  storedValid.targets = [
    {
      nodeId: nodeC,
      project: "frontend",
      configFiles: ["/srv/frontend/docker-compose.yml"],
      dependsOn: [
        `${nodeA}:api`,
        { nodeId: nodeB, project: "worker" },
        "missing-node::database",
        `${nodeC}::frontend`,
        `${nodeA}::api`
      ]
    },
    {
      nodeId: nodeB,
      project: "worker",
      configFiles: ["/srv/worker/docker-compose.yml"]
    },
    {
      nodeId: nodeA,
      project: "api",
      configFiles: ["/srv/api/docker-compose.yml"]
    }
  ];
  storedValid.nodeId = nodeC;
  storedValid.project = "frontend";
  storedValid.configFiles = ["/srv/frontend/docker-compose.yml"];
  const storedCyclic = raw.composeSchedules.find((item) =>
    item.id === cyclic.data.schedule.id
  );
  storedCyclic.targets = [
    {
      nodeId: nodeA,
      project: "loop-a",
      configFiles: ["/srv/loop-a/docker-compose.yml"],
      dependsOn: [`${nodeB}::loop-b`]
    },
    {
      nodeId: nodeB,
      project: "loop-b",
      configFiles: ["/srv/loop-b/docker-compose.yml"],
      dependsOn: [`${nodeA}::loop-a`]
    }
  ];
  fs.writeFileSync(dataFile, JSON.stringify(raw, null, 2));

  service = createLocalService({
    dataDir,
    sshBackend,
    composeScheduler: { autoStart: false }
  });
  ports = await service.start(0);
  authToken = ports.accessToken;
  const listed = await request(ports.multiPort, "/node/system/composeSchedules/list", {
    id: nodeA
  });
  assert.equal(listed.code, 200);
  assert.equal(listed.data.schedules.length, 1);
  const migrated = listed.data.schedules[0];
  assert.equal(migrated.id, valid.data.schedule.id);
  assert.deepEqual(
    migrated.targets.map((item) => item.project),
    ["worker", "api", "frontend"]
  );
  assert.deepEqual(
    migrated.targets.find((item) => item.project === "frontend").dependsOn,
    [`${nodeA}::api`, `${nodeB}::worker`]
  );
  const persisted = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  assert.equal(persisted.composeSchedules.length, 1);
  assert.deepEqual(
    persisted.composeSchedules[0].targets.map((item) => item.project),
    ["worker", "api", "frontend"]
  );
  assert.deepEqual(
    persisted.composeSchedules[0].targets
      .find((item) => item.project === "frontend")
      .dependsOn,
    [`${nodeA}::api`, `${nodeB}::worker`]
  );
  await ports.close();
});
