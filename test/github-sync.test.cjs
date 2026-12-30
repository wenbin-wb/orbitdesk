const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const {
  DEFAULT_SCOPES,
  encryptSyncPayload,
  decryptSyncPayload,
  extractSyncPayload,
  mergeSyncPayload,
  applySyncPayload,
  ensureProviderSyncIds,
  createGithubClient,
  createSyncClient,
  deepEqual
} = require("../src/github-sync.cjs");
const { createLocalService } = require("../src/local-service.cjs");

function createSampleState() {
  return {
    groups: [{ id: "group-1", name: "生产" }],
    machines: [{
      id: "machine-1",
      name: "节点 A",
      ip: "192.0.2.10",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "ssh-secret",
      authValueEnc: "encrypted-old",
      sudoPassword: "sudo-secret",
      statusState: "online",
      online: true,
      lastCheckedAt: 1700000000000,
      latencyMs: 8,
      cpu: 33,
      memory: 44,
      disk: 55,
      hostKeyFingerprint: "SHA256:old",
      updatedAt: 100
    }],
    commands: [{ id: "cmd-1", name: "uptime", content: "uptime", updatedAt: 100 }],
    commandLabels: [],
    commandCategories: [],
    commandGroups: [],
    batchTasks: [],
    composeSchedules: [],
    providers: [{
      id: 1,
      name: "Demo",
      provider: "openai",
      endpoint: "https://example.invalid/v1",
      api_key: "sk-secret",
      api_key_enc: "encrypted-key",
      models: [{ model_id: "demo", context_len: 128 }]
    }],
    skills: [{ id: "skill-1", name: "巡检技能", updated_at: "2026-12-30T00:00:00.000Z" }],
    knowledge: [{ id: "knowledge-1", name: "手册", text: "content" }],
    customTools: [],
    tools: [],
    toolOptions: [],
    settingsOptions: [],
    settings: {
      autoRefresh: true,
      githubSync: {
        enabled: true,
        repo: "owner/repo",
        token: "ghp_local_token",
        passphrase: "local-passphrase"
      }
    }
  };
}

function syncConfig(overrides = {}) {
  return {
    repo: "owner/repo",
    branch: "main",
    path: "orbitdesk/workspace-sync.json",
    mode: "bidirectional",
    intervalMinutes: 15,
    scopes: { ...DEFAULT_SCOPES, ...(overrides.scopes || {}) },
    token: "ghp_test_token_123456",
    passphrase: "sync-pass-123",
    ...overrides
  };
}

