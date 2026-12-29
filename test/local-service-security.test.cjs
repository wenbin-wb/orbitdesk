const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const {
  createLocalService,
  passwordPolicyError,
  verifyPasswordHash
} = require("../src/local-service.cjs");

function rawRequest(port, options = {}) {
  return new Promise((resolve, reject) => {
    const payload = options.body === undefined
      ? null
      : Buffer.from(JSON.stringify(options.body));
    const request = http.request({
      host: "127.0.0.1",
      port,
      path: options.path || "/",
      method: options.method || "GET",
      headers: {
        ...(payload ? {
          "Content-Type": "application/json",
          "Content-Length": payload.length
        } : {}),
        ...(options.headers || {})
      },
      setHost: options.setHost !== false
    }, (response) => {
      const chunks = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () => {
        const text = Buffer.concat(chunks).toString("utf8");
        let json = null;
        try {
          json = text ? JSON.parse(text) : null;
        } catch {}
        resolve({
          status: response.statusCode,
          headers: response.headers,
          text,
          json
        });
      });
    });
    request.on("error", reject);
    if (payload) request.write(payload);
    request.end();
  });
}

async function api(port, token, route, body = {}, method = "POST") {
  const response = await rawRequest(port, {
    method,
    path: route,
    body: method === "GET" ? undefined : body,
    headers: token ? { "X-Orbit-Token": token } : {}
  });
  return response.json;
}

test("local control plane requires a token and restricts Host and Origin", async (context) => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-security-"));
  const service = createLocalService({ dataDir: dataDirectory });
  const ports = await service.start(0);
  context.after(async () => {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  });
  const token = ports.accessToken;
  assert.equal(typeof token, "string");
  assert.ok(token.length >= 40);

  const health = await rawRequest(ports.gmPort, { path: "/health" });
  assert.equal(health.status, 200);
  assert.equal(health.json.ok, true);

  const noToken = await rawRequest(ports.multiPort, {
    method: "POST",
    path: "/node/list",
    body: {}
  });
  assert.equal(noToken.status, 401);
  assert.equal(noToken.headers["access-control-allow-origin"], undefined);

  const wrongToken = await rawRequest(ports.multiPort, {
    method: "POST",
    path: "/node/list",
    body: {},
    headers: { "X-Orbit-Token": "wrong-token" }
  });
  assert.equal(wrongToken.status, 401);

  const valid = await rawRequest(ports.multiPort, {
    method: "POST",
    path: "/node/list",
    body: {},
    headers: { "X-Orbit-Token": token }
  });
  assert.equal(valid.status, 200);
  assert.equal(valid.headers["access-control-allow-origin"], undefined);
  assert.equal(valid.text.includes(token), false);

  const nullOrigin = await rawRequest(ports.multiPort, {
    method: "POST",
    path: "/node/list",
    body: {},
    headers: {
      "X-Orbit-Token": token,
      Origin: "null"
    }
  });
  assert.equal(nullOrigin.status, 403);
  assert.equal(nullOrigin.headers["access-control-allow-origin"], undefined);

  const fileOrigin = await rawRequest(ports.multiPort, {
    method: "POST",
    path: "/node/list",
    body: {},
    headers: {
      "X-Orbit-Token": token,
      Origin: "file://"
    }
  });
  assert.equal(fileOrigin.status, 403);
  assert.equal(fileOrigin.headers["access-control-allow-origin"], undefined);

  const rendererOrigin = await rawRequest(ports.multiPort, {
    method: "POST",
    path: "/node/list",
    body: {},
    headers: {
      "X-Orbit-Token": token,
      Origin: "orbitdesk://renderer"
    }
  });
  assert.equal(rendererOrigin.status, 200);
  assert.equal(
    rendererOrigin.headers["access-control-allow-origin"],
    "orbitdesk://renderer"
  );

  const spoofedRendererOrigin = await rawRequest(ports.multiPort, {
    method: "POST",
    path: "/node/list",
    body: {},
    headers: {
      "X-Orbit-Token": token,
      Origin: "orbitdesk://evil"
    }
  });
  assert.equal(spoofedRendererOrigin.status, 403);

  const evilOrigin = await rawRequest(ports.multiPort, {
    method: "POST",
    path: "/node/list",
    body: {},
    headers: {
      "X-Orbit-Token": token,
      Origin: "https://evil.example"
    }
  });
  assert.equal(evilOrigin.status, 403);
  assert.equal(evilOrigin.headers["access-control-allow-origin"], undefined);

  const evilPreflight = await rawRequest(ports.multiPort, {
    method: "OPTIONS",
    path: "/node/list",
    headers: { Origin: "https://evil.example" }
  });
  assert.equal(evilPreflight.status, 403);
  assert.equal(evilPreflight.headers["access-control-allow-origin"], undefined);

  const preflight = await rawRequest(ports.multiPort, {
    method: "OPTIONS",
    path: "/node/list",
    headers: { Origin: "orbitdesk://renderer" }
  });
  assert.equal(preflight.status, 204);
  assert.equal(preflight.headers["access-control-allow-origin"], "orbitdesk://renderer");
  assert.match(
    preflight.headers["access-control-allow-headers"],
    /X-Orbit-Token/
  );

  const nullPreflight = await rawRequest(ports.multiPort, {
    method: "OPTIONS",
    path: "/node/list",
    headers: { Origin: "null" }
  });
  assert.equal(nullPreflight.status, 403);

  const badHost = await rawRequest(ports.multiPort, {
    method: "POST",
    path: "/node/list",
    body: {},
    headers: {
      Host: `evil.example:${ports.multiPort}`,
      "X-Orbit-Token": token
    }
  });
  assert.equal(badHost.status, 403);

  const results = await Promise.all(
    Array.from({ length: 12 }).map(() => api(ports.multiPort, token, "/node/list"))
  );
  assert.equal(results.every((entry) => entry.code === 200), true);

  const files = fs.readdirSync(dataDirectory, { recursive: true })
    .filter((name) => typeof name === "string");
  for (const name of files) {
    const filePath = path.join(dataDirectory, name);
    try {
      if (!fs.statSync(filePath).isFile()) continue;
      assert.equal(fs.readFileSync(filePath, "utf8").includes(token), false);
    } catch {}
  }
});

