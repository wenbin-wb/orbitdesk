const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const {
  createAiBackend,
  AGENT_TOOL_CATALOG,
  normalizeToolPolicy,
  buildAgentToolSchema,
  decorateToolCalls
} = require("../src/ai-backend.cjs");
const {
  createLocalService,
  REFRESH_INFO_COMMAND
} = require("../src/local-service.cjs");

async function api(port, token, route, body = {}, options = {}) {
  const method = options.method || "POST";
  const response = await fetch(`http://127.0.0.1:${port}${route}`, {
    method,
    headers: {
      "Content-Type": "application/json",
      "X-Orbit-Token": token
    },
    ...(method === "GET"
      ? {}
      : { body: options.rawBody !== undefined ? options.rawBody : JSON.stringify(body) })
  });
  return {
    status: response.status,
    ...(await response.json())
  };
}

async function startService(context, options = {}) {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-agent-tools-"));
  const service = createLocalService({ dataDir, ...options });
  const ports = await service.start(0);
  context.after(async () => {
    await ports.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
  });
  return { service, ports, token: ports.accessToken, dataDir };
}

async function addProvider(port, token, apiKey = "provider-secret-key") {
  const result = await api(port, token, "/api/gmai/provider_add", {
    name: "Test Provider",
    provider: "openai",
    endpoint: "http://127.0.0.1:9/v1",
    api_key: apiKey,
    enable: 1,
    models: [{ model_id: "test-model", name: "Test Model" }]
  });
  assert.equal(result.code, 200);
  return result.data.id;
}

async function addMachine(port, token, authValue = "machine-super-secret") {
  const result = await api(port, token, "/node/add", {
    name: "Tool Node",
    ip: "192.0.2.30",
    port: 22,
    userName: "ops",
    authType: "password",
    authValue
  });
  assert.equal(result.code, 200);
  return result.data.id;
}

async function setPolicy(port, token, key, value) {
  const result = await api(port, token, "/api/gmai/tool_update", { key, value });
  assert.equal(result.code, 200);
  return result;
}

function okCommand(stdout = "", extra = {}) {
  return {
    ok: true,
    exitCode: 0,
    signal: null,
    stdout,
    stderr: "",
    timedOut: false,
    durationMs: 4,
    ...extra
  };
}

