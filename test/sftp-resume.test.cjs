const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { PassThrough } = require("node:stream");
const test = require("node:test");
const {
  createSshBackend,
  buildSftpArguments,
  formatSftpListOutput,
  normalizeDownloadProxy
} = require("../src/ssh-backend.cjs");

const SECRET = "super-secret-transfer-password";
const MACHINE = {
  id: "resume-machine-1",
  ip: "192.0.2.40",
  port: 22,
  userName: "ops",
  authType: "password",
  authValue: SECRET
};

function workspace(t, prefix = "orbitdesk-sftp-resume-") {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
}

function result(ok, stdout = "", stderr = "") {
  return {
    ok,
    exitCode: ok ? 0 : 1,
    signal: null,
    stdout,
    stderr,
    timedOut: false,
    durationMs: 3
  };
}

function decodeSftpToken(value) {
  let decoded = "";
  for (let index = 0; index < value.length; index += 1) {
    if (value[index] === "\\" && index + 1 < value.length) {
      index += 1;
      decoded += value[index];
    } else {
      decoded += value[index];
    }
  }
  return decoded;
}

function parseBatch(text) {
  const commands = [];
  for (const rawLine of text.replace(/\r/g, "").split("\n")) {
    const line = rawLine.trim();
    if (!line || line === "quit") continue;
    const tokens = [];
    const tokenPattern = /"((?:\\.|[^"])*)"/g;
    let tokenMatch;
    while ((tokenMatch = tokenPattern.exec(line))) {
      tokens.push(decodeSftpToken(tokenMatch[1]));
    }
    const prefix = line.slice(0, line.indexOf('"')).trim().split(/\s+/);
    commands.push({
      verb: prefix[0],
      options: prefix.slice(1),
      tokens
    });
  }
  return commands;
}

function remoteFile(content, modified = "Dec 25 12:00") {
  const buffer = Buffer.isBuffer(content) ? content : Buffer.from(content);
  return {
    type: "file",
    content: buffer,
    modified
  };
}

function remoteSymlink(target, modified = "Dec 25 12:00") {
  return {
    type: "symlink",
    linkTarget: target,
    modified
  };
}

function createLocalSymlinkOrSkip(t, target, linkPath) {
  try {
    fs.symlinkSync(target, linkPath, "file");
    return true;
  } catch (error) {
    if (process.platform === "win32" &&
        (error?.code === "EPERM" || error?.code === "EACCES")) {
      t.skip("当前 Windows 环境不允许创建文件符号链接");
      return false;
    }
    throw error;
  }
}

