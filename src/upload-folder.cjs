const fs = require("node:fs");
const path = require("node:path");

const DEFAULT_LIMITS = Object.freeze({
  maxFiles: 2000,
  maxDirectories: 500,
  maxBytes: 2 * 1024 * 1024 * 1024,
  maxDepth: 24
});

function safeSegment(value) {
  const segment = String(value || "");
  return segment &&
    segment !== "." &&
    segment !== ".." &&
    !segment.includes("/") &&
    !segment.includes("\\") &&
    !/[\u0000-\u001f\u007f]/.test(segment);
}

function collectUploadFolder(rootInput, options = {}) {
  const limits = { ...DEFAULT_LIMITS, ...(options || {}) };
  const requested = String(rootInput || "");
  if (!requested) throw new Error("未选择上传目录");
  let root;
  try {
    root = fs.realpathSync(requested);
  } catch {
    throw new Error("所选目录不存在或不可访问");
  }
  const rootStat = fs.statSync(root);
  if (!rootStat.isDirectory()) throw new Error("所选路径不是目录");
  const rootName = path.basename(root);
  if (!safeSegment(rootName)) {
    throw new Error("不能上传文件系统根目录或名称无效的目录");
  }
  const directories = [];
  const files = [];
  let totalBytes = 0;
  let skippedSymlinks = 0;
  let skippedSpecial = 0;

  const visit = (directory, relativeDirectory, depth) => {
    if (depth > limits.maxDepth) {
      throw new Error(`上传目录层级超过 ${limits.maxDepth} 层上限`);
    }
    let entries;
    try {
      entries = fs.readdirSync(directory, { withFileTypes: true });
    } catch (error) {
      throw new Error(`无法读取目录 ${relativeDirectory || "."}：${error.message}`);
    }
    entries.sort((left, right) => left.name.localeCompare(right.name));
    for (const entry of entries) {
      if (!safeSegment(entry.name)) {
        throw new Error("上传目录包含无效文件名");
      }
      const absolute = path.join(directory, entry.name);
      const relative = relativeDirectory
        ? `${relativeDirectory}/${entry.name}`
        : entry.name;
      let stats;
      try {
        stats = fs.lstatSync(absolute);
      } catch {
        skippedSpecial += 1;
        continue;
      }
      if (stats.isSymbolicLink()) {
        skippedSymlinks += 1;
        continue;
      }
      if (stats.isDirectory()) {
        if (directories.length >= limits.maxDirectories) {
          throw new Error(`上传目录子目录数量超过 ${limits.maxDirectories} 个上限`);
        }
        directories.push(relative);
        visit(absolute, relative, depth + 1);
        continue;
      }
      if (!stats.isFile()) {
        skippedSpecial += 1;
        continue;
      }
      if (files.length >= limits.maxFiles) {
        throw new Error(`上传目录文件数量超过 ${limits.maxFiles} 个上限`);
      }
      totalBytes += stats.size;
      if (totalBytes > limits.maxBytes) {
        throw new Error(
          `上传目录总大小超过 ${Math.floor(limits.maxBytes / 1024 / 1024)} MB 上限`
        );
      }
      let realFile;
      try {
        realFile = fs.realpathSync(absolute);
      } catch {
        throw new Error(`无法访问文件：${relative}`);
      }
      if (realFile !== root && !realFile.startsWith(`${root}${path.sep}`)) {
        throw new Error(`文件路径超出所选目录：${relative}`);
      }
      files.push({
        filePath: realFile,
        relativePath: relative,
        name: entry.name,
        size: stats.size
      });
    }
  };

  visit(root, "", 0);
  if (!files.length) {
    throw new Error("所选目录中没有可上传的普通文件");
  }
  return {
    rootPath: root,
    rootName,
    directories,
    files,
    fileCount: files.length,
    directoryCount: directories.length,
    totalBytes,
    skippedSymlinks,
    skippedSpecial
  };
}

module.exports = {
  DEFAULT_LIMITS,
  collectUploadFolder
};
