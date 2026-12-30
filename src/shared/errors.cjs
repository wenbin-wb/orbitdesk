function createAppError(code, message, details = {}) {
  const error = new Error(String(message || ""));
  error.code = String(code || "ERROR");
  if (details && typeof details === "object" && !Array.isArray(details)) {
    Object.assign(error, details);
  }
  return error;
}

module.exports = { createAppError };