function createSftpHarness(initialFiles = {}) {
  const remote = new Map([
    ["/", { type: "directory", modified: "Dec 25 12:00" }],
    ["/srv", { type: "directory", modified: "Dec 25 12:00" }]
  ]);
  const calls = [];
  const behavior = {
    transferFailure: null,
    renameFailures: 0,
    renameAlwaysFail: false,
    renameFalseSuccessError: false,
    renameError: "rename failed",
    lsRaw: null
  };

  const ensureParentDirectories = (filePath) => {
    let directory = path.posix.dirname(filePath);
    while (directory && directory !== "." && directory !== "/") {
      if (!remote.has(directory)) {
        remote.set(directory, { type: "directory", modified: "Dec 25 12:00" });
      }
      directory = path.posix.dirname(directory);
    }
    if (directory === "/" && !remote.has("/")) {
      remote.set("/", { type: "directory", modified: "Dec 25 12:00" });
    }
  };

  for (const [filePath, entry] of Object.entries(initialFiles)) {
    ensureParentDirectories(filePath);
    const normalized = entry?.type === "symlink"
      ? remoteSymlink(entry.linkTarget, entry.modified)
      : remoteFile(entry?.content ?? entry, entry?.modified);
    remote.set(filePath, normalized);
  }

  const listDirectory = (directory) => {
    if (behavior.lsRaw !== null) return result(true, behavior.lsRaw);
    const target = remote.get(directory);
    if (!target || target.type !== "directory") {
      return result(false, "", `Can't ls: "${directory}" not found`);
    }
    const lines = [
      "Connected to 192.0.2.40.",
      `sftp> ls -la "${directory}"`,
      "drwxr-xr-x    2 ops      ops          4096 Dec 25 12:00 .",
      "drwxr-xr-x    2 ops      ops          4096 Dec 25 12:00 .."
    ];
    for (const [entryPath, entry] of remote.entries()) {
      if (path.posix.dirname(entryPath) !== directory) continue;
      const name = path.posix.basename(entryPath);
      if (entry.type === "directory") {
        lines.push(`drwxr-xr-x    2 ops      ops          4096 ${entry.modified} ${name}`);
      } else if (entry.type === "symlink") {
        lines.push(
          `lrwxrwxrwx    1 ops      ops             ${Buffer.byteLength(entry.linkTarget)} ${entry.modified} ${name} -> ${entry.linkTarget}`
        );
      } else {
        lines.push(
          `-rw-r--r--    1 ops      ops             ${entry.content.length} ${entry.modified} ${name}`
        );
      }
    }
    lines.push("sftp> quit");
    return result(true, `${lines.join("\n")}\n`);
  };

  const consumeTransferFailure = (verb) => {
    const failure = behavior.transferFailure;
    if (!failure || failure.verb !== verb) return null;
    if (!failure.repeat) behavior.transferFailure = null;
    return failure;
  };

  const runCommand = (verb, command) => {
    if (verb === "ls") {
      return listDirectory(command.tokens[0] || ".");
    }
    if (verb === "rm") {
      const target = command.tokens[0];
      const entry = remote.get(target);
      if (!entry) return result(false, "", `rm: "${target}" not found`);
      remote.delete(target);
      return result(true, `Removing ${target}\n`);
    }
    if (verb === "rename") {
      const [from, to] = command.tokens;
      if (behavior.renameFalseSuccessError) {
        return result(true, "", behavior.renameError);
      }
      if (behavior.renameAlwaysFail || behavior.renameFailures > 0) {
        if (behavior.renameFailures > 0) behavior.renameFailures -= 1;
        return result(false, "", behavior.renameError);
      }
      if (!remote.has(from)) return result(false, "", `rename: "${from}" not found`);
      if (remote.has(to)) return result(false, "", `rename: "${to}" already exists`);
      remote.set(to, remote.get(from));
      remote.delete(from);
      return result(true, `Renamed ${from} to ${to}\n`);
    }
    if (verb === "put" || verb === "reput") {
      const [localPath, remotePath] = command.tokens;
      if (!fs.existsSync(localPath)) {
        return result(false, "", `local file not found: ${localPath}`);
      }
      const existing = remote.get(remotePath);
      if (verb === "reput" && (!existing || existing.type !== "file")) {
        return result(false, "", `reput: "${remotePath}" is not a regular file`);
      }
      const localContent = fs.readFileSync(localPath);
      const baseContent = verb === "reput" ? existing.content : Buffer.alloc(0);
      const remaining = localContent.subarray(baseContent.length);
      const failure = consumeTransferFailure(verb);
      const written = failure
        ? Math.max(0, Math.min(
          remaining.length,
          Number.isInteger(failure.afterBytes) ? failure.afterBytes : 0
        ))
        : remaining.length;
      const content = Buffer.concat([baseContent, remaining.subarray(0, written)]);
      ensureParentDirectories(remotePath);
      remote.set(remotePath, {
        type: "file",
        content,
        modified: existing?.modified || "Dec 25 12:00"
      });
      return failure
        ? result(false, "", failure.error || `${verb} interrupted`)
        : result(true, `Uploading ${localPath} to ${remotePath}\n`);
    }
    if (verb === "get" || verb === "reget") {
      const [remotePath, localPath] = command.tokens;
      const entry = remote.get(remotePath);
      if (!entry || entry.type !== "file") {
        return result(false, "", `get: "${remotePath}" is not a regular file`);
      }
      let baseContent = Buffer.alloc(0);
      if (verb === "reget") {
        if (!fs.existsSync(localPath)) {
          return result(false, "", `reget: "${localPath}" not found`);
        }
        baseContent = fs.readFileSync(localPath);
      }
      const remaining = entry.content.subarray(baseContent.length);
      const failure = consumeTransferFailure(verb);
      const written = failure
        ? Math.max(0, Math.min(
          remaining.length,
          Number.isInteger(failure.afterBytes) ? failure.afterBytes : 0
        ))
        : remaining.length;
      fs.writeFileSync(
        localPath,
        Buffer.concat([baseContent, remaining.subarray(0, written)])
      );
      return failure
        ? result(false, "", failure.error || `${verb} interrupted`)
        : result(true, `Fetching ${remotePath} to ${localPath}\n`);
    }
    return result(false, "", `unsupported command: ${verb}`);
  };

  const runner = (command, args) => {
    assert.equal(command, "/usr/bin/sftp");
    const batchFile = args[args.indexOf("-b") + 1];
    const batch = fs.readFileSync(batchFile, "utf8");
    const commands = parseBatch(batch);
    const rateIndex = args.indexOf("-l");
    calls.push({
      args: [...args],
      batch,
      commands,
      rateLimitKbps: rateIndex >= 0 ? Number(args[rateIndex + 1]) : null
    });
    let commandResult = result(true);
    for (const sftpCommand of commands) {
      commandResult = runCommand(sftpCommand.verb, sftpCommand);
      if (!commandResult.ok) return Promise.resolve(commandResult);
    }
    return Promise.resolve(commandResult);
  };

  return {
    behavior,
    calls,
    remote,
    runner,
    setFile(filePath, content, modified) {
      ensureParentDirectories(filePath);
      remote.set(filePath, remoteFile(content, modified));
    },
    setSymlink(filePath, target) {
      ensureParentDirectories(filePath);
      remote.set(filePath, remoteSymlink(target));
    }
  };
}

function createBackendForHarness(root, harness) {
  return createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: { commandRunner: harness.runner }
  });
}