test("starting on an occupied port fails explicitly instead of switching ports", async (context) => {
  const blocker = net.createServer();
  await new Promise((resolve) => blocker.listen(0, "127.0.0.1", resolve));
  const occupiedPort = blocker.address().port;
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-port-"));
  const service = createLocalService({ dataDir: dataDirectory });
  context.after(async () => {
    await new Promise((resolve) => blocker.close(resolve));
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  });
  await assert.rejects(
    () => service.start(occupiedPort),
    (error) => /无法监听/.test(error.message) &&
      error.message.includes(String(occupiedPort)) &&
      /占用/.test(error.message)
  );
});

test("node deletion removes persisted tunnels and invokes the lifecycle hook", async (context) => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-delete-"));
  const deleted = [];
  const service = createLocalService({
    dataDir: dataDirectory,
    onMachineDeleted(id) {
      deleted.push(id);
    }
  });
  const ports = await service.start(0);
  const token = ports.accessToken;
  context.after(async () => {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  });
  const first = await api(ports.multiPort, token, "/node/add", {
    name: "First",
    ip: "192.0.2.10",
    authValue: "secret"
  });
  const second = await api(ports.multiPort, token, "/node/add", {
    name: "Second",
    ip: "192.0.2.11",
    authValue: "secret"
  });
  await api(ports.multiPort, token, "/tunnel/add", {
    machineId: first.data.id,
    name: "first tunnel",
    localPort: 18081,
    remoteHost: "127.0.0.1",
    remotePort: 80
  });
  await api(ports.multiPort, token, "/tunnel/add", {
    machineId: second.data.id,
    name: "second tunnel",
    localPort: 18082,
    remoteHost: "127.0.0.1",
    remotePort: 80
  });
  const one = await api(ports.multiPort, token, "/node/delete", {
    id: first.data.id
  });
  assert.equal(one.code, 200);
  assert.deepEqual(deleted, [first.data.id]);
  const tunnelsAfterOne = await api(
    ports.multiPort,
    token,
    "/tunnel/list",
    {}
  );
  assert.deepEqual(
    tunnelsAfterOne.data.list.map((item) => item.machineId),
    [second.data.id]
  );
  const all = await api(ports.multiPort, token, "/node/delete", {
    ids: [second.data.id]
  });
  assert.equal(all.code, 200);
  assert.deepEqual(deleted, [first.data.id, second.data.id]);
  const remaining = await api(ports.multiPort, token, "/node/list", {
    pageNum: 1,
    pageSize: 20
  });
  assert.equal(remaining.data.list.length, 0);
});