function createFakeGitHub(options = {}) {
  const blobs = new Map();
  const trees = new Map();
  const commits = new Map();
  const refs = new Map();
  let counter = 0;
  const nextSha = (prefix) => `${prefix}-${++counter}`;
  const initialTree = new Map();
  if (options.initialFile) {
    const blobSha = nextSha("blob");
    blobs.set(blobSha, options.initialFile.content);
    initialTree.set(options.initialFile.path, blobSha);
  }
  const emptyTree = nextSha("tree");
  trees.set(emptyTree, initialTree);
  const initialCommit = nextSha("commit");
  commits.set(initialCommit, emptyTree);
  refs.set(options.branch || "main", initialCommit);

  const jsonResponse = (status, body) => new Response(
    JSON.stringify(body),
    {
      status,
      headers: { "Content-Type": "application/json" }
    }
  );

  async function fetchImpl(url, init = {}) {
    const parsed = new URL(url);
    assert.equal(parsed.origin, "https://api.github.test");
    assert.match(init.headers?.Authorization || "", /^Bearer ghp_test_token_123456$/);
    const method = init.method || "GET";
    const route = parsed.pathname.replace(/^\/repos\/owner\/repo/, "");
    const body = init.body ? JSON.parse(init.body) : null;
    if (method === "GET" && route === "") {
      return jsonResponse(200, {
        full_name: "owner/repo",
        default_branch: "main",
        permissions: { push: true }
      });
    }
    if (method === "GET" && route.startsWith("/git/ref/heads/")) {
      const branch = decodeURIComponent(route.slice("/git/ref/heads/".length));
      if (!refs.has(branch)) return jsonResponse(404, { message: "Not Found" });
      return jsonResponse(200, { object: { sha: refs.get(branch) } });
    }
    if (method === "GET" && route.startsWith("/git/commits/")) {
      const sha = decodeURIComponent(route.slice("/git/commits/".length));
      if (!commits.has(sha)) return jsonResponse(404, { message: "Not Found" });
      return jsonResponse(200, { sha, tree: { sha: commits.get(sha) } });
    }
    if (method === "GET" && route.startsWith("/git/trees/")) {
      const sha = decodeURIComponent(route.slice("/git/trees/".length));
      if (!trees.has(sha)) return jsonResponse(404, { message: "Not Found" });
      return jsonResponse(200, {
        tree: [...trees.get(sha).entries()].map(([filePath, blobSha]) => ({
          path: filePath,
          type: "blob",
          sha: blobSha
        })),
        truncated: false
      });
    }
    if (method === "GET" && route.startsWith("/git/blobs/")) {
      const sha = decodeURIComponent(route.slice("/git/blobs/".length));
      if (!blobs.has(sha)) return jsonResponse(404, { message: "Not Found" });
      return jsonResponse(200, {
        content: Buffer.from(blobs.get(sha), "utf8").toString("base64"),
        encoding: "base64"
      });
    }
    if (method === "POST" && route === "/git/blobs") {
      const blobSha = nextSha("blob");
      blobs.set(blobSha, Buffer.from(String(body.content || ""), "base64").toString("utf8"));
      return jsonResponse(201, { sha: blobSha });
    }
    if (method === "POST" && route === "/git/trees") {
      const tree = new Map(trees.get(body.base_tree) || []);
      for (const entry of body.tree || []) tree.set(entry.path, entry.sha);
      const treeSha = nextSha("tree");
      trees.set(treeSha, tree);
      return jsonResponse(201, { sha: treeSha });
    }
    if (method === "POST" && route === "/git/commits") {
      const commitSha = nextSha("commit");
      commits.set(commitSha, body.tree);
      commits.set(`${commitSha}:parents`, body.parents || []);
      return jsonResponse(201, { sha: commitSha });
    }
    if (method === "PATCH" && route.startsWith("/git/refs/heads/")) {
      const branch = decodeURIComponent(route.slice("/git/refs/heads/".length));
      refs.set(branch, body.sha);
      return jsonResponse(200, { object: { sha: body.sha } });
    }
    return jsonResponse(404, { message: `Unhandled ${method} ${route}` });
  }

  function readFile(filePath) {
    const commitSha = refs.get(options.branch || "main");
    const tree = trees.get(commits.get(commitSha));
    const blobSha = tree?.get(filePath);
    return blobSha ? blobs.get(blobSha) : null;
  }

  return { fetchImpl, readFile, refs };
}

test("GitHub sync encrypts payloads and rejects wrong passphrases", () => {
  const state = createSampleState();
  const payload = extractSyncPayload(state, syncConfig());
  const envelope = encryptSyncPayload(payload, "sync-pass-123");
  const decrypted = decryptSyncPayload(envelope, "sync-pass-123");
  assert.equal(deepEqual(decrypted, payload), true);
  assert.equal(JSON.stringify(envelope).includes("uptime"), false);
  assert.throws(
    () => decryptSyncPayload(envelope, "wrong-pass-123"),
    /同步口令错误/
  );
  assert.throws(
    () => encryptSyncPayload(payload, "short"),
    /8–128/
  );
});

test("sync extraction strips runtime data and credentials unless opted in", () => {
  const state = createSampleState();
  const withoutCredentials = extractSyncPayload(state, syncConfig({
    scopes: { settings: true }
  }));
  const machine = withoutCredentials.data.machines[0];
  const provider = withoutCredentials.data.providers[0];
  assert.equal(machine.statusState, undefined);
  assert.equal(machine.online, undefined);
  assert.equal(machine.cpu, undefined);
  assert.equal(machine.hostKeyFingerprint, undefined);
  assert.equal(machine.authValue, undefined);
  assert.equal(machine.authValueEnc, undefined);
  assert.equal(provider.api_key, undefined);
  assert.equal(provider.api_key_enc, undefined);
  assert.equal(withoutCredentials.data.settings.githubSync, undefined);

  const withCredentials = extractSyncPayload(state, syncConfig({
    scopes: { credentials: true }
  }));
  assert.equal(withCredentials.data.machines[0].authValue, "ssh-secret");
  assert.equal(withCredentials.data.providers[0].api_key, "sk-secret");
  assert.equal(withCredentials.data.machines[0].authValueEnc, undefined);
});