test("agent tool registry normalizes policies and decorates unknown tools", async (context) => {
  assert.equal(normalizeToolPolicy(0), "ask");
  assert.equal(normalizeToolPolicy("0"), "ask");
  assert.equal(normalizeToolPolicy(1), "auto");
  assert.equal(normalizeToolPolicy("1"), "auto");
  assert.equal(normalizeToolPolicy("silent"), "auto");
  assert.equal(normalizeToolPolicy(2), "excluded");
  assert.equal(normalizeToolPolicy("2"), "excluded");
  assert.equal(normalizeToolPolicy("disabled"), "excluded");
  assert.equal(normalizeToolPolicy("prohibit"), "excluded");
  assert.equal(normalizeToolPolicy("unknown"), "ask");
  const catalogKeys = AGENT_TOOL_CATALOG.map((item) => item.key);
  for (const key of [
    "system_info",
    "process_list",
    "file_read",
    "file_write",
    "terminal_execute",
    "network_diagnose",
    "service_manage",
    "log_search",
    "knowledge_search",
    "command_history",
    "skill_execute"
  ]) {
    assert.equal(catalogKeys.includes(key), true);
  }
  assert.equal(buildAgentToolSchema("skill_execute"), null);
  assert.equal(buildAgentToolSchema("file_read").function.parameters.required[0], "path");
  const decorated = decorateToolCalls([
    { id: "a", type: "function", function: { name: "file_read", arguments: "{}" } },
    { id: "b", type: "function", function: { name: "unknown_tool", arguments: "{}" } }
  ]);
  assert.deepEqual(
    {
      id: decorated[0].id,
      type: decorated[0].type,
      function: decorated[0].function,
      policy: decorated[0].policy,
      policyLabel: decorated[0].policyLabel,
      supported: decorated[0].supported,
      requiresMachine: decorated[0].requiresMachine,
      risk: decorated[0].risk
    },
    {
      id: "a",
      type: "function",
      function: { name: "file_read", arguments: "{}" },
      policy: "ask",
      policyLabel: "始终询问",
      supported: true,
      requiresMachine: true,
      risk: "medium"
    }
  );
  assert.equal(decorated[1].policy, "excluded");
  assert.equal(decorated[1].policyLabel, "禁止执行");
  assert.equal(decorated[1].supported, false);
  assert.equal(decorated[1].requiresMachine, false);
  assert.equal(decorated[1].risk, "high");

  const { ports, token } = await startService(context);
  const listed = await api(
    ports.multiPort,
    token,
    "/api/gmai/agent_tools",
    {},
    { method: "GET" }
  );
  assert.equal(listed.code, 200);
  const items = listed.data.items;
  assert.equal(items.length, 11);
  for (const item of items) {
    assert.equal(typeof item.key, "string");
    assert.equal(typeof item.label, "string");
    assert.equal(typeof item.description, "string");
    assert.equal(["ask", "auto", "excluded"].includes(item.policy), true);
    assert.equal(typeof item.requiresMachine, "boolean");
    assert.equal(typeof item.supported, "boolean");
    assert.equal(typeof item.risk, "string");
  }
  const byKey = Object.fromEntries(items.map((item) => [item.key, item]));
  assert.equal(byKey.file_write.risk, "high");
  assert.equal(byKey.terminal_execute.risk, "high");
  assert.equal(byKey.knowledge_search.requiresMachine, false);
  assert.equal(byKey.command_history.requiresMachine, false);
  assert.equal(byKey.skill_execute.supported, false);
  assert.equal(byKey.file_read.policy, "ask");

  await setPolicy(ports.multiPort, token, "file_read", 1);
  await setPolicy(ports.multiPort, token, "process_list", "2");
  await setPolicy(ports.multiPort, token, "system_info", "auto");
  const updated = await api(
    ports.multiPort,
    token,
    "/api/gmai/agent_tools",
    {},
    { method: "GET" }
  );
  const updatedByKey = Object.fromEntries(
    updated.data.items.map((item) => [item.key, item])
  );
  assert.equal(updatedByKey.file_read.policy, "auto");
  assert.equal(updatedByKey.process_list.policy, "excluded");
  assert.equal(updatedByKey.system_info.policy, "auto");
  await setPolicy(ports.multiPort, token, "file_read", 0);
  const reset = await api(
    ports.multiPort,
    token,
    "/api/gmai/agent_tools",
    {},
    { method: "GET" }
  );
  assert.equal(
    reset.data.items.find((item) => item.key === "file_read").policy,
    "ask"
  );
});

