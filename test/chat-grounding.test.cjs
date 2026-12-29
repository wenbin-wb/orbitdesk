const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

function request(port, token, route, body = {}, method = "POST") {
  return new Promise((resolve, reject) => {
    const payload = method === "GET" ? null : Buffer.from(JSON.stringify(body));
    const req = http.request({
      host: "127.0.0.1",
      port,
      path: route,
      method,
      headers: {
        ...(payload ? {
          "Content-Type": "application/json",
          "Content-Length": payload.length
        } : {}),
        "X-Orbit-Token": token
      }
    }, (res) => {
      const chunks = [];
      res.on("data", (chunk) => chunks.push(chunk));
      res.on("end", () => {
        try {
          resolve(JSON.parse(Buffer.concat(chunks).toString("utf8")));
        } catch (error) {
          reject(error);
        }
      });
    });
    req.on("error", reject);
    if (payload) req.write(payload);
    req.end();
  });
}

test("Orbit AI chat grounds answers in local knowledge and returns citations", async (context) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-chat-rag-"));
  const knowledgeFile = path.join(root, "runbook.md");
  fs.writeFileSync(knowledgeFile, "Restart gateway with systemctl restart gateway and verify health.");
  const captured = [];
  let knowledgeCalls = 0;
  const aiBackend = {
    async inspectKnowledgeSource(source) {
      return {
        id: source.id,
        name: source.name || "Gateway Runbook",
        note: source.note || "",
        sourceType: "local",
        status: "ready",
        text: "Restart gateway with systemctl restart gateway and verify health.",
        path: source.path || knowledgeFile,
        filename: source.filename || "runbook.md",
        size: fs.statSync(knowledgeFile).size
      };
    },
    async searchKnowledge(input, query, options) {
      knowledgeCalls += 1;
      assert.equal(query, "How do I restart the gateway?");
      assert.equal(options.maxResults, 4);
      assert.equal(input.length, 1);
      return {
        results: [{
          id: input[0].id,
          name: "Gateway Runbook",
          note: "Operations",
          sourceType: "local",
          path: knowledgeFile,
          score: 0.92,
          snippet: "Restart gateway with systemctl restart gateway and verify health."
        }]
      };
    },
    async chat(provider, messages) {
      captured.push({ provider, messages });
      return {
        content: "Run `systemctl restart gateway` and verify health. [1]",
        usage: {},
        model: "test-model",
        finishReason: "stop",
        toolCalls: []
      };
    }
  };
  const service = createLocalService({ dataDir: root, aiBackend });
  const ports = await service.start(0);
  const token = ports.accessToken;
  context.after(async () => {
    await ports.close();
    fs.rmSync(root, { recursive: true, force: true });
  });

  await request(ports.multiPort, token, "/api/gmai/provider_add", {
    name: "Test Model",
    provider: "openai",
    endpoint: "http://127.0.0.1:11434/v1",
    api_key: "test",
    enable: 1,
    models: [{ model_id: "test-model", model_name: "Test", context_len: 32 }]
  });
  await request(ports.multiPort, token, "/api/gmai/knowledge_add", {
    path: knowledgeFile,
    filename: "runbook.md",
    name: "Gateway Runbook",
    note: "Operations"
  });

  const grounded = await request(ports.multiPort, token, "/api/gmai/chat", {
    provider_id: 1,
    model: "test-model",
    use_knowledge: true,
    messages: [{
      role: "user",
      content: "How do I restart the gateway?"
    }]
  });
  assert.equal(grounded.code, 200);
  assert.equal(grounded.data.knowledgeUsed, true);
  assert.equal(grounded.data.citations.length, 1);
  assert.equal(grounded.data.citations[0].index, 1);
  assert.equal(grounded.data.citations[0].name, "Gateway Runbook");
  assert.match(grounded.data.citations[0].snippet, /systemctl restart gateway/);
  assert.equal(captured[0].messages[0].role, "system");
  assert.match(captured[0].messages[0].content, /\[1\] Gateway Runbook/);
  assert.match(captured[0].messages[0].content, /cite them as \[1\]/);
  assert.equal(captured[0].messages[1].role, "user");
  assert.equal(knowledgeCalls, 1);

  const ungrounded = await request(ports.multiPort, token, "/api/gmai/chat", {
    provider_id: 1,
    model: "test-model",
    use_knowledge: false,
    messages: [{
      role: "user",
      content: "How do I restart the gateway?"
    }]
  });
  assert.equal(ungrounded.code, 200);
  assert.equal(ungrounded.data.knowledgeUsed, false);
  assert.deepEqual(ungrounded.data.citations, []);
  assert.equal(captured[1].messages.length, 1);
  assert.equal(knowledgeCalls, 1);
});