test("bidirectional merge combines independent edits, additions and deletions", () => {
  const config = syncConfig({
    scopes: {
      machines: true,
      commands: true,
      tasks: false,
      aiProviders: false,
      aiKnowledge: false,
      settings: false,
      credentials: false
    }
  });
  const baseData = {
    groups: [],
    machines: [
      { id: "m1", name: "A", ip: "192.0.2.1", port: 22, userName: "root", updatedAt: 100 },
      { id: "m2", name: "B", ip: "192.0.2.2", port: 22, userName: "root", updatedAt: 100 }
    ],
    commands: [
      { id: "c1", name: "旧命令", content: "old", updatedAt: 100 },
      { id: "c2", name: "C2", content: "c2", updatedAt: 100 }
    ],
    commandLabels: [],
    commandCategories: [],
    commandGroups: []
  };
  const localData = {
    groups: [],
    machines: [
      { id: "m1", name: "A-local", ip: "192.0.2.1", port: 22, userName: "root", updatedAt: 200 },
      { id: "m3", name: "Local New", ip: "192.0.2.3", port: 22, userName: "root", updatedAt: 300 }
    ],
    commands: [
      { id: "c1", name: "本地新命令", content: "new-local", updatedAt: 200 },
      { id: "c2", name: "C2", content: "c2", updatedAt: 100 },
      { id: "c4", name: "Local Added", content: "local", updatedAt: 300 }
    ],
    commandLabels: [],
    commandCategories: [],
    commandGroups: []
  };
  const remoteData = {
    groups: [],
    machines: [
      { id: "m1", name: "A-remote", ip: "192.0.2.1", port: 22, userName: "root", updatedAt: 400 },
      { id: "m2", name: "B", ip: "192.0.2.2", port: 22, userName: "root", updatedAt: 100 },
      { id: "m4", name: "Remote New", ip: "192.0.2.4", port: 22, userName: "root", updatedAt: 300 }
    ],
    commands: [
      { id: "c1", name: "旧命令", content: "old", updatedAt: 100 },
      { id: "c2", name: "C2 Remote", content: "c2-remote", updatedAt: 250 },
      { id: "c3", name: "Remote Added", content: "remote", updatedAt: 300 }
    ],
    commandLabels: [],
    commandCategories: [],
    commandGroups: []
  };
  const merged = mergeSyncPayload(baseData, localData, remoteData, config);
  assert.deepEqual(
    merged.data.machines.map((item) => item.id),
    ["m1", "m3", "m4"]
  );
  assert.equal(merged.data.machines.find((item) => item.id === "m1").name, "A-remote");
  assert.equal(merged.data.machines.some((item) => item.id === "m2"), false);
  assert.equal(merged.data.commands.find((item) => item.id === "c1").name, "本地新命令");
  assert.equal(merged.data.commands.find((item) => item.id === "c2").name, "C2 Remote");
  assert.equal(merged.data.commands.some((item) => item.id === "c3"), true);
  assert.equal(merged.data.commands.some((item) => item.id === "c4"), true);
  assert.ok(merged.conflicts >= 1);
});