test("SFTP rate limit is range checked and forwarded on batch and helper paths", async (t) => {
  const machine = MACHINE;
  const plain = buildSftpArguments(
    machine,
    "/tmp/known_hosts",
    "/tmp/batch",
    {}
  ).args;
  assert.equal(plain.includes("-l"), false);

  for (const rateLimitKbps of [1, 2048, 1_000_000]) {
    const args = buildSftpArguments(
      machine,
      "/tmp/known_hosts",
      "/tmp/batch",
      { rateLimitKbps }
    ).args;
    const index = args.indexOf("-l");
    assert.ok(index >= 0);
    assert.equal(args[index + 1], String(rateLimitKbps));
    assert.ok(index < args.indexOf("ops@192.0.2.40"));
  }
  for (const invalid of [0, 1_000_001, 1.5, "128", Number.NaN, null, true]) {
    assert.throws(
      () => buildSftpArguments(
        machine,
        "/tmp/known_hosts",
        "/tmp/batch",
        { rateLimitKbps: invalid }
      ),
      { code: "INVALID_ARGUMENT" }
    );
  }

  const root = workspace(t);
  const harness = createSftpHarness({
    "/srv/rate.bin": remoteFile("rate-test")
  });
  const backend = createBackendForHarness(root, harness);
  const target = path.join(root, "rate.bin");
  const downloaded = await backend.downloadFile(
    machine,
    "/srv/rate.bin",
    target,
    { rateLimitKbps: 321 }
  );
  assert.equal(downloaded.ok, true);
  assert.ok(harness.calls.length > 0);
  assert.ok(harness.calls.every((call) => call.rateLimitKbps === 321));
  assert.equal(fs.readFileSync(target, "utf8"), "rate-test");

  await assert.rejects(
    () => backend.downloadFile(machine, "/srv/rate.bin", target, {
      resume: "yes"
    }),
    { code: "INVALID_ARGUMENT" }
  );
  await assert.rejects(
    () => backend.uploadFile(machine, target, "/srv/rate.bin", {
      rateLimitKbps: 0
    }),
    { code: "INVALID_ARGUMENT" }
  );

  if (process.platform !== "darwin") return;
  let captured = null;
  const helperBackend = createSshBackend({
    knownHostsFile: path.join(root, "helper_known_hosts"),
    runtime: {
      spawn(command, args) {
        captured = { command, args };
        const child = new EventEmitter();
        child.stdin = new PassThrough();
        child.stdout = new PassThrough();
        child.stderr = new PassThrough();
        child.pid = 424242;
        child.kill = () => true;
        setImmediate(() => {
          child.stdout.write("sftp> pwd\n");
          child.emit("close", 0, null);
        });
        return child;
      }
    }
  });
  const listed = await helperBackend.listDirectory(machine, "/srv", {
    rateLimitKbps: 456
  });
  assert.equal(listed.ok, true);
  assert.equal(captured.command, "/usr/bin/python3");
  const rateIndex = captured.args.indexOf("-l");
  assert.ok(rateIndex > 0);
  assert.equal(captured.args[rateIndex + 1], "456");
});

test("safe SFTP batches quote reget, reput, rename and rm paths", () => {
  const backend = createSshBackend({
    knownHostsFile: "/tmp/unused-known-hosts"
  });
  const batch = backend.buildSafeSftpBatch([
    {
      verb: "reput",
      localPath: "/tmp/upload file.bin",
      remotePath: "/srv/.upload file.orbitdesk-0123456789abcdef.part"
    },
    {
      verb: "reget",
      remotePath: '/srv/report "Q1".bin',
      localPath: '/tmp/report "Q1".bin'
    },
    {
      verb: "rename",
      from: "/srv/.upload file.orbitdesk-0123456789abcdef.part",
      to: "/srv/upload file.bin"
    },
    {
      verb: "rm",
      path: "/srv/old target"
    }
  ]);
  assert.equal(batch, [
    'reput "/tmp/upload file.bin" "/srv/.upload file.orbitdesk-0123456789abcdef.part"',
    'reget "/srv/report \\"Q1\\".bin" "/tmp/report \\"Q1\\".bin"',
    'rename "/srv/.upload file.orbitdesk-0123456789abcdef.part" "/srv/upload file.bin"',
    'rm "/srv/old target"',
    "quit",
    ""
  ].join("\n"));
  assert.throws(
    () => backend.buildSafeSftpBatch([{
      verb: "reput",
      localPath: "/tmp/input",
      remotePath: "-oProxyCommand=bad"
    }]),
    { code: "INVALID_ARGUMENT" }
  );
  assert.throws(
    () => backend.buildSafeSftpBatch([{
      verb: "reget",
      remotePath: "/srv/input\nrm /tmp/x",
      localPath: "/tmp/output"
    }]),
    { code: "INVALID_ARGUMENT" }
  );
});

test("SFTP listing parses GNU, BSD and OpenSSH date and symlink forms", () => {
  const entries = formatSftpListOutput([
    "sftp> ls -la /srv",
    "-rw-r--r--    1 ops      staff        123 Dec 25  2025 /srv/bsd.bin",
    "-rw-r--r--    ? ops      ops           45 Dec 25 12:00 /srv/openssh.bin",
    "lrwxrwxrwx    1 ops      ops            7 Dec 25 12:00 /srv/current -> release",
    "-rw-r--r--    1 ops      ops            9 2026-01-02 03:04 /srv/normalized.iso",
    "sftp> quit"
  ].join("\n"));
  assert.deepEqual(
    entries.map((entry) => [entry.name, entry.type, entry.size, entry.modified]),
    [
      ["bsd.bin", "file", 123, "Dec 25  2025"],
      ["openssh.bin", "file", 45, "Dec 25 12:00"],
      ["current", "symlink", 7, "Dec 25 12:00"],
      ["normalized.iso", "file", 9, "2026-01-02 03:04"]
    ]
  );
});

