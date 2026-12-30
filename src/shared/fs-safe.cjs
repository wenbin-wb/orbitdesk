const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

function temporaryPathFor(filePath) {
  return path.join(
    path.dirname(filePath),
    `.${path.basename(filePath)}.${process.pid}.${crypto.randomBytes(6).toString("hex")}.tmp`
  );
}

function atomicWriteFile(filePath, data, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const constants = fsImpl.constants || fs.constants;
  const mode = options.mode === undefined ? 0o600 : options.mode;
  const directory = path.dirname(filePath);
  fsImpl.mkdirSync(directory, {
    recursive: true,
    mode: options.directoryMode === undefined ? 0o700 : options.directoryMode
  });
  const temporary = temporaryPathFor(filePath);
  let descriptor;
  try {
    descriptor = fsImpl.openSync(
      temporary,
      (constants.O_WRONLY ?? fs.constants.O_WRONLY) |
        (constants.O_CREAT ?? fs.constants.O_CREAT) |
        (constants.O_EXCL ?? fs.constants.O_EXCL),
      mode
    );
    fsImpl.writeFileSync(descriptor, data, typeof data === "string" ? "utf8" : undefined);
    try {
      fsImpl.fchmodSync?.(descriptor, mode);
    } catch {}
    try {
      fsImpl.fsyncSync?.(descriptor);
    } catch {}
    fsImpl.closeSync(descriptor);
    descriptor = undefined;
    if (options.exclusive) {
      fsImpl.linkSync(temporary, filePath);
      try {
        fsImpl.rmSync(temporary, { force: true });
      } catch {}
    } else {
      fsImpl.renameSync(temporary, filePath);
    }
    try {
      fsImpl.chmodSync(filePath, mode);
    } catch {}
    return filePath;
  } catch (error) {
    if (descriptor !== undefined) {
      try {
        fsImpl.closeSync(descriptor);
      } catch {}
    }
    try {
      fsImpl.rmSync(temporary, { force: true });
    } catch {}
    throw error;
  }
}

function openRegularReadNoFollow(filePath, options = {}) {
  const fsImpl = options.fsImpl || fs;
  const constants = fsImpl.constants || fs.constants;
  if (!constants.O_NOFOLLOW && typeof fsImpl.lstatSync === "function") {
    let linkStats = null;
    try {
      linkStats = fsImpl.lstatSync(filePath);
    } catch (error) {
      if (error?.code !== "ENOENT") throw error;
    }
    if (linkStats?.isSymbolicLink?.()) {
      const error = new Error("文件不能是符号链接");
      error.code = "SYMLINK_REJECTED";
      throw error;
    }
  }
  const descriptor = fsImpl.openSync(
    filePath,
    constants.O_RDONLY | (constants.O_NOFOLLOW || 0)
  );
  try {
    const stats = fsImpl.fstatSync(descriptor);
    if (!stats.isFile()) {
      const error = new Error("路径必须是普通文件");
      error.code = "NOT_REGULAR_FILE";
      throw error;
    }
    if (options.maxBytes !== undefined && stats.size > options.maxBytes) {
      const error = new Error("文件大小超过限制");
      error.code = "FILE_TOO_LARGE";
      throw error;
    }
    if (options.allowEmpty === false && stats.size <= 0) {
      const error = new Error("文件不能为空");
      error.code = "EMPTY_FILE";
      throw error;
    }
    return { descriptor, stats, fsImpl };
  } catch (error) {
    try {
      fsImpl.closeSync(descriptor);
    } catch {}
    throw error;
  }
}

function readBoundedText(filePath, maxBytes, options = {}) {
  const { descriptor, stats, fsImpl } = openRegularReadNoFollow(filePath, {
    ...options,
    maxBytes,
    allowEmpty: options.allowEmpty === true
  });
  try {
    const buffer = Buffer.alloc(stats.size);
    let offset = 0;
    while (offset < stats.size) {
      const read = fsImpl.readSync(
        descriptor,
        buffer,
        offset,
        Math.min(64 * 1024, stats.size - offset),
        offset
      );
      if (read <= 0) break;
      offset += read;
    }
    if (offset !== stats.size) {
      const error = new Error("文件读取不完整");
      error.code = "READ_INCOMPLETE";
      throw error;
    }
    return buffer.toString("utf8");
  } finally {
    try {
      fsImpl.closeSync(descriptor);
    } catch {}
  }
}

function readSecureJson(filePath, maxBytes = 64 * 1024, options = {}) {
  return JSON.parse(readBoundedText(filePath, maxBytes, {
    ...options,
    allowEmpty: false
  }));
}

function sha256FileNoFollow(filePath, options = {}) {
  const { descriptor, fsImpl } = openRegularReadNoFollow(filePath, {
    ...options,
    allowEmpty: true
  });
  try {
    const hash = crypto.createHash("sha256");
    const buffer = Buffer.allocUnsafe(
      Number(options.chunkBytes) > 0 ? Number(options.chunkBytes) : 1024 * 1024
    );
    let count = 0;
    while ((count = fsImpl.readSync(descriptor, buffer, 0, buffer.length, null)) > 0) {
      hash.update(buffer.subarray(0, count));
    }
    return hash.digest("hex");
  } finally {
    try {
      fsImpl.closeSync(descriptor);
    } catch {}
  }
}

module.exports = {
  atomicWriteFile,
  openRegularReadNoFollow,
  readBoundedText,
  readSecureJson,
  sha256FileNoFollow
};