test("editing credentials clears mismatched kinds and preserves omitted same-kind credentials", async (context) => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-cred-"));
  const service = createLocalService({ dataDir: dataDirectory });
  const ports = await service.start(0);
  const token = ports.accessToken;
  context.after(async () => {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  });
  const created = await api(ports.multiPort, token, "/node/add", {
    name: "Credential Node",
    ip: "192.0.2.20",
    authType: "password",
    authValue: "old-secret"
  });
  const id = created.data.id;

  await api(ports.multiPort, token, "/node/edit", {
    id,
    name: "Credential Node",
    ip: "192.0.2.20",
    authType: "password"
  });
  let privateNode = ports.privateRequest({ type: "node-get", id }).machine;
  assert.equal(privateNode.authValue, "old-secret");

  await api(ports.multiPort, token, "/node/edit", {
    id,
    name: "Credential Node",
    ip: "192.0.2.20",
    authType: "key"
  });
  privateNode = ports.privateRequest({ type: "node-get", id }).machine;
  assert.equal(privateNode.authValue, "");
  assert.equal(privateNode.keyPath, "");
  assert.equal(privateNode.keyPass, "");

  await api(ports.multiPort, token, "/node/edit", {
    id,
    name: "Credential Node",
    ip: "192.0.2.20",
    authType: "key",
    authValue: "-----BEGIN KEY-----\nabc\n-----END KEY-----",
    keyPass: "key-pass"
  });
  privateNode = ports.privateRequest({ type: "node-get", id }).machine;
  assert.match(privateNode.authValue, /BEGIN KEY/);
  assert.equal(privateNode.keyPass, "key-pass");

  await api(ports.multiPort, token, "/node/edit", {
    id,
    name: "Credential Node",
    ip: "192.0.2.20",
    authType: "password"
  });
  privateNode = ports.privateRequest({ type: "node-get", id }).machine;
  assert.equal(privateNode.authValue, "");
  assert.equal(privateNode.keyPath, "");
  assert.equal(privateNode.keyPass, "");

  await api(ports.multiPort, token, "/node/edit", {
    id,
    name: "Credential Node",
    ip: "192.0.2.20",
    authType: "password",
    authValue: "new-secret"
  });
  await api(ports.multiPort, token, "/node/edit", {
    id,
    name: "Credential Node",
    ip: "192.0.2.20",
    authType: "password",
    authValue: ""
  });
  privateNode = ports.privateRequest({ type: "node-get", id }).machine;
  assert.equal(privateNode.authValue, "");
});

test("password hashing uses salted scrypt, migrates legacy hashes, and throttles failures", async (context) => {
  assert.match(passwordPolicyError("short1!"), /8-32/);
  assert.match(passwordPolicyError("abcdefgh"), /两类/);
  assert.match(passwordPolicyError("12345678"), /两类/);
  assert.equal(passwordPolicyError("Abcd1234"), "");
  assert.equal(passwordPolicyError("abcdefg!"), "");
  assert.match(passwordPolicyError("a".repeat(33)), /8-32/);

  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-pass-"));
  const service = createLocalService({ dataDir: dataDirectory });
  const ports = await service.start(0);
  const token = ports.accessToken;
  context.after(async () => {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  });
  const weak = await api(ports.multiPort, token, "/data/setPassword", {
    password: "abcdefgh"
  });
  assert.equal(weak.code, 400);
  assert.match(weak.msg, /两类/);
  const strong = await api(ports.multiPort, token, "/data/setPassword", {
    password: "Abcd1234"
  });
  assert.equal(strong.code, 200);
  const dataFile = path.join(dataDirectory, "orbit-data.json");
  let persisted = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  assert.match(persisted.passwordHash, /^scrypt\$[a-f0-9]{32}\$[a-f0-9]{128}$/);
  assert.equal(verifyPasswordHash("Abcd1234", persisted.passwordHash).ok, true);
  assert.equal(verifyPasswordHash("wrong", persisted.passwordHash).ok, false);

  const wrongPasswords = ["wrong1", "wrong2", "wrong3", "wrong4"];
  for (const password of wrongPasswords) {
    const response = await api(ports.multiPort, token, "/data/open", { password });
    assert.equal(response.code, 401);
  }
  const fifth = await api(ports.multiPort, token, "/data/open", {
    password: "wrong5"
  });
  assert.equal(fifth.code, 429);
  const duringCooldown = await api(ports.multiPort, token, "/data/open", {
    password: "Abcd1234"
  });
  assert.equal(duringCooldown.code, 429);

  const legacyDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-legacy-"));
  const legacyPassword = "LegacyPass1";
  const legacyHash = crypto
    .createHash("sha256")
    .update(legacyPassword)
    .digest("hex");
  fs.writeFileSync(
    path.join(legacyDirectory, "orbit-data.json"),
    `${JSON.stringify({ schema: 1, passwordHash: legacyHash }, null, 2)}\n`
  );
  const legacyService = createLocalService({ dataDir: legacyDirectory });
  const legacyPorts = await legacyService.start(0);
  context.after(async () => {
    await legacyPorts.close();
    fs.rmSync(legacyDirectory, { recursive: true, force: true });
  });
  const migrated = await api(
    legacyPorts.multiPort,
    legacyPorts.accessToken,
    "/data/open",
    { password: legacyPassword }
  );
  assert.equal(migrated.code, 200);
  persisted = JSON.parse(
    fs.readFileSync(path.join(legacyDirectory, "orbit-data.json"), "utf8")
  );
  assert.match(persisted.passwordHash, /^scrypt\$/);
  assert.equal(
    verifyPasswordHash(legacyPassword, persisted.passwordHash).ok,
    true
  );
});
