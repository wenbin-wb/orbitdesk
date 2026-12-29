const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { collectUploadFolder } = require("../src/upload-folder.cjs");

test("upload folder collection preserves relative paths and skips symlinks", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-upload-folder-"));
  try {
    const source = path.join(root, "release bundle");
    fs.mkdirSync(path.join(source, "bin"), { recursive: true });
    fs.mkdirSync(path.join(source, "config", "nested"), { recursive: true });
    fs.writeFileSync(path.join(source, "README.txt"), "hello", "utf8");
    fs.writeFileSync(path.join(source, "bin", "start.sh"), "#!/bin/sh\n", "utf8");
    fs.writeFileSync(path.join(source, "config", "nested", "app.ini"), "a=1\n", "utf8");
    const outside = path.join(root, "outside.txt");
    fs.writeFileSync(outside, "secret", "utf8");
    fs.symlinkSync(outside, path.join(source, "escape.txt"));
    const collected = collectUploadFolder(source);
    assert.equal(collected.rootName, "release bundle");
    assert.deepEqual(
      Array.from(collected.directories).sort(),
      ["bin", "config", "config/nested"]
    );
    assert.deepEqual(
      Array.from(collected.files, (item) => item.relativePath).sort(),
      ["README.txt", "bin/start.sh", "config/nested/app.ini"]
    );
    assert.equal(collected.skippedSymlinks, 1);
    assert.equal(collected.files.some((item) => item.name === "escape.txt"), false);
    assert.equal(
      collected.files.every((item) => item.filePath.startsWith(collected.rootPath)),
      true
    );
    assert.throws(
      () => collectUploadFolder(source, { maxFiles: 1 }),
      /文件数量超过/
    );
    assert.throws(
      () => collectUploadFolder("/"),
      /根目录|名称无效/
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("upload folder collection rejects empty directories", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-upload-empty-"));
  try {
    fs.mkdirSync(path.join(root, "empty"));
    assert.throws(
      () => collectUploadFolder(path.join(root, "empty")),
      /没有可上传/
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
