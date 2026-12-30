const assert = require("node:assert/strict");
const test = require("node:test");
const { resolveRuntimeTools } = require("../src/platform.cjs");

function fakeFs(files) {
  const set = new Set(files);
  return {
    constants: { X_OK: 1 },
    statSync(file) {
      if (!set.has(file)) throw new Error(`missing: ${file}`);
      return { isFile: () => true };
    },
    accessSync() {},
    readdirSync() {
      return [];
    }
  };
}

test("resolveRuntimeTools resolves Windows OpenSSH and Python paths", () => {
  const fsImpl = fakeFs([
    "C:\\Windows\\System32\\OpenSSH\\ssh.exe",
    "C:\\Windows\\System32\\OpenSSH\\sftp.exe",
    "C:\\Windows\\System32\\OpenSSH\\ssh-keyscan.exe",
    "C:\\Program Files\\Git\\usr\\bin\\unzip.exe",
    "C:\\Python312\\python.exe"
  ]);
  const tools = resolveRuntimeTools({
    platform: "win32",
    env: {
      SystemRoot: "C:\\Windows",
      ProgramFiles: "C:\\Program Files",
      PATH: "C:\\Python312;C:\\Tools",
      PATHEXT: ".EXE;.CMD"
    },
    fsImpl
  });
  assert.equal(tools.ssh, "C:\\Windows\\System32\\OpenSSH\\ssh.exe");
  assert.equal(tools.sftp, "C:\\Windows\\System32\\OpenSSH\\sftp.exe");
  assert.equal(tools.sshKeyscan, "C:\\Windows\\System32\\OpenSSH\\ssh-keyscan.exe");
  assert.equal(tools.unzip, "C:\\Program Files\\Git\\usr\\bin\\unzip.exe");
  assert.equal(tools.python, "C:\\Python312\\python.exe");
  assert.deepEqual(tools.pythonArgs, []);
});

test("resolveRuntimeTools uses py -3 when only the Windows launcher exists", () => {
  const fsImpl = fakeFs([
    "C:\\Windows\\System32\\OpenSSH\\ssh.exe",
    "C:\\Windows\\System32\\OpenSSH\\sftp.exe",
    "C:\\Windows\\System32\\OpenSSH\\ssh-keyscan.exe",
    "C:\\Windows\\py.exe"
  ]);
  const tools = resolveRuntimeTools({
    platform: "win32",
    env: {
      SystemRoot: "C:\\Windows",
      ProgramFiles: "C:\\Program Files",
      PATH: "",
      PATHEXT: ".EXE"
    },
    fsImpl
  });
  assert.equal(tools.python, "C:\\Windows\\py.exe");
  assert.deepEqual(tools.pythonArgs, ["-3"]);
});

test("resolveRuntimeTools filters Microsoft Store Python placeholders on Windows", () => {
  const fsImpl = fakeFs([
    "C:\\Windows\\System32\\OpenSSH\\ssh.exe",
    "C:\\Windows\\System32\\OpenSSH\\sftp.exe",
    "C:\\Windows\\System32\\OpenSSH\\ssh-keyscan.exe",
    "C:\\Users\\me\\AppData\\Local\\Microsoft\\WindowsApps\\python.exe",
    "C:\\Python312\\python.exe"
  ]);
  const tools = resolveRuntimeTools({
    platform: "win32",
    env: {
      SystemRoot: "C:\\Windows",
      ProgramFiles: "C:\\Program Files",
      LOCALAPPDATA: "C:\\Users\\me\\AppData\\Local",
      PATH: "C:\\Users\\me\\AppData\\Local\\Microsoft\\WindowsApps;C:\\Python312",
      PATHEXT: ".EXE"
    },
    fsImpl
  });
  assert.equal(tools.python, "C:\\Python312\\python.exe");
});

test("resolveRuntimeTools resolves POSIX tools and honors explicit overrides", () => {
  const fsImpl = fakeFs([
    "/usr/bin/ssh",
    "/usr/bin/sftp",
    "/usr/bin/ssh-keyscan",
    "/usr/bin/unzip",
    "/usr/bin/python3",
    "/opt/custom/ssh",
    "/opt/custom/python",
    "/opt/custom/sftp",
    "/opt/custom/ssh-keyscan"
  ]);
  const tools = resolveRuntimeTools({
    platform: "linux",
    env: {
      PATH: "/usr/bin",
      ORBITDESK_SSH_PATH: "/opt/custom/ssh",
      ORBITDESK_SFTP_PATH: "/opt/custom/sftp",
      ORBITDESK_SSH_KEYSCAN_PATH: "/opt/custom/ssh-keyscan",
      ORBITDESK_PYTHON_PATH: "/opt/custom/python",
      ORBITDESK_PYTHON_ARGS: "-3 -u"
    },
    fsImpl
  });
  assert.equal(tools.ssh, "/opt/custom/ssh");
  assert.equal(tools.sftp, "/opt/custom/sftp");
  assert.equal(tools.sshKeyscan, "/opt/custom/ssh-keyscan");
  assert.equal(tools.python, "/opt/custom/python");
  assert.deepEqual(tools.pythonArgs, ["-3", "-u"]);

  const missing = resolveRuntimeTools({
    platform: "linux",
    env: { PATH: "" },
    fsImpl: fakeFs([])
  });
  assert.equal(missing.ssh, "ssh");
  assert.equal(missing.sftp, "sftp");
  assert.equal(missing.sshKeyscan, "ssh-keyscan");
  assert.equal(missing.python, "python3");
});
