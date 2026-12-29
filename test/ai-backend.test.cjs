const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const zlib = require("node:zlib");
const {
  createAiBackend,
  normalizeEndpoint,
  endpointUrl,
  isLoopbackHost,
  assertSafeRemoteKnowledgeUrl,
  tokenize,
  rankKnowledgeDocuments,
  extractDocxText
} = require("../src/ai-backend.cjs");

function listen(handler) {
  return new Promise((resolve, reject) => {
    const server = http.createServer(handler);
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      resolve({
        server,
        port: server.address().port,
        url: `http://127.0.0.1:${server.address().port}`
      });
    });
  });
}

function closeServer(server) {
  return new Promise((resolve) => server.close(resolve));
}

function jsonResponse(res, status, payload) {
  res.writeHead(status, {
    "Content-Type": "application/json"
  });
  res.end(JSON.stringify(payload));
}

test("normalizes OpenAI-compatible endpoints without duplicating v1", () => {
  assert.equal(
    normalizeEndpoint("http://127.0.0.1:11434"),
    "http://127.0.0.1:11434/v1"
  );
  assert.equal(
    normalizeEndpoint("http://localhost:8080/v1/"),
    "http://localhost:8080/v1"
  );
  assert.equal(
    normalizeEndpoint("https://api.example.com/proxy/v1/chat/completions"),
    "https://api.example.com/proxy/v1"
  );
  assert.equal(
    normalizeEndpoint("https://api.example.com/proxy/"),
    "https://api.example.com/proxy/v1"
  );
  assert.equal(
    endpointUrl("https://api.example.com/v1", "models?x=1"),
    "https://api.example.com/v1/models?x=1"
  );
  assert.equal(
    endpointUrl("http://127.0.0.1:11434", "chat/completions"),
    "http://127.0.0.1:11434/v1/chat/completions"
  );
  assert.throws(
    () => normalizeEndpoint("http://api.example.com/v1"),
    (error) => error.code === "AI_INVALID_ENDPOINT"
  );
  assert.throws(
    () => normalizeEndpoint("ftp://127.0.0.1/v1"),
    (error) => error.code === "AI_INVALID_ENDPOINT"
  );
  assert.throws(
    () => normalizeEndpoint("https://user:pass@api.example.com/v1"),
    (error) => error.code === "AI_INVALID_ENDPOINT"
  );
  assert.equal(isLoopbackHost("localhost"), true);
  assert.equal(isLoopbackHost("127.0.0.2"), true);
  assert.equal(isLoopbackHost("::1"), true);
  assert.equal(isLoopbackHost("example.com"), false);
});

test("lists models, chats with options, and probes through a real local server", async (context) => {
  const requests = [];
  const local = await listen(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const rawBody = Buffer.concat(chunks).toString("utf8");
    requests.push({
      method: req.method,
      url: req.url,
      authorization: req.headers.authorization,
      body: rawBody ? JSON.parse(rawBody) : null
    });

    if (req.url === "/v1/models") {
      jsonResponse(res, 200, {
        object: "list",
        data: [
          { id: "qwen3:14b", object: "model", owned_by: "local" },
          { id: "qwen3:14b", object: "model" },
          { id: "deepseek-r1", object: "model", owned_by: "local" }
        ]
      });
      return;
    }

    if (req.url === "/v1/chat/completions" && req.method === "POST") {
      const body = JSON.parse(rawBody);
      if (body.model === "slow-model") {
        await new Promise((resolve) => setTimeout(resolve, 300));
        if (!res.destroyed) {
          jsonResponse(res, 200, { choices: [{ message: { content: "too late" } }] });
        }
        return;
      }
      if (body.model === "error-model") {
        jsonResponse(res, 429, {
          error: {
            message: "rate limit reached for secret-key-123"
          }
        });
        return;
      }
      jsonResponse(res, 200, {
        id: "chatcmpl-test",
        model: body.model,
        choices: [
          {
            index: 0,
            message: {
              role: "assistant",
              content: "OrbitOk"
            },
            finish_reason: "stop"
          }
        ],
        usage: {
          prompt_tokens: 8,
          completion_tokens: 2,
          total_tokens: 10
        }
      });
      return;
    }

    if (req.url === "/chat-only/v1/models") {
      jsonResponse(res, 404, { error: { message: "not implemented" } });
      return;
    }
    if (req.url === "/chat-only/v1/chat/completions") {
      jsonResponse(res, 200, {
        model: "tiny",
        choices: [{ message: { content: "OK" }, finish_reason: "stop" }]
      });
      return;
    }
    jsonResponse(res, 404, { error: { message: "unknown endpoint" } });
  });

  context.after(async () => {
    await closeServer(local.server);
  });

  const backend = createAiBackend({ timeoutMs: 1000 });
  const provider = {
    endpoint: local.url,
    api_key: "secret-key-123",
    model: "qwen3:14b"
  };

  const models = await backend.listModels(provider);
  assert.deepEqual(models.models, ["qwen3:14b", "deepseek-r1"]);
  assert.equal(models.details[0].ownedBy, "local");
  assert.equal(requests[0].url, "/v1/models");
  assert.equal(requests[0].authorization, "Bearer secret-key-123");

  const chat = await backend.chat(
    provider,
    [
      { role: "system", content: "Be concise." },
      { role: "user", content: "Say OK." }
    ],
    {
      temperature: 0.2,
      maxTokens: 32,
      push: { stream: true, legacy_option: "keep" }
    }
  );
  assert.equal(chat.content, "OrbitOk");
  assert.equal(chat.model, "qwen3:14b");
  assert.equal(chat.usage.totalTokens, 10);
  assert.equal(chat.finishReason, "stop");
  const chatRequest = requests.find(
    (entry) => entry.url === "/v1/chat/completions"
  );
  assert.equal(chatRequest.body.model, "qwen3:14b");
  assert.equal(chatRequest.body.stream, false);
  assert.equal(chatRequest.body.temperature, 0.2);
  assert.equal(chatRequest.body.max_tokens, 32);
  assert.equal(chatRequest.body.legacy_option, "keep");
  assert.equal(chatRequest.body.messages.length, 2);

  const probe = await backend.testProvider(provider);
  assert.equal(probe.available, true);
  assert.equal(probe.mode, "models");
  assert.deepEqual(probe.models, ["qwen3:14b", "deepseek-r1"]);

  const chatOnlyProvider = {
    endpoint: `${local.url}/chat-only`,
    api_key: "secret-key-123",
    model: "tiny"
  };
  const fallback = await backend.probeProvider(chatOnlyProvider);
  assert.equal(fallback.available, true);
  assert.equal(fallback.mode, "chat");
  const fallbackRequest = requests.find(
    (entry) => entry.url === "/chat-only/v1/chat/completions"
  );
  assert.equal(fallbackRequest.body.model, "tiny");
  assert.equal(fallbackRequest.body.max_tokens, 1);
  assert.equal(fallbackRequest.body.temperature, 0);

  await assert.rejects(
    backend.chat(
      { ...provider, model: "error-model" },
      [{ role: "user", content: "fail" }]
    ),
    (error) => {
      assert.equal(error.code, "AI_HTTP");
      assert.equal(error.status, 429);
      assert.match(error.message, /rate limit reached/);
      assert.equal(error.message.includes("secret-key-123"), false);
      return true;
    }
  );

  await assert.rejects(
    backend.chat(
      { ...provider, model: "slow-model" },
      [{ role: "user", content: "wait" }],
      { timeoutMs: 40 }
    ),
    (error) => error.code === "AI_TIMEOUT"
  );

  const abortedController = new AbortController();
  abortedController.abort();
  await assert.rejects(
    backend.chat(
      provider,
      [{ role: "user", content: "cancel" }],
      { signal: abortedController.signal }
    ),
    (error) => error.code === "AI_CANCELLED" || error.code === "AI_NETWORK"
  );
});