test("resumable upload handles fresh, partial, complete and oversized parts", async (t) => {
  const root = workspace(t);
  const localPath = path.join(root, "upload.bin");
  fs.writeFileSync(localPath, "0123456789");
  const harness = createSftpHarness();
  const backend = createBackendForHarness(root, harness);
  const remotePath = "/srv/upload.bin";

  const first = await backend.uploadFile(
    MACHINE,
    localPath,
    remotePath,
    { resume: true, rateLimitKbps: 200 }
  );
  assert.equal(first.ok, true, JSON.stringify(first));
  assert.equal(first.bytes, 10);
  assert.equal(first.resumedFrom, undefined);
  assert.equal(harness.remote.get(remotePath).content.toString(), "0123456789");
  assert.equal(harness.calls.every((call) => call.rateLimitKbps === 200), true);
  assert.deepEqual(
    harness.calls.flatMap((call) => call.commands.map((item) => item.verb)),
    ["ls", "put", "ls", "rename"]
  );
  const putCommand = harness.calls
    .flatMap((call) => call.commands)
    .find((item) => item.verb === "put");
  const partPath = putCommand.tokens[1];
  assert.match(
    partPath,
    /^\/srv\/\.upload\.bin\.orbitdesk-[0-9a-f]{16}\.part$/
  );

  let phaseStart = harness.calls.length;
  harness.setFile(partPath, "0123");
  const resumed = await backend.uploadFile(
    MACHINE,
    localPath,
    remotePath,
    { resume: true }
  );
  assert.equal(resumed.ok, true);
  assert.equal(resumed.resumedFrom, 4);
  assert.equal(resumed.bytes, 10);
  assert.equal(harness.remote.get(remotePath).content.toString(), "0123456789");
  let phaseCalls = harness.calls.slice(phaseStart);
  assert.deepEqual(
    phaseCalls.flatMap((call) => call.commands.map((item) => item.verb)),
    ["ls", "reput", "ls", "rename", "rename", "rename", "rm"]
  );
  assert.equal(
    phaseCalls
      .flatMap((call) => call.commands)
      .filter((item) => item.verb === "put" || item.verb === "reput")
      .map((item) => item.verb)[0],
    "reput"
  );

  phaseStart = harness.calls.length;
  harness.setFile(partPath, "0123456789");
  const completed = await backend.uploadFile(
    MACHINE,
    localPath,
    remotePath,
    { resume: true }
  );
  assert.equal(completed.ok, true);
  assert.equal(completed.resumedFrom, 10);
  assert.equal(completed.bytes, 10);
  phaseCalls = harness.calls.slice(phaseStart);
  assert.deepEqual(
    phaseCalls.flatMap((call) => call.commands.map((item) => item.verb)),
    ["ls", "ls", "rename", "rename", "rename", "rm"]
  );

  phaseStart = harness.calls.length;
  harness.setFile(partPath, "0123456789EXTRA");
  const oversized = await backend.uploadFile(
    MACHINE,
    localPath,
    remotePath,
    { resume: true }
  );
  assert.equal(oversized.ok, true);
  assert.equal(oversized.resumedFrom, undefined);
  assert.equal(oversized.bytes, 10);
  assert.equal(harness.remote.get(remotePath).content.toString(), "0123456789");
  phaseCalls = harness.calls.slice(phaseStart);
  assert.deepEqual(
    phaseCalls.flatMap((call) => call.commands.map((item) => item.verb)),
    ["ls", "rm", "put", "ls", "rename", "rename", "rename", "rm"]
  );
});

