const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

async function apiRequest(port, token, route, body = {}, method = "POST") {
  const response = await fetch(`http://127.0.0.1:${port}${route}`, {
    method,
    headers: {
      "Content-Type": "application/json",
      ...(token ? { "X-Orbit-Token": token } : {})
    },
    body: method === "GET" ? undefined : JSON.stringify(body)
  });
  return response.json();
}

async function waitForValue(read, predicate, timeoutMs = 1500) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const value = await read();
    if (predicate(value)) return value;
    await new Promise((resolve) => setTimeout(resolve, 15));
  }
  throw new Error("timed out waiting for condition");
}

test("connection changes notify runtime cleanup and cancel related batch tasks", async () => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-conn-lifecycle-"));
  const connectionEvents = [];
  const deleted = [];
  let startedResolve;
  let batchStarted = new Promise((resolve) => {
    startedResolve = resolve;
  });
  const fakeSsh = {
    async runBatch(machines, _command, options) {
      startedResolve?.();
      startedResolve = null;
      return new Promise((resolveBatch) => {
        const finish = () => resolveBatch(machines.map((machine) => ({
          id: machine.id,
          machine,
          ok: false,
          aborted: true,
          exitCode: null,
          stdout: "",
          stderr: "aborted",
          timedOut: false,
          durationMs: 1
        })));
        if (options.signal?.aborted) finish();
        else options.signal?.addEventListener("abort", finish, { once: true });
      });
    }
  };
  const service = createLocalService({
    dataDir,
    sshBackend: fakeSsh,
    onMachineConnectionChanged(id, details) {
      connectionEvents.push({ id, ...details });
    },
    onMachineDeleted(id) {
      deleted.push(id);
    }
  });
  const ports = await service.start(0);
  try {
    const first = await apiRequest(ports.multiPort, ports.accessToken, "/node/add", {
      name: "Lifecycle One",
      ip: "192.0.2.70",
      port: 22,
      userName: "ops",
      authType: "password",
      authValue: "secret-one"
    });
    const second = await apiRequest(ports.multiPort, ports.accessToken, "/node/add", {
      name: "Lifecycle Two",
      ip: "192.0.2.71",
      port: 22,
      userName: "ops",
      authType: "password",
      authValue: "secret-two"
    });

    const firstTask = await apiRequest(
      ports.multiPort,
      ports.accessToken,
      "/batch_command/task_execute",
      {
        name: "Credential change task",
        type: "command",
        content: "sleep 30",
        ids: [first.data.id],
        concurrency: 1
      }
    );
    await batchStarted;

    const edited = await apiRequest(
      ports.multiPort,
      ports.accessToken,
      "/node/edit",
      {
        id: first.data.id,
        name: "Lifecycle One",
        ip: "192.0.2.70",
        port: 22,
        userName: "ops",
        authType: "password",
        authValue: "replacement-secret"
      }
    );
    assert.equal(edited.data.statusState, "unchecked");
    assert.deepEqual(connectionEvents.at(-1), {
      id: first.data.id,
      changed: true,
      targetChanged: false
    });
    let taskAfterEdit;
    for (let attempt = 0; attempt < 50; attempt += 1) {
      taskAfterEdit = await apiRequest(
        ports.multiPort,
        ports.accessToken,
        `/batch_command/task_status/${firstTask.data.id}`,
        {},
        "GET"
      );
      if (taskAfterEdit.data.status !== "running") break;
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
    assert.equal(taskAfterEdit.data.status, "stopped");
    assert.equal(taskAfterEdit.data.results[0].action, "stopped");
    assert.match(taskAfterEdit.data.results[0].error, /节点配置已变更/);

    batchStarted = new Promise((resolve) => {
      startedResolve = resolve;
    });
    const secondTask = await apiRequest(
      ports.multiPort,
      ports.accessToken,
      "/batch_command/task_execute",
      {
        name: "Delete task",
        type: "command",
        content: "sleep 30",
        ids: [second.data.id],
        concurrency: 1
      }
    );
    await batchStarted;
    const removed = await apiRequest(
      ports.multiPort,
      ports.accessToken,
      "/node/delete",
      { id: second.data.id }
    );
    assert.equal(removed.data.deleted, 1);
    assert.deepEqual(deleted, [second.data.id]);
    const taskAfterDelete = await waitForValue(
      async () => apiRequest(
        ports.multiPort,
        ports.accessToken,
        `/batch_command/task_status/${secondTask.data.id}`,
        {},
        "GET"
      ),
      (response) => response.data.status !== "running"
    );
    assert.equal(taskAfterDelete.data.status, "stopped");
    assert.match(taskAfterDelete.data.results[0].error, /节点已删除/);

    const targetChanged = await apiRequest(
      ports.multiPort,
      ports.accessToken,
      "/node/edit",
      {
        id: first.data.id,
        name: "Lifecycle One",
        ip: "192.0.2.72",
        port: 2222,
        userName: "ops",
        authType: "password"
      }
    );
    assert.equal(targetChanged.data.statusState, "unchecked");
    assert.deepEqual(connectionEvents.at(-1), {
      id: first.data.id,
      changed: true,
      targetChanged: true
    });
  } finally {
    await ports.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
  }
});

