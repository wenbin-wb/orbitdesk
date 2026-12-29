const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const test = require("node:test");
const { createChatStreamResponse } = require("../src/chat-stream-response.cjs");

function createResponse() {
  const emitter = new EventEmitter();
  return Object.assign(emitter, {
    headers: {},
    status: 0,
    chunks: [],
    destroyed: false,
    writableEnded: false,
    setHeader(name, value) {
      this.headers[name.toLowerCase()] = value;
    },
    writeHead(status) {
      this.status = status;
    },
    write(chunk) {
      this.chunks.push(String(chunk));
    },
    end(chunk = "") {
      if (chunk) this.chunks.push(String(chunk));
      this.writableEnded = true;
      this.emit("close");
    }
  });
}

function parseFrames(chunks) {
  return chunks.join("")
    .split(/\n\n/)
    .map((frame) => frame.trim())
    .filter(Boolean)
    .map((frame) => frame.replace(/^data:\s*/, ""));
}

test("chat stream response forwards deltas, citations and final metadata as SSE", async () => {
  const response = createResponse();
  const stream = createChatStreamResponse({
    aiBackend: {
      async streamChat(provider, messages, options) {
        assert.equal(provider.id, 7);
        assert.equal(messages.length, 1);
        options.onDelta({ reasoning: "分析", content: "" });
        options.onDelta({ reasoning: "", content: "答案" });
        return {
          content: "答案",
          reasoning: "分析",
          toolCalls: [{ id: "tool_1", function: { name: "inspect" } }],
          model: "m1",
          finishReason: "stop",
          usage: { totalTokens: 3 }
        };
      }
    },
    provider: { id: 7 },
    messages: [{ role: "user", content: "hi" }],
    citations: [{ index: 1, name: "doc" }],
    knowledgeUsed: true,
    model: "m1",
    temperature: 0.2
  });
  await stream.__orbitStream({}, response);
  assert.equal(response.status, 200);
  assert.match(response.headers["content-type"], /text\/event-stream/);
  const frames = parseFrames(response.chunks);
  assert.equal(frames.at(-1), "[DONE]");
  const events = frames.slice(0, -1).map((frame) => JSON.parse(frame));
  assert.deepEqual(events.slice(0, 2), [
    { type: "delta", content: "", reasoning: "分析" },
    { type: "delta", content: "答案", reasoning: "" }
  ]);
  assert.equal(events[2].type, "done");
  assert.equal(events[2].content, "答案");
  assert.equal(events[2].knowledgeUsed, true);
  assert.equal(events[2].toolCalls[0].id, "tool_1");
});

test("chat stream response sends structured errors and aborts on client close", async () => {
  const response = createResponse();
  const stream = createChatStreamResponse({
    aiBackend: {
      async streamChat() {
        throw Object.assign(new Error("模型超时"), { code: "AI_TIMEOUT" });
      }
    },
    provider: { id: 1 },
    messages: [{ role: "user", content: "x" }]
  });
  await stream.__orbitStream({}, response);
  const events = parseFrames(response.chunks).map((frame) => JSON.parse(frame));
  assert.deepEqual(events, [{
    type: "error",
    code: "AI_TIMEOUT",
    message: "模型超时"
  }]);

  const abortResponse = createResponse();
  let aborted = false;
  const abortStream = createChatStreamResponse({
    aiBackend: {
      async streamChat(_provider, _messages, options) {
        return await new Promise((_resolve, reject) => {
          options.signal.addEventListener("abort", () => {
            aborted = true;
            reject(Object.assign(new Error("cancelled"), { code: "AI_CANCELLED" }));
          }, { once: true });
        });
      }
    },
    provider: { id: 1 },
    messages: [{ role: "user", content: "x" }]
  });
  const pending = abortStream.__orbitStream({}, abortResponse);
  abortResponse.destroyed = true;
  abortResponse.emit("close");
  await pending;
  assert.equal(aborted, true);
});
