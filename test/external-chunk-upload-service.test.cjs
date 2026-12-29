const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

function request(port, route, body, token) {
  return new Promise((resolve, reject) => {
    const payload = Buffer.from(JSON.stringify(body));
    const req = http.request({
      host: "127.0.0.1",
      port,
      path: route,
      method: "POST",
      headers: {
        Accept: "application/json",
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
        resolve({
          status: response.statusCode,
          body: parsed
        });
      });
    });
    req.on("error", reject);
    req.end(payload);
  });
}

function shellRunner(options = {}) {
  return async (_machine, command, commandOptions = {}) => {
    if (typeof options.beforeRun === "function") {
      await options.beforeRun(command, commandOptions);
    }
    const startedAt = Date.now();
    const result = spawnSync("/bin/sh", ["-c", command], {
      input: commandOptions.stdinText || "",
      encoding: "utf8",
      maxBuffer: 4 * 1024 * 1024,
      timeout: commandOptions.timeoutMs || 30_000
    });
    const timedOut = result.error?.code === "ETIMEDOUT";
    return {
      ok: !timedOut && result.status === 0,
      exitCode: result.status,
      signal: result.signal || null,
      stdout: result.stdout || "",
      stderr: result.stderr || result.error?.message || "",
      timedOut,
      durationMs: Date.now() - startedAt,
      error: result.error?.message || ""
    };
  };
}

async function createUploadService(context, options = {}) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-chunk-service-"));
  const remoteDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-chunk-remote-"));
  const previousDebug = process.env.ORBITDESK_DEBUG;
  process.env.ORBITDESK_DEBUG = "1";
  let service;
  try {
    service = createLocalService({
      dataDir: directory,
      externalUploadTtlMs: options.ttlMs || 30 * 60 * 1000,
      sshBackend: {
        runCommand: shellRunner(options)
      }
    });
  } finally {
    if (previousDebug === undefined) delete process.env.ORBITDESK_DEBUG;
    else process.env.ORBITDESK_DEBUG = previousDebug;
  }
  const ports = await service.start(0);
  context.after(async () => {
    await ports.close();
    fs.rmSync(directory, { recursive: true, force: true });
    fs.rmSync(remoteDirectory, { recursive: true, force: true });
  });
  const added = await request(ports.multiPort, "/node/add", {
    name: "Chunk Node",
    ip: "192.0.2.30",
    port: 22,
    userName: "root",
    authType: "password",
    authValue: "secret"
  }, ports.accessToken);
  assert.equal(added.body.code, 200);
  return {
    directory,
    remoteDirectory,
    machineId: added.body.data.id,
    port: ports.multiPort,
    token: ports.accessToken,
    ports
  };
}

function call(fixture, route, payload) {
  return request(
    fixture.port,
    `/node/files/uploadChunk/${route}`,
    {
      id: fixture.machineId,
      ...payload
    },
    fixture.token
  );
}

function sha256(buffer) {
  return crypto.createHash("sha256").update(buffer).digest("hex");
}

