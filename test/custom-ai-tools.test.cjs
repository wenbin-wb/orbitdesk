const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const {
  buildCustomToolSchema,
  normalizeCustomToolDefinition,
  normalizeCustomToolCatalog,
  renderCustomToolCommand,
  validateCustomToolArguments,
  decorateToolCalls,
  CUSTOM_TOOL_LIMIT
} = require("../src/ai-backend.cjs");
const { createLocalService } = require("../src/local-service.cjs");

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
      : {
          body: options.rawBody !== undefined
            ? options.rawBody
            : JSON.stringify(body)
        })
  });
  return {
    status: response.status,
    ...(await response.json())
  };
}

async function startService(context, options = {}) {
  const dataDir = options.dataDir ||
    fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-custom-ai-"));
  const service = createLocalService({ dataDir, ...options });
  const ports = await service.start(0);
  const close = async () => {
    await ports.close();
  };
  if (!options.keepOpen) {
    context.after(async () => {
      await close().catch(() => {});
      fs.rmSync(dataDir, { recursive: true, force: true });
    });
  }
  return { service, ports, token: ports.accessToken, dataDir, close };
}

async function addProvider(port, token) {
  const result = await api(port, token, "/api/gmai/provider_add", {
    name: "Custom Tool Provider",
    provider: "openai",
    endpoint: "http://127.0.0.1:9/v1",
    api_key: "provider-secret",
    enable: 1,
    models: [{ model_id: "test-model", name: "Test Model" }]
  });
  assert.equal(result.code, 200);
  return result.data.id;
}

async function addMachine(port, token, secret = "machine-secret-value") {
  const result = await api(port, token, "/node/add", {
    name: "Custom Tool Node",
    ip: "192.0.2.70",
    port: 22,
    userName: "ops",
    authType: "password",
    authValue: secret
  });
  assert.equal(result.code, 200);
  return result.data.id;
}

function diskToolInput(overrides = {}) {
  return {
    name: "磁盘占用检查",
    toolName: "disk_usage",
    description: "查看指定路径的磁盘占用",
    commandTemplate: "df -h {{path}} {{mode}} {{depth}} {{ratio}} {{human}}",
    parameters: [
      { name: "path", type: "string", description: "路径", required: false },
      { name: "mode", type: "enum", description: "模式", enumValues: ["summary", "full", "summary"] },
      { name: "depth", type: "integer", description: "深度" },
      { name: "ratio", type: "number", description: "比例" },
      { name: "human", type: "boolean", description: "人类可读" }
    ],
    enabled: true,
    ...overrides
  };
}

function okCommand(stdout = "", extra = {}) {
  return {
    ok: true,
    exitCode: 0,
    signal: null,
    stdout,
    stderr: "",
    timedOut: false,
    durationMs: 5,
    ...extra
  };
}