test("chat builds policy-filtered tools and decorates non-stream tool calls", async (context) => {
  const chatCalls = [];
  const aiBackend = {
    async chat(provider, messages, options) {
      chatCalls.push({ provider, messages, options });
      return {
        content: "chat result",
        reasoning: "",
        usage: {},
        model: "test-model",
        finishReason: "tool_calls",
        toolCalls: [
          {
            id: "call_file",
            type: "function",
            function: { name: "file_read", arguments: '{"path":"/etc/hosts"}' }
          },
          {
            id: "call_unknown",
            type: "function",
            function: { name: "mystery_tool", arguments: "{}" }
          }
        ]
      };
    },
    async searchKnowledge() {
      return { results: [], skipped: [] };
    }
  };
  const { ports, token } = await startService(context, { aiBackend });
  const providerId = await addProvider(ports.multiPort, token);
  const machineId = await addMachine(ports.multiPort, token);
  await setPolicy(ports.multiPort, token, "file_write", 2);
  await setPolicy(ports.multiPort, token, "knowledge_search", 2);
  await setPolicy(ports.multiPort, token, "skill_execute", 1);
  await setPolicy(ports.multiPort, token, "file_read", 1);

  const withMachine = await api(ports.multiPort, token, "/api/gmai/chat", {
    provider_id: providerId,
    model: "test-model",
    machine_id: machineId,
    messages: [{ role: "user", content: "read hosts" }]
  });
  assert.equal(withMachine.code, 200);
  assert.equal(withMachine.data.toolCalls.length, 2);
  const knownCall = withMachine.data.toolCalls[0];
  assert.equal(knownCall.id, "call_file");
  assert.equal(knownCall.type, "function");
  assert.equal(knownCall.function.name, "file_read");
  assert.equal(knownCall.function.arguments, '{"path":"/etc/hosts"}');
  assert.equal(knownCall.policy, "auto");
  assert.equal(knownCall.policyLabel, "静默执行");
  assert.equal(knownCall.supported, true);
  assert.equal(knownCall.requiresMachine, true);
  assert.equal(knownCall.risk, "medium");
  const unknownCall = withMachine.data.toolCalls[1];
  assert.equal(unknownCall.id, "call_unknown");
  assert.equal(unknownCall.policy, "excluded");
  assert.equal(unknownCall.supported, false);
  assert.equal(unknownCall.risk, "high");

  const toolNames = chatCalls[0].options.tools.map((tool) => tool.function.name);
  assert.equal(toolNames.includes("file_read"), true);
  assert.equal(toolNames.includes("system_info"), true);
  assert.equal(toolNames.includes("command_history"), true);
  assert.equal(toolNames.includes("file_write"), false);
  assert.equal(toolNames.includes("knowledge_search"), false);
  assert.equal(toolNames.includes("skill_execute"), false);
  for (const tool of chatCalls[0].options.tools) {
    assert.equal(tool.type, "function");
    assert.equal(typeof tool.function.description, "string");
    assert.equal(tool.function.parameters.type, "object");
  }

  const withoutMachine = await api(ports.multiPort, token, "/api/gmai/chat", {
    provider_id: providerId,
    model: "test-model",
    messages: [{ role: "user", content: "history" }]
  });
  assert.equal(withoutMachine.code, 200);
  assert.deepEqual(
    chatCalls[1].options.tools.map((tool) => tool.function.name),
    ["command_history"]
  );

  const invalidMachine = await api(ports.multiPort, token, "/api/gmai/chat", {
    provider_id: providerId,
    model: "test-model",
    machine_id: "missing-node",
    messages: [{ role: "user", content: "invalid machine" }]
  });
  assert.equal(invalidMachine.code, 200);
  assert.deepEqual(
    chatCalls[2].options.tools.map((tool) => tool.function.name),
    ["command_history"]
  );

  for (const definition of AGENT_TOOL_CATALOG) {
    await setPolicy(ports.multiPort, token, definition.key, 2);
  }
  const noTools = await api(ports.multiPort, token, "/api/gmai/chat", {
    provider_id: providerId,
    model: "test-model",
    machine_id: machineId,
    messages: [{ role: "user", content: "no tools" }]
  });
  assert.equal(noTools.code, 200);
  assert.deepEqual(chatCalls.at(-1).options.tools, []);
});

