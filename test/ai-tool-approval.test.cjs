const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const root = path.join(__dirname, "..");
const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");

function createElementStub() {
  return {
    innerHTML: "",
    textContent: "",
    dataset: {},
    style: {},
    hidden: false,
    addEventListener() {},
    removeEventListener() {},
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
    classList: { add() {}, remove() {}, toggle() {} },
    focus() {},
    appendChild() {},
    remove() {},
    setAttribute() {},
    removeAttribute() {},
    getAttribute() {
      return null;
    },
    getBoundingClientRect() {
      return { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 };
    }
  };
}

function loadDesktopHelpers() {
  const source = read("src/renderer/desktop.js");
  const storage = new Map();
  const context = {
    window: {
      OrbitIcons: { get: () => "" },
      OrbitApi: {},
      innerWidth: 1440,
      innerHeight: 900,
      localStorage: {
        getItem: (key) => storage.get(key) ?? null,
        setItem: (key, value) => storage.set(key, String(value)),
        removeItem: (key) => storage.delete(key)
      },
      addEventListener() {},
      removeEventListener() {},
      setInterval,
      clearInterval,
      requestAnimationFrame: (callback) => setTimeout(callback, 0),
      cancelAnimationFrame: clearTimeout,
      confirm: () => true
    },
    document: {
      documentElement: { lang: "zh-CN" },
      getElementById: () => null,
      createElement: createElementStub,
      addEventListener() {},
      removeEventListener() {}
    },
    console,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    TextEncoder,
    Intl,
    URL,
    AbortController
  };
  context.window.window = context.window;
  context.window.document = context.document;
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "desktop.js" });
  return context.window.OrbitDesktop.__test;
}

function loadAppHelpers() {
  const source = read("src/renderer/app.js");
  const element = createElementStub();
  const context = {
    window: {
      __ORBIT_APP_TEST__: true,
      OrbitIcons: { get: () => "", brand: () => "" },
      OrbitApi: {},
      innerWidth: 1440,
      innerHeight: 900,
      addEventListener() {},
      removeEventListener() {},
      setTimeout: (callback, delay) => {
        if (Number(delay) >= 1000) return 0;
        return setTimeout(callback, delay);
      },
      clearTimeout,
      setInterval,
      clearInterval,
      matchMedia: () => ({ matches: false, addEventListener() {} }),
      localStorage: {
        getItem: () => null,
        setItem() {},
        removeItem() {}
      },
      orbit: {}
    },
    document: {
      documentElement: {
        lang: "zh-CN",
        dataset: {},
        classList: { add() {}, remove() {}, toggle() {} }
      },
      body: {
        dataset: {},
        appendChild() {},
        classList: { add() {}, remove() {}, toggle() {} }
      },
      getElementById: () => element,
      createElement: createElementStub,
      addEventListener() {},
      removeEventListener() {},
      querySelector: () => null,
      querySelectorAll: () => []
    },
    console,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    Intl,
    URL,
    Blob,
    AbortController,
    navigator: {}
  };
  context.window.window = context.window;
  context.window.document = context.document;
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "app.js" });
  const helpers = context.window.OrbitAppTest;
  helpers.__window = context.window;
  return helpers;
}