test("custom tool validation normalizes schema and rejects unsafe definitions", () => {
  const normalized = normalizeCustomToolDefinition(diskToolInput(), {
    generateId: true,
    now: "2025-01-01T00:00:00.000Z"
  });
  assert.match(normalized.id, /^custom_tool_/);
  assert.equal(normalized.toolName, "custom_disk_usage");
  assert.equal(normalized.policy, "ask");
  assert.equal(normalized.risk, "high");
  assert.equal(normalized.enabled, true);
  assert.deepEqual(normalized.parameters[1].enumValues, ["summary", "full"]);
  assert.equal(normalized.parameters.every((parameter) => parameter.required), true);
  const schema = buildCustomToolSchema(normalized);
  assert.equal(schema.type, "function");
  assert.equal(schema.function.name, "custom_disk_usage");
  assert.deepEqual(schema.function.parameters.required, [
    "path",
    "mode",
    "depth",
    "ratio",
    "human"
  ]);
  assert.equal(schema.function.parameters.additionalProperties, false);
  assert.deepEqual(schema.function.parameters.properties.path, {
    type: "string",
    description: "路径",
    maxLength: 1024
  });
  assert.deepEqual(schema.function.parameters.properties.mode.enum, ["summary", "full"]);
  assert.equal(schema.function.parameters.properties.depth.minimum, -2147483648);
  assert.equal(schema.function.parameters.properties.ratio.maximum, 1_000_000_000_000);
  assert.equal(schema.function.parameters.properties.human.type, "boolean");

  const errors = [
    [diskToolInput({ policy: "auto" }), /不能配置自动执行/],
    [diskToolInput({ toolName: "Bad Name!" }), /工具函数名/],
    [diskToolInput({ commandTemplate: "echo {{unknown}}" }), /未定义参数/],
    [diskToolInput({ commandTemplate: "echo {{path}" }), /未闭合|无效/],
    [diskToolInput({ commandTemplate: "x".repeat(2001) }), /不能超过 2000/],
    [diskToolInput({ parameters: [
      { name: "a", type: "string" },
      { name: "a", type: "integer" }
    ], commandTemplate: "echo {{a}}" }), /参数名重复/],
    [diskToolInput({ parameters: Array.from({ length: 9 }, (_, index) => ({
      name: `p${index}`,
      type: "string"
    })), commandTemplate: "echo {{p0}}" }), /最多支持 8 个参数/],
    [diskToolInput({ parameters: [
      { name: "mode", type: "enum", enumValues: [] }
    ], commandTemplate: "echo {{mode}}" }), /枚举/],
    [diskToolInput({ name: "x".repeat(61) }), /不能超过 60/],
    [diskToolInput({ description: "bad\u0007value" }), /控制字符/],
    [diskToolInput({ enabled: "yes" }), /布尔值/]
  ];
  for (const [input, pattern] of errors) {
    assert.throws(
      () => normalizeCustomToolDefinition(input, { generateId: true }),
      (error) => error.code === "CUSTOM_TOOL_INVALID" ||
        error.code === "CUSTOM_TOOL_POLICY_FORBIDDEN"
    );
  }
  assert.throws(
    () => normalizeCustomToolDefinition(diskToolInput({ policy: "auto" }), {
      generateId: true
    }),
    (error) => error.code === "CUSTOM_TOOL_POLICY_FORBIDDEN"
  );
  assert.throws(
    () => normalizeCustomToolDefinition(diskToolInput(), {
      generateId: true,
      existingTools: [{ id: "custom_tool_existing", toolName: "custom_disk_usage" }]
    }),
    (error) => error.code === "CUSTOM_TOOL_DUPLICATE"
  );
  assert.equal(CUSTOM_TOOL_LIMIT, 30);
  const catalog = normalizeCustomToolCatalog([
    { ...diskToolInput(), id: "custom_tool_valid_12345678" },
    { ...diskToolInput({ toolName: "other" }), id: "bad-id" }
  ]);
  assert.equal(catalog.length, 1);
  assert.equal(buildCustomToolSchema({ ...normalized, enabled: false }), null);
});

