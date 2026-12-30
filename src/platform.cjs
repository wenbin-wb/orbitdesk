const fs = require("node:fs");
const path = require("node:path");

function pathEntries(env = {}, platform = process.platform) {
  const raw = String(env.PATH || env.Path || env.path || "");
  const separator = platform === "win32" ? ";" : ":";
  return raw.split(separator)
    .map((entry) => entry.trim().replace(/^"(.*)"$/, "$1"))
    .filter(Boolean);
}

function executableNames(name, env = {}, platform = process.platform) {
  const raw = String(name || "").trim();
  if (!raw) return [];
  if (platform !== "win32" || /\.[a-z0-9]+$/i.test(raw)) return [raw];
  const extensions = String(env.PATHEXT || ".EXE;.CMD;.BAT;.COM")
    .split(";")
    .map((entry) => entry.trim())
    .filter(Boolean);
  const names = new Set([raw]);
  for (const extension of extensions) {
    names.add(`${raw}${extension.toLowerCase()}`);
    names.add(`${raw}${extension.toUpperCase()}`);
  }
  return [...names];
}

function executableCandidates(name, options = {}) {
  const platform = options.platform || process.platform;
  const env = options.env || process.env;
  const pathImpl = platform === "win32" ? path.win32 : path.posix;
  const names = executableNames(name, env, platform);
  const result = [];
  for (const directory of pathEntries(env, platform)) {
    for (const executable of names) {
      result.push(pathImpl.join(directory, executable));
    }
  }
  return result;
}

function findExecutable(candidates, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const platform = options.platform || process.platform;
  const pathImpl = platform === "win32" ? path.win32 : path.posix;
  const seen = new Set();
  for (const raw of Array.isArray(candidates) ? candidates : []) {
    const candidate = String(raw || "").trim();
    if (!candidate) continue;
    const resolved = pathImpl.resolve(candidate);
    const key = platform === "win32" ? resolved.toLowerCase() : resolved;
    if (seen.has(key)) continue;
    seen.add(key);
    try {
      const stats = fsImpl.statSync(resolved);
      if (!stats.isFile()) continue;
      if (platform !== "win32") {
        fsImpl.accessSync(
          resolved,
          fsImpl.constants?.X_OK ?? fs.constants.X_OK
        );
      }
      return resolved;
    } catch {}
  }
  return "";
}

function firstExisting(candidates, fallback, options) {
  return findExecutable(candidates, options) || fallback;
}

function windowsPythonCandidates(env = {}, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const pathImpl = path.win32;
  const result = [
    ...executableCandidates("python", { env, platform: "win32" }),
    ...executableCandidates("python3", { env, platform: "win32" }),
    ...executableCandidates("py", { env, platform: "win32" })
  ];
  const localAppData = String(env.LOCALAPPDATA || "").trim();
  if (localAppData) {
    const programs = pathImpl.join(localAppData, "Programs", "Python");
    try {
      const entries = fsImpl.readdirSync(programs)
        .filter((name) => /^Python\d+/i.test(name))
        .sort()
        .reverse();
      for (const entry of entries) {
        result.unshift(pathImpl.join(programs, entry, "python.exe"));
      }
    } catch {}
  }
  const systemRoot = String(env.SystemRoot || env.WINDIR || "C:\\Windows");
  result.push(pathImpl.join(systemRoot, "py.exe"));
  return result.filter((candidate) => !isWindowsStorePythonStub(candidate));
}

function isWindowsStorePythonStub(candidate) {
  return /(?:^|[\\/])microsoft[\\/]windowsapps[\\/](?:python3?|pythonw)(?:\.exe)?$/i.test(
    String(candidate || "")
  );
}

