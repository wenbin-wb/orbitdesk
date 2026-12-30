const path = require("node:path");

function isPathInside(root, candidate, options = {}) {
  const allowEqual = options.allowEqual !== false;
  const pathImpl = options.pathImpl || path;
  if (!String(root ?? "").trim() || !String(candidate ?? "").trim()) return false;
  const base = pathImpl.resolve(String(root || ""));
  const target = pathImpl.resolve(String(candidate || ""));
  const relative = pathImpl.relative(base, target);
  if (!relative) return allowEqual;
  if (relative === ".." || relative.startsWith(`..${pathImpl.sep}`) ||
      pathImpl.isAbsolute(relative)) {
    return false;
  }
  return true;
}

module.exports = { isPathInside };