test("custom tool template interpolation enforces types and POSIX quoting", () => {
  const normalized = normalizeCustomToolDefinition(diskToolInput(), {
    generateId: true
  });
  const injected = "/tmp/a'; touch /tmp/pwn; echo '";
  const rendered = renderCustomToolCommand(normalized, {
    path: injected,
    mode: "full",
    depth: -3,
    ratio: 0.75,
    human: true
  });
  const quoted = `'${injected.replace(/'/g, `'\\''`)}'`;
  assert.equal(
    rendered.command,
    `df -h ${quoted} 'full' -3 0.75 true`
  );
  assert.equal(rendered.arguments.path, injected);
  assert.throws(
    () => validateCustomToolArguments(normalized, {
      path: "x",
      mode: "invalid",
      depth: 1,
      ratio: 1,
      human: true
    }),
    (error) => error.code === "CUSTOM_TOOL_INVALID_ARGUMENTS"
  );
  assert.throws(
    () => validateCustomToolArguments(normalized, {
      path: "x",
      mode: "full",
      depth: 1.5,
      ratio: 1,
      human: true
    }),
    (error) => error.code === "CUSTOM_TOOL_INVALID_ARGUMENTS"
  );
  assert.throws(
    () => validateCustomToolArguments(normalized, {
      path: "x",
      mode: "full",
      depth: 1,
      ratio: Number.POSITIVE_INFINITY,
      human: true
    }),
    (error) => error.code === "CUSTOM_TOOL_INVALID_ARGUMENTS"
  );
  assert.throws(
    () => validateCustomToolArguments(normalized, {
      path: "x",
      mode: "full",
      depth: 1,
      ratio: 1,
      human: "true"
    }),
    (error) => error.code === "CUSTOM_TOOL_INVALID_ARGUMENTS"
  );
  assert.throws(
    () => validateCustomToolArguments(normalized, {
      path: "x",
      mode: "full",
      depth: 1,
      ratio: 1,
      human: true,
      extra: 1
    }),
    (error) => error.code === "CUSTOM_TOOL_INVALID_ARGUMENTS"
  );
  assert.throws(
    () => validateCustomToolArguments(normalized, {
      mode: "full",
      depth: 1,
      ratio: 1,
      human: true
    }),
    (error) => error.code === "CUSTOM_TOOL_INVALID_ARGUMENTS"
  );
  assert.throws(
    () => validateCustomToolArguments(normalized, {
      path: "bad\nline",
      mode: "full",
      depth: 1,
      ratio: 1,
      human: true
    }),
    (error) => error.code === "CUSTOM_TOOL_INVALID_ARGUMENTS"
  );
});

test("custom tool CRUD persists locally and enforces confirmation and uniqueness", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-custom-crud-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const first = await startService(context, { dataDir, keepOpen: true });
  let toolId;
  try {
    const saved = await api(first.ports.multiPort, first.token, "/api/gmai/custom_tool_save", diskToolInput());
    assert.equal(saved.code, 200);
    assert.equal(saved.data.ok, true);
    assert.equal(saved.data.item.toolName, "custom_disk_usage");
    assert.equal(saved.data.item.policy, "ask");
    assert.equal(saved.data.limits.tools, 30);
    toolId = saved.data.item.id;

    const duplicate = await api(first.ports.multiPort, first.token, "/api/gmai/custom_tool_save", {
      ...diskToolInput(),
      name: "Duplicate",
      toolName: "custom_disk_usage"
    });
    assert.equal(duplicate.code, 400);
    assert.match(duplicate.msg || duplicate.message || "", /已存在/);

    const update = await api(first.ports.multiPort, first.token, "/api/gmai/custom_tool_save", {
      ...diskToolInput(),
      id: toolId,
      name: "磁盘检查"
    });
    assert.equal(update.code, 200);
    assert.equal(update.data.item.name, "磁盘检查");
    assert.equal(update.data.items.length, 1);

    const disableBlocked = await api(first.ports.multiPort, first.token, "/api/gmai/custom_tool_save", {
      ...diskToolInput(),
      id: toolId,
      enabled: false
    });
    assert.equal(disableBlocked.code, 400);
    assert.match(disableBlocked.msg || disableBlocked.message || "", /确认/);
    const disabled = await api(first.ports.multiPort, first.token, "/api/gmai/custom_tool_save", {
      ...diskToolInput(),
      id: toolId,
      enabled: false,
      confirm: true
    });
    assert.equal(disabled.code, 200);
    assert.equal(disabled.data.item.enabled, false);
  } finally {
    await first.close();
  }

  const second = await startService(context, { dataDir, keepOpen: true });
  try {
    const listed = await api(
      second.ports.multiPort,
      second.token,
      "/api/gmai/custom_tool_list",
      {},
      { method: "GET" }
    );
    assert.equal(listed.code, 200);
    assert.equal(listed.data.items.length, 1);
    assert.equal(listed.data.items[0].id, toolId);
    assert.equal(listed.data.items[0].enabled, false);

    const deleteBlocked = await api(second.ports.multiPort, second.token, "/api/gmai/custom_tool_delete", {
      id: toolId
    });
    assert.equal(deleteBlocked.code, 400);
    assert.match(deleteBlocked.msg || deleteBlocked.message || "", /确认/);
    const deleted = await api(second.ports.multiPort, second.token, "/api/gmai/custom_tool_delete", {
      id: toolId,
      confirm: true
    });
    assert.equal(deleted.code, 200);
    assert.equal(deleted.data.items.length, 0);
  } finally {
    await second.close();
  }
});

test("custom tools enter chat schemas and decorated calls but are never auto-run", async (context) => {
  const chatCalls = [];
  const toolCall = {
    id: "call_custom",
    type: "function",
    function: {
      name: "custom_disk_usage",
      arguments: JSON.stringify({
        path: "/var/log",
        mode: "summary",
        depth: 1,
        ratio: 0.5,
        human: true
      })
    }
  };
  const aiBackend = {
    async chat(provider, messages, options) {
      chatCalls.push({ provider, messages, options });
      return {
        content: "custom result",
        reasoning: "",
        usage: {},
        model: "test-model",
        finishReason: "tool_calls",
        toolCalls: [toolCall]
      };
    },
    async streamChat(provider, messages, options) {
      chatCalls.push({ provider, messages, options });
      return {
        content: "stream custom",
        reasoning: "",
        usage: {},
        model: "test-model",
        finishReason: "tool_calls",
        toolCalls: [toolCall]
      };
    },
    async searchKnowledge() {
      return { results: [], skipped: [] };
    }
  };
  const { ports, token } = await startService(context, { aiBackend });
  const providerId = await addProvider(ports.multiPort, token);
  const machineId = await addMachine(ports.multiPort, token);
  const saved = await api(ports.multiPort, token, "/api/gmai/custom_tool_save", diskToolInput());
  assert.equal(saved.code, 200);
  const toolId = saved.data.item.id;

  const inventory = await api(
    ports.multiPort,
    token,
    "/api/gmai/agent_tools",
    {},
    { method: "GET" }
  );
  const customInventory = inventory.data.items.find((item) =>
    item.key === "custom_disk_usage"
  );
  assert.deepEqual(
    {
      policy: customInventory.policy,
      requiresMachine: customInventory.requiresMachine,
      risk: customInventory.risk,
      custom: customInventory.custom
    },
    { policy: "ask", requiresMachine: true, risk: "high", custom: true }
  );

  const response = await api(ports.multiPort, token, "/api/gmai/chat", {
    provider_id: providerId,
    model: "test-model",
    machine_id: machineId,
    messages: [{ role: "user", content: "check disk" }]
  });
  assert.equal(response.code, 200);
  const names = chatCalls[0].options.tools.map((tool) => tool.function.name);
  assert.equal(names.includes("custom_disk_usage"), true);
  const customSchema = chatCalls[0].options.tools.find((tool) =>
    tool.function.name === "custom_disk_usage"
  );
  assert.equal(customSchema.function.parameters.required.includes("path"), true);
  const decorated = response.data.toolCalls[0];
  assert.equal(decorated.policy, "ask");
  assert.equal(decorated.supported, true);
  assert.equal(decorated.custom, true);
  assert.equal(decorated.approvalRequired, true);
  assert.equal(
    decorated.commandPreview,
    "df -h '/var/log' 'summary' 1 0.5 true"
  );
  assert.equal(
    decorateToolCalls([
      {
        id: "forced",
        type: "function",
        function: { name: "custom_disk_usage", arguments: "{}" }
      }
    ], { custom_disk_usage: "auto" }, [saved.data.item])[0].policy,
    "ask"
  );

  const streamResponse = await fetch(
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
        messages: [{ role: "user", content: "stream check disk" }]
      })
    }
  );
  assert.equal(streamResponse.status, 200);
  const frames = (await streamResponse.text())
    .split(/\n\n/)
    .map((frame) => frame.replace(/^data:\s*/, "").trim())
    .filter(Boolean);
  const done = frames
    .filter((frame) => frame !== "[DONE]")
    .map((frame) => JSON.parse(frame))
    .find((event) => event.type === "done");
  assert.equal(done.toolCalls[0].custom, true);
  assert.equal(done.toolCalls[0].commandPreview, decorated.commandPreview);

  const disabled = await api(ports.multiPort, token, "/api/gmai/custom_tool_save", {
    ...diskToolInput(),
    id: toolId,
    enabled: false,
    confirm: true
  });
  assert.equal(disabled.code, 200);
  const noMachine = await api(ports.multiPort, token, "/api/gmai/chat", {
    provider_id: providerId,
    model: "test-model",
    messages: [{ role: "user", content: "no machine" }]
  });
  assert.equal(noMachine.code, 200);
  assert.equal(
    chatCalls.at(-1).options.tools.some((tool) =>
      tool.function.name === "custom_disk_usage"
    ),
    false
  );
  const withMachine = await api(ports.multiPort, token, "/api/gmai/chat", {
    provider_id: providerId,
    model: "test-model",
    machine_id: machineId,
    messages: [{ role: "user", content: "disabled custom" }]
  });
  assert.equal(withMachine.code, 200);
  assert.equal(
    chatCalls.at(-1).options.tools.some((tool) =>
      tool.function.name === "custom_disk_usage"
    ),
    false
  );
  assert.equal(withMachine.data.toolCalls[0].policy, "excluded");
  assert.equal(withMachine.data.toolCalls[0].supported, true);
});

test("custom tool calls enforce approval, node gates, typed arguments, redaction and errors", async (context) => {
  const calls = [];
  const secret = "custom-machine-secret";
  const sshBackend = {
    async runCommand(machine, command, options) {
      calls.push({ machine, command, options });
      if (command.includes("timeout")) {
        return {
          ok: false,
          exitCode: null,
          signal: null,
          stdout: "",
          stderr: "",
          timedOut: true,
          durationMs: 30000
        };
      }
      if (command.includes("fail")) {
        return {
          ok: false,
          exitCode: 7,
          signal: null,
          stdout: `partial ${secret}`,
          stderr: `broken token=abc123 ${secret}`,
          timedOut: false,
          durationMs: 4
        };
      }
      if (command.includes("trunc")) {
        return okCommand("truncated output", {
          stdoutTruncated: true,
          durationMs: 3
        });
      }
      return okCommand(`ok ${secret}`);
    }
  };
  const { ports, token } = await startService(context, { sshBackend });
  const machineId = await addMachine(ports.multiPort, token, secret);
  const saved = await api(ports.multiPort, token, "/api/gmai/custom_tool_save", {
    name: "Probe",
    toolName: "custom_probe",
    description: "Probe a host",
    commandTemplate: "probe {{mode}} {{label}}",
    parameters: [
      {
        name: "mode",
        type: "enum",
        enumValues: ["ok", "timeout", "fail", "trunc"],
        required: true
      },
      { name: "label", type: "string", required: true }
    ]
  });
  assert.equal(saved.code, 200);
  const toolId = saved.data.item.id;

  const needsApproval = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "custom_probe",
    arguments: { mode: "ok", label: "test" },
    machine_id: machineId
  });
  assert.equal(needsApproval.code, 409);
  assert.equal(needsApproval.data.code, "TOOL_APPROVAL_REQUIRED");
  assert.equal(needsApproval.data.requiresApproval, true);
  assert.equal(calls.length, 0);

  const machineRequired = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "custom_probe",
    arguments: { mode: "ok", label: "test" },
    approved: true
  });
  assert.equal(machineRequired.code, 400);
  assert.equal(machineRequired.data.code, "MACHINE_REQUIRED");

  const injection = "a'; touch /tmp/pwn; echo '";
  const success = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "custom_probe",
    arguments: { mode: "ok", label: injection },
    machine_id: machineId,
    approved: true
  });
  assert.equal(success.code, 200);
  assert.equal(success.data.ok, true);
  assert.equal(success.data.toolKey, "custom_probe");
  assert.equal(success.data.policy, "ask");
  assert.equal(success.data.data.customToolId, toolId);
  assert.equal(success.data.data.customToolName, "Probe");
  assert.equal(success.data.data.timeoutSeconds, 30);
  assert.equal(
    calls[0].command,
    `probe 'ok' 'a'\\''; touch /tmp/pwn; echo '\\'''`
  );
  assert.equal(calls[0].options.timeoutMs, 30000);
  assert.equal(calls[0].options.maxOutputBytes, 64 * 1024);
  assert.equal(JSON.stringify(success).includes(secret), false);
  assert.match(success.data.content, /\[REDACTED\]/);

  for (const args of [
    { mode: "ok" },
    { mode: "bad", label: "x" },
    { mode: "ok", label: 123 },
    { mode: "ok", label: "x", extra: true }
  ]) {
    const invalid = await api(ports.multiPort, token, "/api/gmai/tool_call", {
      tool_key: "custom_probe",
      arguments: args,
      machine_id: machineId,
      approved: true
    });
    assert.equal(invalid.code, 400);
    assert.equal(invalid.data.code, "INVALID_ARGUMENTS");
  }

  const timedOut = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "custom_probe",
    arguments: { mode: "timeout", label: "x" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(timedOut.code, 200);
  assert.equal(timedOut.data.ok, false);
  assert.equal(timedOut.data.code, "TOOL_TIMEOUT");
  assert.equal(timedOut.data.data.timeoutSeconds, 30);
  assert.equal(timedOut.data.data.timedOut, true);

  const failed = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "custom_probe",
    arguments: { mode: "fail", label: "x" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(failed.code, 200);
  assert.equal(failed.data.ok, false);
  assert.equal(failed.data.code, "TOOL_CUSTOM_FAILED");
  assert.equal(failed.data.data.exitCode, 7);
  assert.equal(failed.data.data.stderrTruncated, false);
  const failedJson = JSON.stringify(failed);
  assert.equal(failedJson.includes(secret), false);
  assert.equal(failedJson.includes("abc123"), false);

  const truncated = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "custom_probe",
    arguments: { mode: "trunc", label: "x" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(truncated.data.ok, true);
  assert.equal(truncated.data.data.stdoutTruncated, true);
  assert.equal(truncated.data.truncated, true);

  const disabled = await api(ports.multiPort, token, "/api/gmai/custom_tool_save", {
    id: toolId,
    name: "Probe",
    toolName: "custom_probe",
    description: "Probe a host",
    commandTemplate: "probe {{mode}} {{label}}",
    parameters: [
      {
        name: "mode",
        type: "enum",
        enumValues: ["ok", "timeout", "fail", "trunc"],
        required: true
      },
      { name: "label", type: "string", required: true }
    ],
    enabled: false,
    confirm: true
  });
  assert.equal(disabled.code, 200);
  const excluded = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "custom_probe",
    arguments: { mode: "ok", label: "x" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(excluded.code, 403);
  assert.equal(excluded.data.code, "TOOL_EXCLUDED");

  const unsafeSaved = await api(ports.multiPort, token, "/api/gmai/custom_tool_save", {
    name: "Unsafe",
    toolName: "custom_unsafe",
    description: "Unsafe template",
    commandTemplate: "vim {{file}}",
    parameters: [{ name: "file", type: "string" }]
  });
  assert.equal(unsafeSaved.code, 200);
  const unsafe = await api(ports.multiPort, token, "/api/gmai/tool_call", {
    tool_key: "custom_unsafe",
    arguments: { file: "/tmp/a" },
    machine_id: machineId,
    approved: true
  });
  assert.equal(unsafe.code, 400);
  assert.equal(unsafe.data.code, "UNSAFE_COMMAND");
});

test("custom tool UI, preview route and rendered-command approval wiring are present", async (context) => {
  const appSource = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "app.js"),
    "utf8"
  );
  const desktopSource = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const desktopCss = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  for (const pattern of [
    /custom_tool_list/,
    /custom_tool_save/,
    /custom_tool_delete/,
    /renderCustomToolCards/,
    /renderCustomToolFormModal/,
    /data-action="custom-tool-add-param"/,
    /data-action="custom-tool-remove-param"/,
    /data-action="open-custom-tool-form"/,
    /实际执行命令/,
    /强制逐次人工批准/
  ]) {
    assert.match(appSource, pattern);
  }
  assert.match(appSource, /escapeHtml\(tool\.commandTemplate/);
  assert.match(appSource, /window\.confirm\(/);
  assert.match(desktopSource, /commandPreview/);
  assert.match(desktopSource, /实际执行命令/);
  assert.match(desktopSource, /renderCustomToolsPanel/);
  assert.match(desktopSource, /renderCustomToolEditor/);
  assert.match(desktopSource, /custom_tool_list/);
  assert.match(desktopSource, /custom_tool_save/);
  assert.match(desktopSource, /data-od-custom-tool-new/);
  assert.match(desktopSource, /data-od-custom-tool-save/);
  assert.match(desktopSource, /data-od-custom-tool-add-param/);
  assert.match(desktopSource, /zh: "AI 工具"/);
  assert.match(desktopSource, /escapeHtml\(tool\.commandTemplate/);
  assert.match(desktopSource, /customToolsStore\.saving/);
  assert.match(desktopSource, /window\.confirm\(/);
  assert.match(desktopCss, /\.custom-tool-card/);
  assert.match(desktopCss, /\.ai-tool-command-preview/);
  assert.match(desktopCss, /\.od-ct-editor/);

  const { ports, token } = await startService(context);
  const preview = await api(ports.multiPort, token, "/api/gmai/custom_tool_preview", {
    tool: diskToolInput(),
    arguments: {
      path: "/var/log",
      mode: "summary",
      depth: 2,
      ratio: 1,
      human: true
    }
  });
  assert.equal(preview.code, 200);
  assert.equal(preview.data.ok, true);
  assert.equal(
    preview.data.command,
    "df -h '/var/log' 'summary' 2 1 true"
  );
  const invalid = await api(ports.multiPort, token, "/api/gmai/custom_tool_preview", {
    tool: diskToolInput({ policy: "auto" }),
    arguments: {}
  });
  assert.equal(invalid.code, 400);
});