test("tool_call enforces policy, approval, machine, argument and size gates", async (context) => {
  let sshCalls = 0;
  const sshBackend = {
    async runCommand() {
      sshCalls += 1;
      return okCommand("should not run");
    }
  };
  const { ports, token } = await startService(context, { sshBackend });
  const machineId = await addMachine(ports.multiPort, token, "secret-password-value");
  await setPolicy(ports.multiPort, token, "file_write", 2);
  await setPolicy(ports.multiPort, token, "skill_execute", 1);
  await setPolicy(ports.multiPort, token, "system_info", 1);
  await setPolicy(ports.multiPort, token, "terminal_execute", 1);
  await setPolicy(ports.multiPort, token, "process_list", 1);
  await setPolicy(ports.multiPort, token, "network_diagnose", 1);

  const unknown = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "not_a_tool",
    arguments: {}
  });
  assert.equal(unknown.code, 400);
  assert.equal(unknown.data.code, "UNKNOWN_TOOL");
  assert.equal(typeof unknown.data.message, "string");

  const unsupported = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "skill_execute",
    arguments: {},
    approved: true
  });
  assert.equal(unsupported.code, 400);
  assert.equal(unsupported.data.code, "UNSUPPORTED_TOOL");

  const excluded = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "file_write",
    arguments: { path: "/tmp/a", content: "x" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(excluded.code, 403);
  assert.equal(excluded.data.code, "TOOL_EXCLUDED");

  const approval = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "file_read",
    arguments: { path: "/tmp/a" },
    machine_id: machineId
  });
  assert.equal(approval.code, 409);
  assert.equal(approval.data.requiresApproval, true);
  assert.equal(approval.requiresApproval, true);
  assert.equal(approval.data.policy, "ask");

  const machineMissing = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "system_info",
    arguments: {}
  });
  assert.equal(machineMissing.code, 400);
  assert.equal(machineMissing.data.code, "MACHINE_REQUIRED");
  const machineNotFound = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "system_info",
    arguments: {},
    machine_id: "missing-machine"
  });
  assert.equal(machineNotFound.code, 404);
  assert.equal(machineNotFound.data.code, "MACHINE_NOT_FOUND");

  const invalidArguments = [
    { tool_key: "system_info" },
    { tool_key: "system_info", arguments: null },
    { tool_key: "system_info", arguments: [] },
    { tool_key: "system_info", arguments: { extra: true } },
    { tool_key: "process_list", arguments: { filter: 42 } },
    { tool_key: "process_list", arguments: { filter: "x".repeat(70000) } },
    { tool_key: "network_diagnose", arguments: { host: "bad host" } },
    { tool_key: "network_diagnose", arguments: { host: "example.com", port: 0 } },
    { tool_key: "network_diagnose", arguments: { host: "example.com", port: 70000 } },
    { tool_key: "file_read", arguments: { path: "relative.txt" }, approved: true },
    { tool_key: "file_read", arguments: { path: "/a", extra: 1 }, approved: true },
    { tool_key: "file_read", arguments: { path: "/a", max_bytes: 0 }, approved: true },
    { tool_key: "file_read", arguments: { path: "/a", max_bytes: 524289 }, approved: true },
    { tool_key: "terminal_execute", arguments: { command: "vim /tmp/a" } },
    { tool_key: "terminal_execute", arguments: { command: "tail -f /var/log/syslog" } },
    { tool_key: "terminal_execute", arguments: { command: "while true; do sleep 1; done" } },
    { tool_key: "terminal_execute", arguments: { command: "sleep 500" } },
    { tool_key: "terminal_execute", arguments: { command: "echo ok", timeout_seconds: 121 } },
    { tool_key: "terminal_execute", arguments: { command: "echo ok", sudo: true } }
  ];
  for (const payload of invalidArguments) {
    const response = await api(ports.multiPort, token, "/api/gmai/tool_call", {
      machine_id: machineId,
      ...payload
    });
    assert.equal(
      response.code >= 400 && response.code < 500,
      true,
      `${JSON.stringify(payload)} -> ${JSON.stringify(response)}`
    );
  }

  const dangerousRaw = JSON.stringify({
    tool_key: "system_info",
    arguments: {},
    machine_id: machineId
  }).replace('"arguments":{}', '"arguments":{"__proto__":{"polluted":true}}');
  const dangerous = await api(
    ports.multiPort,
    token,
    "/api/gmai/tool_call",
    {},
    { rawBody: dangerousRaw }
  );
  assert.equal(dangerous.code, 400);
  assert.equal(dangerous.data.code, "INVALID_ARGUMENTS");
  assert.equal(sshCalls, 0);
});