test("resumable upload preserves partials and reports safe rename errors", async (t) => {
  const root = workspace(t);
  const localPath = path.join(root, "upload-fail.bin");
  fs.writeFileSync(localPath, "abcdefgh");
  const harness = createSftpHarness();
  const backend = createBackendForHarness(root, harness);
  const remotePath = "/srv/upload-fail.bin";
  harness.behavior.transferFailure = {
    verb: "put",
    afterBytes: 3,
    error: `put failed with ${SECRET}`
  };

  const failed = await backend.uploadFile(
    MACHINE,
    localPath,
    remotePath,
    { resume: true }
  );
  assert.equal(failed.ok, false);
  assert.equal(failed.resumable, true, JSON.stringify(failed));
  assert.equal(failed.partialBytes, 3);
  assert.equal(failed.totalBytes, 8);
  assert.equal(failed.bytes, 3);
  assert.match(failed.error, /put failed/);
  assert.equal(failed.error.includes(SECRET), false);
  const putCommand = harness.calls
    .flatMap((call) => call.commands)
    .find((item) => item.verb === "put");
  const partPath = putCommand.tokens[1];
  assert.equal(harness.remote.get(partPath).content.toString(), "abc");
  assert.equal(harness.remote.has(remotePath), false);

  const retried = await backend.uploadFile(
    MACHINE,
    localPath,
    remotePath,
    { resume: true }
  );
  assert.equal(retried.ok, true);
  assert.equal(retried.resumedFrom, 3);
  assert.equal(harness.remote.get(remotePath).content.toString(), "abcdefgh");

  const localRenameFailure = path.join(root, "upload-rename-fail.bin");
  fs.writeFileSync(localRenameFailure, "1234");
  harness.behavior.transferFailure = {
    verb: "put",
    afterBytes: 4,
    error: "complete part but report failure"
  };
  const firstAttempt = await backend.uploadFile(
    MACHINE,
    localRenameFailure,
    "/srv/rename-fail.bin",
    { resume: true }
  );
  assert.equal(firstAttempt.ok, false);
  assert.equal(firstAttempt.partialBytes, 4);
  assert.equal(firstAttempt.resumable, false);
  const renamePart = harness.calls.at(-2).commands[0].tokens[1];
  assert.equal(harness.remote.get(renamePart).content.toString(), "1234");
  harness.setFile("/srv/rename-fail.bin", "old");
  harness.behavior.renameFailures = 2;
  harness.behavior.renameError = `rename denied for ${SECRET}`;
  const renameFailed = await backend.uploadFile(
    MACHINE,
    localRenameFailure,
    "/srv/rename-fail.bin",
    { resume: true }
  );
  assert.equal(renameFailed.ok, false);
  assert.match(renameFailed.error, /重命名远程临时分片失败/);
  assert.match(renameFailed.error, /备份现有目标失败/);
  assert.equal(renameFailed.error.includes(SECRET), false);
  assert.equal(harness.remote.get(renamePart).content.toString(), "1234");
  assert.equal(harness.remote.get("/srv/rename-fail.bin").content.toString(), "old");

  harness.setFile("/srv/rename-fail.bin", "old");
  harness.behavior.renameFailures = 0;
  harness.behavior.renameFalseSuccessError = true;
  harness.behavior.renameError = 'rename "/srv/part" "/srv/target": Failure';
  const outputReportedFailure = await backend.uploadFile(
    MACHINE,
    localRenameFailure,
    "/srv/rename-fail.bin",
    { resume: true }
  );
  assert.equal(outputReportedFailure.ok, false);
  assert.match(outputReportedFailure.error, /Failure/);
  assert.equal(harness.remote.get(renamePart).content.toString(), "1234");
});

test("resumable upload replaces a remote symlink part without touching its target", async (t) => {
  const root = workspace(t);
  const localPath = path.join(root, "upload-link.bin");
  fs.writeFileSync(localPath, "fresh-data");
  const harness = createSftpHarness();
  const backend = createBackendForHarness(root, harness);
  harness.behavior.transferFailure = {
    verb: "put",
    afterBytes: 1,
    error: "capture part path"
  };
  await backend.uploadFile(MACHINE, localPath, "/srv/link.bin", { resume: true });
  const partPath = harness.calls
    .flatMap((call) => call.commands)
    .find((item) => item.verb === "put")
    .tokens[1];
  harness.remote.set("/srv/victim.bin", remoteFile("victim"));
  harness.setSymlink(partPath, "/srv/victim.bin");
  const phaseStart = harness.calls.length;

  const uploaded = await backend.uploadFile(
    MACHINE,
    localPath,
    "/srv/link.bin",
    { resume: true }
  );
  assert.equal(uploaded.ok, true, JSON.stringify(uploaded));
  assert.equal(harness.remote.get("/srv/victim.bin").content.toString(), "victim");
  assert.equal(harness.remote.get("/srv/link.bin").content.toString(), "fresh-data");
  assert.deepEqual(
    harness.calls
      .slice(phaseStart)
      .flatMap((call) => call.commands.map((item) => item.verb)),
    ["ls", "rm", "put", "ls", "rename"]
  );
});

