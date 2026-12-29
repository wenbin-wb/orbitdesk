const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

let authToken = "";

async function request(port, route, body = {}, method = "POST", options = {}) {
  const headers = {
    "Content-Type": "application/json"
  };
  const token = options.token === undefined ? authToken : options.token;
  if (token) headers["X-Orbit-Token"] = token;
  if (options.origin) headers.Origin = options.origin;
  const response = await fetch(`http://127.0.0.1:${port}${route}`, {
    method,
    headers,
    body: method === "GET" ? undefined : JSON.stringify(body)
  });
  return response.json();
}

test("local service provides persistent offline CRUD and loopback endpoints", async (context) => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-test-"));
  const fakeSsh = {
    async testConnection(machine) {
      assert.equal(machine.ip, "192.0.2.10");
      return {
        ok: true,
        message: "连接测试成功",
        latencyMs: 12,
        timedOut: false,
        exitCode: 0
      };
    },
    async runCommand(machine, command) {
      return {
        ok: true,
        exitCode: 0,
        signal: null,
        stdout: `${command}:${machine.ip}`,
        stderr: "",
        stdoutTruncated: false,
        stderrTruncated: false,
        timedOut: false,
        durationMs: 5
      };
    },
    async runBatch(machines, command) {
      return machines.map((machine) => ({
        id: machine.id,
        machine,
        ok: true,
        exitCode: 0,
        stdout: `${command}:${machine.ip}`,
        stderr: "",
        timedOut: false,
        durationMs: 4
      }));
    },
    async createDirectory(machine, remotePath) {
      return {
        ok: true,
        path: remotePath,
        error: "",
        timedOut: false,
        durationMs: 2
      };
    },
    async renameRemotePath(machine, from, to) {
      return {
        ok: true,
        from,
        to,
        error: "",
        timedOut: false,
        durationMs: 2
      };
    },
    async deleteRemotePath(machine, remotePath) {
      return {
        ok: true,
        path: remotePath,
        error: "",
        timedOut: false,
        durationMs: 2
      };
    },
    async listDirectory(machine, remotePath) {
      return {
        ok: true,
        path: remotePath,
        entries: [
          {
            type: "file",
            size: 42,
            modified: "2026-12-25 20:00",
            name: "release.txt",
            path: `${remotePath}/release.txt`
          }
        ],
        raw: "",
        error: "",
        timedOut: false,
        durationMs: 3
      };
    },
    async readRemoteFile(machine, remotePath) {
      return {
        ok: true,
        remotePath,
        bytes: 12,
        binary: false,
        encoding: "utf8",
        content: "hello remote",
        error: "",
        timedOut: false,
        durationMs: 3
      };
    },
    async uploadFile(machine, localPath, remotePath) {
      return {
        ok: true,
        localPath,
        remotePath,
        bytes: 64,
        error: "",
        timedOut: false,
        durationMs: 4
      };
    },
    async downloadFile(machine, remotePath, localPath) {
      return {
        ok: true,
        remotePath,
        localPath,
        bytes: 64,
        error: "",
        timedOut: false,
        durationMs: 4
      };
    }
  };
  const service = createLocalService({
    dataDir: dataDirectory,
    sshBackend: fakeSsh,
    secretCodec: {
      encrypt(value) {
        return Buffer.from(`encrypted:${value}`, "utf8").toString("base64");
      },
      decrypt(value) {
        return Buffer.from(value, "base64").toString("utf8").replace(/^encrypted:/, "");
      }
    }
  });
  const ports = await service.start(0);
  authToken = ports.accessToken;

  context.after(async () => {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  });

  const health = await request(ports.gmPort, "/health", {}, "GET");
  assert.equal(health.ok, true);
  assert.equal(health.service, "orbitdesk-local");

  const domain = await request(ports.gmPort, "/api/v1/apiroute/domain", {}, "GET");
  assert.equal(domain.code, 200);
  assert.equal(domain.data.domain, `http://127.0.0.1:${ports.gmPort}`);

  const initialStatus = await request(ports.multiPort, "/data/status");
  assert.equal(initialStatus.data.encrypted, false);

  const setPassword = await request(ports.multiPort, "/data/setPassword", {
    password: "Test-password-123"
  });
  assert.equal(setPassword.code, 200);
  const lockedStatus = await request(ports.multiPort, "/data/status");
  assert.equal(lockedStatus.data.encrypted, true);
  const openWithWrongPassword = await request(ports.multiPort, "/data/open", {
    password: "wrong"
  });
  assert.equal(openWithWrongPassword.code, 401);
  const openWithPassword = await request(ports.multiPort, "/data/open", {
    password: "Test-password-123"
  });
  assert.equal(openWithPassword.code, 200);
  const removeWithWrongPassword = await request(ports.multiPort, "/data/removePassword", {
    password: "wrong"
  });
  assert.equal(removeWithWrongPassword.code, 401);
  const removePassword = await request(ports.multiPort, "/data/removePassword", {
    password: "Test-password-123"
  });
  assert.equal(removePassword.code, 200);

  const group = await request(ports.multiPort, "/group/add", { name: "测试分组" });
  assert.equal(group.code, 200);
  assert.equal(group.data.name, "测试分组");

  const groupList = await request(ports.multiPort, "/group/list");
  assert.equal(groupList.data.list.length, 1);

  const connectionTest = await request(ports.multiPort, "/node/test", {
    name: "Test",
    ip: "192.0.2.10",
    port: 22,
    userName: "root",
    authType: "pass",
    authValue: "not-persisted-secret"
  });
  assert.equal(connectionTest.data.ok, true);
  assert.equal(connectionTest.data.message, "连接测试成功");

  const addedMachine = await request(ports.multiPort, "/node/add", {
    name: "Test Server",
    ip: "192.0.2.10",
    port: 22,
    userName: "root",
    authType: "pass",
    authValue: "not-persisted-secret",
    groupId: group.data.id,
    desc: "自动化测试机器"
  });
  assert.equal(addedMachine.code, 200);
  assert.match(addedMachine.data.id, /^machine_/);
  assert.equal(addedMachine.data.statusState, "unchecked");
  assert.equal(addedMachine.data.lastCheckedAt, null);
  assert.equal(addedMachine.data.online, false);

  const machineList = await request(ports.multiPort, "/node/list", {
    pageNum: 1,
    pageSize: 20
  });
  assert.equal(machineList.data.total, 1);
  assert.equal(machineList.data.list[0].name, "Test Server");

  const persistedText = fs.readFileSync(
    path.join(dataDirectory, "orbit-data.json"),
    "utf8"
  );
  assert.equal(persistedText.includes("not-persisted-secret"), false);
  assert.equal(persistedText.includes('"authValue"'), false);
  assert.match(persistedText, /authValueEnc/);
  assert.equal(machineList.data.list[0].authValue, undefined);
  assert.equal(machineList.data.list[0].authValueEnc, undefined);
  assert.equal(machineList.data.list[0].hasCredential, true);

  const storedConnectionTest = await request(ports.multiPort, "/node/test", {
    id: addedMachine.data.id
  });
  assert.equal(storedConnectionTest.data.ok, true);
  assert.equal(storedConnectionTest.data.statusState, "online");
  assert.equal(storedConnectionTest.data.online, true);
  assert.equal(storedConnectionTest.data.latencyMs, 12);
  assert.ok(storedConnectionTest.data.lastCheckedAt > 0);
  const machineListAfterTest = await request(ports.multiPort, "/node/list", {
    pageNum: 1,
    pageSize: 20
  });
  assert.equal(machineListAfterTest.data.list[0].statusState, "online");
  assert.equal(machineListAfterTest.data.list[0].lastCheckedAt, storedConnectionTest.data.lastCheckedAt);

  const executed = await request(ports.multiPort, "/node/execute", {
    id: addedMachine.data.id,
    command: "printf ok"
  });
  assert.equal(executed.data.ok, true);
  assert.equal(executed.data.stdout, "printf ok:192.0.2.10");

  const remoteFiles = await request(ports.multiPort, "/node/files/list", {
    id: addedMachine.data.id,
    path: "/srv"
  });
  assert.equal(remoteFiles.data.entries[0].name, "release.txt");
  const remoteRead = await request(ports.multiPort, "/node/files/read", {
    id: addedMachine.data.id,
    path: "/srv/release.txt"
  });
  assert.equal(remoteRead.data.content, "hello remote");
  const madeDir = await request(ports.multiPort, "/node/files/mkdir", {
    id: addedMachine.data.id,
    path: "/srv/newdir"
  });
  assert.equal(madeDir.data.ok, true);
  assert.equal(madeDir.data.path, "/srv/newdir");
  const renamedFile = await request(ports.multiPort, "/node/files/rename", {
    id: addedMachine.data.id,
    from: "/srv/release.txt",
    newName: "renamed.txt"
  });
  assert.equal(renamedFile.data.ok, true);
  assert.equal(renamedFile.data.to, "/srv/renamed.txt");
  const deletedFile = await request(ports.multiPort, "/node/files/delete", {
    id: addedMachine.data.id,
    path: "/srv/renamed.txt"
  });
  assert.equal(deletedFile.data.ok, true);
  assert.equal(deletedFile.data.path, "/srv/renamed.txt");

  const exported = await request(ports.multiPort, "/node/export", {});
  assert.equal(exported.data.includesCredentials, false);
  assert.equal(exported.data.machines[0].authValue, undefined);
  const imported = await request(ports.multiPort, "/node/import", {
    version: exported.data.version,
    groups: exported.data.groups,
    machines: exported.data.machines,
    mode: "skip"
  });
  assert.equal(imported.data.added, 0);
  assert.equal(imported.data.skipped, 1);

  const overwritten = await request(ports.multiPort, "/node/import", {
    machines: [{
      id: addedMachine.data.id,
      name: "Test Server Updated",
      ip: "192.0.2.10",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "replacement-secret"
    }],
    mode: "overwrite"
  });
  assert.equal(overwritten.data.updated, 1);
  assert.equal(overwritten.data.added, 0);

  const batchAdded = await request(ports.multiPort, "/node/batch-add", {
    text: "BatchOne 192.0.2.11 2222 ops second-secret",
    mode: "add"
  });
  assert.equal(batchAdded.data.added, 1);
  const afterBatchList = await request(ports.multiPort, "/node/list", {
    pageNum: 1,
    pageSize: 20
  });
  assert.equal(afterBatchList.data.total, 2);
  assert.equal(afterBatchList.data.list.some((item) => item.name === "BatchOne"), true);

  const refreshBefore = await request(ports.multiPort, "/node/autoRefresh", {}, "GET");
  assert.equal(typeof refreshBefore.data.auto_refresh, "boolean");
  const refreshToggle = await request(
    ports.multiPort,
    "/node/autoRefresh/toggle",
    {}
  );
  assert.equal(refreshToggle.data.auto_refresh, !refreshBefore.data.auto_refresh);

  const command = await request(ports.multiPort, "/cmd/add", {
    name: "磁盘检查",
    type: "1",
    content: "df -h",
    intro: "查看磁盘占用",
    labels: []
  });
  assert.equal(command.code, 200);

  const commandList = await request(ports.multiPort, "/cmd/list", {
    page: 1,
    limit: 20
  });
  assert.equal(commandList.data.count, 1);
  assert.equal(commandList.data.data[0].content, "df -h");

  const tags = await request(ports.multiPort, "/tag/list", { keyword: "" });
  assert.ok(Array.isArray(tags.data));

  const providerOptions = await request(ports.gmPort, "/api/gmai/provider_options", {}, "GET");
  assert.ok(providerOptions.data.items.length >= 2);

  const addedProvider = await request(ports.gmPort, "/api/gmai/provider_add", {
    name: "Test Provider",
    provider: "openai",
    endpoint: "https://api.openai.com/v1",
    api_key: "sk-secret-test-key",
      models: [{ model_id: "gpt-4.1", model_name: "GPT-4.1", context_len: 128 }]
  });
  assert.equal(addedProvider.code, 200);
    assert.equal(addedProvider.data.api_key, undefined);
    assert.equal(addedProvider.data.has_api_key, true);
    const updatedProvider = await request(ports.gmPort, "/api/gmai/provider_update", {
      id: addedProvider.data.id,
      name: "Test Provider Renamed",
      models: [{ model_id: "gpt-4.1-mini", model_name: "GPT-4.1 mini", context_len: 256 }]
    });
    assert.equal(updatedProvider.code, 200);
    assert.equal(updatedProvider.data.models.length, 1);
    assert.equal(updatedProvider.data.models[0].model_id, "gpt-4.1-mini");
    assert.equal(updatedProvider.data.api_key, undefined);
    const providerList = await request(ports.gmPort, "/api/gmai/provider_list", {}, "GET");
    assert.equal(providerList.data.items[0].api_key, undefined);
    assert.equal(providerList.data.items[0].has_api_key, true);
  const protectedDataFile = fs.readFileSync(
    path.join(dataDirectory, "orbit-data.json"),
    "utf8"
  );
  assert.equal(protectedDataFile.includes("sk-secret-test-key"), false);
  assert.equal(protectedDataFile.includes("api_key_enc"), true);

  const settingsUpdate = await request(ports.gmPort, "/api/gmai/settings_update", {
    items: [{
      id: "type.global.agent.advanced",
      value: JSON.stringify({ thinking: false, temperature: 1 })
    }]
  });
  assert.equal(settingsUpdate.code, 200);

  const settingsOptions = await request(ports.gmPort, "/api/gmai/settings_options", {}, "GET");
  const advanced = settingsOptions.data.items.find(
    (item) => item.id === "type.global.agent.advanced"
  );
  assert.equal(advanced.value, JSON.stringify({ thinking: false, temperature: 1 }));

  const batchNodes = await request(ports.multiPort, "/batch_command/nodes", { keyword: "" });
  const availableBatchNodes = batchNodes.data.list
    .flatMap((entry) => Array.isArray(entry.nodes) ? entry.nodes : []);
  assert.equal(availableBatchNodes.length, 2);
  assert.equal(availableBatchNodes.some((node) => node.id === addedMachine.data.id), true);
  const executedTask = await request(
    ports.multiPort,
    "/batch_command/task_execute",
    {
      name: "巡检",
      ids: [addedMachine.data.id],
      type: "1",
      content: "uptime",
      timeout: 30
    }
  );
  assert.equal(executedTask.data.status, "running");
  assert.equal(executedTask.data.results.length, 1);
  let completedTask = executedTask.data;
  for (let attempt = 0; attempt < 30; attempt += 1) {
    await new Promise((resolve) => setTimeout(resolve, 20));
    const current = await request(
      ports.multiPort,
      `/batch_command/task_status/${executedTask.data.id}`,
      {},
      "GET"
    );
    completedTask = current.data;
    if (completedTask.status !== "running") break;
  }
  assert.equal(completedTask.status, "completed");
  assert.equal(completedTask.results[0].action, "completed");
  assert.equal(completedTask.completed_count, 1);
  assert.equal(completedTask.results[0].log, "uptime:192.0.2.10");
  const unconfirmedReboot = await request(ports.multiPort, "/node/reboot", {
    id: addedMachine.data.id
  });
  assert.equal(unconfirmedReboot.code, 400);
  assert.match(unconfirmedReboot.msg, /确认/);
  assert.equal(unconfirmedReboot.data, null);
  const unconfirmedShell = await request(ports.multiPort, "/node/loginShell/switch", {
    id: addedMachine.data.id
  });
  assert.equal(unconfirmedShell.code, 400);
  assert.match(unconfirmedShell.msg, /确认/);
  const taskDetails = await request(
    ports.multiPort,
    `/batch_command/task_status/${executedTask.data.id}`,
    {},
    "GET"
  );
  assert.equal(taskDetails.data.name, "巡检");
  assert.equal(taskDetails.data.results[0].id, addedMachine.data.id);
  const taskLog = await request(ports.multiPort, "/batch_command/get_log", {
    task_id: executedTask.data.id,
    server_id: addedMachine.data.id
  });
  assert.equal(typeof taskLog.data, "string");

  await new Promise((resolve, reject) => {
    const socket = new WebSocket(
      `ws://127.0.0.1:${ports.multiPort}/node/ws/refreshInfo?token=${encodeURIComponent(authToken)}`
    );
    const timer = setTimeout(() => reject(new Error("websocket timeout")), 3000);
    socket.addEventListener("open", () => {
      clearTimeout(timer);
      socket.close();
      resolve();
    });
    socket.addEventListener("error", () => {
      clearTimeout(timer);
      reject(new Error("websocket connection failed"));
    });
  });
});