function resolveRuntimeTools(options = {}) {
  const platform = options.platform || process.platform;
  const env = options.env || process.env;
  const pathImpl = platform === "win32" ? path.win32 : path.posix;
  const findOptions = { fsImpl: options.fsImpl, platform };
  const override = (value) => String(value || "").trim();
  const sshOverride = override(env.ORBITDESK_SSH_PATH);
  const sftpOverride = override(env.ORBITDESK_SFTP_PATH);
  const keyscanOverride = override(env.ORBITDESK_SSH_KEYSCAN_PATH);
  const pythonOverride = override(env.ORBITDESK_PYTHON_PATH);
  const pythonArgsOverride = override(env.ORBITDESK_PYTHON_ARGS);

  let sshCandidates;
  let sftpCandidates;
  let keyscanCandidates;
  let unzipCandidates;
  let pythonCandidates;
  if (platform === "win32") {
    const systemRoot = String(env.SystemRoot || env.WINDIR || "C:\\Windows");
    const programFiles = String(env.ProgramFiles || env.PROGRAMFILES || "C:\\Program Files");
    const programFilesX86 = String(
      env["ProgramFiles(x86)"] || env["PROGRAMFILES(X86)"] || "C:\\Program Files (x86)"
    );
    const gitUsr = pathImpl.join(programFiles, "Git", "usr", "bin");
    const openssh = pathImpl.join(systemRoot, "System32", "OpenSSH");
    sshCandidates = [
      pathImpl.join(openssh, "ssh.exe"),
      pathImpl.join(programFiles, "OpenSSH", "ssh.exe"),
      pathImpl.join(gitUsr, "ssh.exe"),
      ...executableCandidates("ssh", { env, platform })
    ];
    sftpCandidates = [
      pathImpl.join(openssh, "sftp.exe"),
      pathImpl.join(programFiles, "OpenSSH", "sftp.exe"),
      pathImpl.join(gitUsr, "sftp.exe"),
      ...executableCandidates("sftp", { env, platform })
    ];
    keyscanCandidates = [
      pathImpl.join(openssh, "ssh-keyscan.exe"),
      pathImpl.join(programFiles, "OpenSSH", "ssh-keyscan.exe"),
      pathImpl.join(gitUsr, "ssh-keyscan.exe"),
      ...executableCandidates("ssh-keyscan", { env, platform })
    ];
    unzipCandidates = [
      pathImpl.join(gitUsr, "unzip.exe"),
      ...executableCandidates("unzip", { env, platform })
    ];
    pythonCandidates = windowsPythonCandidates(env, { fsImpl: options.fsImpl });
    if (programFilesX86) {
      pythonCandidates.push(
        pathImpl.join(programFilesX86, "Python", "python.exe")
      );
    }
  } else {
    sshCandidates = [
      "/usr/bin/ssh",
      "/usr/local/bin/ssh",
      "/opt/homebrew/bin/ssh",
      ...executableCandidates("ssh", { env, platform })
    ];
    sftpCandidates = [
      "/usr/bin/sftp",
      "/usr/local/bin/sftp",
      "/opt/homebrew/bin/sftp",
      ...executableCandidates("sftp", { env, platform })
    ];
    keyscanCandidates = [
      "/usr/bin/ssh-keyscan",
      "/usr/local/bin/ssh-keyscan",
      "/opt/homebrew/bin/ssh-keyscan",
      ...executableCandidates("ssh-keyscan", { env, platform })
    ];
    unzipCandidates = [
      "/usr/bin/unzip",
      "/usr/local/bin/unzip",
      "/opt/homebrew/bin/unzip",
      ...executableCandidates("unzip", { env, platform })
    ];
    pythonCandidates = [
      "/usr/bin/python3",
      "/usr/local/bin/python3",
      "/opt/homebrew/bin/python3",
      ...executableCandidates("python3", { env, platform }),
      ...executableCandidates("python", { env, platform })
    ];
  }

  const python = pythonOverride
    ? pathImpl.resolve(pythonOverride)
    : firstExisting(pythonCandidates, platform === "win32" ? "python.exe" : "python3", findOptions);
  const pythonBase = pathImpl.basename(python).toLowerCase();
  const pythonArgs = pythonArgsOverride
    ? pythonArgsOverride.split(/\s+/).filter(Boolean)
    : (platform === "win32" && (pythonBase === "py" || pythonBase === "py.exe") ? ["-3"] : []);

  return {
    platform,
    ssh: sshOverride
      ? pathImpl.resolve(sshOverride)
      : firstExisting(sshCandidates, platform === "win32" ? "ssh.exe" : "ssh", findOptions),
    sftp: sftpOverride
      ? pathImpl.resolve(sftpOverride)
      : firstExisting(sftpCandidates, platform === "win32" ? "sftp.exe" : "sftp", findOptions),
    sshKeyscan: keyscanOverride
      ? pathImpl.resolve(keyscanOverride)
      : firstExisting(keyscanCandidates, platform === "win32" ? "ssh-keyscan.exe" : "ssh-keyscan", findOptions),
    unzip: firstExisting(unzipCandidates, platform === "win32" ? "unzip.exe" : "unzip", findOptions),
    python,
    pythonArgs
  };
}

module.exports = {
  executableCandidates,
  findExecutable,
  resolveRuntimeTools,
  windowsPythonCandidates,
  isWindowsStorePythonStub
};
