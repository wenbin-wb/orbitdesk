const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

function fingerprint(seed = "primary") {
  return `SHA256:${crypto
    .createHash("sha256")
    .update(seed)
    .digest("base64")
    .replace(/=+$/g, "")}`;
}

function request(port, route, body = {}, token = "") {
  return new Promise((resolve, reject) => {
    const payload = Buffer.from(JSON.stringify(body));
    const req = http.request({
      host: "127.0.0.1",
      port,
      path: route,
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "Content-Length": payload.length,
        ...(token ? { "X-Orbit-Token": token } : {})
      }
    }, (response) => {
      const chunks = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () => {
        let parsed = null;
        try {
          parsed = JSON.parse(Buffer.concat(chunks).toString("utf8"));
        } catch {}
        resolve({ status: response.statusCode, body: parsed });
      });
    });
    req.on("error", reject);
    req.write(payload);
    req.end();
  });
}

test("host fingerprints are server-owned, stored after success and reset on target changes", async (context) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-host-trust-service-"));
  let testResult = {
    ok: false,
    message: "Permission denied",
    latencyMs: 14,
    timedOut: false,
    exitCode: 255,
    hostKeyFingerprint: fingerprint("failed-handshake"),
    hostKeyAlgorithm: "ssh-ed25519"
  };
  let refreshResult = {
    ok: true,
    exitCode: 0,
    stdout: "OS=Linux\nKERNEL=6.9.0-test\nUPTIME=100\nCORES=4\nMEM=30\nDISK=20\nPROCS=40\nCPU=5\n",
    stderr: "",
    timedOut: false,
    durationMs: 8,
    hostKeyFingerprint: fingerprint("refresh"),
    hostKeyAlgorithm: "ssh-ed25519"
  };
  const backend = {
    async testConnection(machine) {
      return { ...testResult, machineId: machine.id };
    },
    async runCommand() {
      return { ...refreshResult };
    }
  };
  const service = createLocalService({
    dataDir: directory,
    sshBackend: backend
  });
  const ports = await service.start(0);
  context.after(async () => {
    await ports.close();
    fs.rmSync(directory, { recursive: true, force: true });
  });
  const call = (route, body) => request(ports.multiPort, route, body, ports.accessToken);

  const spoofed = fingerprint("spoofed");
  const added = await call("/node/add", {
    name: "Trusted Target",
    ip: "192.0.2.71",
    port: 22,
    userName: "ops",
    authType: "password",
    authValue: "secret",
    proxyJump: "jump-user@203.0.113.9:2222",
    hostKeyFingerprint: spoofed,
    hostKeyAlgorithm: "ssh-rsa",
    hostKeyVerifiedAt: Date.now()
  });
  assert.equal(added.body.code, 200);
  assert.equal(added.body.data.proxyJump, "jump-user@203.0.113.9:2222");
  assert.equal(added.body.data.hostKeyFingerprint, "");
  assert.equal(added.body.data.hostKeyAlgorithm, "");

  const invalidJump = await call("/node/add", {
    name: "Bad Jump",
    ip: "192.0.2.72",
    port: 22,
    userName: "ops",
    authType: "password",
    authValue: "secret",
    proxyJump: "jump.example -oProxyCommand=bad"
  });
  assert.equal(invalidJump.status, 400);
  assert.equal(invalidJump.body.code, 400);

  const failed = await call("/node/test", { id: added.body.data.id });
  assert.equal(failed.body.data.ok, false);
  assert.equal(failed.body.data.statusState, "offline");
  let detail = await call("/node/detail", { id: added.body.data.id });
  assert.equal(detail.body.data.hostKeyFingerprint, "");
  assert.equal(detail.body.data.hostKeyVerifiedAt, 0);

  const verified = fingerprint("verified");
  testResult = {
    ok: true,
    message: "连接测试成功",
    latencyMs: 11,
    timedOut: false,
    exitCode: 0,
    hostKeyFingerprint: verified,
    hostKeyAlgorithm: "ssh-ed25519"
  };
  const passed = await call("/node/test", { id: added.body.data.id });
  assert.equal(passed.body.data.ok, true);
  detail = await call("/node/detail", { id: added.body.data.id });
  assert.equal(detail.body.data.hostKeyFingerprint, verified);
  assert.equal(detail.body.data.hostKeyAlgorithm, "ssh-ed25519");
  assert.ok(detail.body.data.hostKeyVerifiedAt > 0);

  const spoofedEdit = await call("/node/edit", {
    id: added.body.data.id,
    name: "Trusted Target Renamed",
    ip: "192.0.2.71",
    port: 22,
    userName: "ops",
    authType: "password",
    proxyJump: "jump-user@203.0.113.9:2222",
    hostKeyFingerprint: spoofed,
    hostKeyAlgorithm: "ssh-rsa",
    hostKeyVerifiedAt: 1
  });
  assert.equal(spoofedEdit.body.data.hostKeyFingerprint, verified);
  assert.equal(spoofedEdit.body.data.hostKeyAlgorithm, "ssh-ed25519");
  assert.ok(spoofedEdit.body.data.hostKeyVerifiedAt > 1);

  const changedJump = await call("/node/edit", {
    id: added.body.data.id,
    name: "Trusted Target Renamed",
    ip: "192.0.2.71",
    port: 22,
    userName: "ops",
    authType: "password",
    proxyJump: "jump-user@203.0.113.10:2222"
  });
  assert.equal(changedJump.body.data.hostKeyFingerprint, "");
  assert.equal(changedJump.body.data.hostKeyAlgorithm, "");
  assert.equal(changedJump.body.data.hostKeyVerifiedAt, 0);

  const refreshed = await call("/node/refreshInfo", { ids: [added.body.data.id] });
  assert.equal(refreshed.body.data.updated, 1);
  assert.equal(refreshed.body.data.list[0].hostKeyFingerprint, fingerprint("refresh"));
  assert.equal(refreshed.body.data.list[0].hostKeyAlgorithm, "ssh-ed25519");

  const persisted = JSON.parse(
    fs.readFileSync(path.join(directory, "orbit-data.json"), "utf8")
  );
  const stored = persisted.machines.find((machine) => machine.id === added.body.data.id);
  assert.equal(stored.proxyJump, "jump-user@203.0.113.10:2222");
  assert.equal(stored.hostKeyFingerprint, fingerprint("refresh"));
  assert.equal(stored.hostKeyAlgorithm, "ssh-ed25519");
  assert.ok(stored.hostKeyVerifiedAt > 0);
  assert.equal(JSON.stringify(persisted).includes("secret"), false);

  const knownHostsPath = path.join(directory, "known-hosts");
  fs.writeFileSync(knownHostsPath, [
    "# OrbitDesk isolated pins",
    "192.0.2.71 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIA==",
    "[192.0.2.71]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIB==",
    "203.0.113.50 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC==",
    ""
  ].join("\n"), { mode: 0o600 });
  const reset = await call("/node/resetHostKey", { id: added.body.data.id });
  assert.equal(reset.body.code, 200);
  assert.equal(reset.body.data.hostKeyFingerprint, "");
  assert.equal(reset.body.data.hostKeyAlgorithm, "");
  assert.equal(reset.body.data.hostKeyVerifiedAt, 0);
  assert.equal(reset.body.data.statusState, "unchecked");
  assert.equal(reset.body.data.lastCheckedAt, null);
  const afterReset = JSON.parse(
    fs.readFileSync(path.join(directory, "orbit-data.json"), "utf8")
  ).machines.find((machine) => machine.id === added.body.data.id);
  assert.equal(afterReset.hostKeyFingerprint, "");
  assert.equal(afterReset.hostKeyVerifiedAt, 0);
  const knownHostsAfterReset = fs.readFileSync(knownHostsPath, "utf8");
  assert.equal(knownHostsAfterReset.includes("192.0.2.71 ssh-ed25519"), false);
  assert.equal(knownHostsAfterReset.includes("[192.0.2.71]:2222"), true);
  assert.equal(knownHostsAfterReset.includes("203.0.113.50"), true);
  assert.equal(fs.statSync(knownHostsPath).mode & 0o777, 0o600);
  const missingReset = await call("/node/resetHostKey", { id: "missing" });
  assert.equal(missingReset.body.code, 404);
});