test("default local key encrypts provider credentials across restart", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-key-"));
  const firstService = createLocalService({ dataDir: dataDirectory });
  const firstPorts = await firstService.start(0);
  authToken = firstPorts.accessToken;

  try {
    await request(firstPorts.gmPort, "/api/gmai/provider_add", {
      name: "Encrypted Provider",
      provider: "openai",
      endpoint: "https://api.openai.com/v1",
      api_key: "sk-local-encryption-check",
      models: []
    });

    const dataFile = path.join(dataDirectory, "orbit-data.json");
    const keyFile = path.join(dataDirectory, "orbit-secret.key");
    const persisted = fs.readFileSync(dataFile, "utf8");
    assert.equal(persisted.includes("sk-local-encryption-check"), false);
    assert.equal(persisted.includes("api_key_enc"), true);
    assert.equal(fs.statSync(dataFile).mode & 0o777, 0o600);
    assert.equal(fs.statSync(keyFile).mode & 0o777, 0o600);
  } finally {
    await firstPorts.close();
  }

  const secondService = createLocalService({ dataDir: dataDirectory });
  const secondPorts = await secondService.start(0);
  authToken = secondPorts.accessToken;
  try {
    const providers = await request(
      secondPorts.gmPort,
      "/api/gmai/provider_list",
      {},
      "GET"
    );
    assert.equal(providers.data.items.length, 1);
    assert.equal(
      providers.data.items[0].has_api_key,
      true
    );
    assert.equal(providers.data.items[0].api_key, undefined);
  } finally {
    await secondPorts.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});