test("rejects malformed, empty, and non-JSON model responses", async (context) => {
  const local = await listen((req, res) => {
    if (req.url === "/v1/models") {
      res.writeHead(200, { "Content-Type": "text/plain" });
      res.end("not-json");
      return;
    }
    if (req.url === "/v1/chat/completions") {
      jsonResponse(res, 200, { id: "missing-choices", object: "chat.completion" });
      return;
    }
    jsonResponse(res, 404, { error: { message: "missing" } });
  });
  context.after(() => closeServer(local.server));
  const backend = createAiBackend();
  const provider = {
    endpoint: local.url,
    api_key: "k",
    model: "m"
  };
  await assert.rejects(
    backend.listModels(provider),
    (error) => error.code === "AI_INVALID_RESPONSE"
  );
  await assert.rejects(
    backend.chat(provider, [{ role: "user", content: "x" }]),
    (error) => error.code === "AI_INVALID_RESPONSE"
  );
  await assert.rejects(
    backend.listModels(provider, { endpoint: "http://example.com/v1" }),
    (error) => error.code === "AI_INVALID_ENDPOINT"
  );
  await assert.rejects(
    backend.chat(provider, []),
    (error) => error.code === "AI_INVALID_INPUT"
  );
  await assert.rejects(
    backend.chat({ endpoint: local.url, api_key: "k" }, "hello"),
    (error) => error.code === "AI_CONFIG"
  );
});

test("model redirects stay on safe hops and responses have a size limit", async () => {
  const requests = [];
  const backend = createAiBackend({
    maxResponseBytes: 256,
    fetchImpl: async (url, options) => {
      requests.push({
        url,
        authorization: options.headers.Authorization || ""
      });
      if (url === "http://127.0.0.1:9000/v1/models") {
        return new Response(null, {
          status: 302,
          headers: {
            Location: "http://127.0.0.1:9001/v1/models"
          }
        });
      }
      if (url === "http://127.0.0.1:9001/v1/models") {
        return new Response(JSON.stringify({
          data: [{ id: "redirected-model" }]
        }), {
          status: 200,
          headers: {
            "Content-Type": "application/json"
          }
        });
      }
      if (url === "https://api.example.com/v1/models") {
        return new Response(null, {
          status: 302,
          headers: {
            Location: "http://api.example.com/v1/models"
          }
        });
      }
      if (url === "https://api.example.com/v1/chat/completions") {
        return new Response("x".repeat(1024), {
          status: 200,
          headers: {
            "Content-Type": "application/json"
          }
        });
      }
      throw new Error(`unexpected URL ${url}`);
    }
  });
  const localRedirect = await backend.listModels({
    endpoint: "http://127.0.0.1:9000/v1",
    api_key: "local-secret"
  });
  assert.deepEqual(localRedirect.models, ["redirected-model"]);
  assert.equal(
    requests.find((entry) => entry.url === "http://127.0.0.1:9001/v1/models").authorization,
    ""
  );

  await assert.rejects(
    backend.listModels({
      endpoint: "https://api.example.com/v1",
      api_key: "remote-secret"
    }),
    (error) => error.code === "AI_INVALID_REDIRECT"
  );
  const remoteRequests = requests.filter(
    (entry) => entry.url.startsWith("https://api.example.com")
  );
  assert.equal(remoteRequests.length, 1);
  assert.equal(remoteRequests[0].authorization, "Bearer remote-secret");

  await assert.rejects(
    backend.chat(
      {
        endpoint: "https://api.example.com/v1",
        api_key: "remote-secret",
        model: "large"
      },
      [{ role: "user", content: "hello" }]
    ),
    (error) => error.code === "AI_RESPONSE_TOO_LARGE"
  );
});