test("chunk routes upload resumably, verify hash, preserve mode and redact request logs", async (context) => {
  const fixture = await createUploadService(context);
  const target = path.join(fixture.remoteDirectory, "report final.bin");
  fs.writeFileSync(target, Buffer.from("original remote content"));
  fs.chmodSync(target, 0o640);
  const baselineMtime = 1_700_000_000;
  fs.utimesSync(target, baselineMtime, baselineMtime);

  const modified = Buffer.alloc(512 * 1024 + 317);
  for (let index = 0; index < modified.length; index += 1) {
    modified[index] = (index * 17) % 251;
  }
  const expectedSha256 = sha256(modified);
  const chunkSize = 512 * 1024;
  const began = await call(fixture, "begin", {
    remotePath: target,
    expectedSha256,
    totalBytes: modified.length,
    chunkSize,
    expectedRemoteMtime: baselineMtime
  });
  assert.equal(began.body.code, 200);
  assert.equal(began.body.data.ok, true);
  const uploadId = began.body.data.uploadId;
  assert.match(uploadId, /^up_[a-f0-9]{24}$/);
  assert.equal(began.body.data.uploadedBytes, 0);
  assert.equal(began.body.data.resumed, false);

  const tempEntries = fs.readdirSync(fixture.remoteDirectory)
    .filter((name) => name.startsWith(".orbitdesk-upload-"));
  assert.equal(tempEntries.length, 1);
  const tempPath = path.join(fixture.remoteDirectory, tempEntries[0]);
  assert.equal(fs.statSync(tempPath).mode & 0o777, 0o600);

  const first = await call(fixture, "chunk", {
    uploadId,
    offset: 0,
    contentBase64: modified.subarray(0, chunkSize).toString("base64")
  });
  assert.equal(first.body.code, 200);
  assert.equal(first.body.data.uploadedBytes, chunkSize);

  const resumed = await call(fixture, "begin", {
    remotePath: target,
    expectedSha256,
    totalBytes: modified.length,
    chunkSize,
    expectedRemoteMtime: baselineMtime,
    uploadId
  });
  assert.equal(resumed.body.code, 200);
  assert.equal(resumed.body.data.resumed, true);
  assert.equal(resumed.body.data.uploadedBytes, chunkSize);

  const second = await call(fixture, "chunk", {
    uploadId,
    offset: chunkSize,
    contentBase64: modified.subarray(chunkSize).toString("base64")
  });
  assert.equal(second.body.code, 200);
  assert.equal(second.body.data.uploadedBytes, modified.length);

  const status = await call(fixture, "status", { uploadId });
  assert.equal(status.body.code, 200);
  assert.equal(status.body.data.uploadedBytes, modified.length);
  assert.equal(status.body.data.resumable, true);

  const finished = await call(fixture, "finish", { uploadId });
  assert.equal(finished.body.code, 200);
  assert.equal(finished.body.data.ok, true);
  assert.equal(finished.body.data.bytes, modified.length);
  assert.equal(finished.body.data.sha256, expectedSha256);
  assert.deepEqual(fs.readFileSync(target), modified);
  assert.equal(fs.statSync(target).mode & 0o777, 0o640);
  assert.equal(fs.existsSync(tempPath), false);
  assert.equal(
    fs.readdirSync(fixture.remoteDirectory)
      .some((name) => name.startsWith(".orbitdesk-upload-")),
    false
  );

  const repeatedFinish = await call(fixture, "finish", { uploadId });
  assert.equal(repeatedFinish.body.data.ok, false);
  assert.equal(repeatedFinish.body.data.code, "UPLOAD_SESSION_LOST");

  const logPath = path.join(fixture.directory, "orbit-requests.log");
  const logs = fs.readFileSync(logPath, "utf8")
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  const chunkLogs = logs.filter((entry) =>
    entry.url === "/node/files/uploadChunk/chunk"
  );
  assert.equal(chunkLogs.length, 2);
  for (const entry of chunkLogs) {
    assert.match(entry.body.contentBase64, /^\[base64 \d+ chars\]$/);
  }
  assert.equal(
    logs.some((entry) =>
      entry.url === "/node/files/uploadChunk/chunk" &&
      entry.body.contentBase64.includes(modified.subarray(0, 64).toString("base64"))
    ),
    false
  );
});

