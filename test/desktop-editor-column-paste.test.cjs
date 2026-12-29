const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

test("desktop editor wires Option/Alt column selection and rectangular paste preview", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "editor-advanced.css"),
    "utf8"
  );
  for (const token of [
    "data-od-editor-paste-preview",
    "startColumnDrag",
    "buildColumnDragIndex",
    "measureColumnDragLine",
    "columnPositionFromPoint",
    "is-column-selecting",
    "rectangularPastePlan",
    "showPastePreview",
    "confirmPastePreview",
    "pasteRectangular",
    "data-od-paste-confirm",
    "data-od-paste-cancel",
    "data-od-paste-close",
    "Option/Alt 拖拽列选择"
  ]) {
    assert.match(desktop, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  assert.match(
    desktop,
    /textarea\.addEventListener\("mousedown"[\s\S]{0,260}event\.altKey && startColumnDrag\(event\)/
  );
  assert.match(
    desktop,
    /textarea\.addEventListener\("paste"[\s\S]{0,900}showPastePreview\(text\)[\s\S]{0,220}replaceSelections\(text\)/
  );
  assert.match(
    desktop,
    /const clearMultiCursor[\s\S]{0,120}closePastePreview\(false\)/
  );
  assert.match(
    desktop,
    /pastePreviewHost\?\.addEventListener\("keydown"[\s\S]{0,420}Escape/
  );
  assert.match(desktop, /if \(nextText !== previousText\) textarea\.value = nextText/);
  assert.match(
    desktop,
    /if \(nextText !== previousText\)[\s\S]{0,120}syncTextarea\(\)/
  );
  assert.match(desktop, /previewSnippet\(assignment\.text/);
  assert.match(desktop, /trapModalFocus\(event, pastePreviewHost\)/);
  assert.match(css, /\.te-editor-stage\.is-column-selecting\s*>\s*\.od-editor-text/);
  assert.match(css, /\.od-editor-paste-preview\s*\{/);
  assert.match(css, /\.od-paste-preview-card\s*\{/);
  assert.match(css, /\.od-paste-preview-row\s*\{/);
  assert.match(css, /\.od-paste-preview-row\.is-skip\s*\{/);
  assert.match(css, /@media \(max-width: 720px\)/);
});
