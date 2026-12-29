const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const root = path.join(__dirname, "..");
const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");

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
      createElement: () => ({
        style: {},
        dataset: {},
        classList: { add() {}, remove() {}, toggle() {} },
        addEventListener() {},
        removeEventListener() {},
        querySelector: () => null,
        querySelectorAll: () => [],
        appendChild() {},
        remove() {}
      }),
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
    URL
  };
  context.window.window = context.window;
  context.window.document = context.document;
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "desktop.js" });
  return context.window.OrbitDesktop.__test;
}

test("desktop AI streaming and conversation management are wired without blocking chat or external resources", () => {
  const desktop = read("src/renderer/desktop.js");
  const css = read("src/renderer/desktop.css");
  assert.match(desktop, /gmStream\("\/api\/gmai\/chat_stream"/);
  assert.doesNotMatch(desktop, /gmPost\("\/api\/gmai\/chat"/);
  assert.match(desktop, /createAiRequestGuard\(/);
  assert.match(desktop, /AbortController/);
  assert.match(desktop, /signal: token\.controller\?\.signal/);
  assert.match(desktop, /onDelta: \(delta\) =>/);
  assert.match(desktop, /requestGuard\.isCurrent\(token\)/);
  assert.match(desktop, /mergeAiStreamDelta\(assistant, delta\)/);
  assert.match(desktop, /mergeAiStreamResult\(assistant, result\)/);
  assert.match(desktop, /requestGuard\.cancel\(/);
  assert.match(desktop, /win\.cleanup\.push\(\(\) => \{[\s\S]*stopGeneration\(/);
  assert.match(desktop, /const clearConversation = \(\) => \{[\s\S]*stopGeneration\(/);
  assert.match(desktop, /const switchSession = \(sessionId, fromDialog = false\) => \{[\s\S]*stopGeneration\(/);
  assert.match(desktop, /data-od-ai-stop/);
  assert.match(desktop, /data-od-ai-regenerate/);
  assert.match(desktop, /data-od-ai-reasoning|od-ai-reasoning/);
  assert.match(desktop, /od-ai-message-status is-stopped/);
  assert.match(desktop, /od-ai-message-status is-error/);
  assert.match(desktop, /data-od-ai-session-open/);
  assert.match(desktop, /data-od-ai-new-session/);
  assert.match(desktop, /data-od-ai-session-search/);
  assert.match(desktop, /data-od-ai-compression/);
  assert.match(desktop, /data-od-ai-audit-open/);
  assert.match(desktop, /data-od-ai-audit-search/);
  assert.match(desktop, /data-od-ai-audit-export="json"/);
  assert.match(desktop, /data-od-ai-audit-clear/);
  assert.match(desktop, /recordDesktopAudit\(/);
  assert.match(desktop, /compressAiContextMessages\(/);
  assert.match(desktop, /data-od-ai-session-rename-form/);
  assert.match(desktop, /data-od-ai-session-menu/);
  assert.match(desktop, /导出 JSON/);
  assert.match(desktop, /导出 Markdown/);
  assert.match(desktop, /createObjectURL/);
  assert.match(desktop, /link\.download = exportData\.filename/);
  assert.match(desktop, /trapModalFocus\(event, card\)/);
  assert.match(desktop, /getFocusableElements\(card\)/);
  assert.match(desktop, /backToSessionList/);
  assert.match(desktop, /escapeHtml\(session\.title\)/);
  assert.match(desktop, /renderMessageBody[\s\S]*escapeHtml\(reasoning\)/);
  assert.match(desktop, /use_knowledge: Boolean\(win\.data\.useKnowledge\)/);
  assert.match(desktop, /MAX_AI_CONTEXT_REQUEST_CHARS = 240_000/);
  assert.match(desktop, /prepareDesktopAiRequestMessages/);
  assert.match(desktop, /renderCitations/);
  assert.doesNotMatch(desktop, /<script\b|<link\b/i);
  assert.match(desktop, /toolCalls/);
  assert.match(css, /\.od-ai-reasoning/);
  assert.match(css, /\.od-ai-stream-cursor/);
  assert.match(css, /\.od-ai-message-status\.is-stopped/);
  assert.match(css, /\.od-ai-message-status\.is-error/);
  assert.match(css, /\.od-ai-session-list/);
  assert.match(css, /\.od-ai-session-row\.is-active/);
  assert.match(css, /\.od-ai-session-search-row/);
  assert.match(css, /\.od-ai-context-compression/);
  assert.match(css, /\.od-ai-audit-card/);
});

test("AI session normalization migrates legacy history, trims limits, cleans empty sessions and strips attachment bodies", () => {
  const helpers = loadDesktopHelpers();
  const legacyMessages = Array.from({ length: 70 }, (_, index) => {
    const role = index % 2 === 0 ? "user" : "assistant";
    if (role === "user") {
      return {
        role,
        content: `legacy-${index}`,
        attachments: [{
          name: "secret.txt",
          path: "/srv/secret.txt",
          type: "file",
          size: 12,
          content: "DO-NOT-PERSIST",
          truncated: true
        }],
        at: 1_000 + index
      };
    }
    return {
      role,
      content: `answer-${index}`,
      reasoning: `reason-${index}`,
      citations: [{ index: index, name: "Doc", snippet: "Snippet" }],
      at: 1_000 + index
    };
  });
  const migrated = helpers.normalizeAiStore({
    providerId: " provider-1 ",
    model: "model-1",
    useKnowledge: false,
    messages: legacyMessages
  }, { now: 5_000, restoreAttachments: true });
  assert.equal(migrated.version, 2);
  assert.equal(migrated.providerId, "provider-1");
  assert.equal(migrated.model, "model-1");
  assert.equal(migrated.useKnowledge, false);
  assert.equal(migrated.activeSessionId, "ai_session_legacy_1");
  assert.equal(migrated.sessions.length, 1);
  assert.equal(migrated.sessions[0].messages.length, 60);
  assert.equal(migrated.sessions[0].title, "legacy-10");
  const migratedAttachment = migrated.sessions[0].messages[0].attachments[0];
  assert.equal(migratedAttachment.name, "secret.txt");
  assert.equal(migratedAttachment.path, "/srv/secret.txt");
  assert.equal(migratedAttachment.content, "");
  assert.equal(migratedAttachment.restored, true);
  assert.equal(JSON.stringify(migrated).includes("DO-NOT-PERSIST"), false);

  const many = [];
  for (let index = 0; index < 30; index += 1) {
    many.push({
      id: `ai_session_test_${index}`,
      title: index === 1 ? `  ../../标题\n${"长".repeat(80)}` : `会话 ${index}`,
      createdAt: 10 + index,
      updatedAt: 100 + index,
      messages: [{ role: "user", content: `hello-${index}`, at: 100 + index }]
    });
  }
  many.push({ id: "ai_session_empty", title: "空", messages: [] });
  many.push({
    id: "ai_session_duplicate",
    title: "重复一",
    updatedAt: 999,
    messages: [{ role: "user", content: "one", at: 999 }]
  });
  many.push({
    id: "ai_session_duplicate",
    title: "重复二",
    updatedAt: 998,
    messages: [{ role: "user", content: "two", at: 998 }]
  });
  const normalized = helpers.normalizeAiStore({
    activeSessionId: "ai_session_test_2",
    sessions: many
  }, { now: 2_000, restoreAttachments: true });
  assert.equal(normalized.sessions.length, 24);
  assert.equal(normalized.sessions.some((session) => session.id === "ai_session_empty"), false);
  assert.equal(normalized.sessions.some((session) => session.id === "ai_session_test_2"), true);
  assert.equal(normalized.activeSessionId, "ai_session_test_2");
  const duplicateIds = normalized.sessions
    .filter((session) => session.id.startsWith("ai_session_duplicate"))
    .map((session) => session.id);
  assert.equal(duplicateIds.length, 2);
  assert.notEqual(duplicateIds[0], duplicateIds[1]);
  assert.equal(
    helpers.normalizeAiSessionTitle(`  ../\n标题\u0000${"x".repeat(100)}`).length,
    60
  );
  assert.equal(
    helpers.normalizeAiStore({ activeSessionId: "missing", sessions: many.slice(0, 2) }).activeSessionId,
    "ai_session_test_1"
  );
  const preferencesOnly = helpers.normalizeAiStore({
    providerId: "provider-keep",
    model: "model-keep",
    useKnowledge: false
  }, { now: 9_000 });
  assert.equal(preferencesOnly.sessions.length, 0);
  assert.equal(preferencesOnly.activeSessionId, "");
  assert.equal(preferencesOnly.providerId, "provider-keep");
  assert.equal(preferencesOnly.model, "model-keep");
  assert.equal(preferencesOnly.useKnowledge, false);
});

test("AI stream merge preserves partial content, caps lengths and handles stale or cancelled requests", () => {
  const helpers = loadDesktopHelpers();
  const merged = helpers.mergeAiStreamDelta({
    role: "assistant",
    content: "hello",
    reasoning: "think",
    citations: []
  }, {
    content: " world\u0000",
    reasoning: " more\u0000"
  });
  assert.equal(merged.content, "hello world");
  assert.equal(merged.reasoning, "think more");

  const capped = helpers.mergeAiStreamDelta({
    content: "a".repeat(199_995),
    reasoning: "b".repeat(79_995)
  }, {
    content: "123456789",
    reasoning: "123456789"
  });
  assert.equal(capped.content.length, 200_000);
  assert.equal(capped.reasoning.length, 80_000);

  const citations = Array.from({ length: 30 }, (_, index) => ({
    index: index + 1,
    name: `Doc ${index + 1}`,
    snippet: "snippet"
  }));
  const preserved = helpers.mergeAiStreamResult({
    content: "partial answer",
    reasoning: "partial thought",
    streaming: true
  }, {
    content: "",
    reasoning: "",
    citations
  });
  assert.equal(preserved.content, "partial answer");
  assert.equal(preserved.reasoning, "partial thought");
  assert.equal(preserved.citations.length, 24);
  assert.equal(preserved.streaming, false);
  assert.equal(preserved.error, false);
  assert.equal(preserved.stopped, false);

  const final = helpers.mergeAiStreamResult(preserved, {
    content: "final answer",
    reasoning: "final thought",
    citations: [{ index: 1, name: "Final", snippet: "done" }]
  });
  assert.equal(final.content, "final answer");
  assert.equal(final.reasoning, "final thought");
  assert.equal(final.citations.length, 1);
  assert.equal(final.citations[0].name, "Final");

  class FakeController {
    constructor() {
      this.signal = { aborted: false };
      this.abortReason = null;
    }

    abort(reason) {
      this.signal.aborted = true;
      this.abortReason = reason;
    }
  }
  const guard = helpers.createAiRequestGuard(FakeController);
  const first = guard.begin({ tag: "first" });
  assert.equal(guard.isCurrent(first), true);
  const second = guard.begin({ tag: "second" });
  assert.equal(first.controller.signal.aborted, true);
  assert.equal(guard.isCurrent(first), false);
  assert.equal(guard.isCurrent(second), true);
  assert.equal(guard.sequence, 2);
  const cancelled = guard.cancel("stop");
  assert.equal(cancelled, second);
  assert.equal(second.controller.signal.aborted, true);
  assert.equal(second.controller.abortReason, "stop");
  assert.equal(guard.isCurrent(second), false);
  assert.equal(guard.sequence, 3);
  const third = guard.begin({ tag: "third" });
  assert.equal(guard.isCurrent(second), false);
  assert.equal(guard.isCurrent(third), true);
  assert.equal(guard.finish(third), true);
  assert.equal(guard.isCurrent(third), false);
  assert.equal(guard.finish(third), false);

  let visible = { content: "partial", reasoning: "" };
  const applyDelta = (token, delta) => {
    if (!guard.isCurrent(token)) return false;
    visible = helpers.mergeAiStreamDelta(visible, delta);
    return true;
  };
  const raceOne = guard.begin({ tag: "race-one" });
  assert.equal(applyDelta(raceOne, { content: "-A" }), true);
  guard.cancel("stop");
  assert.equal(applyDelta(raceOne, { content: "-STALE" }), false);
  const raceTwo = guard.begin({ tag: "race-two" });
  assert.equal(applyDelta(raceOne, { content: "-STILL-STALE" }), false);
  assert.equal(applyDelta(raceTwo, { content: "-B" }), true);
  assert.equal(visible.content, "partial-A-B");

  const requestMessages = helpers.prepareDesktopAiRequestMessages([
    { role: "user", content: "question" },
    { role: "assistant", content: "partial", stopped: true },
    { role: "assistant", content: "broken", error: true }
  ]);
  assert.deepEqual(Array.from(requestMessages, (message) => message.role), ["user"]);
});

test("AI session export produces sanitized JSON and Markdown without attachment bodies", () => {
  const helpers = loadDesktopHelpers();
  const now = Date.UTC(2026, 11, 27, 12, 34, 56);
  const session = {
    id: "ai_session_export_1",
    title: "../../<script>\n导出会话",
    createdAt: now - 2_000,
    updatedAt: now - 1_000,
    messages: [
      {
        role: "user",
        content: "请总结 `notes`",
        attachments: [{
          name: "secret.txt",
          path: "/srv/secret.txt",
          type: "file",
          size: 1024,
          truncated: true,
          content: "ATTACHMENT-BODY-MUST-NOT-EXPORT"
        }],
        at: now - 2_000
      },
      {
        role: "assistant",
        content: "结论是 **安全**",
        reasoning: "先检查约束\n再回答",
        citations: [{ index: 1, name: "Runbook", snippet: "Keep secrets local" }],
        stopped: true,
        at: now - 1_000
      }
    ]
  };
  const json = helpers.buildAiSessionExport(session, "json", { now });
  assert.equal(json.format, "json");
  assert.match(json.mime, /application\/json/);
  assert.match(json.filename, /\.json$/);
  assert.equal(/[\\/]/.test(json.filename), false);
  assert.equal(json.filename.includes(".."), false);
  assert.equal(json.messageCount, 2);
  assert.equal(json.content.includes("ATTACHMENT-BODY-MUST-NOT-EXPORT"), false);
  const parsed = JSON.parse(json.content);
  assert.equal(parsed.format, "orbitdesk-ai-session");
  assert.equal(parsed.version, 2);
  assert.equal(parsed.session.messages[0].attachments[0].name, "secret.txt");
  assert.equal("content" in parsed.session.messages[0].attachments[0], false);
  assert.equal(parsed.session.messages[1].reasoning, "先检查约束\n再回答");
  assert.equal(parsed.session.messages[1].stopped, true);

  const markdown = helpers.buildAiSessionExport(session, "markdown", { now });
  assert.equal(markdown.format, "markdown");
  assert.match(markdown.mime, /text\/markdown/);
  assert.match(markdown.filename, /\.md$/);
  assert.match(markdown.content, /^# /);
  assert.match(markdown.content, /secret\.txt/);
  assert.match(markdown.content, /附件（仅元数据）/);
  assert.match(markdown.content, /思考过程/);
  assert.match(markdown.content, /先检查约束/);
  assert.match(markdown.content, /状态：已停止生成/);
  assert.match(markdown.content, /Runbook/);
  assert.equal(markdown.content.includes("ATTACHMENT-BODY-MUST-NOT-EXPORT"), false);

  const manyMessages = Array.from({ length: 70 }, (_, index) => ({
    role: index % 2 === 0 ? "user" : "assistant",
    content: `message-${index}`,
    at: now + index
  }));
  const truncated = helpers.buildAiSessionExport({
    id: "ai_session_export_long",
    title: "长会话",
    messages: manyMessages
  }, "json", { now });
  assert.equal(truncated.messageCount, 60);
  assert.equal(JSON.parse(truncated.content).session.messages[0].content, "message-10");
});

test("AI tool audit redacts secrets, truncates large fields, caps entries and filters exports", () => {
  const helpers = loadDesktopHelpers();
  const now = Date.UTC(2026, 11, 27, 12, 34, 56);
  const audit = helpers.createAiAuditEntry({
    id: "audit_secret",
    at: now,
    tool: "terminal_execute",
    policy: "ask",
    risk: "high",
    decision: "approved",
    status: "approved",
    node: "prod-node",
    arguments: {
      command: "curl -H 'Authorization: Bearer TOPSECRET123456' https://example.test",
      api_key: "api-key-should-never-persist",
      password: "hunter2",
      content: `ATTACHMENT-BODY\n${"x".repeat(50_000)}`
    },
    result: {
      summary: `ok token=RESULT_SECRET_999 ${"s".repeat(800)}`,
      content: "RESULT-BODY-MUST-NOT-EXPORT"
    },
    durationMs: 37
  }, { now });
  const serialized = JSON.stringify(audit);
  assert.equal(serialized.includes("TOPSECRET123456"), false);
  assert.equal(serialized.includes("api-key-should-never-persist"), false);
  assert.equal(serialized.includes("hunter2"), false);
  assert.equal(serialized.includes("ATTACHMENT-BODY"), false);
  assert.equal(serialized.includes("RESULT-BODY-MUST-NOT-EXPORT"), false);
  assert.ok(audit.argumentsSummary.length <= 360);
  assert.ok(audit.resultSummary.length <= 260);
  assert.match(serialized, /REDACTED|TOPSECRET/);
  assert.equal(audit.durationMs, 37);

  let log = { version: 1, entries: [] };
  for (let index = 0; index < 520; index += 1) {
    log = helpers.appendAiAuditEntry(log, {
      id: `audit_${index}`,
      at: now + index,
      tool: index % 2 ? "file_read" : "terminal_execute",
      policy: "ask",
      risk: index % 3 ? "low" : "high",
      decision: index % 3 === 0 ? "auto" : index % 3 === 1 ? "approved" : "rejected",
      status: index % 4 === 0 ? "error" : "approved",
      arguments: { path: `/tmp/file-${index}.txt` },
      result: { summary: `result-${index}` }
    }, { now });
  }
  assert.equal(log.entries.length, 500);
  assert.equal(log.entries[0].id, "audit_519");
  assert.equal(log.entries.at(-1).id, "audit_20");

  const onlyRejected = helpers.filterAiAuditEntries(log.entries, {
    decision: "rejected",
    status: "all",
    tool: "all",
    query: "file-"
  });
  assert.ok(onlyRejected.length > 0);
  assert.equal(onlyRejected.every((entry) => entry.decision === "rejected"), true);
  assert.equal(new Set(onlyRejected.map((entry) => entry.tool)).size >= 1, true);

  const exportedJson = helpers.exportAiAudit(log, {
    decision: "rejected",
    status: "all",
    tool: "file_read"
  }, "json", { now });
  assert.equal(exportedJson.format, "json");
  assert.equal(exportedJson.count, log.entries.filter((entry) =>
    entry.decision === "rejected" && entry.tool === "file_read"
  ).length);
  assert.match(exportedJson.content, /"format": "orbitdesk-ai-audit"/);
  assert.equal(exportedJson.content.includes("RESULT-BODY-MUST-NOT-EXPORT"), false);

  const exportedMarkdown = helpers.exportAiAudit(log, {}, "markdown", { now });
  assert.equal(exportedMarkdown.format, "markdown");
  assert.equal(exportedMarkdown.count, 500);
  assert.match(exportedMarkdown.content, /^# /);

  const normalized = helpers.normalizeAiAuditLog({
    entries: [{
      id: "legacy_secret",
      tool: "terminal_execute",
      arguments: { token: "LEGACY-TOKEN", cmd: "uptime" },
      result: { content: "LEGACY-BODY" },
      decision: "manual",
      status: "ok"
    }]
  });
  const legacyText = JSON.stringify(normalized);
  assert.equal(legacyText.includes("LEGACY-TOKEN"), false);
  assert.equal(legacyText.includes("LEGACY-BODY"), false);
  assert.equal(normalized.entries[0].decision, "approved");
  assert.equal(normalized.entries[0].status, "approved");
});

test("AI session search matches title, message and tool summaries case-safely", () => {
  const helpers = loadDesktopHelpers();
  const sessions = [
    {
      id: "titled",
      title: "Production Deploy Checklist",
      messages: [{ role: "user", content: "hello" }]
    },
    {
      id: "message",
      title: "日常检查",
      messages: [{ role: "user", content: "请检查 Nginx 配置" }]
    },
    {
      id: "tool",
      title: "工具会话",
      messages: [{
        role: "assistant",
        content: "",
        toolCalls: [{
          name: "terminal_execute",
          status: "approved",
          argumentsPreview: '{"cmd":"systemctl status nginx"}',
          result: { summary: "NGINX active" }
        }]
      }]
    }
  ];
  assert.deepEqual(
    Array.from(helpers.searchAiSessions(sessions, "DEPLOY"), (session) => session.id),
    ["titled"]
  );
  assert.deepEqual(
    Array.from(helpers.searchAiSessions(sessions, "nginx"), (session) => session.id),
    ["message", "tool"]
  );
  assert.deepEqual(
    Array.from(helpers.searchAiSessions(sessions, "systemctl"), (session) => session.id),
    ["tool"]
  );
  assert.equal(helpers.searchAiSessions(sessions, "   ").length, 3);
  assert.equal(helpers.searchAiSessions(sessions, "missing").length, 0);
});

test("AI context compression respects budget, preserves recent messages and tool feedback", () => {
  const helpers = loadDesktopHelpers();
  const messages = Array.from({ length: 10 }, (_, index) => {
    if (index === 8) {
      return {
        role: "user",
        content: "latest request",
        attachments: [{
          name: "latest.txt",
          content: "latest tool feedback",
          path: "/tmp/latest.txt"
        }]
      };
    }
    return {
      role: index % 2 === 0 ? "user" : "assistant",
      content: `${index === 0 ? "SECRET sk-live-1234567890 " : ""}${"L".repeat(1_000)}-${index}`
    };
  });
  const compressed = helpers.compressAiContextMessages(messages, {
    maxChars: 6_000,
    recentMessages: 5
  });
  assert.equal(compressed.compressed, true);
  assert.equal(compressed.keptRecentCount, 5);
  assert.equal(compressed.summarizedCount, 5);
  assert.ok(compressed.compressedChars <= 6_000);
  assert.ok(compressed.originalChars > compressed.compressedChars);
  assert.equal(
    compressed.messages.reduce((sum, message) => sum + message.content.length, 0) <= 6_000,
    true
  );
  const conversationMessages = compressed.messages.filter((message) => message.role !== "system");
  assert.equal(conversationMessages.length >= 5, true);
  assert.equal(JSON.stringify(compressed.messages).includes("latest tool feedback"), true);
  assert.equal(
    conversationMessages.some((message) => /latest request/.test(message.content)),
    true
  );
  assert.equal(JSON.stringify(compressed.messages).includes("sk-live-1234567890"), false);
  assert.equal(
    compressed.messages
      .filter((message) => message.role === "user")
      .some((message) => /latest request/.test(message.content)),
    true
  );

  const untouched = helpers.compressAiContextMessages(messages.slice(0, 4), {
    maxChars: 20_000,
    recentMessages: 4
  });
  assert.equal(untouched.compressed, false);
  assert.equal(untouched.keptRecentCount, 4);
  assert.equal(untouched.messages.length, 4);
});
