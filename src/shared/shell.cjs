function shellSingleQuote(value, options = {}) {
  const text = String(value ?? "");
  if (!options.allowControlChars && /[\0\r\n]/.test(text)) {
    const error = new Error("参数包含非法控制字符");
    error.code = "INVALID_ARGUMENT";
    throw error;
  }
  return `'${text.replace(/'/g, `'\\''`)}'`;
}

module.exports = { shellSingleQuote };