test("tool_call executes system, process, network, service, log and terminal tools safely", async (context) => {
  const calls = [];
  const secret = "machine-super-secret";
  const sshBackend = {
    async runCommand(machine, command, options) {
      calls.push({ machine, command, options });
      if (command === REFRESH_INFO_COMMAND) {
        return okCommand([
          "OS=Linux",
          "KERNEL=6.8-test",
          "UPTIME=1234",
          "CORES=4",
          "MEM=37",
          "DISK=48",
          "PROCS=12",
          "CPU=11",
          "DISK_ITEM=/dev/sda1|1000|480|520|48|/"
        ].join("\n"));
      }
      if (command.includes("ps -eo")) {
        return okCommand([
          "101 1 root S 0.5 1.2 1024 00:01 /usr/sbin/nginx -g daemon off;",
          "202 1 app S 1.0 2.0 2048 00:02 node server.js",
          "303 1 root S 0.0 0.1 512 00:03 /usr/bin/nginx-helper"
        ].join("\n"));
      }
      if (command.includes("__OD_TEST_HOST__")) {
        return okCommand([
          "__OD_TEST_HOST__",
          "example.com",
          "__OD_TEST_DNS__",
          "93.184.216.34",
          "__OD_TEST_PING__",
          "ok",
          "__OD_TEST_TCP__",
          "ok"
        ].join("\n"));
      }
      if (command.includes("__OD_SYSTEMD__")) {
        return okCommand([
          "__OD_SYSTEMD__",
          "available",
          "__OD_FAILED__",
          "",
          "__OD_RUNNING__",
          "nginx.service loaded active running Web Server",
          "__OD_DOCKER__",
          "abc123def456\tweb\tnginx:latest\tUp 1 hour\t0.0.0.0:80->80/tcp"
        ].join("\n"));
      }
      if (command.startsWith("out=$(journalctl")) {
        return okCommand(
          Array.from({ length: 205 }, (_, index) => `log line ${index}`)
            .concat([`password=top-secret ${secret}`])
            .join("\n")
        );
      }
      if (command === "printf terminal-ok") {
        return okCommand("terminal-ok\n", { durationMs: 9 });
      }
      if (command === "printf leak-secret") {
        return {
          ok: false,
          exitCode: 1,
          signal: null,
          stdout: "",
          stderr: `failed ${secret} token=abc123`,
          timedOut: false,
          durationMs: 7
        };
      }
      if (command === "slow-command") {
        return {
          ok: false,
          exitCode: null,
          signal: null,
          stdout: "",
          stderr: "",
          timedOut: true,
          durationMs: 120000
        };
      }
      return okCommand("");
    }
  };
  const { ports, token } = await startService(context, { sshBackend });
  const machineId = await addMachine(ports.multiPort, token, secret);
  await setPolicy(ports.multiPort, token, "system_info", 1);

  const systemInfo = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "system_info",
    arguments: {},
    machine_id: machineId
  });
  assert.equal(systemInfo.code, 200);
  assert.equal(systemInfo.data.ok, true);
  assert.equal(systemInfo.data.toolKey, "system_info");
  assert.equal(systemInfo.data.policy, "auto");
  assert.match(systemInfo.data.content, /Linux 6\.8-test/);
  assert.match(systemInfo.data.content, /CPU: 11%/);
  assert.equal(systemInfo.data.data.machine.id, machineId);
  assert.equal(typeof systemInfo.data.durationMs, "number");
  assert.equal(systemInfo.data.truncated, false);
  assert.equal(JSON.stringify(systemInfo).includes(secret), false);
  assert.equal(calls[0].command, REFRESH_INFO_COMMAND);
  assert.equal(calls[0].options.timeoutMs, 15000);
  assert.equal(calls[0].options.maxOutputBytes <= 64 * 1024, true);

  const processList = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "process_list",
    arguments: { filter: "nginx" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(processList.data.ok, true);
  assert.equal(processList.data.data.totalMatched, 2);
  assert.equal(processList.data.data.processes.length, 2);
  assert.equal(calls[1].command.includes("nginx"), false);
  assert.match(calls[1].command, /^LC_ALL=C ps -eo /);
  assert.equal(calls[1].options.timeoutMs, 10000);

  const network = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "network_diagnose",
    arguments: { host: "example.com", port: 443 },
    machine_id: machineId,
    approved: true
  });
  assert.equal(network.data.ok, true);
  assert.equal(network.data.data.reachable, true);
  assert.equal(network.data.data.tcp, true);
  assert.match(calls[2].command, /example\.com/);
  assert.match(calls[2].command, /443/);

  const services = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "service_manage",
    arguments: { scope: "docker" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(services.data.ok, true);
  assert.equal(services.data.data.scope, "docker");
  assert.equal(services.data.data.docker.containers[0].name, "web");
  assert.match(services.data.content, /Docker: 可用/);
  assert.equal(calls[3].command, require("../src/remote-system.cjs").buildServicesCommand());

  const logs = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "log_search",
    arguments: { scope: "system" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(logs.data.ok, true);
  assert.equal(logs.data.data.lines.length, 200);
  assert.equal(logs.data.data.totalLines, 206);
  assert.equal(logs.data.data.truncated, true);
  assert.equal(logs.data.truncated, true);
  assert.equal(JSON.stringify(logs).includes(secret), false);
  assert.equal(JSON.stringify(logs).includes("top-secret"), false);
  assert.equal(JSON.stringify(logs).includes("abc123"), false);
  assert.equal(logs.data.content.length <= 64 * 1024, true);

  const terminal = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "terminal_execute",
    arguments: { command: "printf terminal-ok", timeout_seconds: 5 },
    machine_id: machineId,
    approved: true
  });
  assert.equal(terminal.data.ok, true);
  assert.match(terminal.data.content, /terminal-ok/);
  assert.equal(terminal.data.data.exitCode, 0);
  assert.equal(terminal.data.data.timeoutSeconds, 5);
  const terminalCall = calls.at(-1);
  assert.equal(terminalCall.command, "printf terminal-ok");
  assert.equal(terminalCall.options.timeoutMs, 5000);
  assert.equal(terminalCall.options.maxOutputBytes, 64 * 1024);

  const timedOut = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "terminal_execute",
    arguments: { command: "slow-command", timeout_seconds: 2 },
    machine_id: machineId,
    approved: true
  });
  assert.equal(timedOut.code, 200);
  assert.equal(timedOut.data.ok, false);
  assert.equal(timedOut.data.code, "TOOL_TIMEOUT");
  assert.match(timedOut.data.message, /超过 2 秒/);

  const leaked = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "terminal_execute",
    arguments: { command: "printf leak-secret" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(leaked.data.ok, false);
  const leakedText = JSON.stringify(leaked);
  assert.equal(leakedText.includes(secret), false);
  assert.equal(leakedText.includes("abc123"), false);
  assert.match(leaked.data.message, /\[REDACTED\]/);
});

