const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { shellSingleQuote } = require("./shell.cjs");

const DEFAULT_KEY_MAX_BYTES = 1024 * 1024;

function writePrivateFile(file, content, mode = 0o600) {
  fs.writeFileSync(file, content, { mode });
  fs.chmodSync(file, mode);
  return file;
}

function createTempWorkspace(prefix = "orbitdesk-ssh-") {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  fs.chmodSync(root, 0o700);
  return root;
}

function nodeRequireOption(file) {
  const value = String(file || "").replace(/"/g, '\\"');
  return `--require=${/\s/.test(value) ? `"${value}"` : value}`;
}

function windowsAskpassScript(markerFile, secretFile) {
  return [
    'const fs = require("node:fs");',
    `const marker = ${JSON.stringify(String(markerFile))};`,
    `const secret = ${JSON.stringify(String(secretFile))};`,
    "try {",
    "  if (fs.existsSync(marker)) process.exit(1);",
    "  fs.writeFileSync(marker, '1', { flag: 'wx' });",
    "  process.stdout.write(fs.readFileSync(secret));",
    "  process.exit(0);",
    "} catch {",
    "  process.exit(1);",
    "}"
  ].join("\n") + "\n";
}

function createAskpassHelper(directory, password, options = {}) {
  const secretFile = writePrivateFile(
    path.join(directory, options.secretName || "askpass.secret"),
    password,
    0o600
  );
  const markerFile = path.join(
    directory,
    options.markerName || "askpass.marker"
  );
  if (process.platform === "win32") {
    const helperFile = path.join(
      directory,
      options.windowsHelperName || "askpass-helper.cjs"
    );
    writePrivateFile(helperFile, windowsAskpassScript(markerFile, secretFile), 0o600);
    return {
      helperFile: process.execPath,
      secretFile,
      markerFile,
      env: {
        ELECTRON_RUN_AS_NODE: "1",
        NODE_OPTIONS: nodeRequireOption(helperFile)
      }
    };
  }
  const helperFile = writePrivateFile(
    path.join(directory, options.helperName || "askpass-helper"),
    [
      "#!/bin/sh",
      "set -C",
      `if [ -f ${shellSingleQuote(markerFile)} ]; then exit 1; fi`,
      `: > ${shellSingleQuote(markerFile)}`,
      `exec /bin/cat ${shellSingleQuote(secretFile)}`
    ].join("\n") + "\n",
    0o700
  );
  return { helperFile, secretFile, markerFile };
}

function writeIdentityFile(directory, identity, options = {}) {
  const content = String(identity ?? "");
  if (!content.trim()) {
    if (options.allowEmpty) return "";
    const error = new Error("私钥内容为空");
    error.code = "INVALID_ARGUMENT";
    throw error;
  }
  const maxBytes = Number(options.maxBytes) > 0
    ? Number(options.maxBytes)
    : DEFAULT_KEY_MAX_BYTES;
  if (Buffer.byteLength(content, "utf8") > maxBytes) {
    const error = new Error("私钥内容过大");
    error.code = "INVALID_ARGUMENT";
    throw error;
  }
  const normalized = content.endsWith("\n") ? content : `${content}\n`;
  return writePrivateFile(
    path.join(directory, options.name || "identity"),
    normalized,
    0o600
  );
}

module.exports = {
  DEFAULT_KEY_MAX_BYTES,
  writePrivateFile,
  createTempWorkspace,
  nodeRequireOption,
  windowsAskpassScript,
  createAskpassHelper,
  writeIdentityFile
};
