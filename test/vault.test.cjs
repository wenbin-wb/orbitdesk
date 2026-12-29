const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

function rawRequest(port, options = {}) {
  return new Promise((resolve, reject) => {
    const payload = options.body === undefined
      ? null
      : Buffer.from(JSON.stringify(options.body));
    const request = http.request({
      host: "127.0.0.1",
      port,
      path: options.path || "/",
      method: options.method || "POST",
      headers: {
        ...(payload
          ? {
              "Content-Type": "application/json",
              "Content-Length": payload.length
            }
          : {}),
        ...(options.headers || {})
      }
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

function api(port, token, route, body = {}, method = "POST") {
  return rawRequest(port, {
    method,
    path: route,
    body: method === "GET" ? undefined : body,
    headers: token ? { "X-Orbit-Token": token } : {}
  });
}

function upgradeRequest(port, token) {
  return new Promise((resolve, reject) => {
    const request = http.request({
      host: "127.0.0.1",
      port,
      path: `/node/ws/refreshInfo?token=${encodeURIComponent(token)}`,
      method: "GET",
      headers: {
        Connection: "Upgrade",
        Upgrade: "websocket",
        "Sec-WebSocket-Version": "13",
        "Sec-WebSocket-Key": crypto.randomBytes(16).toString("base64")
      }
    });
    request.on("response", (response) => {
      response.resume();
      resolve(response.statusCode);
    });
    request.on("upgrade", (_response, socket) => {
      socket.destroy();
      resolve(101);
    });
    request.on("error", reject);
    request.end();
  });
}

async function addSecretFixtures(service, ports, suffix = "") {
  const token = ports.accessToken;
  const machine = await api(ports.multiPort, token, "/node/add", {
    name: `Vault Machine${suffix}`,
    ip: "192.0.2.41",
    port: 22,
    userName: "root",
    authType: "password",
    authValue: `machine-secret${suffix}`
  });
  const provider = await api(ports.multiPort, token, "/api/gmai/provider_add", {
    name: "Vault Provider",
    provider: "openai",
    endpoint: "http://127.0.0.1:11434/v1",
    api_key: `provider-secret${suffix}`,
    enable: 1,
    models: [{ model_id: "vault-model", model_name: "Vault", context_len: 32 }]
  });
  return {
    machineId: machine.json.data.id,
    providerId: provider.json.data.id
  };
}

function capturingAi(captured, suffix = "") {
  return {
    async chat(provider) {
      captured.push({
        apiKey: provider.api_key,
        provider
      });
      return {
        content: "ok",
        model: "vault-model",
        finishReason: "stop",
        toolCalls: [],
        usage: {}
      };
    }
  };
}

test("password vault wraps the DEK, locks the service and restores secrets on unlock", async (context) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-vault-"));
  const dataFile = path.join(directory, "orbit-data.json");
  const keyFile = path.join(directory, "orbit-secret.key");
  const services = [];
  context.after(async () => {
    for (const entry of services.reverse()) {
      await entry.ports?.close?.().catch(() => {});
      await entry.service?.close?.().catch?.(() => {});
    }
    fs.rmSync(directory, { recursive: true, force: true });
  });

  const firstService = createLocalService({ dataDir: directory });
  const firstPorts = await firstService.start(0);
  services.push({ service: firstService, ports: firstPorts });
  const fixtures = await addSecretFixtures(firstService, firstPorts);
  assert.equal(fs.existsSync(keyFile), true);
  assert.equal(fs.statSync(keyFile).mode & 0o777, 0o600);

  const setPassword = await api(
    firstPorts.multiPort,
    firstPorts.accessToken,
    "/data/setPassword",
    { password: "VaultPass12" }
  );
  assert.equal(setPassword.json.code, 200);
  assert.equal(setPassword.json.data.open, true);
  assert.equal(fs.existsSync(keyFile), false);
  let disk = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  assert.equal(disk.vault.algorithm, "scrypt");
  assert.match(disk.vault.salt, /^[a-f0-9]{32}$/);
  assert.ok(Buffer.from(disk.vault.wrappedKey, "base64").length === 60);
  assert.equal(JSON.stringify(disk).includes("machine-secret"), false);
  assert.equal(JSON.stringify(disk).includes("provider-secret"), false);
  assert.equal("dataKey" in disk, false);
  await firstPorts.close();
  services.pop();

  const captured = [];
  const secondService = createLocalService({
    dataDir: directory,
    aiBackend: capturingAi(captured)
  });
  const secondPorts = await secondService.start(0);
  services.push({ service: secondService, ports: secondPorts });

  const lockedStatus = await api(
    secondPorts.multiPort,
    secondPorts.accessToken,
    "/data/status"
  );
  assert.equal(lockedStatus.json.data.encrypted, true);
  assert.equal(lockedStatus.json.data.open, false);
  assert.equal(lockedStatus.json.data.locked, true);
  assert.deepEqual(secondPorts.privateSnapshot(), []);

  const privateLocked = secondPorts.privateRequest({
    type: "node-get",
    id: fixtures.machineId
  });
  assert.equal(privateLocked.ok, false);
  assert.equal(privateLocked.error, "workspace locked");
  assert.equal(privateLocked.locked, true);

  for (const route of [
    "/node/list",
    "/api/gmai/provider_list",
    "/group/list",
    "/batch_command/task_list"
  ]) {
    const response = await api(
      secondPorts.multiPort,
      secondPorts.accessToken,
      route
    );
    assert.equal(response.status, 423, `${route} should be locked`);
    assert.equal(response.json.code, 423);
    assert.match(response.json.msg, /锁定/);
  }
  assert.equal(await upgradeRequest(secondPorts.multiPort, secondPorts.accessToken), 423);

  const wrong = await api(
    secondPorts.multiPort,
    secondPorts.accessToken,
    "/data/open",
    { password: "WrongPass12" }
  );
  assert.equal(wrong.json.code, 401);
  const opened = await api(
    secondPorts.multiPort,
    secondPorts.accessToken,
    "/data/open",
    { password: "VaultPass12" }
  );
  assert.equal(opened.json.code, 200);
  assert.equal(opened.json.data.open, true);
  assert.equal(opened.json.data.locked, false);

  const statusAfterOpen = await api(
    secondPorts.multiPort,
    secondPorts.accessToken,
    "/data/status"
  );
  assert.equal(statusAfterOpen.json.data.open, true);
  assert.equal(statusAfterOpen.json.data.locked, false);
  assert.equal(secondPorts.privateSnapshot().length, 1);
  const privateOpened = secondPorts.privateRequest({
    type: "node-get",
    id: fixtures.machineId
  });
  assert.equal(privateOpened.ok, true);
  assert.equal(privateOpened.machine.authValue, "machine-secret");

  const chat = await api(
    secondPorts.multiPort,
    secondPorts.accessToken,
    "/api/gmai/chat",
    {
      provider_id: fixtures.providerId,
      model: "vault-model",
      use_knowledge: false,
      messages: [{ role: "user", content: "ping" }]
    }
  );
  assert.equal(chat.json.code, 200);
  assert.equal(captured.length, 1);
  assert.equal(captured[0].apiKey, "provider-secret");

  const originalWrappedKey = disk.vault.wrappedKey;
  const changed = await api(
    secondPorts.multiPort,
    secondPorts.accessToken,
    "/data/setPassword",
    {
      oldPassword: "VaultPass12",
      password: "NewVaultPass34"
    }
  );
  assert.equal(changed.json.code, 200);
  assert.equal(fs.existsSync(keyFile), false);
  disk = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  assert.notEqual(disk.vault.wrappedKey, originalWrappedKey);
  assert.match(disk.passwordHash, /^scrypt\$/);
  await secondPorts.close();
  services.pop();

  const thirdService = createLocalService({
    dataDir: directory,
    aiBackend: capturingAi(captured)
  });
  const thirdPorts = await thirdService.start(0);
  services.push({ service: thirdService, ports: thirdPorts });
  const oldPassword = await api(
    thirdPorts.multiPort,
    thirdPorts.accessToken,
    "/data/open",
    { password: "VaultPass12" }
  );
  assert.equal(oldPassword.json.code, 401);
  const newPassword = await api(
    thirdPorts.multiPort,
    thirdPorts.accessToken,
    "/data/open",
    { password: "NewVaultPass34" }
  );
  assert.equal(newPassword.json.code, 200);
  assert.equal(
    thirdPorts.privateRequest({
      type: "node-get",
      id: fixtures.machineId
    }).machine.authValue,
    "machine-secret"
  );

  const removed = await api(
    thirdPorts.multiPort,
    thirdPorts.accessToken,
    "/data/removePassword",
    { password: "NewVaultPass34" }
  );
  assert.equal(removed.json.code, 200);
  assert.equal(fs.existsSync(keyFile), true);
  assert.equal(fs.statSync(keyFile).size, 32);
  assert.equal(fs.statSync(keyFile).mode & 0o777, 0o600);
  disk = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  assert.equal(disk.passwordHash, null);
  assert.equal("vault" in disk, false);
  await thirdPorts.close();
  services.pop();

  const fourthService = createLocalService({
    dataDir: directory,
    aiBackend: capturingAi(captured)
  });
  const fourthPorts = await fourthService.start(0);
  services.push({ service: fourthService, ports: fourthPorts });
  const openStatus = await api(
    fourthPorts.multiPort,
    fourthPorts.accessToken,
    "/data/status"
  );
  assert.equal(openStatus.json.data.open, true);
  assert.equal(openStatus.json.data.locked, false);
  assert.equal(
    fourthPorts.privateRequest({
      type: "node-get",
      id: fixtures.machineId
    }).machine.authValue,
    "machine-secret"
  );
  const chatAfterRemoval = await api(
    fourthPorts.multiPort,
    fourthPorts.accessToken,
    "/api/gmai/chat",
    {
      provider_id: fixtures.providerId,
      model: "vault-model",
      use_knowledge: false,
      messages: [{ role: "user", content: "ping" }]
    }
  );
  assert.equal(chatAfterRemoval.json.code, 200);
  assert.equal(captured.at(-1).apiKey, "provider-secret");
});

test("legacy password data migrates its key file into a wrapped DEK", async (context) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-vault-legacy-"));
  const dataFile = path.join(directory, "orbit-data.json");
  const keyFile = path.join(directory, "orbit-secret.key");
  const services = [];
  context.after(async () => {
    for (const entry of services.reverse()) {
      await entry.ports?.close?.().catch(() => {});
    }
    fs.rmSync(directory, { recursive: true, force: true });
  });
  const legacyPassword = "LegacyPass12";

  const firstService = createLocalService({ dataDir: directory });
  const firstPorts = await firstService.start(0);
  services.push({ ports: firstPorts });
  const fixtures = await addSecretFixtures(firstService, firstPorts, "Legacy");
  assert.equal(fs.existsSync(keyFile), true);
  await firstPorts.close();
  services.pop();

  const legacyData = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  delete legacyData.vault;
  legacyData.passwordHash = crypto
    .createHash("sha256")
    .update(legacyPassword)
    .digest("hex");
  fs.writeFileSync(dataFile, `${JSON.stringify(legacyData, null, 2)}\n`);

  const migratedService = createLocalService({ dataDir: directory });
  const migratedPorts = await migratedService.start(0);
  services.push({ ports: migratedPorts });
  assert.equal(
    migratedPorts.privateRequest({
      type: "node-get",
      id: fixtures.machineId
    }).error,
    "workspace locked"
  );
  const lockedList = await api(
    migratedPorts.multiPort,
    migratedPorts.accessToken,
    "/node/list"
  );
  assert.equal(lockedList.status, 423);

  const open = await api(
    migratedPorts.multiPort,
    migratedPorts.accessToken,
    "/data/open",
    { password: legacyPassword }
  );
  assert.equal(open.json.code, 200);
  assert.equal(fs.existsSync(keyFile), false);
  const migrated = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  assert.equal(migrated.vault.algorithm, "scrypt");
  assert.match(migrated.passwordHash, /^scrypt\$/);
  assert.equal(
    migratedPorts.privateRequest({
      type: "node-get",
      id: fixtures.machineId
    }).machine.authValue,
    "machine-secretLegacy"
  );
});

test("corrupted wrapped keys are rejected without unlocking business routes", async (context) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-vault-corrupt-"));
  const dataFile = path.join(directory, "orbit-data.json");
  const keyFile = path.join(directory, "orbit-secret.key");
  const services = [];
  context.after(async () => {
    for (const entry of services.reverse()) {
      await entry.ports?.close?.().catch(() => {});
    }
    fs.rmSync(directory, { recursive: true, force: true });
  });
  const firstService = createLocalService({ dataDir: directory });
  const firstPorts = await firstService.start(0);
  services.push({ ports: firstPorts });
  const fixtures = await addSecretFixtures(firstService, firstPorts, "Corrupt");
  await api(
    firstPorts.multiPort,
    firstPorts.accessToken,
    "/data/setPassword",
    { password: "CorruptPass12" }
  );
  await firstPorts.close();
  services.pop();

  const corrupted = JSON.parse(fs.readFileSync(dataFile, "utf8"));
  corrupted.vault.wrappedKey = crypto.randomBytes(60).toString("base64");
  fs.writeFileSync(dataFile, `${JSON.stringify(corrupted, null, 2)}\n`);
  assert.equal(fs.existsSync(keyFile), false);

  const service = createLocalService({ dataDir: directory });
  const ports = await service.start(0);
  services.push({ ports });
  const failed = await api(
    ports.multiPort,
    ports.accessToken,
    "/data/open",
    { password: "CorruptPass12" }
  );
  assert.equal(failed.json.code, 401);
  assert.match(failed.json.msg, /保险库密钥损坏/);
  const status = await api(
    ports.multiPort,
    ports.accessToken,
    "/data/status"
  );
  assert.equal(status.json.data.locked, true);
  const privateResult = ports.privateRequest({
    type: "node-get",
    id: fixtures.machineId
  });
  assert.equal(privateResult.ok, false);
  const lockedBusiness = await api(
    ports.multiPort,
    ports.accessToken,
    "/node/list"
  );
  assert.equal(lockedBusiness.status, 423);
});
