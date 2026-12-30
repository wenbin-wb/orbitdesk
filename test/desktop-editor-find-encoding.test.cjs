const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

test("desktop editor wires encoding options, find history, highlight-all and terminal output copy", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  const tools = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "terminal-editor-tools.js"),
    "utf8"
  );
  const advanced = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "editor-advanced.js"),
    "utf8"
  );
  for (const token of [
    "data-od-editor-find-history",
    "data-od-editor-find-highlight-all",
    "data-od-editor-find-layer",
    "forceBase64: true",
    "/node/files/uploadBase64",
    "TEXT_ENCODING_OPTIONS",
    "detectTextEncoding",
    "decodeTextBytes",
    "encodeTextBytes",
    "normalizeFindHistory",
    "recordFindQuery",
    "orbitdesk:editor:find-history:v1",
    "data-od-terminal-copy-output",
    "commandOutputBlocks",
    "createSessionController",
    "data-od-editor-merge-toggle",
    "data-od-editor-merge-apply",
    "data-od-editor-merge-use-remote",
    "mergeThreeWayText",
    "skipMerge"
  ]) {
    assert.match(desktop, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(desktop, /detectedEncoding/);
  assert.match(desktop, /currentSavePayload/);
  assert.match(desktop, /renderFindHighlights/);
  assert.match(desktop, /MAX_FIND_HIGHLIGHT_MATCHES/);
  assert.match(desktop, /translateToString/);
  assert.match(css, /\.od-editor-find-history\s*\{/);
  assert.match(css, /\.od-editor-find-layer\s*\{/);
  assert.match(css, /\.od-find-match\s*\{/);
  assert.match(css, /\.od-find-match\.is-current\s*\{/);
  assert.match(css, /\.od-editor-merge-slot\s*\{/);
  assert.match(css, /\.od-merge-panel\s*\{/);
  assert.match(css, /\.od-merge-text\s*\{/);
  for (const token of [
    "TEXT_ENCODING_OPTIONS",
    "normalizeTextEncoding",
    "detectTextEncoding",
    "base64ToBytes",
    "decodeTextBytes",
    "encodeTextBytes",
    "normalizeFindHistory",
    "recordFindQuery",
    "gb18030"
  ]) {
    assert.match(tools, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(advanced, /mergeThreeWayText/);
});