test("blocks SSRF targets and unsafe redirects for knowledge URLs", async () => {
  const backend = createAiBackend({
    lookupImpl: async (hostname) => {
      if (hostname === "public.example") {
        return [{ address: "93.184.216.34", family: 4 }];
      }
      if (hostname === "rebind.example") {
        return [{ address: "93.184.216.34", family: 4 }, { address: "10.0.0.4", family: 4 }];
      }
      return [{ address: "192.168.1.25", family: 4 }];
    }
  });

  for (const blocked of [
    "http://localhost:8080/doc.md",
    "http://127.0.0.1/doc.md",
    "http://[::1]/doc.md",
    "http://10.0.0.1/doc.md",
    "http://172.16.4.2/doc.md",
    "http://192.168.1.4/doc.md",
    "http://169.254.169.254/latest/meta-data",
    "http://[::ffff:127.0.0.1]/doc.md",
    "http://[::ffff:10.0.0.1]/doc.md",
    "http://[fc00::1]/doc.md",
    "http://[fe80::1]/doc.md",
    "http://internal.example/doc.md",
    "http://rebind.example/doc.md"
  ]) {
    await assert.rejects(
      backend.assertSafeRemoteKnowledgeUrl(blocked),
      (error) => error.code === "PRIVATE_HOST_REJECTED",
      blocked
    );
  }

  const publicUrl = await backend.assertSafeRemoteKnowledgeUrl(
    "https://public.example/docs/page.md"
  );
  assert.equal(publicUrl.toString(), "https://public.example/docs/page.md");
  await assert.rejects(
    backend.assertSafeRemoteKnowledgeUrl("file:///etc/passwd"),
    (error) => error.code === "KNOWLEDGE_INVALID_URL"
  );
  await assert.rejects(
    backend.assertSafeRemoteKnowledgeUrl("https://user:pass@public.example/a.md"),
    (error) => error.code === "KNOWLEDGE_INVALID_URL"
  );
  await assert.rejects(
    backend.assertSafeRemoteKnowledgeUrl("https://unknown.example/a.md"),
    (error) => error.code === "PRIVATE_HOST_REJECTED"
  );

  const followup = await assertSafeRemoteKnowledgeUrl(
    "https://public.example/docs/page.md",
    { lookupImpl: async () => [{ address: "93.184.216.34", family: 4 }] }
  );
  assert.equal(followup.protocol, "https:");
});

test("knowledge inspection supports text and marks binary or unsafe links unsupported", async (context) => {
  const temporaryDirectory = fs.mkdtempSync(
    path.join(os.tmpdir(), "orbitdesk-knowledge-")
  );
  const textFile = path.join(temporaryDirectory, "runbook.md");
  const pdfFile = path.join(temporaryDirectory, "guide.pdf");
  const invalidPdfFile = path.join(temporaryDirectory, "broken.pdf");
  const binaryTextFile = path.join(temporaryDirectory, "blob.txt");
  fs.writeFileSync(
    textFile,
    "# Runbook\nRestart the gateway and check nginx upstream errors.\n",
    "utf8"
  );
  fs.writeFileSync(
    pdfFile,
    buildSimplePdf("OrbitDesk PDF runbook restart gateway", { flate: true })
  );
  fs.writeFileSync(invalidPdfFile, Buffer.from("not a PDF document"));
  fs.writeFileSync(
    binaryTextFile,
    Buffer.from([0, 1, 2, 3, 4, 5, 0, 255, 254])
  );

  const local = await listen((req, res) => {
    if (req.url === "/slow.md") {
      setTimeout(() => {
        if (!res.destroyed) {
          res.writeHead(200, { "Content-Type": "text/plain" });
          res.end("# Slow document");
        }
      }, 300);
      return;
    }
    res.writeHead(404);
    res.end();
  });
  context.after(async () => {
    await closeServer(local.server);
    fs.rmSync(temporaryDirectory, { recursive: true, force: true });
  });

  const backend = createAiBackend({
    timeoutMs: 100
  });

  const localText = await backend.inspectKnowledgeSource({
    id: "local-md",
    name: "Runbook",
    path: textFile
  });
  assert.equal(localText.status, "ready");
  assert.match(localText.text, /Restart the gateway/);
  assert.equal(localText.size, fs.statSync(textFile).size);
  assert.equal(localText.sourceType, "local");

  const localPdf = await backend.inspectKnowledgeSource({
    name: "Guide",
    path: pdfFile
  });
  assert.equal(localPdf.status, "ready");
  assert.equal(localPdf.extracted, true);
  assert.equal(localPdf.extension, ".pdf");
  assert.equal(localPdf.pageCount, 1);
  assert.match(localPdf.text, /PDF runbook restart gateway/);
  const brokenPdf = await backend.inspectKnowledgeSource({
    name: "Broken PDF",
    path: invalidPdfFile
  });
  assert.equal(brokenPdf.status, "error");
  assert.equal(brokenPdf.code, "KNOWLEDGE_PDF_INVALID");

  const disguisedBinary = await backend.inspectKnowledgeSource({
    name: "blob.txt",
    path: binaryTextFile
  });
  assert.equal(disguisedBinary.status, "unsupported");
  assert.match(disguisedBinary.error, /二进制/);

  const relativePath = await backend.inspectKnowledgeSource({
    path: "relative-file.md"
  });
  assert.equal(relativePath.status, "error");
  assert.equal(relativePath.code, "KNOWLEDGE_INVALID_PATH");

  const localPublic = await listen((_req, res) => {
    res.writeHead(200, { "Content-Type": "text/markdown" });
    res.end("# Local service guide");
  });
  context.after(() => closeServer(localPublic.server));

  const blockedLocalhost = await backend.inspectKnowledgeSource({
    url: `${localPublic.url}/guide.md`
  });
  assert.equal(blockedLocalhost.status, "error");
  assert.equal(blockedLocalhost.code, "PRIVATE_HOST_REJECTED");

  const allowLoopback = createAiBackend({
    allowPrivateKnowledgeHosts: true,
    timeoutMs: 100
  });
  const loopbackDocument = await allowLoopback.inspectKnowledgeSource({
    name: "Local guide",
    url: `${localPublic.url}/guide.md`
  });
  assert.equal(loopbackDocument.status, "ready");
  assert.match(loopbackDocument.text, /Local service guide/);

  const timedOutDocument = await allowLoopback.inspectKnowledgeSource({
    name: "Slow guide",
    url: `${local.url}/slow.md`
  });
  assert.equal(timedOutDocument.status, "error");
  assert.equal(timedOutDocument.code, "KNOWLEDGE_TIMEOUT");
});