test("batch stop aborts the running SSH batch and preserves stopped state", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-stop-"));
  let commandOptions = null;
  const fakeSsh = {
    async runBatch(machines, command, options) {
      commandOptions = options;
      await new Promise((resolve) => {
        options.signal.addEventListener("abort", resolve, { once: true });
      });
      return [{
        id: machines[0].id,
        ok: false,
        aborted: true,
        exitCode: null,
        stdout: "",
        stderr: "aborted",
        timedOut: false,
        durationMs: 12
      }];
    }
  };
  const service = createLocalService({ dataDir: dataDirectory, sshBackend: fakeSsh });
  const ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const machine = await request(ports.multiPort, "/node/add", {
      name: "Stop Server",
      ip: "192.0.2.50",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret"
    });
    const task = await request(ports.multiPort, "/batch_command/task_execute", {
      name: "可取消任务",
      ids: [machine.data.id],
      content: "sleep 100",
      timeout: 120
    });
    assert.equal(task.data.status, "running");
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.equal(commandOptions.signal.aborted, false);
    const stop = await request(ports.multiPort, "/batch_command/task_stop", {
      task_id: task.data.id
    });
    assert.equal(stop.data.status, "stopped");
    assert.equal(commandOptions.signal.aborted, true);
    await new Promise((resolve) => setTimeout(resolve, 40));
    const status = await request(
      ports.multiPort,
      `/batch_command/task_status/${task.data.id}`,
      {},
      "GET"
    );
    assert.equal(status.data.status, "stopped");
    assert.equal(status.data.results[0].action, "stopped");
    assert.equal(status.data.active, false);
  } finally {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});