test("resumable download handles fresh, partial, mismatched and complete parts", async (t) => {
  const root = workspace(t);
  const target = path.join(root, "downloads", "report.bin");
  const partPath = path.join(root, "downloads", ".report.bin.orbitdesk-part");
  const metadataPath = `${partPath}.json`;
  const harness = createSftpHarness({
    "/srv/report.bin": remoteFile("abcdefghij", "Dec 25 12:00")
  });
  const backend = createBackendForHarness(root, harness);

  const first = await backend.downloadFile(
    MACHINE,
    "/srv/report.bin",
    target,
    { resume: true, rateLimitKbps: 77 }
  );
  assert.equal(first.ok, true);
  assert.equal(first.bytes, 10);
  assert.equal(first.resumedFrom, undefined);
  assert.equal(fs.readFileSync(target, "utf8"), "abcdefghij");
  assert.equal(fs.existsSync(partPath), false);
  assert.equal(fs.existsSync(metadataPath), false);
  assert.equal(harness.calls.every((call) => call.rateLimitKbps === 77), true);
  assert.deepEqual(
    harness.calls.flatMap((call) => call.commands.map((item) => item.verb)),
    ["ls", "get"]
  );

  let phaseStart = harness.calls.length;
  fs.writeFileSync(target, "old-target");
  fs.writeFileSync(partPath, "abcd");
  fs.writeFileSync(metadataPath, JSON.stringify({
    remotePath: "/srv/report.bin",
    size: 10,
    modified: "Dec 25 12:00"
  }));
  const resumed = await backend.downloadFile(
    MACHINE,
    "/srv/report.bin",
    target,
    { resume: true }
  );
  assert.equal(resumed.ok, true);
  assert.equal(resumed.resumedFrom, 4, JSON.stringify(resumed));
  assert.equal(resumed.bytes, 10);
  assert.equal(fs.readFileSync(target, "utf8"), "abcdefghij");
  assert.equal(fs.existsSync(partPath), false);
  assert.equal(fs.existsSync(metadataPath), false);
  assert.deepEqual(
    harness.calls
      .slice(phaseStart)
      .flatMap((call) => call.commands.map((item) => item.verb)),
    ["ls", "reget"]
  );

  phaseStart = harness.calls.length;
  fs.writeFileSync(target, "stale-target");
  fs.writeFileSync(partPath, "0123456789");
  fs.writeFileSync(metadataPath, JSON.stringify({
    remotePath: "/srv/report.bin",
    size: 10,
    modified: "Dec 24 12:00"
  }));
  const mismatched = await backend.downloadFile(
    MACHINE,
    "/srv/report.bin",
    target,
    { resume: true }
  );
  assert.equal(mismatched.ok, true);
  assert.equal(mismatched.resumedFrom, undefined);
  assert.equal(fs.readFileSync(target, "utf8"), "abcdefghij");
  assert.deepEqual(
    harness.calls
      .slice(phaseStart)
      .flatMap((call) => call.commands.map((item) => item.verb)),
    ["ls", "get"]
  );

  phaseStart = harness.calls.length;
  fs.writeFileSync(target, "old-target");
  fs.writeFileSync(partPath, "abcdefghij");
  fs.writeFileSync(metadataPath, JSON.stringify({
    remotePath: "/srv/report.bin",
    size: 10,
    modified: "Dec 25 12:00"
  }));
  const completed = await backend.downloadFile(
    MACHINE,
    "/srv/report.bin",
    target,
    { resume: true }
  );
  assert.equal(completed.ok, true);
  assert.equal(completed.resumedFrom, 10);
  assert.equal(completed.bytes, 10);
  assert.equal(fs.readFileSync(target, "utf8"), "abcdefghij");
  assert.equal(fs.existsSync(metadataPath), false);
  assert.deepEqual(
    harness.calls
      .slice(phaseStart)
      .flatMap((call) => call.commands.map((item) => item.verb)),
    ["ls"]
  );
});

test("resumable download falls back safely and preserves failed partial metadata", async (t) => {
  const root = workspace(t);
  const fallbackTarget = path.join(root, "fallback.bin");
  const fallbackHarness = createSftpHarness({
    "/srv/fallback.bin": remoteFile("fallback-content")
  });
  fallbackHarness.behavior.lsRaw = "unparseable remote listing";
  const fallbackBackend = createBackendForHarness(root, fallbackHarness);
  const fallback = await fallbackBackend.downloadFile(
    MACHINE,
    "/srv/fallback.bin",
    fallbackTarget,
    { resume: true, rateLimitKbps: 55 }
  );
  assert.equal(fallback.ok, true);
  assert.equal(fallback.bytes, Buffer.byteLength("fallback-content"));
  assert.equal(fs.readFileSync(fallbackTarget, "utf8"), "fallback-content");
  assert.deepEqual(
    fallbackHarness.calls.flatMap((call) => call.commands.map((item) => item.verb)),
    ["ls", "get"]
  );
  assert.equal(
    fallbackHarness.calls.every((call) => call.rateLimitKbps === 55),
    true
  );
  assert.equal(fs.existsSync(path.join(root, ".fallback.bin.orbitdesk-part")), false);

  const failedTarget = path.join(root, "failed.bin");
  const partPath = path.join(root, ".failed.bin.orbitdesk-part");
  const metadataPath = `${partPath}.json`;
  const failedHarness = createSftpHarness({
    "/srv/failed.bin": remoteFile("abcdefghij", "Dec 25 12:00")
  });
  failedHarness.behavior.transferFailure = {
    verb: "get",
    afterBytes: 4,
    error: `download interrupted with ${SECRET}`
  };
  const failedBackend = createBackendForHarness(root, failedHarness);
  const failed = await failedBackend.downloadFile(
    MACHINE,
    "/srv/failed.bin",
    failedTarget,
    { resume: true }
  );
  assert.equal(failed.ok, false);
  assert.equal(failed.resumable, true, JSON.stringify(failed));
  assert.equal(failed.partialBytes, 4);
  assert.equal(failed.totalBytes, 10);
  assert.equal(failed.bytes, 4);
  assert.match(failed.error, /download interrupted/);
  assert.equal(failed.error.includes(SECRET), false);
  assert.equal(fs.existsSync(failedTarget), false);
  assert.equal(fs.readFileSync(partPath, "utf8"), "abcd");
  assert.deepEqual(JSON.parse(fs.readFileSync(metadataPath, "utf8")), {
    remotePath: "/srv/failed.bin",
    size: 10,
    modified: "Dec 25 12:00"
  });
  if (process.platform !== "win32") {
    assert.equal(fs.statSync(metadataPath).mode & 0o777, 0o600);
  }
});