test("applying remote machines preserves runtime state and local credentials by default", () => {
  const state = createSampleState();
  const config = syncConfig();
  const payload = extractSyncPayload(state, config);
  payload.data.machines[0].name = "远端改名";
  payload.data.machines[0].authValue = "remote-secret-not-included";
  payload.data.machines.push({
    id: "machine-2",
    name: "新节点",
    ip: "192.0.2.20",
    port: 22,
    userName: "root",
    authType: "password"
  });
  applySyncPayload(state, payload, config);
  const existing = state.machines.find((machine) => machine.id === "machine-1");
  assert.equal(existing.name, "远端改名");
  assert.equal(existing.authValue, "ssh-secret");
  assert.equal(existing.statusState, "online");
  assert.equal(existing.cpu, 33);
  const added = state.machines.find((machine) => machine.id === "machine-2");
  assert.equal(added.statusState, "unchecked");
  assert.equal(added.authValue, "");

  const withCredentials = syncConfig({ scopes: { credentials: true } });
  const credentialPayload = extractSyncPayload(state, withCredentials);
  credentialPayload.data.machines[0].authValue = "remote-password";
  applySyncPayload(state, credentialPayload, withCredentials);
  const updated = state.machines.find((machine) => machine.id === "machine-1");
  assert.equal(updated.authValue, "remote-password");
  assert.equal(updated.authValueEnc, undefined);
});

test("provider sync uses stable identity without leaking local API keys across id collisions", () => {
  const providerOnly = syncConfig({
    scopes: {
      machines: false,
      commands: false,
      tasks: false,
      aiProviders: true,
      aiKnowledge: false,
      settings: false,
      credentials: false
    }
  });
  const state = {
    ...createSampleState(),
    providers: [{
      id: 1,
      name: "Local Provider",
      provider: "openai",
      endpoint: "https://local.example/v1",
      api_key: "local-secret-key",
      created_at: "2026-01-01T00:00:00.000Z"
    }]
  };
  const remotePayload = {
    data: {
      providers: [{
        id: 1,
        name: "Remote Provider",
        provider: "anthropic",
        endpoint: "https://remote.example/v1",
        api_key: "remote-secret-not-included",
        created_at: "2026-01-02T00:00:00.000Z"
      }]
    }
  };
  applySyncPayload(state, remotePayload, providerOnly);
  assert.equal(state.providers.length, 1);
  assert.equal(state.providers[0].name, "Remote Provider");
  assert.notEqual(state.providers[0].id, 1);
  assert.equal(state.providers[0].api_key, undefined);

  const localDevice = {
    ...createSampleState(),
    providers: [{
      id: 1,
      name: "Local Added",
      provider: "openai",
      endpoint: "https://local.example/v1",
      created_at: "2026-01-01T00:00:00.000Z"
    }]
  };
  const remoteDevice = {
    ...createSampleState(),
    providers: [{
      id: 1,
      name: "Remote Added",
      provider: "anthropic",
      endpoint: "https://remote.example/v1",
      created_at: "2026-01-02T00:00:00.000Z"
    }]
  };
  const localData = extractSyncPayload(localDevice, providerOnly).data;
  const remoteData = extractSyncPayload(remoteDevice, providerOnly).data;
  const merged = mergeSyncPayload({}, localData, remoteData, providerOnly);
  assert.equal(merged.data.providers.length, 2);
  assert.deepEqual(
    merged.data.providers.map((provider) => provider.name).sort(),
    ["Local Added", "Remote Added"]
  );
  const appliedState = { ...localDevice, providers: [] };
  applySyncPayload(appliedState, { data: merged.data }, providerOnly);
  assert.equal(appliedState.providers.length, 2);
  assert.equal(new Set(appliedState.providers.map((provider) => String(provider.id))).size, 2);
  assert.equal(
    new Set(appliedState.providers.map((provider) => provider.syncId)).size,
    2
  );

  const stableState = {
    providers: [{
      id: 1,
      name: "Before Rename",
      provider: "openai",
      endpoint: "https://stable.example/v1",
      created_at: "2026-01-03T00:00:00.000Z"
    }]
  };
  assert.equal(ensureProviderSyncIds(stableState), true);
  const syncId = stableState.providers[0].syncId;
  assert.ok(syncId);
  stableState.providers[0].name = "After Rename";
  assert.equal(ensureProviderSyncIds(stableState), false);
  assert.equal(stableState.providers[0].syncId, syncId);
});

