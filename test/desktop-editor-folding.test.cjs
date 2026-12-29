const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

test("desktop editor wires fold gutter, toolbar, read-only fold overlay and return action", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  const foldingCss = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "editor-advanced.css"),
    "utf8"
  );
  const html = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "index.html"),
    "utf8"
  );
  for (const token of [
    "data-od-editor-fold-toggle",
    "data-od-editor-fold-banner",
    "data-od-editor-fold-exit",
    "data-od-editor-fold-line",
    "Alt+Shift+F",
    "detectFoldRanges",
    "buildFoldedTextModel",
    "toggleFoldStart",
    "refreshFoldRanges",
    "toggleAllFolds",
    "enterFoldView",
    "exitFoldView",
    "is-folded"
  ]) {
    assert.match(desktop, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(desktop, /data-od-editor-fold-line="\$\{range\.startLine\}"/);
  assert.match(desktop, /editorStage\?\.classList\.add\("is-folded"\)/);
  assert.match(desktop, /textarea\.readOnly = true/);
  assert.match(desktop, /placeholder: \(count\) =>/);
  assert.match(css, /\.od-editor-main\.is-foldable \.od-editor-lines\s*\{/);
  assert.match(css, /\.od-editor-fold-banner\s*\{/);
  assert.match(css, /\.od-editor-fold-banner\[hidden\]\s*\{/);
  assert.match(css, /\.te-editor-stage\.is-folded > \.te-editor-highlight\s*\{/);
  assert.match(css, /\.te-editor-stage\.is-folded > \.od-editor-text\.te-editor-input\s*\{/);
  assert.match(foldingCss, /\.od-editor-fold-btn\s*\{/);
  assert.match(foldingCss, /\.od-editor-gutter-row\s*\{/);
  assert.match(html, /href="\.\/editor-advanced\.css"/);
});