test("refreshInfo collects telemetry, imports safely, and persists knowledge text", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-refresh-"));
  const documentPath = path.join(dataDirectory, "manual.md");
  fs.writeFileSync(documentPath, "OrbitDesk 夜间巡检手册：检查磁盘与 SSH 服务。\n");
  let refreshCalls = 0;
  const fakeSsh = {
    async runCommand(machine, command) {
      if (command.includes("KERNEL=")) {
        refreshCalls += 1;
        if (machine.name === "Offline Node") {
          return {
            ok: false,
            exitCode: 255,
            stdout: "",
            stderr: "connection refused",
            timedOut: false,
            durationMs: 10
          };
        }
        return {
          ok: true,
          exitCode: 0,
          stdout: [
            "OS=Linux",
            "KERNEL=6.8.0-test",
            "UPTIME=12345",
            "CORES=8",
            "MEM=61",
            "DISK=47",
            "PROCS=133",
            "CPU=22"
          ].join("\n"),
          stderr: "",
          timedOut: false,
          durationMs: 11
        };
      }
      return {
        ok: true,
        exitCode: 0,
        stdout: "ok",
        stderr: "",
        timedOut: false,
        durationMs: 4
      };
    }
  };
  const firstService = createLocalService({ dataDir: dataDirectory, sshBackend: fakeSsh });
  const firstPorts = await firstService.start(0);
  authToken = firstPorts.accessToken;
  let knowledgeId;
  try {
    const added = await request(firstPorts.multiPort, "/node/import", {
      groups: [{ id: "g1", name: "生产" }],
      machines: [
        {
          name: "Online Node",
          ip: "192.0.2.60",
          port: 22,
          userName: "ops",
          authType: "password",
          authValue: "secret-one",
          groupId: "g1"
        },
        {
          name: "Offline Node",
          ip: "192.0.2.61",
          port: 22,
          userName: "ops",
          authType: "password",
          authValue: "secret-two"
        }
      ]
    });
    assert.equal(added.data.added, 2);
    assert.equal(added.data.groups?.length, undefined);
    const beforeRefresh = await request(firstPorts.multiPort, "/node/list", {});
    assert.equal(beforeRefresh.data.list.every((item) => item.statusState === "unchecked"), true);
    assert.equal(beforeRefresh.data.list.every((item) => item.lastCheckedAt === null), true);
    const groups = await request(firstPorts.multiPort, "/group/list", {});
    assert.equal(groups.data.list.length, 1);
    const refreshed = await request(firstPorts.multiPort, "/node/refreshInfo", {});
    assert.equal(refreshed.data.updated, 1);
    assert.equal(refreshed.data.failed, 1);
    const online = refreshed.data.list.find((item) => item.name === "Online Node");
    assert.equal(online.online, true);
    assert.equal(online.statusState, "online");
    assert.ok(online.lastCheckedAt > 0);
    assert.equal(online.latencyMs, 11);
    assert.equal(online.system, "Linux 6.8.0-test");
    assert.equal(online.cpu, 22);
    assert.equal(online.cpuCores, 8);
    assert.equal(online.memory, 61);
    assert.equal(online.disk, 47);
    assert.equal(online.uptime, 12345);
    assert.equal(online.processCount, 133);
    const offline = refreshed.data.list.find((item) => item.name === "Offline Node");
    assert.equal(offline.online, false);
    assert.equal(offline.statusState, "offline");
    assert.ok(offline.lastCheckedAt > 0);
    assert.equal(offline.latencyMs, 10);
    assert.match(offline.refreshError, /connection refused/);
    assert.equal(refreshed.data.online, 1);
    assert.equal(refreshed.data.offline, 1);

    const knowledge = await request(firstPorts.gmPort, "/api/gmai/knowledge_add", {
      name: "巡检手册",
      filename: "manual.md",
      path: documentPath
    });
    assert.equal(knowledge.data.status, "ready");
    assert.equal(knowledge.data.has_text, true);
    assert.equal(knowledge.data.text, undefined);
    knowledgeId = knowledge.data.id;
    const unsupportedKnowledge = await request(firstPorts.gmPort, "/api/gmai/knowledge_add", {
      name: "暂不支持的文档",
      filename: "guide.zip",
      path: path.join(dataDirectory, "guide.zip")
    });
    assert.equal(unsupportedKnowledge.data.status, "unsupported");
    assert.equal(unsupportedKnowledge.data.parse_state, "unsupported");
    assert.equal(unsupportedKnowledge.data.has_text, false);
    const editedKnowledge = await request(firstPorts.gmPort, "/api/gmai/knowledge_remote_edit", {
      id: knowledgeId,
      name: "巡检手册（更新）",
      note: "已刷新",
      path: documentPath
    });
    assert.equal(editedKnowledge.data.status, "ready");
    assert.equal(editedKnowledge.data.parse_state, "done");
    assert.equal(editedKnowledge.data.has_text, true);
    const list = await request(firstPorts.gmPort, "/api/gmai/knowledge_list", {}, "GET");
    assert.equal(list.data.items[0].text, undefined);
    assert.equal(list.data.items[0].has_text, true);
  } finally {
    await firstPorts.close();
  }

  const secondService = createLocalService({
    dataDir: dataDirectory,
    sshBackend: fakeSsh
  });
  const secondPorts = await secondService.start(0);
  authToken = secondPorts.accessToken;
  try {
    const search = await request(secondPorts.gmPort, "/api/gmai/knowledge_search", {
      query: "夜间巡检 磁盘",
      limit: 5
    });
    assert.equal(search.data.results.length, 1);
    assert.equal(search.data.results[0].id, knowledgeId);
    assert.match(search.data.results[0].snippet, /巡检手册/);
    const persistedStatuses = await request(secondPorts.multiPort, "/node/list", {});
    assert.equal(
      persistedStatuses.data.list.find((item) => item.name === "Online Node").statusState,
      "online"
    );
    assert.equal(
      persistedStatuses.data.list.find((item) => item.name === "Offline Node").statusState,
      "offline"
    );
  } finally {
    await secondPorts.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});