test("downloads remote knowledge with safe redirects and enforces size and type limits", async (context) => {
  const local = await listen((req, res) => {
    if (req.url === "/redirect") {
      res.writeHead(302, { Location: "/final.md" });
      res.end();
      return;
    }
    if (req.url === "/final.md") {
      res.writeHead(200, {
        "Content-Type": "text/markdown; charset=utf-8"
      });
      res.end("# Remote runbook\nUse systemctl restart service.");
      return;
    }
    if (req.url === "/broken") {
      jsonResponse(res, 500, { error: { message: "backend unavailable" } });
      return;
    }
    if (req.url === "/html") {
      res.writeHead(200, { "Content-Type": "text/html" });
      res.end("<html><body>not readable</body></html>");
      return;
    }
    if (req.url === "/large.txt") {
      res.writeHead(200, {
        "Content-Type": "text/plain",
        "Content-Length": "1000000"
      });
      res.end("x".repeat(1000000));
      return;
    }
    if (req.url === "/redirect-to-private") {
      res.writeHead(302, {
        Location: "http://localhost:8080/secret.md"
      });
      res.end();
      return;
    }
    res.writeHead(404);
    res.end();
  });
  context.after(() => closeServer(local.server));

  const backend = createAiBackend({
    allowPrivateKnowledgeHosts: true,
    timeoutMs: 1000,
    maxKnowledgeBytes: 1024
  });
  const redirectDocument = await backend.inspectKnowledgeSource({
    url: `${local.url}/redirect`
  });
  assert.equal(redirectDocument.status, "ready");
  assert.match(redirectDocument.text, /Remote runbook/);
  assert.equal(redirectDocument.url.endsWith("/final.md"), true);

  const broken = await backend.inspectKnowledgeSource({
    url: `${local.url}/broken`
  });
  assert.equal(broken.status, "error");
  assert.equal(broken.code, "KNOWLEDGE_HTTP");
  assert.match(broken.error, /backend unavailable/);

  const html = await backend.inspectKnowledgeSource({
    url: `${local.url}/html`
  });
  assert.equal(html.status, "ready");
  assert.equal(html.text, "not readable");
  assert.equal(html.contentType, "text/html");

  const large = await backend.inspectKnowledgeSource({
    url: `${local.url}/large.txt`
  });
  assert.equal(large.status, "error");
  assert.equal(large.code, "KNOWLEDGE_TOO_LARGE");

  const strictBackend = createAiBackend({
    timeoutMs: 1000,
    lookupImpl: async () => [{ address: "93.184.216.34", family: 4 }]
  });
  await assert.rejects(
    assertSafeRemoteKnowledgeUrl("https://unknown.example/doc.md", {
      allowPrivateKnowledgeHosts: false,
      lookupImpl: async () => [{ address: "192.168.1.5", family: 4 }]
    }),
    (error) => error.code === "PRIVATE_HOST_REJECTED"
  );

  const blockedRedirectBackend = createAiBackend({
    allowPrivateKnowledgeHosts: false,
    timeoutMs: 1000,
    fetchImpl: async (url) => {
      if (url === "https://public.example/redirect") {
        return {
          status: 302,
          ok: false,
          headers: {
            get(name) {
              return name.toLowerCase() === "location"
                ? "http://localhost:8080/secret.md"
                : null;
            }
          }
        };
      }
      throw new Error(`unexpected request ${url}`);
    },
    lookupImpl: async (hostname) => {
      if (hostname === "public.example") {
        return [{ address: "93.184.216.34", family: 4 }];
      }
      return [{ address: "127.0.0.1", family: 4 }];
    }
  });
  const blockedRedirect = await blockedRedirectBackend.inspectKnowledgeSource({
    url: "https://public.example/redirect"
  });
  assert.equal(blockedRedirect.status, "error");
  assert.equal(blockedRedirect.code, "PRIVATE_HOST_REJECTED");
  assert.equal(strictBackend === blockedRedirectBackend, false);
});