test("file_read and file_write enforce path, size and response boundaries", async (context) => {
  const reads = [];
  const writes = [];
  const secret = "file-machine-secret";
  const sshBackend = {
    async readRemoteFile(machine, remotePath, target, options) {
      reads.push({ machine, remotePath, options });
      if (remotePath === "/srv/missing.txt") {
        return {
          ok: false,
          remotePath,
          bytes: 0,
          error: `not found ${secret}`,
          timedOut: false,
          durationMs: 3
        };
      }
      return {
        ok: true,
        remotePath,
        bytes: 12,
        binary: false,
        encoding: "utf8",
        content: "file-content",
        durationMs: 4
      };
    },
    async writeRemoteFile(machine, remotePath, content, options) {
      writes.push({ machine, remotePath, content, options });
      return {
        ok: true,
        remotePath,
        bytes: Buffer.byteLength(content, "utf8"),
        error: "",
        durationMs: 5
      };
    }
  };
  const { ports, token } = await startService(context, { sshBackend });
  const machineId = await addMachine(ports.multiPort, token, secret);

  const read = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "file_read",
    arguments: { path: "/srv/data.txt", max_bytes: 128 },
    machine_id: machineId,
    approved: true
  });
  assert.equal(read.code, 200);
  assert.equal(read.data.ok, true);
  assert.equal(read.data.content, "file-content");
  assert.equal(read.data.data.path, "/srv/data.txt");
  assert.equal(read.data.data.maxBytes, 128);
  assert.equal(reads[0].remotePath, "/srv/data.txt");
  assert.equal(reads[0].options.maxBytes, 128);
  assert.equal(reads[0].options.timeoutMs, 15000);

  const defaultRead = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "file_read",
    arguments: { path: "/srv/default.txt" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(defaultRead.data.data.maxBytes, 64 * 1024);

  const readFailure = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "file_read",
    arguments: { path: "/srv/missing.txt" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(readFailure.code, 200);
  assert.equal(readFailure.data.ok, false);
  assert.equal(JSON.stringify(readFailure).includes(secret), false);

  const content = "new file <content> & data";
  const write = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "file_write",
    arguments: { path: "/srv/new.txt", content },
    machine_id: machineId,
    approved: true
  });
  assert.equal(write.code, 200);
  assert.equal(write.data.ok, true);
  assert.match(write.data.content, /已写入 \/srv\/new\.txt/);
  assert.equal(write.data.content.includes(content), false);
  assert.equal(writes[0].remotePath, "/srv/new.txt");
  assert.equal(writes[0].content, content);
  assert.equal(writes[0].options.timeoutMs, 30000);

  const beforeErrors = reads.length + writes.length;
  const badPaths = ["relative.txt", "/srv/../etc/passwd", "/"];
  for (const value of badPaths) {
    const response = await api(ports.multiPort, token, "/api/gmai/tool_call", {
      tool_key: "file_read",
      arguments: { path: value },
      machine_id: machineId,
      approved: true
    });
    assert.equal(response.code, 400);
  }
  const oversizedWrite = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "file_write",
    arguments: { path: "/srv/big.txt", content: "x".repeat(70_000) },
    machine_id: machineId,
    approved: true
  });
  assert.equal(oversizedWrite.code, 400);
  assert.equal(oversizedWrite.data.code, "ARGUMENTS_TOO_LARGE");
  const wrongType = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "file_write",
    arguments: { path: "/srv/a.txt", content: 123 },
    machine_id: machineId,
    approved: true
  });
  assert.equal(wrongType.code, 400);
  assert.equal(reads.length + writes.length, beforeErrors);
});

