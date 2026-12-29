const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

async function request(port, token, route, body = {}, method = "POST") {
  const response = await fetch(`http://127.0.0.1:${port}${route}`, {
    method,
    headers: {
      "Content-Type": "application/json",
      "X-Orbit-Token": token
    },
    body: method === "GET" ? undefined : JSON.stringify(body)
  });
  return response.json();
}

function createSecretCodec() {
  return {
    encrypt(value) {
      return Buffer.from(`sealed:${value}`, "utf8").toString("base64");
    },
    decrypt(value) {
      return Buffer.from(String(value || ""), "base64")
        .toString("utf8")
        .replace(/^sealed:/, "");
    }
  };
}

async function addNode(port, token, overrides = {}) {
  const result = await request(port, token, "/node/add", {
    name: "Complete Ops Node",
    ip: "192.0.2.50",
    port: 22,
    userName: "ops",
    authType: "password",
    authValue: "ssh-login-secret",
    ...overrides
  });
  assert.equal(result.code, 200);
  return result.data;
}

test("file operations support recursive delete, chmod, and persistent recycle bin lifecycle", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-complete-files-"));
  const calls = [];
  let restoreConflict = false;
  const fakeSsh = {
    async deleteRemotePath(machine, remotePath, options = {}) {
      calls.push({ kind: "delete", remotePath, options });
      return {
        ok: true,
        path: remotePath,
        error: "",
        timedOut: false,
        durationMs: 2
      };
    },
    async chmodRemotePath(machine, remotePath, mode) {
      calls.push({ kind: "chmod", remotePath, mode });
      return {
        ok: true,
        path: remotePath,
        mode,
        error: "",
        timedOut: false,
        durationMs: 2
      };
    },
    async moveToTrash(machine, remotePath, trashId) {
      calls.push({ kind: "trash", remotePath, trashId });
      return {
        ok: true,
        path: remotePath,
        name: path.posix.basename(remotePath),
        trashId,
        error: "",
        timedOut: false,
        durationMs: 2
      };
    },
    async restoreFromTrash(machine, entry) {
      calls.push({ kind: "restore", entry });
      if (restoreConflict) {
        return {
          ok: false,
          targetExists: true,
          error: "OrbitDesk: target already exists"
        };
      }
      return {
        ok: true,
        originalPath: entry.originalPath,
        name: entry.name,
        trashId: entry.trashId,
        error: "",
        timedOut: false,
        durationMs: 2
      };
    },
    async purgeTrashEntry(machine, entry) {
      calls.push({ kind: "purge", entry });
      return { ok: true, trashId: entry.trashId, name: entry.name, error: "" };
    },
    async emptyTrash(machine, entries) {
      calls.push({ kind: "empty", entries });
      return { ok: true, count: entries.length, error: "" };
    }
  };
  const secretCodec = createSecretCodec();
  let service = createLocalService({
    dataDir,
    sshBackend: fakeSsh,
    secretCodec,
    knownHostsFile: path.join(dataDir, "known-hosts")
  });
  let ports = await service.start(0);
  const token = ports.accessToken;
  context.after(async () => {
    try {
      await ports.close();
    } catch {}
    fs.rmSync(dataDir, { recursive: true, force: true });
  });
  const node = await addNode(ports.multiPort, token);

  const recursiveDelete = await request(
    ports.multiPort,
    token,
    "/node/files/delete",
    { id: node.id, path: "/srv/old directory", recursive: true }
  );
  assert.equal(recursiveDelete.data.ok, true);
  assert.equal(calls.at(-1).kind, "delete");
  assert.equal(calls.at(-1).remotePath, "/srv/old directory");
  assert.deepEqual(calls.at(-1).options, { recursive: true });

  const rootDelete = await request(
    ports.multiPort,
    token,
    "/node/files/delete",
    { id: node.id, path: "/", recursive: true }
  );
  assert.equal(rootDelete.code, 400);

  const invalidMode = await request(
    ports.multiPort,
    token,
    "/node/files/chmod",
    { id: node.id, path: "/srv/app.conf", mode: "999" }
  );
  assert.equal(invalidMode.code, 400);
  const changedMode = await request(
    ports.multiPort,
    token,
    "/node/files/chmod",
    { id: node.id, path: "/srv/app.conf", mode: "640" }
  );
  assert.equal(changedMode.data.ok, true);
  assert.equal(changedMode.data.mode, "640");
  assert.equal(calls.at(-1).kind, "chmod");

  const trashed = await request(
    ports.multiPort,
    token,
    "/node/files/trash",
    {
      id: node.id,
      path: "/srv/release notes",
      type: "directory",
      size: 2048
    }
  );
  assert.equal(trashed.data.ok, true);
  assert.equal(trashed.data.originalPath, "/srv/release notes");
  assert.equal(trashed.data.name, "release notes");
  assert.equal(trashed.data.type, "directory");
  assert.equal(trashed.data.size, 2048);
  assert.match(trashed.data.trashId, /^[a-f0-9]{24}$/);
  assert.match(trashed.data.id, /^trash_/);

  const listed = await request(
    ports.multiPort,
    token,
    "/node/files/trash/list",
    { id: node.id }
  );
  assert.equal(listed.data.total, 1);
  assert.equal(listed.data.list[0].originalPath, "/srv/release notes");

  await ports.close();
  service = createLocalService({
    dataDir,
    sshBackend: fakeSsh,
    secretCodec,
    knownHostsFile: path.join(dataDir, "known-hosts")
  });
  ports = await service.start(0);
  const restartedToken = ports.accessToken;
  const listedAfterRestart = await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash/list",
    { id: node.id }
  );
  assert.equal(listedAfterRestart.data.total, 1);

  const conflictEntry = listedAfterRestart.data.list[0];
  restoreConflict = true;
  const conflictedRestore = await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash/restore",
    { id: node.id, entryId: conflictEntry.id }
  );
  assert.equal(conflictedRestore.data.restored, false);
  assert.equal(conflictedRestore.data.targetExists, true);
  const listedAfterConflict = await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash/list",
    { id: node.id }
  );
  assert.equal(listedAfterConflict.data.total, 1);

  restoreConflict = false;
  const restored = await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash/restore",
    { id: node.id, entryId: conflictEntry.id }
  );
  assert.equal(restored.data.ok, true);
  assert.equal(restored.data.restored, true);
  assert.equal(restored.data.path, "/srv/release notes");
  assert.equal(calls.at(-1).kind, "restore");

  const secondTrash = await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash",
    { id: node.id, path: "/srv/cache.bin", type: "file", size: 128 }
  );
  const purged = await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash/purge",
    { id: node.id, entryId: secondTrash.data.id }
  );
  assert.equal(purged.data.ok, true);
  assert.equal(purged.data.removed, true);

  await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash",
    { id: node.id, path: "/srv/a.txt" }
  );
  await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash",
    { id: node.id, path: "/srv/b.txt" }
  );
  const emptied = await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash/empty",
    { id: node.id }
  );
  assert.equal(emptied.data.ok, true);
  assert.equal(emptied.data.removed, 2);
  const finalList = await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash/list",
    { id: node.id }
  );
  assert.equal(finalList.data.total, 0);

  const byTrashId = await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash",
    { id: node.id, path: "/srv/find-by-id.txt" }
  );
  const restoredByTrashId = await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash/restore",
    { id: node.id, trashId: byTrashId.data.trashId }
  );
  assert.equal(restoredByTrashId.data.ok, true);
  assert.equal(restoredByTrashId.data.entry.originalPath, "/srv/find-by-id.txt");

  const missingEntry = await request(
    ports.multiPort,
    restartedToken,
    "/node/files/trash/purge",
    { id: node.id, entryId: "trash_missing" }
  );
  assert.equal(missingEntry.code, 400);
});

