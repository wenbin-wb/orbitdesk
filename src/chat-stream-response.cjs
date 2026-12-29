const {
  decorateToolCalls: decorateAgentToolCalls
} = require("./ai-backend.cjs");

function createChatStreamResponse(options = {}) {
  const aiBackend = options.aiBackend;
  const provider = options.provider;
  const messages = Array.isArray(options.messages) ? options.messages : [];
  const citations = Array.isArray(options.citations) ? options.citations : [];
  const knowledgeUsed = Boolean(options.knowledgeUsed);
  const model = String(options.model || "");
  const temperature = options.temperature;
  const temperatureNumber = typeof temperature === "number" ||
      (typeof temperature === "string" && temperature.trim() !== "")
    ? Number(temperature)
    : Number.NaN;
  const hasTemperature = temperature !== null &&
    temperature !== undefined &&
    temperature !== "" &&
    typeof temperature !== "boolean" &&
    Number.isFinite(temperatureNumber);
  const tools = Array.isArray(options.tools) ? options.tools : undefined;
  const toolPolicies = options.toolPolicies || options.agentTools || options.toolMetadata;
  const customTools = Array.isArray(options.customTools)
    ? options.customTools
    : [];
  const decorateCalls = typeof options.decorateToolCalls === "function"
    ? options.decorateToolCalls
    : (calls) => decorateAgentToolCalls(calls, toolPolicies, customTools);

  return {
    __orbitStream: async (_request, res) => {
      if (!res || res.destroyed || res.writableEnded) return;
      res.setHeader("Content-Type", "text/event-stream; charset=utf-8");
      res.setHeader("Cache-Control", "no-cache, no-transform");
      res.setHeader("Connection", "keep-alive");
      res.setHeader("X-Accel-Buffering", "no");
      res.writeHead(200);

      const controller = new AbortController();
      const abortOnClose = () => {
        if (!res.writableEnded) {
          try {
            controller.abort();
          } catch {}
        }
      };
      res.on?.("close", abortOnClose);
      const send = (payload) => {
        if (res.destroyed || res.writableEnded) return false;
        try {
          res.write(`data: ${JSON.stringify(payload)}\n\n`);
          return true;
        } catch {
          return false;
        }
      };

      try {
        if (!aiBackend || typeof aiBackend.streamChat !== "function") {
          throw Object.assign(new Error("流式对话后端不可用"), {
            code: "AI_STREAM_UNAVAILABLE"
          });
        }
        const streamOptions = {
          model,
          ...(hasTemperature
            ? { temperature: temperatureNumber }
            : {}),
          signal: controller.signal,
          onDelta: (delta) => {
            if (controller.signal.aborted) return;
            if (delta?.content || delta?.reasoning) {
              send({
                type: "delta",
                content: String(delta.content || ""),
                reasoning: String(delta.reasoning || "")
              });
            }
          }
        };
        if (tools !== undefined) streamOptions.tools = tools;
        const result = await aiBackend.streamChat(provider, messages, streamOptions);
        const rawToolCalls = Array.isArray(result?.toolCalls) ? result.toolCalls : [];
        send({
          type: "done",
          content: String(result?.content || ""),
          reasoning: String(result?.reasoning || ""),
          citations,
          knowledgeUsed,
          toolCalls: decorateCalls(rawToolCalls),
          usage: result?.usage || null,
          model: String(result?.model || ""),
          finishReason: result?.finishReason ?? null
        });
        if (!res.destroyed && !res.writableEnded) {
          res.end("data: [DONE]\n\n");
        }
      } catch (error) {
        if (!controller.signal.aborted && !res.destroyed && !res.writableEnded) {
          send({
            type: "error",
            code: error?.code || "AI_STREAM_FAILED",
            message: error?.message || String(error)
          });
          try {
            res.end();
          } catch {}
        }
      } finally {
        res.off?.("close", abortOnClose);
      }
    }
  };
}

module.exports = {
  createChatStreamResponse
};