test("GitHub client reads and writes files through the Git Data API", async () => {
  const fake = createFakeGitHub();
  const client = createGithubClient({
    token: "ghp_test_token_123456",
    repo: "owner/repo",
    branch: "main",
    path: "orbitdesk/workspace-sync.json",
    apiBase: "https://api.github.test",
    fetchImpl: fake.fetchImpl
  });
  const initial = await client.readFile();
  assert.equal(initial.exists, false);
  const connection = await client.testConnection();
  assert.equal(connection.repo, "owner/repo");
  assert.equal(connection.fileExists, false);
  await client.writeFile("first-content", "sync 1", initial);
  assert.equal(fake.readFile("orbitdesk/workspace-sync.json"), "first-content");
  const second = await client.readFile();
  assert.equal(second.exists, true);
  assert.equal(second.content, "first-content");
  await client.writeFile("second-content", "sync 2", second);
  assert.equal(fake.readFile("orbitdesk/workspace-sync.json"), "second-content");
});

test("WebDAV client supports auth, collections, conditional writes and conflicts", async () => {
  let file = null;
  let version = 0;
  let etag = "";
  const calls = [];
  const fetchImpl = async (url, init = {}) => {
    const method = init.method || "GET";
    calls.push({ method, url: String(url), headers: init.headers || {}, body: init.body });
    if (method === "PROPFIND") {
      return new Response("<multistatus/>", { status: 207 });
    }
    if (method === "MKCOL") {
      return new Response("", { status: 201 });
    }
    if (method === "GET") {
      if (file === null) return new Response("not found", { status: 404 });
      return new Response(file, { status: 200, headers: { etag } });
    }
    if (method === "PUT") {
      if (init.headers?.["If-Match"] && init.headers["If-Match"] !== etag) {
        return new Response("precondition failed", { status: 412 });
      }
      file = String(init.body || "");
      etag = `"v${++version}"`;
      return new Response("", { status: 201, headers: { etag } });
    }
    return new Response("", { status: 405 });
  };
  const client = createSyncClient({
    provider: "webdav",
    webdavUrl: "https://dav.example.test/remote.php/dav/files/alice/",
    webdavUsername: "alice",
    webdavPassword: "dav-secret",
    path: "orbitdesk/workspace-sync.json"
  }, { fetchImpl });
  const initial = await client.readFile();
  assert.equal(initial.exists, false);
  const tested = await client.testConnection();
  assert.equal(tested.ok, true);
  assert.equal(tested.provider, "webdav");
  assert.equal(tested.fileExists, false);
  const first = await client.writeFile("dav-first", "sync", initial);
  assert.equal(file, "dav-first");
  assert.ok(first.commitSha);
  assert.ok(calls.some((call) => call.method === "MKCOL"));
  const putCall = calls.find((call) => call.method === "PUT");
  assert.equal(
    putCall.headers.Authorization,
    `Basic ${Buffer.from("alice:dav-secret").toString("base64")}`
  );
  const loaded = await client.readFile();
  assert.equal(loaded.exists, true);
  assert.equal(loaded.content, "dav-first");
  await client.writeFile("dav-second", "sync", loaded);
  assert.equal(file, "dav-second");
  await assert.rejects(
    () => client.writeFile("stale", "sync", { exists: true, etag: '"old"' }),
    /其他设备更新/
  );
});