test("builds and ranks a hybrid knowledge index with snippets and skipped sources", async (context) => {
  const temporaryDirectory = fs.mkdtempSync(
    path.join(os.tmpdir(), "orbitdesk-index-")
  );
  const files = {
    docker: path.join(temporaryDirectory, "docker.md"),
    network: path.join(temporaryDirectory, "network.txt"),
    backup: path.join(temporaryDirectory, "backup.md"),
    unsupported: path.join(temporaryDirectory, "diagram.pdf")
  };
  fs.writeFileSync(
    files.docker,
    "Docker restart: docker compose restart gateway. Port mapping 8080:80.",
    "utf8"
  );
  fs.writeFileSync(
    files.network,
    "Nginx upstream error: upstream timed out while connecting. Check DNS and firewall.",
    "utf8"
  );
  fs.writeFileSync(
    files.backup,
    "Backup verification: restore the latest archive and check SHA-256 checksums.",
    "utf8"
  );
  fs.writeFileSync(files.unsupported, buildSimplePdf("Encrypted diagram", {
    encrypted: true
  }));

  const backend = createAiBackend();
  const index = await backend.buildKnowledgeIndex([
    {
      id: "docker",
      name: "Docker 运维手册",
      note: "容器发布",
      path: files.docker
    },
    {
      id: "network",
      name: "Nginx 排障",
      note: "网关超时",
      path: files.network
    },
    {
      id: "backup",
      name: "备份恢复",
      path: files.backup
    },
    {
      id: "diagram",
      name: "架构图",
      path: files.unsupported
    }
  ]);

  context.after(() => fs.rmSync(temporaryDirectory, { recursive: true, force: true }));

  assert.equal(index.documents.length, 4);
  assert.equal(index.ready.length, 3);
  assert.equal(index.skipped.length, 1);
  assert.equal(index.skipped[0].status, "unsupported");

  const dockerSearch = await backend.searchKnowledge(index, "docker compose restart");
  assert.equal(dockerSearch.results[0].id, "docker");
  assert.match(dockerSearch.results[0].snippet, /Docker restart/);
  assert.equal(dockerSearch.results[0].sourceType, "local");
  assert.ok(dockerSearch.results[0].score > 0);
  assert.ok(dockerSearch.results[0].coverage > 0);

  const networkSearch = rankKnowledgeDocuments(
    index.documents,
    "nginx upstream 超时",
    { maxResults: 2, snippetLength: 120 }
  );
  assert.equal(networkSearch.results[0].id, "network");
  assert.ok(networkSearch.results[0].snippet.length <= 122);
  assert.ok(networkSearch.results.some((entry) => entry.id !== "network") === false);
  assert.equal(networkSearch.scanned, 3);
  assert.equal(networkSearch.skipped.length, 1);

  const titleBoost = rankKnowledgeDocuments(index.documents, "Docker");
  assert.equal(titleBoost.results[0].id, "docker");
  const chineseSearch = rankKnowledgeDocuments(index.documents, "容器");
  assert.equal(chineseSearch.results[0].id, "docker");

  const noResult = rankKnowledgeDocuments(index.documents, "unmatched-token-xyz");
  assert.deepEqual(noResult.results, []);
  assert.ok(tokenize("hello-world 123").includes("hello-world"));
  assert.deepEqual(tokenize(""), []);
});

function htmlResponse(res, contentType, body) {
  res.writeHead(200, {
    "Content-Type": contentType,
    "Content-Length": Buffer.byteLength(body, "utf8")
  });
  res.end(body);
}

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function buildZip(entries, options = {}) {
  const localParts = [];
  const centralParts = [];
  let localOffset = 0;
  for (const entry of entries) {
    const name = Buffer.from(entry.name, "utf8");
    const raw = Buffer.isBuffer(entry.data)
      ? entry.data
      : Buffer.from(String(entry.data), "utf8");
    const compressed = entry.store
      ? raw
      : zlib.deflateRawSync(raw);
    const checksum = crc32(raw);
    const localHeader = Buffer.alloc(30);
    localHeader.writeUInt32LE(0x04034b50, 0);
    localHeader.writeUInt16LE(20, 4);
    localHeader.writeUInt16LE(entry.utf8 === false ? 0 : 0x0800, 6);
    localHeader.writeUInt16LE(entry.store ? 0 : 8, 8);
    localHeader.writeUInt32LE(checksum, 14);
    localHeader.writeUInt32LE(compressed.length, 18);
    localHeader.writeUInt32LE(entry.declaredUncompressed ?? raw.length, 22);
    localHeader.writeUInt16LE(name.length, 26);
    localParts.push(localHeader, name, compressed);

    const centralHeader = Buffer.alloc(46);
    centralHeader.writeUInt32LE(0x02014b50, 0);
    centralHeader.writeUInt16LE(20, 4);
    centralHeader.writeUInt16LE(20, 6);
    centralHeader.writeUInt16LE(entry.utf8 === false ? 0 : 0x0800, 8);
    centralHeader.writeUInt16LE(entry.store ? 0 : 8, 10);
    centralHeader.writeUInt32LE(checksum, 16);
    centralHeader.writeUInt32LE(compressed.length, 20);
    centralHeader.writeUInt32LE(entry.declaredUncompressed ?? raw.length, 24);
    centralHeader.writeUInt16LE(name.length, 28);
    centralHeader.writeUInt32LE(localOffset, 42);
    centralParts.push(centralHeader, name);
    localOffset += localHeader.length + name.length + compressed.length;
  }
  if (options.centralOrder) {
    centralParts.length = 0;
    let offset = 0;
    for (const entry of entries) {
      const name = Buffer.from(entry.name, "utf8");
      const raw = Buffer.isBuffer(entry.data)
        ? entry.data
        : Buffer.from(String(entry.data), "utf8");
      const compressed = entry.store ? raw : zlib.deflateRawSync(raw);
      const header = Buffer.alloc(46);
      header.writeUInt32LE(0x02014b50, 0);
      header.writeUInt16LE(20, 4);
      header.writeUInt16LE(20, 6);
      header.writeUInt16LE(entry.utf8 === false ? 0 : 0x0800, 8);
      header.writeUInt16LE(entry.store ? 0 : 8, 10);
      header.writeUInt32LE(crc32(raw), 16);
      header.writeUInt32LE(compressed.length, 20);
      header.writeUInt32LE(entry.declaredUncompressed ?? raw.length, 24);
      header.writeUInt16LE(name.length, 28);
      header.writeUInt32LE(offset, 42);
      centralParts.push(header, name);
      offset += 30 + name.length + compressed.length;
    }
  }
  const centralDirectory = Buffer.concat(centralParts);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralDirectory.length, 12);
  eocd.writeUInt32LE(localOffset, 16);
  eocd.writeUInt16LE(0, 20);
  return Buffer.concat([...localParts, centralDirectory, eocd]);
}

function escapePdfLiteral(value) {
  return String(value)
    .replace(/\\/g, "\\\\")
    .replace(/\(/g, "\\(")
    .replace(/\)/g, "\\)");
}

