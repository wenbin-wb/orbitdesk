const assert = require("node:assert/strict");
const http = require("node:http");
const test = require("node:test");
const {
  createAiBackend,
  extractReasoningText
} = require("../src/ai-backend.cjs");

function listen(handler) {
  return new Promise((resolve, reject) => {
    const server = http.createServer(handler);
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      resolve({
        server,
        url: `http://127.0.0.1:${server.address().port}`
      });
    });
  });
}

function closeServer(server) {
  return new Promise((resolve) => server.close(resolve));
}

test("streamChat parses split SSE frames, reasoning, usage and final content", async () => {
  const requests = [];
  const local = await listen(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    requests.push(JSON.parse(Buffer.concat(chunks).toString("utf8")));
    res.writeHead(200, {
      "Content-Type": "text/event-stream",
      "Cache-Control": "no-cache"
    });
    const frames = [
      'data: {"model":"m1","choices":[{"delta":{"role":"assistant","reasoning_content":"先分析"}}]}\n\n',
      'data: {"choices":[{"delta":{"content":"你好"},"finish_reason":null}]}\n\n',
      'data: {"choices":[{"delta":{"content":"，世界"},"finish_reason":"stop"}],"usage":{"prompt_tokens":4,"completion_tokens":5,"total_tokens":9}}\n\n',
      "data: [DONE]\n\n"
    ];
    for (const frame of frames) {
      const middle = Math.max(1, Math.floor(frame.length / 2));
      res.write(frame.slice(0, middle));
      await new Promise((resolve) => setTimeout(resolve, 5));
      res.write(frame.slice(middle));
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
    res.end();
  });
  try {
    const backend = createAiBackend();
    const deltas = [];
    const result = await backend.streamChat(
      { endpoint: local.url, api_key: "secret", model: "m1" },
      [{ role: "user", content: "hello" }],
      { temperature: 0.2, onDelta: (delta) => deltas.push(delta) }
    );
    assert.equal(requests[0].stream, true);
    assert.equal(requests[0].temperature, 0.2);
    assert.deepEqual(Array.from(deltas), [
      { content: "", reasoning: "先分析" },
      { content: "你好", reasoning: "" },
      { content: "，世界", reasoning: "" }
    ]);
    assert.equal(result.content, "你好，世界");
    assert.equal(result.reasoning, "先分析");
    assert.equal(result.finishReason, "stop");
    assert.equal(result.usage.totalTokens, 9);
  } finally {
    await closeServer(local.server);
  }
});

test("streamChat assembles tool call deltas and accepts JSON fallback responses", async () => {
  const local = await listen(async (req, res) => {
    for await (const _chunk of req) {}
    if (req.url.includes("chat/completions") && req.headers.accept?.includes("text/event-stream")) {
      if (req.headers["x-test-json"] === "1") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({
          model: "fallback",
          choices: [{ message: { content: "完整响应", reasoning_content: "完整思考" }, finish_reason: "stop" }]
        }));
        return;
      }
      res.writeHead(200, { "Content-Type": "text/event-stream" });
      res.write('data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"run","arguments":"{\\"cmd\\":"}}]}}]}\n\n');
      res.write('data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\\"uptime\\"}"}}]}}]}\n\n');
      res.end("data: [DONE]\n\n");
      return;
    }
    res.writeHead(404, { "Content-Type": "application/json" });
    res.end("{}");
  });
  try {
    const backend = createAiBackend();
    const result = await backend.streamChat(
      { endpoint: local.url, api_key: "k", model: "m" },
      [{ role: "user", content: "hi" }]
    );
    assert.equal(result.toolCalls.length, 1);
    assert.equal(result.toolCalls[0].id, "call_1");
    assert.equal(result.toolCalls[0].function.name, "run");
    assert.equal(result.toolCalls[0].function.arguments, '{"cmd":"uptime"}');

    const fallback = await backend.streamChat(
      { endpoint: local.url, api_key: "k", model: "m" },
      [{ role: "user", content: "hi" }],
      { fetchImpl: async (url, options) => {
        const response = await fetch(url, {
          ...options,
          headers: { ...options.headers, "x-test-json": "1" }
        });
        return response;
      } }
    );
    assert.equal(fallback.content, "完整响应");
    assert.equal(fallback.reasoning, "完整思考");
  } finally {
    await closeServer(local.server);
  }
});

test("streamChat supports cancellation and response size limits", async () => {
  const local = await listen(async (req, res) => {
    for await (const _chunk of req) {}
    if (req.headers["x-test-large"] === "1") {
      res.writeHead(200, { "Content-Type": "text/event-stream" });
      res.write(`data: {"choices":[{"delta":{"content":"${"x".repeat(120)}"}}]}\n\n`);
      res.end();
      return;
    }
    res.writeHead(200, { "Content-Type": "text/event-stream" });
    res.write('data: {"choices":[{"delta":{"content":"part"}}]}\n\n');
    await new Promise((resolve) => setTimeout(resolve, 400));
    if (!res.destroyed) res.end("data: [DONE]\n\n");
  });
  try {
    const backend = createAiBackend({ maxResponseBytes: 64 });
    const controller = new AbortController();
    const pending = backend.streamChat(
      { endpoint: local.url, api_key: "k", model: "m" },
      [{ role: "user", content: "hi" }],
      {
        signal: controller.signal,
        fetchImpl: async (url, options) => fetch(url, {
          ...options,
          headers: { ...options.headers, "x-test-large": "1" }
        })
      }
    );
    await assert.rejects(pending, (error) => error.code === "AI_RESPONSE_TOO_LARGE");

    const cancelBackend = createAiBackend();
    const cancelController = new AbortController();
    const delayed = cancelBackend.streamChat(
      { endpoint: local.url, api_key: "k", model: "m" },
      [{ role: "user", content: "hi" }],
      { signal: cancelController.signal }
    );
    setTimeout(() => cancelController.abort(), 30);
    await assert.rejects(delayed, (error) => error.code === "AI_CANCELLED");
  } finally {
    await closeServer(local.server);
  }
});

test("extractReasoningText supports compatibility fields", () => {
  assert.equal(extractReasoningText({ choices: [{ message: { reasoning_content: "A" } }] }), "A");
  assert.equal(extractReasoningText({ choices: [{ message: { reasoning: [{ text: "B" }] } }] }), "B");
  assert.equal(extractReasoningText({ reasoning_content: "C" }), "C");
  assert.equal(extractReasoningText({}), "");
});
