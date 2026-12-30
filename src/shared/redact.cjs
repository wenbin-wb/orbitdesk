const REDACTED = "[REDACTED]";
const SENSITIVE_KEY_PATTERN =
  /(?:authValue|password|passphrase|api_key|apiKey|secret|token|authorization)/i;

function redactSecretsInText(value, secrets, options = {}) {
  let text = String(value ?? "");
  const minLength = Number.isFinite(Number(options.minLength))
    ? Math.max(1, Number(options.minLength))
    : 1;
  const list = (Array.isArray(secrets) ? secrets : [secrets])
    .filter((secret) =>
      (typeof secret === "string" || typeof secret === "number") &&
      String(secret).length >= minLength
    )
    .map((secret) => String(secret))
    .sort((left, right) => right.length - left.length);
  for (const secret of new Set(list)) {
    text = text.split(secret).join(REDACTED);
  }
  return text;
}

function redactSensitiveObject(value) {
  if (Array.isArray(value)) return value.map(redactSensitiveObject);
  if (!value || typeof value !== "object") return value;
  const result = {};
  for (const [key, entry] of Object.entries(value)) {
    if (SENSITIVE_KEY_PATTERN.test(key)) {
      result[key] = REDACTED;
    } else {
      result[key] = redactSensitiveObject(entry);
    }
  }
  return result;
}

module.exports = {
  REDACTED,
  SENSITIVE_KEY_PATTERN,
  redactSecretsInText,
  redactSensitiveObject
};
