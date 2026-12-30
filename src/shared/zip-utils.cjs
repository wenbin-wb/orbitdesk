const zlib = require("node:zlib");

function crc32Buffer(buffer) {
  if (zlib && typeof zlib.crc32 === "function") {
    return zlib.crc32(buffer) >>> 0;
  }
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function findEndOfCentralDirectory(bytes) {
  const minimum = Math.max(0, bytes.length - 65_557);
  for (let offset = bytes.length - 22; offset >= minimum; offset -= 1) {
    if (bytes.readUInt32LE(offset) === 0x06054b50) return offset;
  }
  return -1;
}

function normalizeZipName(value) {
  const name = String(value || "").replace(/\\/g, "/");
  if (!name ||
      name.includes("\u0000") ||
      name.startsWith("/") ||
      /^[A-Za-z]:/.test(name)) {
    return null;
  }
  const parts = name.split("/");
  if (parts.some((part) => part === "..")) return null;
  return name.replace(/^\.\//, "");
}

module.exports = {
  crc32Buffer,
  findEndOfCentralDirectory,
  normalizeZipName
};