test("chunk routes enforce limits, busy state, conflict detection, cancel and expiry", async (context) => {
  let delayChunk = false;
  const fixture = await createUploadService(context, {
    ttlMs: 300,
    beforeRun: async (_command, commandOptions) => {
      if (delayChunk && commandOptions.stdinText) {
        delayChunk = false;
        await new Promise((resolve) => setTimeout(resolve, 60));
      }
    }
  });
  const target = path.join(fixture.remoteDirectory, "guarded.bin");
  fs.writeFileSync(target, Buffer.from("guarded target"));
  fs.chmodSync(target, 0o644);
  const currentMtime = Math.floor(fs.statSync(target).mtimeMs / 1000);

  const oversized = await call(fixture, "begin", {
    remotePath: target,
    expectedSha256: "a".repeat(64),
    totalBytes: 64 * 1024 * 1024 + 1,
    chunkSize: 512 * 1024
  });
  assert.equal(oversized.body.code, 400);
  assert.equal(oversized.body.data.ok, false);
  assert.equal(oversized.body.data.code, "UPLOAD_SIZE_INVALID");
  const badChunkSize = await call(fixture, "begin", {
    remotePath: target,
    expectedSha256: "b".repeat(64),
    totalBytes: 10,
    chunkSize: 1000
  });
  assert.equal(badChunkSize.body.code, 400);
  assert.equal(badChunkSize.body.data.ok, false);
  assert.equal(badChunkSize.body.data.code, "UPLOAD_CHUNK_SIZE_INVALID");

  const payload = Buffer.from("concurrent chunk bytes");
  const uploadIdA = (await call(fixture, "begin", {
    remotePath: target,
    expectedSha256: sha256(payload),
    totalBytes: payload.length,
    chunkSize: 512 * 1024,
    expectedRemoteMtime: currentMtime
  })).body.data.uploadId;
  const wrongOffset = await call(fixture, "chunk", {
    uploadId: uploadIdA,
    offset: 4096,
    contentBase64: payload.toString("base64")
  });
  assert.equal(wrongOffset.body.code, 409);
  assert.equal(wrongOffset.body.data.ok, false);
  assert.equal(wrongOffset.body.data.code, "UPLOAD_OFFSET_MISMATCH");

  delayChunk = true;
  const [racingFirst, racingSecond] = await Promise.all([
    call(fixture, "chunk", {
      uploadId: uploadIdA,
      offset: 0,
      contentBase64: payload.toString("base64")
    }),
    call(fixture, "chunk", {
      uploadId: uploadIdA,
      offset: 0,
      contentBase64: payload.toString("base64")
    })
  ]);
  const raceCodes = [racingFirst.body.code, racingSecond.body.code];
  assert.equal(raceCodes.includes(409), true);
  assert.equal(raceCodes.filter((code) => code === 200).length, 1);
  const busyResponse = racingFirst.body.code === 409
    ? racingFirst
    : racingSecond;
  assert.equal(busyResponse.body.data.code, "UPLOAD_BUSY");
  const finished = await call(fixture, "finish", { uploadId: uploadIdA });
  assert.equal(finished.body.data.ok, true);
  assert.equal(fs.readFileSync(target, "utf8"), payload.toString());

  fs.writeFileSync(target, Buffer.from("remote changed outside"));
  const conflictPayload = Buffer.from("new local bytes");
  const conflictUpload = await call(fixture, "begin", {
    remotePath: target,
    expectedSha256: sha256(conflictPayload),
    totalBytes: conflictPayload.length,
    chunkSize: 512 * 1024
  });
  const conflictUploadId = conflictUpload.body.data.uploadId;
  await call(fixture, "chunk", {
    uploadId: conflictUploadId,
    offset: 0,
    contentBase64: conflictPayload.toString("base64")
  });
  fs.writeFileSync(target, Buffer.from("changed while uploading"));
  const conflictFinish = await call(fixture, "finish", {
    uploadId: conflictUploadId
  });
  assert.equal(conflictFinish.body.code, 409);
  assert.equal(conflictFinish.body.data.ok, false);
  assert.equal(conflictFinish.body.data.code, "REMOTE_FILE_CHANGED");
  assert.equal(fs.readFileSync(target, "utf8"), "changed while uploading");

  const cancelUploadId = (await call(fixture, "begin", {
    remotePath: target,
    expectedSha256: sha256(conflictPayload),
    totalBytes: conflictPayload.length,
    chunkSize: 512 * 1024
  })).body.data.uploadId;
  const canceled = await call(fixture, "cancel", {
    uploadId: cancelUploadId
  });
  assert.equal(canceled.body.data.ok, true);
  assert.equal(canceled.body.data.canceled, true);
  assert.equal(
    fs.readdirSync(fixture.remoteDirectory)
      .some((name) => name.startsWith(".orbitdesk-upload-")),
    false
  );

  const expiredUploadId = (await call(fixture, "begin", {
    remotePath: target,
    expectedSha256: sha256(conflictPayload),
    totalBytes: conflictPayload.length,
    chunkSize: 512 * 1024
  })).body.data.uploadId;
  await new Promise((resolve) => setTimeout(resolve, 360));
  const expired = await call(fixture, "status", {
    uploadId: expiredUploadId
  });
  assert.equal(expired.body.code, 410);
  assert.equal(expired.body.data.ok, false);
  assert.equal(expired.body.data.code, "UPLOAD_SESSION_LOST");
  assert.equal(
    fs.readdirSync(fixture.remoteDirectory)
      .some((name) => name.startsWith(".orbitdesk-upload-")),
    false
  );
});