test("knowledge_search and command_history work locally with limits and redaction", async (context) => {
  const providerSecret = "provider-secret-key";
  const knowledgeCalls = [];
  const aiBackend = {
    async searchKnowledge(input, query, options) {
      knowledgeCalls.push({ input, query, options });
      return {
        results: [{
          id: "doc-1",
          name: "Runbook",
          note: "Ops",
          sourceType: "local",
          path: "/docs/runbook.md",
          url: "",
          score: 0.9,
          snippet: `restart with token=abc123 password=${providerSecret}`
        }],
        skipped: []
      };
    },
    async chat() {
      return { content: "ok", toolCalls: [] };
    }
  };
  const { ports, token } = await startService(context, { aiBackend });
  await addProvider(ports.multiPort, token, providerSecret);
  const added = await api(ports.multiPort, token, "/cmd/add", {
    name: "Deploy App",
    content: `ssh deploy@prod && echo token=cmd-secret ${providerSecret}`,
    tags: ["prod", "deploy"]
  });
  assert.equal(added.code, 200);
  await api(ports.multiPort, token, "/cmd/add", {
    name: "Disk Check",
    content: "df -h",
    tags: ["ops"]
  });

  const knowledge = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "knowledge_search",
    arguments: { query: "restart service", limit: 2 },
    approved: true
  });
  assert.equal(knowledge.code, 200);
  assert.equal(knowledge.data.ok, true);
  assert.equal(knowledgeCalls.length, 1);
  assert.equal(knowledgeCalls[0].query, "restart service");
  assert.equal(knowledgeCalls[0].options.maxResults, 2);
  assert.equal(knowledgeCalls[0].options.snippetLength, 420);
  assert.match(knowledge.data.content, /Runbook/);
  assert.equal(JSON.stringify(knowledge).includes(providerSecret), false);
  assert.equal(JSON.stringify(knowledge).includes("abc123"), false);
  assert.match(JSON.stringify(knowledge), /\[REDACTED\]/);

  const historyByTag = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "command_history",
    arguments: { query: "prod", limit: 1 },
    approved: true
  });
  assert.equal(historyByTag.data.ok, true);
  assert.equal(historyByTag.data.data.totalMatches, 1);
  assert.equal(historyByTag.data.data.items.length, 1);
  assert.equal(historyByTag.data.data.items[0].name, "Deploy App");
  assert.equal(JSON.stringify(historyByTag).includes("cmd-secret"), false);
  assert.equal(JSON.stringify(historyByTag).includes(providerSecret), false);
  assert.match(JSON.stringify(historyByTag), /\[REDACTED\]/);

  const historyByContent = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "command_history",
    arguments: { query: "df -h" },
    approved: true
  });
  assert.equal(historyByContent.data.data.items[0].name, "Disk Check");

  const invalidQueries = [
    { tool_key: "knowledge_search", arguments: { query: "   " } },
    { tool_key: "knowledge_search", arguments: { query: "x", limit: 9 } },
    { tool_key: "command_history", arguments: { query: "x", limit: 21 } },
    { tool_key: "command_history", arguments: { query: "line\nbreak" } }
  ];
  for (const payload of invalidQueries) {
    const response = await api(ports.multiPort, token, "/api/gmai/tool_call", {
      ...payload,
      approved: true
    });
    assert.equal(response.code, 400);
  }
});

