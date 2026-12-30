function remoteCommandError(result, fallback) {
  if (!result || result.ok) return "";
  const detail = String(
    result.stderr ||
    result.stdout ||
    result.error ||
    result.message ||
    ""
  ).trim();
  if (detail) return detail;
  if (result.timedOut) return "远程操作超时";
  return fallback || "远程操作失败";
}

module.exports = { remoteCommandError };
