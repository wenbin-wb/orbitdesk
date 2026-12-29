const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

function listen(handler) {
  return new Promise((resolve, reject) => {
    const server = http.createServer(handler);
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => resolve({
      server,
      port: server.address().port
    }));
  });
}

test("local service exposes a validated SSE chat stream route", async () => {
  const requests = [];
  const providerServer = await listen(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    requests.push(JSON.parse(Buffer.concat(chunks).toString("utf8")));
    res.writeHead(200, { "Content-Type": "text/event-stream" });
    res.write('data: {"choices":[{"delta":{"reasoning_content":"先检查"}}]}\n\n');
    res.write('data: {"choices":[{"delta":{"content":"流式"}}]}\n\n');
    res.write('data: {"choices":[{"delta":{"content":"回答"},"finish_reason":"stop"}]}\n\n');
    res.end("data: [DONE]\n\n");
  });
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-chat-stream-"));
  const service = createLocalService({ dataDir: dataDirectory });
  const ports = await service.start(0);
  try {
    const addResponse = await fetch(`http://127.0.0.1:${ports.multiPort}/api/gmai/provider_add`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Orbit-Token": ports.accessToken
      },
      body: JSON.stringify({
        name: "Local SSE",
        provider: "openai",
        endpoint: `http://127.0.0.1:${providerServer.port}/v1`,
        api_key: "secret",
        enable: 1,
        models: [{ model_id: "stream-model", name: "Stream" }]
      })
    }).then((response) => response.json());
    assert.equal(addResponse.code, 200);
    const response = await fetch(`http://127.0.0.1:${ports.multiPort}/api/gmai/chat_stream`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Orbit-Token": ports.accessToken
      },
      body: JSON.stringify({
        provider_id: addResponse.data.id,
        model: "stream-model",
        messages: [{ role: "user", content: "hello" }]
      })
    });
    assert.equal(response.status, 200);
    assert.match(response.headers.get("content-type"), /text\/event-stream/);
    const frames = (await response.text())
      .split(/\n\n/)
      .map((frame) => frame.replace(/^data:\s*/, "").trim())
      .filter(Boolean);
    assert.equal(frames.at(-1), "[DONE]");
    const events = frames.slice(0, -1).map((frame) => JSON.parse(frame));
    assert.deepEqual(events.slice(0, 2), [
      { type: "delta", content: "", reasoning: "先检查" },
      { type: "delta", content: "流式", reasoning: "" }
    ]);
    assert.equal(events.at(-1).type, "done");
    assert.equal(events.at(-1).content, "流式回答");
    assert.equal(requests[0].stream, true);
  } finally {
    await ports.close();
    await new Promise((resolve) => providerServer.server.close(resolve));
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});