test("resumable download rejects symlink artifacts and preserves files on rename failure", async (t) => {
  const root = workspace(t);
  const target = path.join(root, "safe.bin");
  const partPath = path.join(root, ".safe.bin.orbitdesk-part");
  const metadataPath = `${partPath}.json`;
  const victim = path.join(root, "victim.txt");
  fs.writeFileSync(victim, "do-not-touch");
  const harness = createSftpHarness({
    "/srv/safe.bin": remoteFile("safe-data", "Dec 25 12:00")
  });
  const backend = createBackendForHarness(root, harness);

  if (!createLocalSymlinkOrSkip(t, victim, partPath)) return;
  const partLinkResult = await backend.downloadFile(
    MACHINE,
    "/srv/safe.bin",
    target,
    { resume: true }
  );
  assert.equal(partLinkResult.ok, false, JSON.stringify(partLinkResult));
  assert.match(partLinkResult.error, /符号链接/);
  assert.equal(fs.readFileSync(victim, "utf8"), "do-not-touch");
  assert.equal(fs.lstatSync(partPath).isSymbolicLink(), true);
  assert.equal(
    harness.calls.some((call) =>
      call.commands.some((command) =>
        command.verb === "get" || command.verb === "reget")),
    false
  );

  fs.unlinkSync(partPath);
  const secondVictim = path.join(root, "victim-meta.txt");
  fs.writeFileSync(secondVictim, "metadata-victim");
  if (!createLocalSymlinkOrSkip(t, secondVictim, metadataPath)) return;
  const metaLinkResult = await backend.downloadFile(
    MACHINE,
    "/srv/safe.bin",
    target,
    { resume: true }
  );
  assert.equal(metaLinkResult.ok, false);
  assert.match(metaLinkResult.error, /符号链接/);
  assert.equal(fs.readFileSync(secondVictim, "utf8"), "metadata-victim");
  assert.equal(fs.lstatSync(metadataPath).isSymbolicLink(), true);
  fs.unlinkSync(metadataPath);

  const finalTarget = path.join(root, "directory-failure.bin");
  const finalPart = path.join(root, ".directory-failure.bin.orbitdesk-part");
  const finalMeta = `${finalPart}.json`;
  fs.mkdirSync(finalTarget);
  fs.writeFileSync(path.join(finalTarget, "keep.txt"), "still-here");
  const finalResult = await backend.downloadFile(
    MACHINE,
    "/srv/safe.bin",
    finalTarget,
    { resume: true }
  );
  assert.equal(finalResult.ok, false);
  assert.match(finalResult.error, /完成下载失败/);
  assert.equal(finalResult.bytes, Buffer.byteLength("safe-data"));
  assert.equal(fs.readFileSync(finalPart, "utf8"), "safe-data");
  assert.equal(fs.existsSync(finalMeta), true);
  assert.equal(fs.readFileSync(path.join(finalTarget, "keep.txt"), "utf8"), "still-here");
});

test("URL download proxies are strictly normalized and applied to curl safely", async (t) => {
  assert.equal(normalizeDownloadProxy(undefined), "");
  assert.equal(normalizeDownloadProxy(null), "");
  assert.equal(normalizeDownloadProxy("   "), "");
  assert.equal(
    normalizeDownloadProxy(" HTTP://127.0.0.1:8080 "),
    "http://127.0.0.1:8080"
  );
  assert.equal(
    normalizeDownloadProxy("https://Proxy.Example:8443/"),
    "https://proxy.example:8443"
  );
  assert.equal(
    normalizeDownloadProxy("SOCKS5://127.0.0.1:1080"),
    "socks5://127.0.0.1:1080"
  );
  assert.equal(
    normalizeDownloadProxy("socks5h://[::1]:1080"),
    "socks5h://[::1]:1080"
  );
  for (const invalid of [
    "http://user:secret@proxy.example:8080",
    "socks5://user@proxy.example:1080",
    "file:///etc/passwd",
    "ftp://proxy.example:21",
    "http://proxy.example:8080/path",
    "http://proxy.example:8080?key=value",
    "http://proxy.example:8080#fragment",
    "http://proxy.example:8080\n",
    "http://proxy.example:8080\u0000",
    "http://proxy.example:99999",
    "http://:8080",
    "http://",
    `http://${"a".repeat(510)}.example`,
    123
  ]) {
    assert.throws(
      () => normalizeDownloadProxy(invalid),
      { code: "INVALID_ARGUMENT" },
      String(invalid)
    );
  }

  const root = workspace(t);
  const commands = [];
  const backend = createSshBackend({
    knownHostsFile: path.join(root, "known_hosts"),
    runtime: {
      commandRunner(_command, args) {
        commands.push(String(args.at(-1) || ""));
        return Promise.resolve({
          ok: true,
          exitCode: 0,
          signal: null,
          stdout: "__OD_DOWNLOAD_BYTES__=32\n",
          stderr: "",
          timedOut: false,
          durationMs: 2
        });
      }
    }
  });
  const proxied = await backend.downloadUrlToRemote(
    MACHINE,
    "https://example.com/archive.bin",
    "/srv/downloads",
    "archive.bin",
    { proxy: " socks5h://127.0.0.1:1080 ", maxBytes: 2 * 1024 * 1024 }
  );
  assert.equal(proxied.ok, true);
  assert.equal(proxied.proxy, "socks5h://127.0.0.1:1080");
  assert.match(
    commands[0],
    /--proxy 'socks5h:\/\/127\.0\.0\.1:1080' --noproxy ''/
  );
  assert.match(commands[0], /--max-filesize 2097152/);
  assert.match(commands[0], /-- 'https:\/\/example\.com\/archive\.bin'/);

  const direct = await backend.downloadUrlToRemote(
    MACHINE,
    "https://example.com/archive.bin",
    "/srv/downloads",
    "direct.bin"
  );
  assert.equal(direct.ok, true);
  assert.equal(direct.proxy, "");
  assert.equal(commands[1].includes("--proxy"), false);
  await assert.rejects(
    () => backend.downloadUrlToRemote(
      MACHINE,
      "https://example.com/archive.bin",
      "/srv/downloads",
      "",
      { proxy: "http://user:secret@proxy.example:8080" }
    ),
    { code: "INVALID_ARGUMENT" }
  );
  assert.equal(commands.length, 2);
});

