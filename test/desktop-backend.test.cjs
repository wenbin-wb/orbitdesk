const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createSshBackend } = require("../src/ssh-backend.cjs");
const { createLocalService } = require("../src/local-service.cjs");

function request(port, route, body, token = "") {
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

test("writeRemoteFile uploads editor content through SFTP and cleans temporary files", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-write-remote-"));
  const knownHostsFile = path.join(root, "known_hosts");
  let batchContent = "";
  let batchPath = "";
  const backend = createSshBackend({
    knownHostsFile,
    runtime: {
      commandRunner(_command, args) {
        const index = args.indexOf("-b");
        batchPath = index >= 0 ? args[index + 1] : "";
        batchContent = batchPath && fs.existsSync(batchPath)
          ? fs.readFileSync(batchPath, "utf8")
          : "";
        return Promise.resolve({
          ok: true,
          exitCode: 0,
          signal: null,
          stdout: "",
          stderr: "",
          timedOut: false,
          durationMs: 4
        });
      }
    }
  });
  const machine = {
    id: "m1",
    ip: "192.0.2.10",
    port: 22,
    userName: "ops",
    authType: "key",
    authValue: "-----BEGIN OPENSSH PRIVATE KEY-----\nfake\n-----END OPENSSH PRIVATE KEY-----"
  };
  try {
    const result = await backend.writeRemoteFile(machine, "/etc/app.conf", "hello\n");
    assert.equal(result.ok, true);
    assert.equal(result.remotePath, "/etc/app.conf");
    assert.equal(result.bytes, 6);
    assert.match(batchContent, /put ".*editor-content" "\/etc\/app\.conf"/);
    assert.equal(fs.existsSync(batchPath), false);
    await assert.rejects(
      () => backend.writeRemoteFile(machine, "/", "x"),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.writeRemoteFile(machine, "/etc/big", "x".repeat(2 * 1024 * 1024 + 1)),
      /2 MiB/
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("local service exposes remote file write for the desktop editor", async (context) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-desktop-write-"));
  const calls = [];
  const service = createLocalService({
    dataDir: directory,
    sshBackend: {
      async writeRemoteFile(machine, remotePath, content) {
        calls.push({ machine, remotePath, content });
        return {
          ok: true,
          remotePath,
          bytes: Buffer.byteLength(content, "utf8"),
          error: "",
          timedOut: false,
          durationMs: 2
        };
      }
    }
  });
  const ports = await service.start(0);
  context.after(async () => {
    await ports.close();
    fs.rmSync(directory, { recursive: true, force: true });
  });
  const token = ports.accessToken;
  const added = await request(ports.multiPort, "/node/add", {
    name: "Editor Node",
    ip: "192.0.2.20",
    port: 22,
    userName: "root",
    authType: "password",
    authValue: "secret"
  }, token);
  const written = await request(ports.multiPort, "/node/files/write", {
    id: added.body.data.id,
    path: "/etc/motd",
    content: "OrbitDesk desktop editor\n"
  }, token);
  assert.equal(written.status, 200);
  assert.equal(written.body.code, 200);
  assert.equal(written.body.data.ok, true);
  assert.equal(written.body.data.remotePath, "/etc/motd");
  assert.equal(calls.length, 1);
  assert.equal(calls[0].remotePath, "/etc/motd");
  assert.equal(calls[0].content, "OrbitDesk desktop editor\n");
});

test("uploadBuffer writes binary bytes through SFTP and respects safe limits", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-upload-buffer-"));
  const knownHostsFile = path.join(root, "known_hosts");
  const uploadedFiles = new Map();
  const backend = createSshBackend({
    knownHostsFile,
    runtime: {
      commandRunner(_command, args) {
        const index = args.indexOf("-b");
        const batchPath = index >= 0 ? args[index + 1] : "";
        const batch = batchPath && fs.existsSync(batchPath)
          ? fs.readFileSync(batchPath, "utf8")
          : "";
        for (const match of batch.matchAll(/put "([^"]+)" "([^"]+)"/g)) {
          uploadedFiles.set(match[2], fs.readFileSync(match[1]));
        }
        return Promise.resolve({
          ok: true,
          exitCode: 0,
          signal: null,
          stdout: "",
          stderr: "",
          timedOut: false,
          durationMs: 3
        });
      }
    }
  });
  const machine = {
    id: "m1",
    ip: "192.0.2.10",
    port: 22,
    userName: "ops",
    authType: "key",
    authValue: "-----BEGIN OPENSSH PRIVATE KEY-----\nfake\n-----END OPENSSH PRIVATE KEY-----"
  };
  try {
    const expected = Buffer.from([0, 1, 2, 255, 254, 13, 10, 80, 75]);
    const result = await backend.uploadBuffer(machine, expected, "/srv/binary.zip");
    assert.equal(result.ok, true);
    assert.equal(result.bytes, expected.length);
    assert.deepEqual(uploadedFiles.get("/srv/binary.zip"), expected);
    const empty = await backend.uploadBuffer(machine, Buffer.alloc(0), "/srv/empty");
    assert.equal(empty.ok, true);
    assert.equal(empty.bytes, 0);
    assert.deepEqual(uploadedFiles.get("/srv/empty"), Buffer.alloc(0));
    await assert.rejects(
      () => backend.uploadBuffer(machine, expected, "/"),
      { code: "INVALID_ARGUMENT" }
    );
    await assert.rejects(
      () => backend.uploadBuffer(machine, Buffer.alloc(65), "/srv/big", { maxBytes: 64 }),
      /不能超过/
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("local service exposes strict binary upload and rejects malformed base64", async (context) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-upload-route-"));
  const calls = [];
  const service = createLocalService({
    dataDir: directory,
    sshBackend: {
      async uploadBuffer(machine, bytes, remotePath, options) {
        calls.push({ machine, bytes, remotePath, options });
        return {
          ok: true,
          remotePath,
          bytes: bytes.length,
          error: "",
          timedOut: false,
          durationMs: 2
        };
      }
    }
  });
  const ports = await service.start(0);
  context.after(async () => {
    await ports.close();
    fs.rmSync(directory, { recursive: true, force: true });
  });
  const token = ports.accessToken;
  const added = await request(ports.multiPort, "/node/add", {
    name: "Binary Node",
    ip: "192.0.2.20",
    port: 22,
    userName: "root",
    authType: "password",
    authValue: "secret"
  }, token);
  const bytes = Buffer.from([0, 1, 2, 250, 253, 254, 255]);
  const uploaded = await request(ports.multiPort, "/node/files/uploadBase64", {
    id: added.body.data.id,
    path: "/srv/report.docx",
    contentBase64: bytes.toString("base64")
  }, token);
  assert.equal(uploaded.status, 200);
  assert.equal(uploaded.body.code, 200);
  assert.equal(uploaded.body.data.ok, true);
  assert.equal(calls.length, 1);
  const emptyUpload = await request(ports.multiPort, "/node/files/uploadBase64", {
    id: added.body.data.id,
    path: "/srv/empty.txt",
    contentBase64: ""
  }, token);
  assert.equal(emptyUpload.body.code, 200);
  assert.equal(calls.length, 2);
  assert.equal(calls[1].bytes.length, 0);
  calls.length = 1;
  assert.equal(calls[0].remotePath, "/srv/report.docx");
  assert.deepEqual(calls[0].bytes, bytes);
  assert.equal(calls[0].options.maxBytes, 64 * 1024 * 1024);

  for (const [payload, pattern] of [
    [{ path: "/srv/../escape", contentBase64: "AQID" }, /远程路径无效/],
    [{ path: "/srv/ok", contentBase64: "not base64!" }, /格式无效/],
    [{ path: "/srv/ok", contentBase64: "AB==" }, /损坏|上限|格式/]
  ]) {
    const rejected = await request(ports.multiPort, "/node/files/uploadBase64", {
      id: added.body.data.id,
      ...payload
    }, token);
    assert.equal(rejected.status, 200);
    assert.equal(rejected.body.code, 400);
    assert.match(rejected.body.msg || rejected.body.message || "", pattern);
  }
  assert.equal(calls.length, 1);
  const missing = await request(ports.multiPort, "/node/files/uploadBase64", {
    id: added.body.data.id,
    path: "/srv/ok"
  }, token);
  assert.equal(missing.body.code, 400);
});