test("machine import strips stale runtime state and metrics", async () => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-import-runtime-"));
  const service = createLocalService({ dataDir });
  const ports = await service.start(0);
  try {
    const imported = await apiRequest(
      ports.multiPort,
      ports.accessToken,
      "/node/import",
      {
        mode: "add",
        machines: [{
          id: "machine_import_clean",
          name: "Imported Runtime",
          ip: "192.0.2.80",
          port: 22,
          userName: "root",
          authType: "password",
          statusState: "online",
          online: true,
          lastCheckedAt: Date.now(),
          latencyMs: 12,
          cpu: 88,
          cpuCores: 16,
          memory: 71,
          disk: 62,
          disks: [{
            device: "/dev/sda1",
            mount: "/",
            percent: 62
          }],
          metricsVersion: 2,
          uptime: 99999,
          processCount: 321,
          system: "Stale Linux",
          kernel: "6.1-stale",
          refreshError: "old error",
          hostKeyFingerprint: `SHA256:${"A".repeat(43)}`,
          hostKeyAlgorithm: "ssh-ed25519",
          hostKeyVerifiedAt: Date.now(),
          rebootState: { status: "booted" },
          loginShell: "/bin/fish"
        }]
      }
    );
    const node = imported.data.list.find((item) => item.id === "machine_import_clean");
    assert.ok(node);
    assert.equal(node.statusState, "unchecked");
    assert.equal(node.online, false);
    assert.equal(node.lastCheckedAt, null);
    assert.equal(node.cpu, 0);
    assert.equal(node.cpuCores, 1);
    assert.equal(node.memory, 0);
    assert.equal(node.disk, 0);
    assert.deepEqual(node.disks, []);
    assert.equal(node.metricsVersion, 0);
    assert.equal(node.uptime, 0);
    assert.equal(node.processCount, 0);
    assert.equal(node.refreshError, "");
    assert.equal(node.hostKeyFingerprint, "");
    assert.equal(node.rebootState, undefined);
    assert.equal(node.loginShell, "");
  } finally {
    await ports.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
  }
});