test("S3-compatible client signs AWS4 requests and reads/writes objects", async () => {
  const objects = new Map();
  const calls = [];
  const fetchImpl = async (url, init = {}) => {
    const method = init.method || "GET";
    const parsed = new URL(url);
    calls.push({ method, url: parsed, headers: init.headers || {}, body: init.body });
    if (method === "GET") {
      if (!objects.has(parsed.pathname)) {
        return new Response("<Error><Code>NoSuchKey</Code></Error>", { status: 404 });
      }
      return new Response(objects.get(parsed.pathname), {
        status: 200,
        headers: { etag: '"s3-v1"' }
      });
    }
    if (method === "PUT") {
      objects.set(parsed.pathname, String(init.body || ""));
      return new Response("", { status: 200, headers: { etag: '"s3-v2"' } });
    }
    return new Response("", { status: 405 });
  };
  const client = createSyncClient({
    provider: "s3",
    s3Endpoint: "https://s3.example.test",
    s3Region: "us-east-1",
    s3Bucket: "orbitdesk-sync",
    s3AccessKeyId: "AKIAEXAMPLEKEY",
    s3SecretAccessKey: "s3-secret-key",
    path: "orbitdesk/workspace-sync.json"
  }, { fetchImpl });
  const initial = await client.readFile();
  assert.equal(initial.exists, false);
  const tested = await client.testConnection();
  assert.equal(tested.ok, true);
  assert.equal(tested.provider, "s3");
  assert.equal(tested.fileExists, false);
  await client.writeFile("s3-first", "sync", initial);
  assert.equal(
    objects.get("/orbitdesk-sync/orbitdesk/workspace-sync.json"),
    "s3-first"
  );
  const putCall = calls.find((call) => call.method === "PUT");
  assert.match(putCall.headers.authorization, /^AWS4-HMAC-SHA256 Credential=AKIAEXAMPLEKEY\/\d{8}\/us-east-1\/s3\/aws4_request/);
  assert.match(putCall.headers.authorization, /SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date/);
  assert.equal(putCall.headers["x-amz-content-sha256"].length, 64);
  const loaded = await client.readFile();
  assert.equal(loaded.exists, true);
  assert.equal(loaded.content, "s3-first");
  await client.writeFile("s3-second", "sync", loaded);
  assert.equal(
    objects.get("/orbitdesk-sync/orbitdesk/workspace-sync.json"),
    "s3-second"
  );
});

test("local service encrypts WebDAV credentials and validates provider config", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-cloud-config-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const service = createLocalService({
    dataDir,
    composeScheduler: { autoStart: false }
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  const api = async (route, body = {}) => {
    const response = await fetch(`http://127.0.0.1:${ports.gmPort}${route}`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Orbit-Token": ports.accessToken
      },
      body: JSON.stringify(body)
    });
    return response.json();
  };
  const invalid = await api("/api/github_sync/save", {
    enabled: true,
    provider: "webdav",
    webdavUrl: "https://dav.example.test/files/alice/",
    webdavUsername: "alice",
    webdavPassword: "",
    passphrase: "sync-pass-123",
    path: "orbitdesk/workspace-sync.json"
  });
  assert.equal(invalid.code, 400);
  assert.match(invalid.msg, /WebDAV 密码/);
  const saved = await api("/api/github_sync/save", {
    enabled: true,
    provider: "webdav",
    webdavUrl: "https://dav.example.test/files/alice/",
    webdavUsername: "alice",
    webdavPassword: "dav-secret-password",
    passphrase: "sync-pass-123",
    path: "orbitdesk/workspace-sync.json",
    scopes: {
      machines: true,
      commands: true,
      tasks: true,
      aiProviders: true,
      aiKnowledge: true,
      settings: false,
      credentials: false
    }
  });
  assert.equal(saved.code, 200, saved.msg);
  assert.equal(saved.data.config.provider, "webdav");
  assert.equal(saved.data.config.hasWebdavPassword, true);
  assert.equal(JSON.stringify(saved).includes("dav-secret-password"), false);
  const persisted = fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8");
  assert.equal(persisted.includes("dav-secret-password"), false);
  assert.equal(persisted.includes("sync-pass-123"), false);
  assert.match(persisted, /webdavPasswordEnc/);
});