test("SSE done event decorates tool calls and forwards prepared tools", async (context) => {
  let captured = null;
  const aiBackend = {
    async streamChat(provider, messages, options) {
      captured = { provider, messages, options };
      return {
        content: "stream answer",
        reasoning: "thinking",
        usage: {},
        model: "test-model",
        finishReason: "tool_calls",
        toolCalls: [
          {
            id: "stream_call",
            type: "function",
            function: { name: "file_read", arguments: '{"path":"/etc/hosts"}' }
          },
          {
            id: "stream_unknown",
            type: "function",
            function: { name: "not_registered", arguments: "{}" }
          }
        ]
      };
    },
    async chat() {
      return { content: "unused", toolCalls: [] };
    }
  };
  const { ports, token } = await startService(context, { aiBackend });
  const providerId = await addProvider(ports.multiPort, token);
  const machineId = await addMachine(ports.multiPort, token);
  await setPolicy(ports.multiPort, token, "file_read", 1);

  const response = await fetch(
    `http://127.0.0.1:${ports.multiPort}/api/gmai/chat_stream`,
    {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Orbit-Token": token
      },
      body: JSON.stringify({
        provider_id: providerId,
        model: "test-model",
        machine_id: machineId,
        messages: [{ role: "user", content: "read" }]
      })
    }
  );
  assert.equal(response.status, 200);
  const frames = (await response.text())
    .split(/\n\n/)
    .map((frame) => frame.replace(/^data:\s*/, "").trim())
    .filter(Boolean);
  assert.equal(frames.at(-1), "[DONE]");
  const events = frames.slice(0, -1).map((frame) => JSON.parse(frame));
  const done = events.find((event) => event.type === "done");
  assert.ok(done);
  assert.equal(done.toolCalls.length, 2);
  const decorated = done.toolCalls[0];
  assert.equal(decorated.id, "stream_call");
  assert.equal(decorated.type, "function");
  assert.equal(decorated.function.name, "file_read");
  assert.equal(decorated.function.arguments, '{"path":"/etc/hosts"}');
  assert.equal(decorated.policy, "auto");
  assert.equal(decorated.policyLabel, "静默执行");
  assert.equal(decorated.supported, true);
  assert.equal(decorated.requiresMachine, true);
  assert.equal(decorated.risk, "medium");
  assert.equal(done.toolCalls[1].policy, "excluded");
  assert.equal(done.toolCalls[1].supported, false);
  assert.equal(captured.options.tools.some((tool) =>
    tool.function.name === "file_read"
  ), true);
});

test("AI backend preserves request payload when tools are empty", async (context) => {
  const requests = [];
  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    requests.push(JSON.parse(Buffer.concat(chunks).toString("utf8")));
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({
      id: "chat-test",
      model: "test-model",
      choices: [{
        finish_reason: "stop",
        message: { role: "assistant", content: "ok" }
      }],
      usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 }
    }));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  context.after(() => new Promise((resolve) => server.close(resolve)));
  const backend = createAiBackend();
  const provider = {
    endpoint: `http://127.0.0.1:${server.address().port}/v1`,
    api_key: "test-key",
    model: "test-model",
    models: [{ model_id: "test-model" }]
  };
  const messages = [{ role: "user", content: "hi" }];
  await backend.chat(provider, messages, { tools: [] });
  assert.equal("tools" in requests[0], false);
  await backend.chat(provider, messages, {
    tools: [buildAgentToolSchema("system_info")]
  });
  assert.equal(requests[1].tools[0].function.name, "system_info");
});