test("closed local services ignore late async persistence and reboot records clear after boot", async () => {
  const closedDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-close-guard-"));
  let releaseRefresh;
  let refreshStartedResolve;
  const refreshStarted = new Promise((resolve) => {
    refreshStartedResolve = resolve;
  });
  const slowService = createLocalService({
    dataDir: closedDir,
    sshBackend: {
      async runCommand() {
        refreshStartedResolve?.();
        refreshStartedResolve = null;
        return new Promise((resolve) => {
          releaseRefresh = resolve;
        });
      }
    }
  });
  const slowPorts = await slowService.start(0);
  try {
    const added = await apiRequest(
      slowPorts.multiPort,
      slowPorts.accessToken,
      "/node/add",
      {
        name: "Slow Probe",
        ip: "192.0.2.90",
        port: 22,
        userName: "ops",
        authType: "password",
        authValue: "secret"
      }
    );
    const refreshRequest = apiRequest(
      slowPorts.multiPort,
      slowPorts.accessToken,
      "/node/refreshInfo",
      { ids: [added.data.id] }
    ).catch(() => null);
    await refreshStarted;
    await slowPorts.close();
    const dataFile = path.join(closedDir, "orbit-data.json");
    const sentinel = `${JSON.stringify({ marker: "closed-guard" }, null, 2)}\n`;
    fs.writeFileSync(dataFile, sentinel, "utf8");
    releaseRefresh({
      ok: true,
      exitCode: 0,
      stdout: "CPU=42\nMEM=50\nDISK=20\n",
      stderr: "",
      timedOut: false,
      durationMs: 2
    });
    await refreshRequest;
    await new Promise((resolve) => setTimeout(resolve, 40));
    assert.equal(fs.readFileSync(dataFile, "utf8"), sentinel);
  } finally {
    fs.rmSync(closedDir, { recursive: true, force: true });
  }

  const rebootDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-reboot-clear-"));
  let marker = "boot-marker-a";
  const rebootService = createLocalService({
    dataDir: rebootDir,
    sshBackend: {
      async readBootMarker() {
        return { ok: true, marker, error: "", timedOut: false, durationMs: 1 };
      },
      async scheduleReboot() {
        return {
          ok: true,
          error: "",
          timedOut: false,
          durationMs: 1,
          stdout: "scheduled",
          stderr: ""
        };
      }
    }
  });
  const rebootPorts = await rebootService.start(0);
  try {
    const added = await apiRequest(
      rebootPorts.multiPort,
      rebootPorts.accessToken,
      "/node/add",
      {
        name: "Reboot Node",
        ip: "192.0.2.91",
        port: 22,
        userName: "root",
        authType: "password",
        authValue: "secret"
      }
    );
    const requested = await apiRequest(
      rebootPorts.multiPort,
      rebootPorts.accessToken,
      "/node/reboot",
      { id: added.data.id, confirm: true }
    );
    assert.equal(requested.data.status, "reboot-requested");
    assert.ok(requested.data.deadline > requested.data.requestedAt);
    const pendingPersisted = JSON.parse(
      fs.readFileSync(path.join(rebootDir, "orbit-data.json"), "utf8")
    );
    const pendingMachine = pendingPersisted.machines.find(
      (item) => item.id === added.data.id
    );
    assert.equal(pendingMachine.rebootState.status, "reboot-requested");
    assert.equal(pendingMachine.rebootState.requestedAt, requested.data.requestedAt);
    assert.equal(pendingMachine.rebootState.deadline, requested.data.deadline);
    assert.match(
      pendingPersisted.reboots[added.data.id].markerBefore,
      /^boot-marker-/
    );
    marker = "boot-marker-b";
    const booted = await apiRequest(
      rebootPorts.multiPort,
      rebootPorts.accessToken,
      "/node/check-boot",
      { id: added.data.id }
    );
    assert.equal(booted.data.booted, true);
    const persisted = JSON.parse(
      fs.readFileSync(path.join(rebootDir, "orbit-data.json"), "utf8")
    );
    assert.equal(
      Object.prototype.hasOwnProperty.call(persisted.reboots || {}, added.data.id),
      false
    );
    const bootedMachine = persisted.machines.find(
      (item) => item.id === added.data.id
    );
    assert.equal(bootedMachine.rebootState.status, "booted");
    assert.equal(bootedMachine.rebootState.requestedAt, requested.data.requestedAt);
    assert.equal(bootedMachine.rebootState.deadline, requested.data.deadline);
    assert.ok(bootedMachine.rebootState.bootedAt >= requested.data.requestedAt);
    const afterCleanup = await apiRequest(
      rebootPorts.multiPort,
      rebootPorts.accessToken,
      "/node/check-boot",
      { id: added.data.id }
    );
    assert.equal(afterCleanup.data.booted, false);
    assert.equal(afterCleanup.data.status, "idle");
  } finally {
    await rebootPorts.close();
    fs.rmSync(rebootDir, { recursive: true, force: true });
  }
});

test("main process closes service gate before async manager shutdown", () => {
  const main = fs.readFileSync(
    path.join(__dirname, "..", "src", "main.cjs"),
    "utf8"
  );
  const stopBody = main.slice(
    main.indexOf("async function stopServiceInternal()"),
    main.indexOf("function trustedSender")
  );
  const gateIndex = stopBody.indexOf("serviceOpen = false");
  const closeExternalIndex = stopBody.indexOf("activeExternalBrowser.closeAll");
  assert.ok(gateIndex >= 0);
  assert.ok(closeExternalIndex > gateIndex);
  assert.match(main, /onMachineConnectionChanged: handleMachineConnectionChanged/);
  assert.match(main, /clearMachineData\(id\)/);
});

test("runtime managers stay closed after closeAll", () => {
  const tunnel = fs.readFileSync(
    path.join(__dirname, "..", "src", "tunnel-manager.cjs"),
    "utf8"
  );
  const serverBrowser = fs.readFileSync(
    path.join(__dirname, "..", "src", "server-browser.cjs"),
    "utf8"
  );
  const externalBrowser = fs.readFileSync(
    path.join(__dirname, "..", "src", "external-browser.cjs"),
    "utf8"
  );
  const terminalHost = fs.readFileSync(
    path.join(__dirname, "..", "src", "terminal-host.cjs"),
    "utf8"
  );
  assert.match(tunnel, /if \(closed\)[\s\S]*TUNNEL_MANAGER_CLOSED/);
  assert.match(tunnel, /async function closeAll\(\) \{\s*closed = true;/);
  assert.match(serverBrowser, /closed \|\| generation !== lifecycleGeneration/);
  assert.match(serverBrowser, /async function closeAll\(\) \{\s*closed = true;/);
  assert.match(serverBrowser, /async function clearMachineData/);
  assert.match(externalBrowser, /if \(closed\)[\s\S]*CHROME_ABORTED/);
  assert.match(externalBrowser, /async function closeAll\(\) \{\s*closed = true;/);
  assert.match(terminalHost, /pendingOpenGeneration \+= 1/);
  assert.match(terminalHost, /TERMINAL_CANCELLED/);
});
