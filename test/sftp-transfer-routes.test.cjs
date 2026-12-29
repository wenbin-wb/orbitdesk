const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

async function request(port, token, route, body = {}) {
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

test("file transfer routes forward resume and optional rate limit options", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-sftp-routes-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const calls = [];
  const service = createLocalService({
    dataDir,
    composeScheduler: { autoStart: false },
    sshBackend: {
      async uploadFile(machine, localPath, remotePath, options = {}) {
        calls.push({ type: "upload", machine, localPath, remotePath, options });
        return { ok: true, bytes: 10 };
      },
      async downloadFile(machine, remotePath, localPath, options = {}) {
        calls.push({ type: "download", machine, remotePath, localPath, options });
        return { ok: true, bytes: 10 };
      },
      async downloadUrlToRemote(
        machine,
        url,
        directory,
        fileName,
        options = {}
      ) {
        calls.push({
          type: "downloadUrl",
          machine,
          url,
          directory,
          fileName,
          options
        });
        return {
          ok: true,
          url,
          directory,
          fileName,
          remotePath: `${directory}/${fileName}`,
          proxy: options.proxy || "",
          bytes: 10
        };
      },
      async runCommand() {
        return {
          ok: true,
          exitCode: 0,
          stdout: "",
          stderr: "",
          timedOut: false,
          durationMs: 1
        };
      }
    }
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  const token = ports.accessToken;
  const added = await request(ports.multiPort, token, "/node/add", {
    name: "Transfer Node",
    ip: "192.0.2.180",
    port: 22,
    userName: "root",
    authType: "password",
    authValue: "secret"
  });
  assert.equal(added.code, 200);
  const id = added.data.id;

  const upload = await request(ports.multiPort, token, "/node/files/upload", {
    id,
    localPath: "/tmp/source.bin",
    remotePath: "/srv/source.bin",
    resume: true,
    rateLimitKbps: 2000
  });
  assert.equal(upload.code, 200);
  assert.equal(upload.data.ok, true);
  assert.equal(calls.at(-1).type, "upload");
  assert.equal(calls.at(-1).options.resume, true);
  assert.equal(calls.at(-1).options.rateLimitKbps, 2000);

  await request(ports.multiPort, token, "/node/files/upload", {
    id,
    localPath: "/tmp/source2.bin",
    remotePath: "/srv/source2.bin",
    resume: true,
    rateLimitKbps: 0
  });
  assert.equal(calls.at(-1).options.resume, true);
  assert.equal(
    Object.prototype.hasOwnProperty.call(calls.at(-1).options, "rateLimitKbps"),
    false
  );

  await request(ports.multiPort, token, "/node/files/download", {
    id,
    remotePath: "/srv/source.bin",
    localPath: "/tmp/source.bin",
    resume: true,
    rateLimitKbps: 512
  });
  assert.equal(calls.at(-1).type, "download");
  assert.equal(calls.at(-1).options.resume, true);
  assert.equal(calls.at(-1).options.rateLimitKbps, 512);

  await request(ports.multiPort, token, "/node/files/download", {
    id,
    remotePath: "/srv/source.bin",
    localPath: "/tmp/source.bin"
  });
  assert.equal(calls.at(-1).options.resume, false);
  assert.equal(
    Object.prototype.hasOwnProperty.call(calls.at(-1).options, "rateLimitKbps"),
    false
  );

  const proxied = await request(ports.multiPort, token, "/node/files/downloadUrl", {
    id,
    url: "https://example.com/file.bin",
    directory: "/srv",
    fileName: "file.bin",
    proxy: " socks5h://127.0.0.1:1080 "
  });
  assert.equal(proxied.code, 200);
  assert.equal(proxied.data.ok, true);
  assert.equal(calls.at(-1).type, "downloadUrl");
  assert.equal(calls.at(-1).options.proxy, "socks5h://127.0.0.1:1080");
  assert.equal(proxied.data.proxy, "socks5h://127.0.0.1:1080");

  const directUrl = await request(
    ports.multiPort,
    token,
    "/node/files/downloadUrl",
    {
      id,
      url: "https://example.com/direct.bin",
      directory: "/srv",
      fileName: "direct.bin"
    }
  );
  assert.equal(directUrl.code, 200);
  assert.equal(calls.at(-1).type, "downloadUrl");
  assert.equal(
    Object.prototype.hasOwnProperty.call(calls.at(-1).options, "proxy"),
    false
  );

  const callCountBeforeInvalid = calls.length;
  const invalidProxy = await request(
    ports.multiPort,
    token,
    "/node/files/downloadUrl",
    {
      id,
      url: "https://example.com/blocked.bin",
      directory: "/srv",
      fileName: "blocked.bin",
      proxy: "http://user:secret@proxy.example:8080"
    }
  );
  assert.equal(invalidProxy.code, 400);
  assert.match(invalidProxy.msg, /用户名或密码/);
  assert.equal(calls.length, callCountBeforeInvalid);
});