function buildSimplePdf(text, options = {}) {
  const content = Buffer.from(
    `BT /F1 12 Tf 72 720 Td (${escapePdfLiteral(text)}) Tj ET`,
    "latin1"
  );
  const streamData = options.flate
    ? zlib.deflateSync(content)
    : content;
  const filter = options.flate ? "/Filter /FlateDecode " : "";
  const objects = [
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>"],
    [5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"],
    [6, Buffer.concat([
      Buffer.from(`<< ${filter}/Length ${streamData.length} >>\nstream\n`, "latin1"),
      streamData,
      Buffer.from("\nendstream", "latin1")
    ])]
  ];
  if (options.encrypted) {
    objects.push([9, "<< /Filter /Standard /V 1 >>"]);
  }
  const chunks = [Buffer.from("%PDF-1.7\n%\xE2\xE3\xCF\xD3\n", "latin1")];
  const offsets = [];
  let maxObject = 0;
  for (const [number, body] of objects) {
    maxObject = Math.max(maxObject, number);
    offsets[number] = chunks.reduce((total, chunk) => total + chunk.length, 0);
    chunks.push(
      Buffer.from(`${number} 0 obj\n`, "latin1"),
      Buffer.isBuffer(body) ? body : Buffer.from(body, "latin1"),
      Buffer.from("\nendobj\n", "latin1")
    );
  }
  const xrefOffset = chunks.reduce((total, chunk) => total + chunk.length, 0);
  const rows = ["0000000000 65535 f "];
  for (let number = 1; number <= maxObject; number += 1) {
    rows.push(`${String(offsets[number] || 0).padStart(10, "0")} 00000 n `);
  }
  chunks.push(Buffer.from(
    `xref\n0 ${maxObject + 1}\n${rows.join("\n")}\ntrailer\n<< /Size ${maxObject + 1} /Root 1 0 R ${options.encrypted ? "/Encrypt 9 0 R " : ""}>>\nstartxref\n${xrefOffset}\n%%EOF\n`,
    "latin1"
  ));
  return Buffer.concat(chunks);
}

test("extracts readable text from text/html and application/xhtml+xml", async (context) => {
  const page = `<!doctype html>
  <html><head>
    <style>.hidden { color: red }</style>
    <script>window.secret = "do-not-index";</script>
  </head>
  <body>
    <template><p>Template content should be removed</p></template>
    <noscript><div>Noscript content should be removed</div></noscript>
    <header><h1>Runbook &amp; Gateway</h1></header>
    <main>
      <p>重启&nbsp;Gateway 后检查<strong>Nginx</strong> upstream。</p>
      <ul><li>First item</li><li>Second item &#x2F; ready</li></ul>
      <pre>docker compose restart gateway</pre>
    </main>
    <footer>Support &lt;support@example.com&gt;</footer>
  </body></html>`;

  const local = await listen((_req, res) => {
    htmlResponse(res, "text/html; charset=utf-8", page);
  });
  context.after(() => closeServer(local.server));

  const backend = createAiBackend({
    allowPrivateKnowledgeHosts: true,
    timeoutMs: 1000
  });
  const result = await backend.inspectKnowledgeSource({
    id: "html-page",
    name: "Runbook",
    url: `${local.url}/runbook`
  });

  assert.equal(result.status, "ready");
  assert.equal(result.sourceType, "remote");
  assert.equal(result.contentType, "text/html");
  assert.equal(result.size, Buffer.byteLength(page, "utf8"));
  assert.match(result.text, /Runbook & Gateway/);
  assert.match(result.text, /重启 Gateway 后检查Nginx upstream。/);
  assert.match(result.text, /docker compose restart gateway/);
  assert.equal(result.text.includes("do-not-index"), false);
  assert.equal(result.text.includes("Template content should be removed"), false);
  assert.equal(result.text.includes("Noscript content should be removed"), false);
  assert.equal(result.text.includes("<h1>"), false);
  assert.equal(result.text.includes("&amp;"), false);
  assert.equal(result.text.includes("&nbsp;"), false);
  assert.match(result.text, /Support <support@example\.com>/);

  const htmlDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-html-local-"));
  context.after(() => fs.rmSync(htmlDirectory, { recursive: true, force: true }));
  const localHtmlPath = path.join(htmlDirectory, "runbook.html");
  fs.writeFileSync(localHtmlPath, page);
  const localHtml = await backend.inspectKnowledgeSource({ path: localHtmlPath });
  assert.equal(localHtml.status, "ready");
  assert.equal(localHtml.extracted, true);
  assert.match(localHtml.text, /Runbook & Gateway/);
  assert.match(localHtml.text, /重启 Gateway 后检查Nginx upstream/);
  assert.equal(localHtml.text.includes("do-not-index"), false);

  const xhtml = await listen((_req, res) => {
    htmlResponse(
      res,
      "application/xhtml+xml; charset=utf-8",
      "<html xmlns='http://www.w3.org/1999/xhtml'><body><p>XHTML body</p><script>bad()</script></body></html>"
    );
  });
  context.after(() => closeServer(xhtml.server));
  const xhtmlResult = await backend.inspectKnowledgeSource({
    id: "xhtml-page",
    name: "XHTML",
    url: `${xhtml.url}/page`
  });
  assert.equal(xhtmlResult.status, "ready");
  assert.equal(xhtmlResult.contentType, "application/xhtml+xml");
  assert.match(xhtmlResult.text, /XHTML body/);
  assert.equal(xhtmlResult.text.includes("bad()"), false);

  const cdataPath = path.join(htmlDirectory, "cdata.html");
  fs.writeFileSync(
    cdataPath,
    "<html><body><p>Before <![CDATA[Use <tag> literally]]> after</p></body></html>"
  );
  const cdataResult = await backend.inspectKnowledgeSource({ path: cdataPath });
  assert.equal(cdataResult.status, "ready");
  assert.match(cdataResult.text, /Before Use <tag> literally after/);

  const binaryHtmlPath = path.join(htmlDirectory, "binary.html");
  fs.writeFileSync(
    binaryHtmlPath,
    Buffer.concat([
      Buffer.from("<html><body>alpha"),
      Buffer.from([0]),
      Buffer.from("beta</body></html>")
    ])
  );
  const binaryHtml = await backend.inspectKnowledgeSource({ path: binaryHtmlPath });
  assert.equal(binaryHtml.status, "unsupported");
  assert.equal(binaryHtml.code, "KNOWLEDGE_UNSUPPORTED");
  assert.match(binaryHtml.error, /二进制/);

  const emptyLocalPath = path.join(htmlDirectory, "empty.html");
  fs.writeFileSync(
    emptyLocalPath,
    "<html><head><style>body{}</style></head><body> </body></html>"
  );
  const emptyLocal = await backend.inspectKnowledgeSource({ path: emptyLocalPath });
  assert.equal(emptyLocal.status, "error");
  assert.equal(emptyLocal.code, "KNOWLEDGE_HTML_EMPTY");

  const empty = await listen((_req, res) => {
    htmlResponse(
      res,
      "text/html; charset=utf-8",
      "<html><head><script>onlyNoise()</script></head><body>  </body></html>"
    );
  });
  context.after(() => closeServer(empty.server));
  const emptyResult = await backend.inspectKnowledgeSource({
    url: `${empty.url}/empty`
  });
  assert.equal(emptyResult.status, "error");
  assert.equal(emptyResult.code, "KNOWLEDGE_HTML_EMPTY");
});

test("extracts DOCX paragraphs and safely rejects malformed or oversized archives", async (context) => {
  const temporaryDirectory = fs.mkdtempSync(
    path.join(os.tmpdir(), "orbitdesk-docx-")
  );
  const validPath = path.join(temporaryDirectory, "runbook.docx");
  const wrongMemberPath = path.join(temporaryDirectory, "missing-member.docx");
  const corruptPath = path.join(temporaryDirectory, "corrupt.docx");
  const bombPath = path.join(temporaryDirectory, "bomb.docx");
  const traversalPath = path.join(temporaryDirectory, "traversal.docx");

  const documentXml = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
  <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
    <w:body>
      <w:p><w:r><w:t>OrbitDesk</w:t></w:r><w:r><w:t xml:space="preserve"> 运维手册</w:t></w:r></w:p>
      <w:p><w:r><w:t>Restart &amp; verify &lt;gateway&gt;.</w:t></w:r></w:p>
      <w:p/>
      <w:p><w:r><w:t>第三行：检查日志</w:t></w:r></w:p>
    </w:body>
  </w:document>`;

  fs.writeFileSync(
    validPath,
    buildZip([
      { name: "[Content_Types].xml", data: "<Types/>" },
      { name: "word/document.xml", data: documentXml },
      { name: "word/styles.xml", data: "<w:styles/>" }
    ])
  );
  fs.writeFileSync(
    wrongMemberPath,
    buildZip([{ name: "word/other.xml", data: documentXml }])
  );
  fs.writeFileSync(corruptPath, Buffer.from("PK\u0003\u0004broken"));
  fs.writeFileSync(
    bombPath,
    buildZip([
      {
        name: "word/document.xml",
        data: "A".repeat(120_000)
      }
    ])
  );
  fs.writeFileSync(
    traversalPath,
    buildZip([
      { name: "../word/document.xml", data: documentXml }
    ])
  );
  const mixedTraversalPath = path.join(
    temporaryDirectory,
    "mixed-traversal.docx"
  );
  fs.writeFileSync(
    mixedTraversalPath,
    buildZip([
      { name: "docs/../secret.xml", data: "<secret/>" },
      { name: "word/document.xml", data: documentXml }
    ])
  );

  context.after(() => fs.rmSync(temporaryDirectory, { recursive: true, force: true }));
  const backend = createAiBackend({ maxKnowledgeBytes: 64 * 1024 });

  const valid = await backend.inspectKnowledgeSource({
    id: "docx-ok",
    name: "Runbook.docx",
    path: validPath
  });
  assert.equal(valid.status, "ready");
  assert.equal(valid.extension, ".docx");
  assert.equal(valid.text, "OrbitDesk 运维手册\nRestart & verify <gateway>.\n第三行：检查日志");
  assert.equal(
    extractDocxText(fs.readFileSync(validPath), 8 * 1024 * 1024),
    "OrbitDesk 运维手册\nRestart & verify <gateway>.\n第三行：检查日志"
  );
  assert.equal(valid.size, fs.statSync(validPath).size);

  const missing = await backend.inspectKnowledgeSource({
    name: "missing.docx",
    path: wrongMemberPath
  });
  assert.equal(missing.status, "error");
  assert.equal(missing.code, "KNOWLEDGE_DOCX_INVALID");

  const corrupt = await backend.inspectKnowledgeSource({
    name: "corrupt.docx",
    path: corruptPath
  });
  assert.equal(corrupt.status, "error");
  assert.equal(corrupt.code, "KNOWLEDGE_DOCX_INVALID");

  const traversal = await backend.inspectKnowledgeSource({
    name: "traversal.docx",
    path: traversalPath
  });
  assert.equal(traversal.status, "error");
  assert.equal(traversal.code, "KNOWLEDGE_DOCX_INVALID");

  const mixedTraversal = await backend.inspectKnowledgeSource({
    name: "mixed-traversal.docx",
    path: mixedTraversalPath
  });
  assert.equal(mixedTraversal.status, "error");
  assert.equal(mixedTraversal.code, "KNOWLEDGE_DOCX_INVALID");

  const bomb = await backend.inspectKnowledgeSource({
    name: "bomb.docx",
    path: bombPath
  });
  assert.equal(bomb.status, "error");
  assert.equal(bomb.code, "KNOWLEDGE_DOCX_TOO_LARGE");

  const stored = buildZip([
    { name: "word/document.xml", data: documentXml, store: true }
  ]);
  const storedPath = path.join(temporaryDirectory, "stored.docx");
  fs.writeFileSync(storedPath, stored);
  const storedResult = await backend.inspectKnowledgeSource({
    name: "stored.docx",
    path: storedPath
  });
  assert.equal(storedResult.status, "ready");
  assert.match(storedResult.text, /OrbitDesk 运维手册/);

  const corruptedCrcPath = path.join(temporaryDirectory, "corrupted-crc.docx");
  const corruptedCrc = buildZip([
    { name: "word/document.xml", data: documentXml }
  ]);
  corruptedCrc.writeUInt32LE(
    0xffffffff,
    corruptedCrc.indexOf(Buffer.from("word/document.xml")) + 46 + 16
  );
  fs.writeFileSync(corruptedCrcPath, corruptedCrc);
  const corruptedCrcResult = await backend.inspectKnowledgeSource({
    name: "corrupted-crc.docx",
    path: corruptedCrcPath
  });
  assert.equal(corruptedCrcResult.status, "error");
  assert.equal(corruptedCrcResult.code, "KNOWLEDGE_DOCX_INVALID");

  const inlineXmlPath = path.join(temporaryDirectory, "inline-breaks.docx");
  const inlineXml = `<?xml version="1.0" encoding="UTF-8"?>
  <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
    <w:body>
      <w:p><w:r><w:t>Hello</w:t><w:br/><w:t>World</w:t><w:tab/><w:t>Tabbed</w:t></w:r></w:p>
      <w:p><w:r><w:t>A&#0;B&#1;C</w:t></w:r></w:p>
    </w:body>
  </w:document>`;
  fs.writeFileSync(
    inlineXmlPath,
    buildZip([{ name: "word/document.xml", data: inlineXml }])
  );
  const inlineResult = await backend.inspectKnowledgeSource({
    name: "inline-breaks.docx",
    path: inlineXmlPath
  });
  assert.equal(inlineResult.status, "ready");
  assert.equal(inlineResult.text, "Hello\nWorld\tTabbed\nA&#0;B&#1;C");
  assert.equal(inlineResult.text.includes("\0"), false);
});

test("inspects local and remote PDF knowledge sources and indexes extracted text", async (context) => {
  const temporaryDirectory = fs.mkdtempSync(
    path.join(os.tmpdir(), "orbitdesk-pdf-knowledge-")
  );
  const validPath = path.join(temporaryDirectory, "runbook.pdf");
  const encryptedPath = path.join(temporaryDirectory, "encrypted.pdf");
  const malformedPath = path.join(temporaryDirectory, "malformed.pdf");
  const validPdf = buildSimplePdf("Remote PDF runbook restart gateway", {
    flate: true
  });
  const encryptedPdf = buildSimplePdf("Hidden PDF runbook", {
    encrypted: true
  });
  fs.writeFileSync(validPath, validPdf);
  fs.writeFileSync(encryptedPath, encryptedPdf);
  fs.writeFileSync(malformedPath, Buffer.from("not a PDF document"));
  context.after(() => fs.rmSync(temporaryDirectory, { recursive: true, force: true }));

  const pdfServer = await listen((req, res) => {
    if (req.url === "/encrypted.pdf") {
      res.writeHead(200, { "Content-Type": "application/pdf" });
      res.end(encryptedPdf);
      return;
    }
    if (req.url === "/runbook.pdf" || req.url === "/download") {
      res.writeHead(200, {
        "Content-Type": req.url === "/download" ? "application/pdf" : "application/octet-stream"
      });
      res.end(validPdf);
      return;
    }
    res.writeHead(404);
    res.end();
  });
  context.after(() => closeServer(pdfServer.server));

  const backend = createAiBackend({
    allowPrivateKnowledgeHosts: true,
    timeoutMs: 1000,
    maxKnowledgeBytes: 256 * 1024
  });
  const local = await backend.inspectKnowledgeSource({
    id: "pdf-local",
    name: "Runbook PDF",
    path: validPath
  });
  assert.equal(local.status, "ready");
  assert.equal(local.extension, ".pdf");
  assert.equal(local.extracted, true);
  assert.equal(local.pageCount, 1);
  assert.match(local.text, /Remote PDF runbook restart gateway/);

  const encrypted = await backend.inspectKnowledgeSource({
    name: "encrypted.pdf",
    path: encryptedPath
  });
  assert.equal(encrypted.status, "unsupported");
  assert.equal(encrypted.code, "KNOWLEDGE_UNSUPPORTED");
  assert.match(encrypted.error, /加密/);

  const malformed = await backend.inspectKnowledgeSource({
    name: "malformed.pdf",
    path: malformedPath
  });
  assert.equal(malformed.status, "error");
  assert.equal(malformed.code, "KNOWLEDGE_PDF_INVALID");

  const remoteByExtension = await backend.inspectKnowledgeSource({
    name: "Remote Runbook",
    url: `${pdfServer.url}/runbook.pdf`
  });
  assert.equal(remoteByExtension.status, "ready");
  assert.equal(remoteByExtension.contentType, "application/octet-stream");
  assert.equal(remoteByExtension.extracted, true);
  assert.match(remoteByExtension.text, /Remote PDF runbook/);

  const remoteByContentType = await backend.inspectKnowledgeSource({
    name: "Download",
    url: `${pdfServer.url}/download`
  });
  assert.equal(remoteByContentType.status, "ready");
  assert.equal(remoteByContentType.contentType, "application/pdf");
  assert.match(remoteByContentType.text, /Remote PDF runbook/);

  const remoteEncrypted = await backend.inspectKnowledgeSource({
    name: "Encrypted",
    url: `${pdfServer.url}/encrypted.pdf`
  });
  assert.equal(remoteEncrypted.status, "unsupported");
  assert.match(remoteEncrypted.error, /加密/);

  const index = await backend.buildKnowledgeIndex([
    {
      id: "pdf-indexed",
      name: "Runbook PDF",
      path: validPath
    }
  ]);
  assert.equal(index.ready.length, 1);
  assert.equal(index.skipped.length, 0);
  const search = await backend.searchKnowledge(index, "restart gateway");
  assert.equal(search.results[0].id, "pdf-indexed");
  assert.match(search.results[0].snippet, /restart gateway/);
});