test("workspace and desktop wire machine-aware tool approval, rejection, auto-run and round limits", () => {
  const app = read("src/renderer/app.js");
  const desktop = read("src/renderer/desktop.js");
  const appCss = read("src/renderer/styles.css");
  const desktopCss = read("src/renderer/desktop.css");

  assert.match(app, /Api\.gmPost\("\/api\/gmai\/tool_call"/);
  assert.match(app, /Api\.gmGet\("\/api\/gmai\/agent_tools"\)/);
  assert.match(app, /data-filter="chat-target-machine"/);
  assert.match(app, /data-ai-tool-policy-summary/);
  assert.match(app, /data-action="approve-tool-call"/);
  assert.match(app, /data-action="reject-tool-call"/);
  assert.match(app, /data-action="continue-chat-tools"/);
  assert.match(app, /machine_id: targetMachineId \|\| undefined/);
  assert.match(app, /MAX_TOOL_CALL_ROUNDS = 4/);
  assert.match(app, /toolRound: toolRound \+ 1/);
  assert.match(app, /toolRound >= MAX_TOOL_CALL_ROUNDS/);
  assert.match(app, /needsManualContinue = true/);
  assert.match(app, /call\.policy !== "auto"/);
  assert.match(app, /call\.status !== "pending"/);
  assert.match(app, /用户拒绝执行/);
  assert.match(app, /focusChatToolCard/);
  assert.match(app, /result\?\.toolCalls \?\? result\?\.tool_calls/);
  assert.match(app, /summarizeToolPolicies/);

  assert.match(desktop, /api\(\)\.gmPost\("\/api\/gmai\/tool_call"/);
  assert.match(desktop, /data-od-ai-tool-action="approve"/);
  assert.match(desktop, /data-od-ai-tool-action="reject"/);
  assert.match(desktop, /data-od-ai-continue-tools/);
  assert.match(desktop, /machine_id: machineId/);
  assert.match(desktop, /MAX_TOOL_CALL_ROUNDS = 4/);
  assert.match(desktop, /toolRound: toolRound \+ 1/);
  assert.match(desktop, /toolRound >= MAX_TOOL_CALL_ROUNDS/);
  assert.match(desktop, /needsManualContinue = true/);
  assert.match(desktop, /call\.policy !== "auto"/);
  assert.match(desktop, /call\.status !== "pending"/);
  assert.match(desktop, /用户拒绝执行/);
  assert.match(desktop, /focusDesktopToolCard/);
  assert.match(desktop, /normalizeToolCalls\(/);
  assert.match(desktop, /prepareDesktopAiRequestMessages/);

  assert.match(appCss, /\.ai-tool-policy-summary/);
  assert.match(appCss, /\.ai-tool-badge/);
  assert.match(appCss, /\.ai-tool-result/);
  assert.match(appCss, /\.ai-tool-actions/);
  assert.match(desktopCss, /\.od-ai-tool-call/);
  assert.match(desktopCss, /\.od-ai-tool-result/);
  assert.match(desktopCss, /\.od-ai-tool-actions/);
});

test("tool call helpers normalize policies, arguments, risks, counts and truncated results", () => {
  for (const [variant, helpers] of [
    ["workspace", loadAppHelpers()],
    ["desktop", loadDesktopHelpers()]
  ]) {
    assert.equal(helpers.normalizeToolPolicy("ask"), "ask", variant);
    assert.equal(helpers.normalizeToolPolicy("silent"), "auto", variant);
    assert.equal(helpers.normalizeToolPolicy("auto"), "auto", variant);
    assert.equal(helpers.normalizeToolPolicy("disabled"), "excluded", variant);
    assert.equal(helpers.normalizeToolPolicy("excluded"), "excluded", variant);

    const parsed = helpers.parseToolArguments('{"cmd":"uptime","path":"/tmp"}');
    assert.equal(parsed.ok, true, variant);
    assert.equal(parsed.value.cmd, "uptime", variant);
    assert.match(parsed.preview, /"cmd": "uptime"/, variant);
    assert.deepEqual({ ...helpers.parseToolArguments("").value }, {}, variant);
    assert.equal(helpers.parseToolArguments("{bad").ok, false, variant);
    assert.match(helpers.parseToolArguments("{bad").error, /JSON/, variant);

    const inventory = helpers.normalizeAgentTools({
      items: [
        {
          key: "terminal_execute",
          label: "终端命令",
          description: "执行命令",
          policy: "ask",
          supported: true,
          requiresMachine: true,
          risk: { level: "high", label: "高风险" }
        },
        { key: "file_read", label: "读文件", policy: "auto", supported: true },
        { key: "file_write", label: "写文件", policy: "excluded", supported: true },
        { key: "docker_manage", label: "容器", policy: "ask", supported: false }
      ]
    });
    const summary = helpers.summarizeToolPolicies(inventory);
    assert.equal(summary.total, 4, variant);
    assert.equal(summary.enabled, 2, variant);
    assert.equal(summary.ask, 1, variant);
    assert.equal(summary.auto, 1, variant);
    assert.equal(summary.excluded, 1, variant);
    assert.equal(summary.unsupported, 1, variant);
    assert.equal(summary.requiresMachine, 1, variant);

    const call = helpers.normalizeToolCall({
      id: "call_1",
      type: "function",
      function: { name: "terminal_execute", arguments: '{"cmd":"uptime"}' },
      policy: "ask",
      policyLabel: "需审批",
      supported: true,
      requiresMachine: true,
      risk: "high"
    }, 0, { inventory });
    assert.equal(call.name, "terminal_execute", variant);
    assert.equal(call.policy, "ask", variant);
    assert.equal(call.status, "pending", variant);
    assert.equal(call.requiresMachine, true, variant);
    assert.equal(call.risk, "high", variant);
    assert.match(call.riskLabel, /高|High/, variant);
    assert.match(helpers.toolCallBlockReason(call, { machineId: "" }), /节点|node/i, variant);
    assert.equal(helpers.toolCallBlockReason(call, { machineId: "node-1" }), "", variant);

    const excluded = helpers.normalizeToolCall({
      id: "call_2",
      function: { name: "file_write", arguments: "{}" },
      policy: "excluded",
      supported: true
    });
    assert.equal(excluded.status, "disabled", variant);
    assert.ok(excluded.disabledReason, variant);
    const unsupported = helpers.normalizeToolCall({
      id: "call_3",
      function: { name: "docker_manage", arguments: "{}" },
      policy: "ask",
      supported: false
    });
    assert.equal(unsupported.status, "disabled", variant);
    assert.match(helpers.toolCallBlockReason(unsupported, { machineId: "node-1" }), /不受支持|supported/i, variant);
    const invalidArgs = helpers.normalizeToolCall({
      id: "call_4",
      function: { name: "file_read", arguments: "{broken" },
      policy: "ask"
    });
    assert.equal(invalidArgs.argumentsOk, false, variant);
    assert.match(helpers.toolCallBlockReason(invalidArgs, { machineId: "node-1" }), /JSON/, variant);

    const longArgs = helpers.normalizeToolCalls(
      Array.from({ length: 12 }, (_, index) => ({
        id: "dup",
        function: {
          name: "file_read",
          arguments: `{"pad":"${"x".repeat(5000)}"}`
        },
        policy: "ask"
      }))
    );
    assert.equal(longArgs.length, 8, variant);
    assert.equal(new Set(longArgs.map((entry) => entry.id)).size, 8, variant);
    assert.equal(longArgs[0].argumentsOk, true, variant);
    assert.ok(longArgs[0].argumentsPreview.length <= 1_200, variant);
    const oversized = helpers.normalizeToolCall({
      id: "call_huge",
      function: {
        name: "file_write",
        arguments: `{"path":"/tmp/x","content":"${"x".repeat(70_000)}"}`
      },
      policy: "ask"
    });
    assert.equal(oversized.argumentsOk, false, variant);
    assert.ok(oversized.arguments.length <= 65_536, variant);
    assert.match(oversized.argumentsError, /过大|large/i, variant);

    const result = helpers.normalizeToolResult({
      content: `<script>${"x".repeat(9_000)}</script>`,
      summary: "s".repeat(800),
      truncated: false,
      policy: "ask",
      toolKey: "file_read",
      durationMs: 12
    });
    assert.equal(result.truncated, true, variant);
    assert.ok(result.content.length <= 6_000, variant);
    assert.ok(result.summary.length <= 500, variant);
    assert.equal(result.durationMs, 12, variant);

    const rejected = helpers.normalizeToolCall({
      id: "call_reject",
      function: { name: "file_write", arguments: "{}" },
      status: "rejected",
      policy: "ask",
      feedback: "用户拒绝执行"
    });
    assert.equal(rejected.status, "rejected", variant);
    assert.equal(helpers.toolCallFeedbackContent(rejected), "用户拒绝执行", variant);
    assert.equal(helpers.isTerminalToolStatus("rejected"), true, variant);
    assert.equal(helpers.allToolCallsResolved([call]), false, variant);
    assert.equal(helpers.allToolCallsResolved([rejected, longArgs[0]]), false, variant);
  }
});

test("request builders emit assistant tool_calls and role tool feedback with rejection text", () => {
  const messages = [
    { role: "user", content: "检查磁盘" },
    {
      role: "assistant",
      content: "",
      toolCalls: [
        {
          id: "call_ok",
          function: { name: "terminal_execute", arguments: '{"cmd":"df -h"}' },
          policy: "ask",
          status: "approved",
          supported: true,
          result: { content: "Filesystem 100G", summary: "ok" }
        },
        {
          id: "call_no",
          function: { name: "file_write", arguments: '{"path":"/etc/x"}' },
          policy: "ask",
          status: "rejected",
          supported: true,
          feedback: "用户拒绝执行"
        }
      ]
    }
  ];
  for (const [variant, helpers, builder] of [
    ["workspace", loadAppHelpers(), (api, input) => api.buildChatRequestMessages(input)],
    ["desktop", loadDesktopHelpers(), (api, input) => api.prepareDesktopAiRequestMessages(input)]
  ]) {
    const request = builder(helpers, messages);
    assert.equal(request.length, 4, variant);
    assert.deepEqual(Array.from(request, (entry) => entry.role), [
      "user",
      "assistant",
      "tool",
      "tool"
    ], variant);
    assert.equal(request[1].tool_calls.length, 2, variant);
    assert.equal(request[1].tool_calls[0].id, "call_ok", variant);
    assert.equal(request[1].tool_calls[0].function.name, "terminal_execute", variant);
    assert.equal(request[1].tool_calls[0].function.arguments, '{"cmd":"df -h"}', variant);
    assert.equal(request[2].tool_call_id, "call_ok", variant);
    assert.equal(request[2].content, "Filesystem 100G", variant);
    assert.equal(request[3].tool_call_id, "call_no", variant);
    assert.equal(request[3].content, "用户拒绝执行", variant);
  }
});

test("workspace tool policy summary and cards disable missing-node actions and escape results", () => {
  const helpers = loadAppHelpers();
  const state = helpers.state;
  state.booted = true;
  state.view = "ai";
  state.aiTab = "chat";
  state.data.providers = [{ id: "p1", name: "P1", enable: 1, models: [{ model_id: "m1" }] }];
  state.data.machines = [
    { id: "node-online", name: "在线节点", ip: "10.0.0.8", statusState: "online", online: true },
    { id: "node-offline", name: "离线节点", ip: "10.0.0.9", statusState: "offline", online: false }
  ];
  state.data.agentTools = helpers.normalizeAgentTools({
    items: [
      {
        key: "terminal_execute",
        label: "终端命令",
        policy: "ask",
        supported: true,
        requiresMachine: true,
        risk: "high"
      },
      { key: "file_write", label: "写文件", policy: "excluded", supported: true },
      { key: "docker_manage", label: "容器", policy: "ask", supported: false }
    ]
  });
  state.chat.targetMachineId = "";
  state.chat.sending = false;
  state.chat.messages = [
    { role: "user", content: "执行检查" },
    {
      role: "assistant",
      content: "",
      toolRound: 0,
      toolCalls: [
        {
          id: "call_machine",
          function: { name: "terminal_execute", arguments: '{"cmd":"uptime"}' },
          policy: "ask",
          supported: true,
          requiresMachine: true,
          risk: "high"
        },
        {
          id: "call_excluded",
          function: { name: "file_write", arguments: "{}" },
          policy: "excluded",
          supported: true
        },
        {
          id: "call_unsupported",
          function: { name: "docker_manage", arguments: "{}" },
          policy: "ask",
          supported: false
        }
      ]
    }
  ];
  const noNodeHtml = helpers.renderAiChatPane();
  assert.match(noNodeHtml, /data-ai-tool-policy-summary/);
  assert.match(noNodeHtml, /启用 1\/3/);
  assert.match(noNodeHtml, /未选择目标节点/);
  assert.match(noNodeHtml, /在线节点/);
  assert.equal(noNodeHtml.includes("离线节点"), false);
  assert.match(noNodeHtml, /data-action="approve-tool-call"[^>]*disabled/);
  assert.match(noNodeHtml, /请选择目标节点/);
  assert.match(noNodeHtml, /data-tool-status="disabled"/);
  assert.match(noNodeHtml, /该工具当前不受支持/);

  state.chat.targetMachineId = "node-online";
  const withNodeHtml = helpers.renderAiChatPane();
  assert.match(withNodeHtml, /data-action="approve-tool-call"[^>]*data-message-index="1" data-tool-index="0"/);
  assert.doesNotMatch(withNodeHtml, /data-message-index="1" data-tool-index="0" aria-label="[^"]*"[^>]*disabled/);

  state.chat.messages = [{
    role: "assistant",
    content: "已完成",
    needsManualContinue: true,
    toolCalls: [
      {
        id: "call_done",
        function: { name: "terminal_execute", arguments: '{"cmd":"<b>x</b>"}' },
        policy: "ask",
        supported: true,
        status: "approved",
        result: {
          content: "<script>alert(1)</script>",
          summary: "<b>summary</b>",
          truncated: true
        }
      }
    ]
  }];
  const resultHtml = helpers.renderAiChatPane();
  assert.match(resultHtml, /ai-tool-limit-note/);
  assert.match(resultHtml, /data-action="continue-chat-tools"/);
  assert.equal(resultHtml.includes("<script>alert(1)</script>"), false);
  assert.match(resultHtml, /&lt;script&gt;alert\(1\)&lt;\/script&gt;/);
  assert.equal(resultHtml.includes("<b>summary</b>"), false);
  assert.match(resultHtml, /已截断/);
  assert.match(resultHtml, /&lt;b&gt;x&lt;\/b&gt;/);
});

test("workspace runtime executes auto tools once, rejects with tool feedback and enforces four-round continuation", async () => {
  const helpers = loadAppHelpers();
  const state = helpers.state;
  const orbitApi = helpers.__window.OrbitApi;
  const resetChat = (draft, targetMachineId = "node-1") => {
    state.chat.messages = [];
    state.chat.draft = draft;
    state.chat.attachments = [];
    state.chat.sending = false;
    state.chat.controller = null;
    state.chat.requestSeq = 0;
    state.chat.providerId = "p1";
    state.chat.model = "m1";
    state.chat.targetMachineId = targetMachineId;
    state.chat.useKnowledge = false;
  };
  state.booted = true;
  state.locking = false;
  state.view = "ai";
  state.aiTab = "chat";
  state.service = { running: true, gmPort: 12345, multiPort: 12346, defaultPort: 21789 };
  state.prefs.soundEnabled = false;
  state.data.providers = [{
    id: "p1",
    name: "Smoke Model",
    enable: 1,
    models: [{ model_id: "m1" }]
  }];
  state.data.machines = [{
    id: "node-1",
    name: "Node One",
    ip: "10.0.0.8",
    statusState: "online",
    online: true
  }];
  state.data.agentTools = helpers.normalizeAgentTools({
    items: [
      { key: "file_read", label: "文件读取", policy: "auto", supported: true, requiresMachine: false },
      { key: "terminal_execute", label: "终端", policy: "ask", supported: true, requiresMachine: true }
    ]
  });

  const streamPayloads = [];
  const toolRequests = [];
  let streamStep = 0;
  orbitApi.gmStream = async (route, payload) => {
    streamPayloads.push({ route, payload });
    streamStep += 1;
    if (streamStep === 1) {
      return {
        content: "",
        toolCalls: [{
          id: "auto_1",
          type: "function",
          function: { name: "file_read", arguments: '{"path":"/tmp/demo.txt"}' },
          policy: "auto",
          supported: true,
          requiresMachine: false,
          risk: "low"
        }]
      };
    }
    return { content: "自动执行完成", toolCalls: [] };
  };
  orbitApi.gmPost = async (route, payload) => {
    toolRequests.push({ route, payload });
    assert.equal(route, "/api/gmai/tool_call");
    return {
      ok: true,
      toolKey: "file_read",
      policy: "auto",
      content: "file-body",
      summary: "read ok",
      truncated: false,
      durationMs: 4
    };
  };
  resetChat("读取演示文件");
  await helpers.runChatCompletion({ appendUser: true });
  assert.equal(streamPayloads.length, 2);
  assert.equal(toolRequests.length, 1);
  assert.equal(toolRequests[0].payload.tool_key, "file_read");
  assert.equal(toolRequests[0].payload.machine_id, "node-1");
  assert.equal(toolRequests[0].payload.approved, true);
  assert.deepEqual({ ...toolRequests[0].payload.arguments }, { path: "/tmp/demo.txt" });
  assert.equal(streamPayloads[0].payload.machine_id, "node-1");
  assert.equal(streamPayloads[1].payload.messages.some((message) => message.role === "tool"), true);
  const autoAssistant = state.chat.messages.find((message) =>
    message.role === "assistant" && message.toolCalls?.length
  );
  assert.equal(autoAssistant.toolCalls[0].status, "approved");
  assert.equal(autoAssistant.toolCalls[0].result.content, "file-body");
  assert.equal(state.chat.messages.at(-1).content, "自动执行完成");
  assert.equal(state.chat.sending, false);

  streamPayloads.length = 0;
  toolRequests.length = 0;
  streamStep = 0;
  orbitApi.gmStream = async (route, payload) => {
    streamPayloads.push({ route, payload });
    streamStep += 1;
    if (streamStep === 1) {
      return {
        content: "",
        toolCalls: [{
          id: "ask_1",
          type: "function",
          function: { name: "terminal_execute", arguments: '{"command":"uptime"}' },
          policy: "ask",
          supported: true,
          requiresMachine: true,
          risk: "high"
        }]
      };
    }
    return { content: "拒绝后已继续", toolCalls: [] };
  };
  resetChat("执行终端命令");
  await helpers.runChatCompletion({ appendUser: true });
  assert.equal(orbitApi && toolRequests.length, 0);
  assert.equal(state.chat.sending, false);
  assert.equal(state.chat.messages[1].toolCalls[0].status, "pending");
  await helpers.rejectToolCall(1, 0);
  assert.equal(toolRequests.length, 0);
  assert.equal(state.chat.messages[1].toolCalls[0].status, "rejected");
  assert.equal(state.chat.messages[1].toolCalls[0].feedback, "用户拒绝执行");
  assert.equal(streamPayloads.length, 2);
  const rejectionMessages = streamPayloads[1].payload.messages;
  const rejectionTool = rejectionMessages.find((message) =>
    message.role === "tool" && message.tool_call_id === "ask_1"
  );
  assert.equal(rejectionTool.content, "用户拒绝执行");
  assert.equal(state.chat.messages.at(-1).content, "拒绝后已继续");

  streamPayloads.length = 0;
  toolRequests.length = 0;
  streamStep = 0;
  orbitApi.gmStream = async (route, payload) => {
    streamPayloads.push({ route, payload });
    streamStep += 1;
    if (streamStep === 1) {
      return {
        content: "",
        toolCalls: [{
          id: "ask_approve",
          type: "function",
          function: { name: "terminal_execute", arguments: '{"command":"uptime"}' },
          policy: "ask",
          supported: true,
          requiresMachine: true,
          risk: "high"
        }]
      };
    }
    return { content: "批准执行后完成", toolCalls: [] };
  };
  orbitApi.gmPost = async (route, payload) => {
    toolRequests.push({ route, payload });
    return {
      ok: true,
      toolKey: "terminal_execute",
      policy: "ask",
      content: "up 1 day",
      summary: "uptime ok",
      truncated: false
    };
  };
  resetChat("批准终端命令");
  await helpers.runChatCompletion({ appendUser: true });
  assert.equal(state.chat.messages[1].toolCalls[0].status, "pending");
  await helpers.approveToolCall(1, 0);
  assert.equal(toolRequests.length, 1);
  assert.equal(toolRequests[0].payload.approved, true);
  assert.equal(toolRequests[0].payload.machine_id, "node-1");
  assert.equal(state.chat.messages[1].toolCalls[0].status, "approved");
  assert.equal(state.chat.messages[1].toolCalls[0].result.content, "up 1 day");
  assert.equal(state.chat.messages.at(-1).content, "批准执行后完成");
  assert.equal(streamPayloads.length, 2);

  streamPayloads.length = 0;
  toolRequests.length = 0;
  streamStep = 0;
  let forceFinal = false;
  let round = 0;
  orbitApi.gmStream = async (route, payload) => {
    streamPayloads.push({ route, payload });
    if (forceFinal) {
      return { content: "手动继续后的回答", toolCalls: [] };
    }
    round += 1;
    return {
      content: "",
      toolCalls: [{
        id: `round_${round}`,
        type: "function",
        function: { name: "file_read", arguments: '{"path":"/tmp/loop.txt"}' },
        policy: "auto",
        supported: true,
        requiresMachine: false,
        risk: "low"
      }]
    };
  };
  orbitApi.gmPost = async (route, payload) => {
    toolRequests.push({ route, payload });
    return {
      ok: true,
      toolKey: "file_read",
      policy: "auto",
      content: `body-${toolRequests.length}`,
      summary: "ok",
      truncated: false
    };
  };
  resetChat("循环读取");
  await helpers.runChatCompletion({ appendUser: true });
  assert.equal(streamPayloads.length, helpers.MAX_TOOL_CALL_ROUNDS + 1);
  assert.equal(toolRequests.length, helpers.MAX_TOOL_CALL_ROUNDS + 1);
  const limitAssistant = state.chat.messages.at(-1);
  assert.equal(limitAssistant.needsManualContinue, true);
  assert.match(helpers.renderAiChatPane(), /data-action="continue-chat-tools"/);
  const manualIndex = state.chat.messages.length - 1;
  forceFinal = true;
  await helpers.continueChatTools(manualIndex);
  assert.equal(state.chat.messages.at(-1).content, "手动继续后的回答");
  assert.equal(state.chat.messages.at(-1).needsManualContinue, false);
});

test("workspace audit helpers redact, filter and export without attachment or secret bodies", () => {
  const helpers = loadAppHelpers();
  const secretArgs = JSON.stringify({
    command: "curl -H 'Authorization: Bearer TOKEN-ABC-123456' https://example.test",
    password: "pw-never-store",
    content: `attachment body ${"x".repeat(10_000)}`
  });
  const text = helpers.sanitizeAuditText(
    "api_key=sk-live-1234567890 password=hunter2 " + "z".repeat(1_000),
    120
  );
  assert.equal(text.includes("sk-live-1234567890"), false);
  assert.equal(text.includes("hunter2"), false);
  assert.ok(text.length <= 120);
  assert.match(text, /REDACTED/);
  const redacted = helpers.redactAuditValue(JSON.parse(secretArgs));
  assert.equal(redacted.password, "[REDACTED]");
  assert.equal(redacted.content.length <= 260, true);
  const call = {
    id: "call_audit",
    name: "terminal_execute",
    arguments: secretArgs,
    policy: "ask",
    risk: "high",
    riskLabel: "高风险",
    status: "approved",
    result: {
      summary: "completed token=RESULT_TOKEN_123",
      content: "RESULT-CONTENT-MUST-NOT-EXPORT"
    },
    durationMs: 42
  };
  const entry = helpers.auditToolText(call, "approved");
  assert.equal(JSON.stringify(entry).includes("pw-never-store"), false);
  assert.equal(JSON.stringify(entry).includes("RESULT-CONTENT-MUST-NOT-EXPORT"), false);
  assert.equal(entry.durationMs, 42);
  assert.equal(entry.decision, "approved");

  const log = {
    version: 1,
    entries: [
      { ...entry, id: "a1", at: 100, decision: "approved", status: "approved", tool: "terminal_execute" },
      { ...entry, id: "a2", at: 90, decision: "rejected", status: "rejected", tool: "file_read" },
      { ...entry, id: "a3", at: 80, decision: "auto", status: "approved", tool: "file_read" }
    ]
  };
  const filtered = helpers.filterAiAuditLog(log.entries, {
    auditQuery: "FILE",
    auditDecision: "all",
    auditStatus: "all",
    auditTool: "all"
  });
  assert.deepEqual(Array.from(filtered, (item) => item.id), ["a2", "a3"]);
  const json = helpers.exportAiAuditLog(filtered, "json", 1234);
  assert.match(json.content, /orbitdesk-ai-audit/);
  assert.equal(json.count, 2);
  assert.equal(json.content.includes("RESULT-CONTENT-MUST-NOT-EXPORT"), false);
  const markdown = helpers.exportAiAuditLog(filtered, "markdown", 1234);
  assert.match(markdown.content, /^# /);
  assert.equal(markdown.filename.endsWith(".md"), true);
});

test("workspace context compression keeps recent messages and fits a strict budget", () => {
  const helpers = loadAppHelpers();
  const messages = Array.from({ length: 9 }, (_, index) => ({
    role: index % 2 ? "assistant" : "user",
    content: `message-${index} ${"m".repeat(900)}`
  }));
  messages[7] = {
    role: "assistant",
    content: "recent tool assistant",
    toolCalls: [{
      id: "call_recent",
      name: "file_read",
      arguments: '{"path":"/tmp/latest"}',
      policy: "auto",
      status: "approved",
      supported: true,
      result: { content: "RECENT-TOOL-FEEDBACK", summary: "latest tool result" }
    }]
  };
  const compressed = helpers.compressChatContext(messages, {
    maxChars: 1_500,
    recentMessages: 4
  });
  assert.equal(compressed.compressed, true);
  assert.ok(compressed.compressedChars <= 1_500);
  assert.equal(compressed.summary.role, "system");
  assert.equal(compressed.recent.length, 4);
  assert.equal(compressed.keptRecentCount, 4);
  assert.equal(compressed.summarizedCount, 5);
  assert.equal(compressed.recent.some((message) => message.role === "assistant" && message.toolCalls?.length), true);
  const built = helpers.buildChatRequestMessages([
    compressed.summary,
    ...compressed.recent
  ]);
  assert.equal(built[0].role, "system");
  assert.equal(
    built.some((message) =>
      message.role === "tool" && message.content === "RECENT-TOOL-FEEDBACK"
    ),
    true
  );
  const under = helpers.compressChatContext(messages.slice(0, 3), {
    maxChars: 100_000,
    recentMessages: 4
  });
  assert.equal(under.compressed, false);
  assert.equal(under.summarizedCount, 0);
});