test("failed partial cleanup primitives reject unsafe paths and symlinks", async (t) => {
  const root = workspace(t);
  const partPath = path.join(root, ".report.bin.orbitdesk-part");
  const metadataPath = `${partPath}.json`;
  fs.writeFileSync(partPath, "partial-data");
  fs.writeFileSync(metadataPath, "{\"remotePath\":\"/srv/report.bin\"}");
  const harness = createSftpHarness({
    "/srv/.upload.bin.orbitdesk-0123456789abcdef.part": remoteFile("remote-part")
  });
  const backend = createBackendForHarness(root, harness);

  const localCleanup = backend.removeDownloadPartials(partPath, metadataPath);
  assert.equal(localCleanup.ok, true);
  assert.equal(localCleanup.removed, true);
  assert.equal(fs.existsSync(partPath), false);
  assert.equal(fs.existsSync(metadataPath), false);
  const localMissing = backend.removeDownloadPartials(partPath, metadataPath);
  assert.equal(localMissing.ok, true);
  assert.equal(localMissing.removed, false);
  assert.equal(localMissing.missing, true);

  const wrongLocal = path.join(root, "report.bin.orbitdesk-part");
  fs.writeFileSync(wrongLocal, "keep");
  fs.writeFileSync(`${wrongLocal}.json`, "{}");
  assert.equal(
    backend.removeDownloadPartials(wrongLocal, `${wrongLocal}.json`).ok,
    false
  );
  assert.equal(fs.existsSync(wrongLocal), true);
  assert.equal(fs.existsSync(`${wrongLocal}.json`), true);
  const mismatch = backend.removeDownloadPartials(
    path.join(root, ".other.orbitdesk-part"),
    path.join(root, "other.json")
  );
  assert.equal(mismatch.ok, false);

  const remotePart = "/srv/.upload.bin.orbitdesk-0123456789abcdef.part";
  const remoteCleanup = await backend.cleanupTransferPartial(MACHINE, {
    kind: "upload",
    partPath: remotePart
  });
  assert.equal(remoteCleanup.ok, true, JSON.stringify(remoteCleanup));
  assert.equal(remoteCleanup.removed, true);
  assert.equal(harness.remote.has(remotePart), false);
  const callsBeforeInvalid = harness.calls.length;
  for (const invalidRemote of [
    "/srv/upload.bin.orbitdesk-0123456789abcdef.part",
    "/srv/.upload.bin.orbitdesk-0123.part",
    "/srv/.upload.bin.orbitdesk-ABCDEF0123456789.part",
    "/srv/.upload.bin.orbitdesk-0123456789abcdef.part/"
  ]) {
    const invalid = await backend.removeUploadPartial(MACHINE, invalidRemote);
    assert.equal(invalid.ok, false, invalidRemote);
  }
  assert.equal(harness.calls.length, callsBeforeInvalid);

  const victim = path.join(root, "victim.txt");
  fs.writeFileSync(victim, "do-not-delete");
  const linkPart = path.join(root, ".linked.orbitdesk-part");
  const linkMeta = `${linkPart}.json`;
  fs.writeFileSync(linkMeta, "{}");
  if (!createLocalSymlinkOrSkip(t, victim, linkPart)) return;
  const linkResult = backend.removeDownloadPartials(linkPart, linkMeta);
  assert.equal(linkResult.ok, false);
  assert.match(linkResult.error, /非普通文件/);
  assert.equal(fs.readFileSync(victim, "utf8"), "do-not-delete");
  assert.equal(fs.existsSync(linkMeta), true);

  const remoteLink = "/srv/.linked.bin.orbitdesk-abcdef0123456789.part";
  harness.setFile("/srv/remote-victim.bin", "remote-victim");
  harness.setSymlink(remoteLink, "/srv/remote-victim.bin");
  const callsBeforeLink = harness.calls.length;
  const remoteLinkResult = await backend.removeUploadPartial(
    MACHINE,
    remoteLink
  );
  assert.equal(remoteLinkResult.ok, false);
  assert.match(remoteLinkResult.error, /符号链接/);
  assert.equal(
    harness.remote.get("/srv/remote-victim.bin").content.toString(),
    "remote-victim"
  );
  assert.equal(harness.remote.get(remoteLink).type, "symlink");
  assert.equal(
    harness.calls
      .slice(callsBeforeLink)
      .flatMap((call) => call.commands)
      .some((command) => command.verb === "rm"),
    false
  );
});