test("WebDAV sync configuration survives service restart and uploads encrypted data", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-webdav-sync-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  let file = null;
  let etag = "";
  let version = 0;
  const fetchImpl = async (_url, init = {}) => {
    const method = init.method || "GET";
    if (method === "PROPFIND") return new Response("<multistatus/>", { status: 207 });
    if (method === "MKCOL") return new Response("", { status: 201 });
    if (method === "GET") {
      if (file === null) return new Response("not found", { status: 404 });
      return new Response(file, { status: 200, headers: { etag } });
    }
    if (method === "PUT") {
      file = String(init.body || "");
      etag = `"v${++version}"`;
      return new Response("", { status: 201, headers: { etag } });
    }
    return new Response("", { status: 405 });
  };
  async function startService() {
    const service = createLocalService({
      dataDir,
      githubSyncFetch: fetchImpl,
      githubSyncApiBase: "https://api.github.test",
      composeScheduler: { autoStart: false }
    });
    const ports = await service.start(0);
    return { service, ports };
  }
  async function api(ports, route, body = {}) {
    const response = await fetch(`http://127.0.0.1:${ports.gmPort}${route}`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Orbit-Token": ports.accessToken
      },
      body: JSON.stringify(body)
    });
    return response.json();
  }

  let instance = await startService();
  await api(instance.ports, "/cmd/add", {
    name: "重启后的命令",
    type: "1",
    content: "uname -a",
    intro: "persisted"
  });
  const saved = await api(instance.ports, "/api/github_sync/save", {
    enabled: true,
    provider: "webdav",
    webdavUrl: "https://dav.example.test/remote.php/dav/files/alice/",
    webdavUsername: "alice",
    webdavPassword: "dav-password-123",
    passphrase: "sync-pass-123",
    intervalMinutes: 30,
    mode: "bidirectional",
    path: "orbitdesk/workspace-sync.json",
    scopes: {
      machines: true,
      commands: true,
      tasks: true,
      aiProviders: true,
      aiKnowledge: true,
      settings: false,
      credentials: false
    }
  });
  assert.equal(saved.code, 200, saved.msg);
  await instance.ports.close();

  instance = await startService();
  context.after(() => instance.ports.close());
  const status = await api(instance.ports, "/api/github_sync/status");
  assert.equal(status.data.config.provider, "webdav");
  assert.equal(status.data.config.hasWebdavPassword, true);
  assert.equal(status.data.config.hasPassphrase, true);
  const run = await api(instance.ports, "/api/github_sync/run");
  assert.equal(run.code, 200, run.msg);
  assert.equal(run.data.result.uploaded, true);
  assert.ok(file);
  assert.match(file, /"format":"orbitdesk-github-sync"/);
  assert.equal(file.includes("重启后的命令"), false);
  assert.equal(file.includes("uname -a"), false);
  assert.equal(file.includes("dav-password-123"), false);
});