test("system operations validate process, shell, sudo, reboot, and clear-cache flows", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-complete-system-"));
  const knownHostsFile = path.join(dataDir, "known-hosts");
  fs.writeFileSync(
    knownHostsFile,
    "192.0.2.50 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIfixture\n",
    { mode: 0o600 }
  );
  const calls = [];
  let currentShell = "/bin/bash";
  let shellOnline = true;
  let marker = "boot-marker-1";
  let switchShouldFail = false;
  const fakeSsh = {
    async moveToTrash(machine, remotePath, trashId) {
      return {
        ok: true,
        path: remotePath,
        name: path.posix.basename(remotePath),
        trashId,
        error: ""
      };
    },
    async killRemoteProcess(machine, pid, signal) {
      calls.push({ kind: "kill", pid, signal });
      return {
        ok: true,
        pid,
        signal,
        error: "",
        timedOut: false,
        durationMs: 2
      };
    },
    async getLoginShell() {
      if (!shellOnline) {
        return {
          ok: false,
          shell: "",
          available: [],
          error: "No route to host",
          timedOut: false,
          durationMs: 2
        };
      }
      return {
        ok: true,
        shell: currentShell,
        available: ["/bin/sh", "/bin/bash", "/bin/zsh"],
        error: "",
        timedOut: false,
        durationMs: 2
      };
    },
    async switchLoginShell(machine, shell, options = {}) {
      calls.push({ kind: "switchShell", shell, sudoPassword: options.sudoPassword });
      if (switchShouldFail) {
        return {
          ok: false,
          shell,
          error: "sudo: a password is required",
          timedOut: false,
          durationMs: 2
        };
      }
      currentShell = shell;
      return {
        ok: true,
        shell,
        error: "",
        timedOut: false,
        durationMs: 2
      };
    },
    async validateSudoPassword(machine, password) {
      calls.push({ kind: "validateSudo", password });
      return password === "Sudo-Secret-42"
        ? { ok: true, error: "", timedOut: false, durationMs: 2 }
        : { ok: false, error: "Sorry, try again.", timedOut: false, durationMs: 2 };
    },
    async readBootMarker() {
      if (!shellOnline) {
        return {
          ok: false,
          marker: "",
          error: "No route to host",
          timedOut: false,
          durationMs: 2
        };
      }
      return {
        ok: true,
        marker,
        error: "",
        timedOut: false,
        durationMs: 2
      };
    },
    async scheduleReboot(machine, sudoPassword) {
      calls.push({ kind: "scheduleReboot", sudoPassword });
      marker = "boot-marker-2";
      return {
        ok: true,
        error: "",
        timedOut: false,
        durationMs: 2
      };
    }
  };
  const secretCodec = createSecretCodec();
  let service = createLocalService({
    dataDir,
    sshBackend: fakeSsh,
    secretCodec,
    knownHostsFile
  });
  let ports = await service.start(0);
  let token = ports.accessToken;
  context.after(async () => {
    try {
      await ports.close();
    } catch {}
    fs.rmSync(dataDir, { recursive: true, force: true });
  });
  const node = await addNode(ports.multiPort, token);

  const unconfirmedKill = await request(
    ports.multiPort,
    token,
    "/node/process/kill",
    { id: node.id, pid: 4321 }
  );
  assert.equal(unconfirmedKill.code, 400);
  const invalidPid = await request(
    ports.multiPort,
    token,
    "/node/process/kill",
    { id: node.id, pid: 1, confirm: true }
  );
  assert.equal(invalidPid.code, 400);
  const invalidSignal = await request(
    ports.multiPort,
    token,
    "/node/process/kill",
    { id: node.id, pid: 4321, signal: "STOP", confirm: true }
  );
  assert.equal(invalidSignal.code, 400);
  const killed = await request(
    ports.multiPort,
    token,
    "/node/process/kill",
    { id: node.id, pid: 4321, signal: "KILL", confirm: true }
  );
  assert.equal(killed.data.ok, true);
  assert.equal(killed.data.signal, "KILL");
  assert.deepEqual(calls.at(-1), { kind: "kill", pid: 4321, signal: "KILL" });

  const loginShell = await request(
    ports.multiPort,
    token,
    "/node/loginShell",
    { id: node.id }
  );
  assert.equal(loginShell.data.ok, true);
  assert.equal(loginShell.data.shell, "/bin/bash");
  const detailsAfterShell = await request(
    ports.multiPort,
    token,
    "/node/detail",
    { id: node.id }
  );
  assert.equal(detailsAfterShell.data.loginShell, "/bin/bash");

  const unconfirmedShell = await request(
    ports.multiPort,
    token,
    "/node/loginShell/switch",
    { id: node.id, shell: "/bin/zsh" }
  );
  assert.equal(unconfirmedShell.code, 400);
  const invalidShell = await request(
    ports.multiPort,
    token,
    "/node/loginShell/switch",
    { id: node.id, shell: "/bin/evil", confirm: true }
  );
  assert.equal(invalidShell.code, 400);
  switchShouldFail = true;
  const noSudoSwitch = await request(
    ports.multiPort,
    token,
    "/node/loginShell/switch",
    { id: node.id, shell: "/bin/zsh", confirm: true }
  );
  assert.equal(noSudoSwitch.data.ok, false);
  assert.match(noSudoSwitch.data.error, /保存 sudo 密码/);
  switchShouldFail = false;
  const switched = await request(
    ports.multiPort,
    token,
    "/node/loginShell/switch",
    { id: node.id, shell: "/bin/zsh", confirm: true }
  );
  assert.equal(switched.data.ok, true);
  assert.equal(switched.data.shell, "/bin/zsh");
  assert.deepEqual(calls.at(-1), {
    kind: "switchShell",
    shell: "/bin/zsh",
    sudoPassword: ""
  });

  const wrongSudo = await request(
    ports.multiPort,
    token,
    "/node/sudoPassword/save",
    { id: node.id, password: "wrong-password" }
  );
  assert.equal(wrongSudo.data.ok, false);
  assert.equal(wrongSudo.data.saved, false);
  assert.equal(wrongSudo.data.hasSudoPassword, false);
  let persisted = fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8");
  assert.equal(persisted.includes("wrong-password"), false);
  assert.equal(persisted.includes("sudoPasswordEnc"), false);

  const savedSudo = await request(
    ports.multiPort,
    token,
    "/node/sudoPassword/save",
    { id: node.id, password: "Sudo-Secret-42" }
  );
  assert.equal(savedSudo.data.ok, true);
  assert.equal(savedSudo.data.saved, true);
  assert.equal(savedSudo.data.hasSudoPassword, true);
  assert.equal(JSON.stringify(savedSudo.data).includes("Sudo-Secret-42"), false);
  persisted = fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8");
  assert.equal(persisted.includes("Sudo-Secret-42"), false);
  assert.equal(persisted.includes("sudoPasswordEnc"), true);
  const listWithSudo = await request(
    ports.multiPort,
    token,
    "/node/list",
    { pageNum: 1, pageSize: 20 }
  );
  assert.equal(listWithSudo.data.list[0].hasSudoPassword, true);
  assert.equal(listWithSudo.data.list[0].sudoPassword, undefined);
  assert.equal(listWithSudo.data.list[0].sudoPasswordEnc, undefined);

  const injectedEdit = await request(
    ports.multiPort,
    token,
    "/node/edit",
    {
      id: node.id,
      name: "Complete Ops Node",
      ip: "192.0.2.50",
      port: 22,
      userName: "ops",
      sudoPassword: "client-injected"
    }
  );
  assert.equal(injectedEdit.data.hasSudoPassword, true);
  assert.equal(injectedEdit.data.sudoPassword, undefined);
  assert.equal(JSON.stringify(injectedEdit.data).includes("client-injected"), false);

  await ports.close();
  service = createLocalService({
    dataDir,
    sshBackend: fakeSsh,
    secretCodec,
    knownHostsFile
  });
  ports = await service.start(0);
  token = ports.accessToken;
  const listAfterRestart = await request(
    ports.multiPort,
    token,
    "/node/list",
    { pageNum: 1, pageSize: 20 }
  );
  assert.equal(listAfterRestart.data.list[0].hasSudoPassword, true);

  const switchedWithSavedSudo = await request(
    ports.multiPort,
    token,
    "/node/loginShell/switch",
    { id: node.id, shell: "/bin/bash", confirm: true }
  );
  assert.equal(switchedWithSavedSudo.data.ok, true);
  assert.deepEqual(calls.at(-1), {
    kind: "switchShell",
    shell: "/bin/bash",
    sudoPassword: "Sudo-Secret-42"
  });

  const unconfirmedReboot = await request(
    ports.multiPort,
    token,
    "/node/reboot",
    { id: node.id }
  );
  assert.equal(unconfirmedReboot.code, 400);
  const rebooted = await request(
    ports.multiPort,
    token,
    "/node/reboot",
    { id: node.id, confirm: true }
  );
  assert.equal(rebooted.data.ok, true);
  assert.equal(rebooted.data.status, "reboot-requested");
  assert.ok(rebooted.data.requestedAt > 0);
  assert.deepEqual(calls.at(-1), {
    kind: "scheduleReboot",
    sudoPassword: "Sudo-Secret-42"
  });

  shellOnline = false;
  const offlineShell = await request(
    ports.multiPort,
    token,
    "/node/loginShell",
    { id: node.id }
  );
  assert.equal(offlineShell.code, 502);
  assert.match(offlineShell.msg, /No route to host/);
  const offlineCheck = await request(
    ports.multiPort,
    token,
    "/node/check-boot",
    { id: node.id }
  );
  assert.equal(offlineCheck.data.online, false);
  assert.equal(offlineCheck.data.booted, false);
  assert.equal(offlineCheck.data.status, "offline");
  shellOnline = true;
  const booted = await request(
    ports.multiPort,
    token,
    "/node/check-boot",
    { id: node.id }
  );
  assert.equal(booted.data.online, true);
  assert.equal(booted.data.changed, true);
  assert.equal(booted.data.booted, true);
  assert.equal(booted.data.previousMarker, "boot-marker-1");
  assert.equal(booted.data.marker, "boot-marker-2");
  assert.equal(booted.data.status, "booted");

  const cleared = await request(
    ports.multiPort,
    token,
    "/node/clearAuthCache",
    { id: node.id, clearHostTrust: true }
  );
  assert.equal(cleared.data.ok, true);
  assert.ok(cleared.data.cleared.includes("sudoPassword"));
  assert.ok(cleared.data.cleared.includes("hostTrust"));
  assert.equal(cleared.data.hasSudoPassword, false);
  assert.equal(cleared.data.hostTrustCleared, true);
  assert.equal(fs.readFileSync(knownHostsFile, "utf8").includes("192.0.2.50"), false);
  const listAfterClear = await request(
    ports.multiPort,
    token,
    "/node/list",
    { pageNum: 1, pageSize: 20 }
  );
  assert.equal(listAfterClear.data.list[0].hasSudoPassword, false);
  assert.equal(listAfterClear.data.list[0].statusState, "unchecked");

  await request(
    ports.multiPort,
    token,
    "/node/sudoPassword/save",
    { id: node.id, password: "Sudo-Secret-42" }
  );
  const changedTarget = await request(
    ports.multiPort,
    token,
    "/node/edit",
    {
      id: node.id,
      name: "Complete Ops Node",
      ip: "192.0.2.51",
      port: 22,
      userName: "ops"
    }
  );
  assert.equal(changedTarget.data.hasSudoPassword, false);
  const listAfterTargetChange = await request(
    ports.multiPort,
    token,
    "/node/list",
    { pageNum: 1, pageSize: 20 }
  );
  assert.equal(listAfterTargetChange.data.list[0].hasSudoPassword, false);
  persisted = fs.readFileSync(path.join(dataDir, "orbit-data.json"), "utf8");
  assert.equal(persisted.includes("sudoPasswordEnc"), false);
});