test("legacy machines without probe timestamps stay unchecked after migration", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-legacy-status-"));
  const legacyData = {
    schema: 1,
    groups: [],
    machines: [
      {
        id: "machine_legacy",
        name: "Legacy Node",
        ip: "192.0.2.88",
        port: 22,
        userName: "root",
        user: "root",
        authType: "password",
        authValue: "legacy-secret",
        online: false,
        updatedAt: Date.now(),
        createdAt: Date.now() - 1000
      }
    ],
    commands: [],
    batchTasks: [],
    tunnels: [],
    providers: [],
    skills: [],
    knowledge: [],
    tools: [],
    settings: { autoRefresh: false }
  };
  fs.writeFileSync(
    path.join(dataDirectory, "orbit-data.json"),
    `${JSON.stringify(legacyData, null, 2)}\n`
  );
  const service = createLocalService({
    dataDir: dataDirectory,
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
  authToken = ports.accessToken;
  try {
    const listed = await request(ports.multiPort, "/node/list", {});
    assert.equal(listed.data.list.length, 1);
    assert.equal(listed.data.list[0].statusState, "unchecked");
    assert.equal(listed.data.list[0].online, false);
    assert.equal(listed.data.list[0].lastCheckedAt, null);
    const migratedRefresh = await request(ports.multiPort, "/node/autoRefresh", {}, "GET");
    assert.equal(migratedRefresh.data.auto_refresh, true);
    const disabledRefresh = await request(
      ports.multiPort,
      "/node/autoRefresh/toggle",
      {}
    );
    assert.equal(disabledRefresh.data.auto_refresh, false);
    const persistedSettings = JSON.parse(
      fs.readFileSync(path.join(dataDirectory, "orbit-data.json"), "utf8")
    ).settings;
    assert.equal(persistedSettings.autoRefresh, false);
    assert.equal(persistedSettings.autoRefreshConfigured, true);
  } finally {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});

test("machine status records failed tests and resets when connection settings change", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-status-transition-"));
  let testResult = {
    ok: false,
    message: "Permission denied",
    latencyMs: 24,
    timedOut: false,
    exitCode: 255
  };
  const service = createLocalService({
    dataDir: dataDirectory,
    sshBackend: {
      async testConnection() {
        return { ...testResult };
      },
      async runCommand() {
        return {
          ok: true,
          exitCode: 0,
          stdout: "",
          stderr: "",
          timedOut: false,
          durationMs: 2
        };
      }
    }
  });
  const ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const added = await request(ports.multiPort, "/node/add", {
      name: "Transition Node",
      ip: "192.0.2.91",
      port: 22,
      userName: "ops",
      authType: "password",
      authValue: "secret"
    });
    assert.equal(added.data.statusState, "unchecked");

    const failed = await request(ports.multiPort, "/node/test", {
      id: added.data.id
    });
    assert.equal(failed.data.ok, false);
    assert.equal(failed.data.statusState, "offline");
    assert.equal(failed.data.online, false);
    assert.match(failed.data.refreshError, /Permission denied/);
    assert.equal(failed.data.latencyMs, 24);

    const renamed = await request(ports.multiPort, "/node/edit", {
      id: added.data.id,
      name: "Renamed Node",
      ip: "192.0.2.91",
      port: 22,
      userName: "ops",
      authType: "password"
    });
    assert.equal(renamed.data.statusState, "offline");

    testResult = {
      ok: true,
      message: "连接测试成功",
      latencyMs: 9,
      timedOut: false,
      exitCode: 0
    };
    const passed = await request(ports.multiPort, "/node/test", {
      id: added.data.id
    });
    assert.equal(passed.data.statusState, "online");
    assert.equal(passed.data.online, true);
    assert.equal(passed.data.refreshError, "");

    const moved = await request(ports.multiPort, "/node/edit", {
      id: added.data.id,
      name: "Renamed Node",
      ip: "192.0.2.91",
      port: 2222,
      userName: "ops",
      authType: "password"
    });
    assert.equal(moved.data.statusState, "unchecked");
    assert.equal(moved.data.online, false);
    assert.equal(moved.data.lastCheckedAt, null);
    assert.equal(moved.data.refreshError, "");
  } finally {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});

test("script tasks reject unknown languages and recover interrupted tasks on restart", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-script-"));
  const observed = [];
  const fakeSsh = {
    async runScript(machine, language, script, options) {
      observed.push({ machine, language, script, options });
      assert.equal(options.remoteCommand.includes(script), false);
      assert.match(options.remoteCommand, /exec python3 -$/);
      return {
        ok: true,
        exitCode: 0,
        stdout: `executed:${language}`,
        stderr: "",
        timedOut: false,
        durationMs: 7
      };
    },
    async runCommand(machine, command) {
      return {
        ok: true,
        exitCode: 0,
        stdout: command,
        stderr: "",
        timedOut: false,
        durationMs: 4
      };
    }
  };
  const firstService = createLocalService({ dataDir: dataDirectory, sshBackend: fakeSsh });
  const firstPorts = await firstService.start(0);
  authToken = firstPorts.accessToken;
  let machineId;
  try {
    const machine = await request(firstPorts.multiPort, "/node/add", {
      name: "Script Node",
      ip: "192.0.2.70",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret"
    });
    machineId = machine.data.id;
    const invalid = await request(firstPorts.multiPort, "/batch_command/task_execute", {
      name: "未知脚本",
      ids: [machineId],
      type: "script",
      language: "ruby",
      content: "puts 1"
    });
    assert.equal(invalid.code, 400);
    assert.match(invalid.msg, /不支持的脚本语言/);
    const empty = await request(firstPorts.multiPort, "/batch_command/task_execute", {
      name: "空脚本",
      ids: [machineId],
      type: "script",
      language: "python",
      content: "   "
    });
    assert.equal(empty.code, 400);
    const overlongCommand = await request(firstPorts.multiPort, "/batch_command/task_execute", {
      name: "超长命令",
      ids: [machineId],
      type: "command",
      content: "x".repeat(120 * 1024 + 1)
    });
    assert.equal(overlongCommand.code, 400);
    assert.match(overlongCommand.msg, /120 KiB/);
    const scriptTask = await request(firstPorts.multiPort, "/batch_command/task_execute", {
      name: "Python 脚本",
      ids: [machineId],
      type: "script",
      language: "python",
      content: "print('来自脚本的值')\n",
      timeout: 30
    });
    assert.equal(scriptTask.code, 200);
    assert.equal(scriptTask.data.type, "script");
    assert.equal(scriptTask.data.language, "python");
    let current = scriptTask.data;
    for (let attempt = 0; attempt < 50; attempt += 1) {
      await new Promise((resolve) => setTimeout(resolve, 10));
      current = (await request(
        firstPorts.multiPort,
        `/batch_command/task_status/${scriptTask.data.id}`,
        {},
        "GET"
      )).data;
      if (current.status !== "running") break;
    }
    assert.equal(current.status, "completed");
    assert.equal(current.results[0].log, "executed:python");
    assert.equal(observed.length, 1);
    assert.equal(observed[0].machine.id, machineId);
    assert.equal(observed[0].script, "print('来自脚本的值')\n");
    const commandTask = await request(firstPorts.multiPort, "/batch_command/task_execute", {
      name: "普通命令",
      ids: [machineId],
      type: "command",
      content: "printf direct",
      timeout: 30
    });
    assert.equal(commandTask.data.type, "command");
    for (let attempt = 0; attempt < 50; attempt += 1) {
      await new Promise((resolve) => setTimeout(resolve, 10));
      const state = (await request(
        firstPorts.multiPort,
        `/batch_command/task_status/${commandTask.data.id}`,
        {},
        "GET"
      )).data;
      if (state.status !== "running") break;
    }
  } finally {
    await firstPorts.close();
  }

  const persistedFile = path.join(dataDirectory, "orbit-data.json");
  const persisted = JSON.parse(fs.readFileSync(persistedFile, "utf8"));
  persisted.batchTasks.unshift({
    id: "task_interrupted",
    name: "中断前任务",
    type: "command",
    status: "running",
    active: true,
    completed_count: 1,
    stopped_count: 0,
    failed_count: 0,
    results: [
      { id: machineId, action: "completed", error: "", log: "done" },
      { id: "offline-id", action: "running", error: "", log: "" },
      { id: "pending-id", action: "pending", error: "", log: "" }
    ]
  });
  persisted.batchTasks.unshift({
    id: "task_queued",
    name: "排队中任务",
    type: "command",
    status: "queued",
    active: true,
    completed_count: 0,
    stopped_count: 0,
    failed_count: 0,
    results: [
      { id: machineId, action: "queued", error: "", log: "" }
    ]
  });
  fs.writeFileSync(persistedFile, `${JSON.stringify(persisted, null, 2)}\n`);
  const secondService = createLocalService({ dataDir: dataDirectory, sshBackend: fakeSsh });
  const secondPorts = await secondService.start(0);
  authToken = secondPorts.accessToken;
  try {
    const recovered = await request(
      secondPorts.multiPort,
      "/batch_command/task_status/task_interrupted",
      {},
      "GET"
    );
    assert.equal(recovered.data.status, "stopped");
    assert.equal(recovered.data.result, "stopped");
    assert.equal(recovered.data.active, false);
    assert.equal(recovered.data.interrupted, true);
    assert.equal(recovered.data.completed_count, 1);
    assert.equal(recovered.data.stopped_count, 2);
    assert.equal(recovered.data.results[1].action, "stopped");
    assert.equal(recovered.data.results[2].action, "stopped");
    assert.match(recovered.data.results[1].error, /应用已重启/);
    const disk = JSON.parse(fs.readFileSync(persistedFile, "utf8"));
    const stored = disk.batchTasks.find((task) => task.id === "task_interrupted");
    assert.equal(stored.status, "stopped");
    assert.equal(stored.active, false);
    const queued = await request(
      secondPorts.multiPort,
      "/batch_command/task_status/task_queued",
      {},
      "GET"
    );
    assert.equal(queued.data.status, "stopped");
    assert.equal(queued.data.results[0].action, "stopped");
    assert.equal(queued.data.stopped_count, 1);
    assert.match(queued.data.results[0].error, /应用已重启/);
  } finally {
    await secondPorts.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});

test("script batch tasks enforce bounded concurrency", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-concurrency-"));
  let active = 0;
  let peak = 0;
  const fakeSsh = {
    async runScript(machine, language) {
      active += 1;
      peak = Math.max(peak, active);
      await new Promise((resolve) => setTimeout(resolve, 25));
      active -= 1;
      return {
        ok: true,
        exitCode: 0,
        stdout: language,
        stderr: "",
        timedOut: false,
        durationMs: 25
      };
    },
    async runCommand() {
      return {
        ok: true,
        exitCode: 0,
        stdout: "ok",
        stderr: "",
        timedOut: false,
        durationMs: 5
      };
    }
  };
  const service = createLocalService({ dataDir: dataDirectory, sshBackend: fakeSsh });
  const ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const ids = [];
    for (let index = 0; index < 5; index += 1) {
      const machine = await request(ports.multiPort, "/node/add", {
        name: `Batch Node ${index}`,
        ip: `192.0.2.${100 + index}`,
        port: 22,
        userName: "root",
        authType: "password",
        authValue: "secret"
      });
      ids.push(machine.data.id);
    }
    const invalid = await request(ports.multiPort, "/batch_command/task_execute", {
      name: "Invalid concurrency",
      ids,
      type: "script",
      language: "shell",
      content: "echo ok",
      concurrency: 0
    });
    assert.equal(invalid.code, 400);
    assert.match(invalid.msg, /并发数/);
    const task = await request(ports.multiPort, "/batch_command/task_execute", {
      name: "Bounded script",
      ids,
      type: "script",
      language: "shell",
      content: "echo ok",
      concurrency: 2
    });
    assert.equal(task.code, 200);
    assert.equal(task.data.concurrency, 2);
    let status;
    for (let attempt = 0; attempt < 80; attempt += 1) {
      await new Promise((resolve) => setTimeout(resolve, 12));
      status = await request(
        ports.multiPort,
        `/batch_command/task_status/${task.data.id}`,
        {},
        "GET"
      );
      if (status.data.status !== "running") break;
    }
    assert.equal(status.data.status, "completed");
    assert.equal(status.data.results.length, 5);
    assert.equal(peak, 2);
  } finally {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});