test("local service GitHub sync supports bidirectional upload and pull-only follow", async (context) => {
  const fake = createFakeGitHub();
  const config = {
    enabled: true,
    repo: "owner/repo",
    branch: "main",
    path: "orbitdesk/workspace-sync.json",
    mode: "bidirectional",
    intervalMinutes: 15,
    token: "ghp_test_token_123456",
    passphrase: "sync-pass-123",
    scopes: {
      machines: true,
      commands: true,
      tasks: false,
      aiProviders: true,
      aiKnowledge: false,
      settings: false,
      credentials: false
    }
  };
  const dataDirA = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-gh-a-"));
  const dataDirB = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-gh-b-"));
  context.after(() => {
    fs.rmSync(dataDirA, { recursive: true, force: true });
    fs.rmSync(dataDirB, { recursive: true, force: true });
  });

  async function startService(dataDir) {
    const service = createLocalService({
      dataDir,
      githubSyncFetch: fake.fetchImpl,
      githubSyncApiBase: "https://api.github.test",
      composeScheduler: { autoStart: false }
    });
    const ports = await service.start(0);
    return { service, ports };
  }

  async function api(port, token, route, body = {}) {
    const response = await fetch(`http://127.0.0.1:${port}${route}`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Orbit-Token": token
      },
      body: JSON.stringify(body)
    });
    return response.json();
  }

  const a = await startService(dataDirA);
  context.after(() => a.ports.close());
  await api(a.ports.multiPort, a.ports.accessToken, "/cmd/add", {
    name: "磁盘巡检",
    type: "1",
    content: "df -h",
    intro: "检查磁盘"
  });
  await api(a.ports.gmPort, a.ports.accessToken, "/api/gmai/provider_add", {
    name: "Demo",
    provider: "openai",
    endpoint: "https://example.invalid/v1",
    api_key: "sk-test-secret",
    models: [{ model_id: "demo", context_len: 128 }]
  });
  const saved = await api(a.ports.gmPort, a.ports.accessToken, "/api/github_sync/save", config);
  assert.equal(saved.code, 200);
  assert.equal(saved.data.config.hasToken, true);
  assert.equal(saved.data.config.hasPassphrase, true);
  const settingsView = await api(
    a.ports.multiPort,
    a.ports.accessToken,
    "/settings/get",
    {}
  );
  const exposed = JSON.stringify(settingsView);
  assert.equal(exposed.includes("ghp_test_token_123456"), false);
  assert.equal(exposed.includes("sync-pass-123"), false);
  const persisted = fs.readFileSync(path.join(dataDirA, "orbit-data.json"), "utf8");
  assert.equal(persisted.includes("ghp_test_token_123456"), false);
  assert.equal(persisted.includes("sync-pass-123"), false);
  assert.match(persisted, /tokenEnc/);

  const tested = await api(a.ports.gmPort, a.ports.accessToken, "/api/github_sync/test", {});
  assert.equal(tested.code, 200, tested.msg);
  assert.equal(tested.data.ok, true);
  assert.equal(tested.data.repo, "owner/repo");

  const firstRun = await api(a.ports.gmPort, a.ports.accessToken, "/api/github_sync/run", {});
  assert.equal(firstRun.code, 200, firstRun.msg);
  assert.equal(firstRun.data.result.uploaded, true);
  const remoteFile = fake.readFile(config.path);
  assert.ok(remoteFile);
  assert.equal(remoteFile.includes("df -h"), false);
  assert.equal(remoteFile.includes("sk-test-secret"), false);
  const syncStateRaw = fs.readFileSync(
    path.join(dataDirA, "github-sync-state.json"),
    "utf8"
  );
  assert.equal(syncStateRaw.includes("df -h"), false);
  assert.equal(syncStateRaw.includes("sk-test-secret"), false);

  await api(a.ports.multiPort, a.ports.accessToken, "/cmd/add", {
    name: "网络检查",
    type: "1",
    content: "ss -lntp",
    intro: "检查监听端口"
  });
  const secondRun = await api(a.ports.gmPort, a.ports.accessToken, "/api/github_sync/run", {});
  assert.equal(secondRun.code, 200, secondRun.msg);
  assert.equal(secondRun.data.result.uploaded, true);

  const b = await startService(dataDirB);
  context.after(() => b.ports.close());
  const pullSaved = await api(b.ports.gmPort, b.ports.accessToken, "/api/github_sync/save", {
    ...config,
    mode: "pull"
  });
  assert.equal(pullSaved.code, 200, pullSaved.msg);
  const pullRun = await api(b.ports.gmPort, b.ports.accessToken, "/api/github_sync/run", {});
  assert.equal(pullRun.code, 200, pullRun.msg);
  assert.equal(pullRun.data.result.mode, "pull");
  assert.equal(pullRun.data.result.uploaded, false);
  assert.equal(pullRun.data.result.applied, true);
  const commandsB = await api(b.ports.multiPort, b.ports.accessToken, "/cmd/list", {
    page: 1,
    limit: 20
  });
  assert.equal(commandsB.data.count, 2);
  const providersB = await api(
    b.ports.gmPort,
    b.ports.accessToken,
    "/api/gmai/provider_list",
    {}
  );
  assert.equal(providersB.data.items[0].name, "Demo");
  assert.equal(providersB.data.items[0].has_api_key, false);

  await api(b.ports.multiPort, b.ports.accessToken, "/cmd/add", {
    name: "本地临时命令",
    type: "1",
    content: "echo local-only",
    intro: "不应上传"
  });
  const localOnlyRun = await api(b.ports.gmPort, b.ports.accessToken, "/api/github_sync/run", {});
  assert.equal(localOnlyRun.code, 200, localOnlyRun.msg);
  assert.equal(localOnlyRun.data.result.uploaded, false);
  const commandsAfter = await api(b.ports.multiPort, b.ports.accessToken, "/cmd/list", {
    page: 1,
    limit: 20
  });
  assert.equal(commandsAfter.data.count, 2);
  assert.equal(commandsAfter.data.data.some((item) => item.name === "本地临时命令"), false);
});
