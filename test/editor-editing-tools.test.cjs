const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const tools = require("../src/renderer/terminal-editor-tools.js");

test("bracket matching handles nested brackets, cursor adjacency and positions", () => {
  const text = "function run() {\n  if (a[1] > 0) { return (a[0] + 2); }\n}";
  const open = text.indexOf("(");
  const inner = tools.findMatchingBracket(text, open + 1, { language: "javascript" });
  assert.equal(inner.ok, true);
  assert.equal(inner.matched, true);
  assert.equal(inner.openIndex, open);
  assert.equal(inner.opener, "(");
  assert.equal(inner.closer, ")");
  assert.equal(inner.line, 1);
  assert.equal(inner.column, open + 1);

  const close = inner.closeIndex;
  const reverse = tools.findMatchingBracket(text, close, { language: "javascript" });
  assert.equal(reverse.matched, true);
  assert.equal(reverse.openIndex, open);
  assert.equal(reverse.closeIndex, close);

  const arrayClose = text.lastIndexOf("]");
  const arrayMatch = tools.findMatchingBracket(text, arrayClose + 1, { language: "javascript" });
  assert.equal(arrayMatch.matched, true);
  assert.equal(text[arrayMatch.openIndex], "[");

  const noBracket = tools.findMatchingBracket("abc", 1, { language: "javascript" });
  assert.equal(noBracket.ok, true);
  assert.equal(noBracket.matched, false);
  assert.equal(noBracket.bracketIndex, -1);
});

test("bracket matching ignores brackets in strings and comments", () => {
  const text = 'const s = "(";\nconst t = \'[\';\n// ) ] }\nconst v = { a: 1 };';
  const open = text.lastIndexOf("{");
  const matched = tools.findMatchingBracket(text, open + 1, { language: "javascript" });
  assert.equal(matched.matched, true);
  assert.equal(matched.openIndex, open);
  assert.equal(matched.closeIndex, text.lastIndexOf("}"));

  const fake = text.indexOf("(") + 1;
  const fakeMatch = tools.findMatchingBracket(text, fake, { language: "javascript" });
  assert.equal(fakeMatch.matched, false);
});

test("toggle line comment comments and uncomments selections", () => {
  const text = "if (a) {\n  run();\n  stop();\n}";
  const start = text.indexOf("  run();");
  const end = text.indexOf("\n}");
  const commented = tools.toggleLineComment(text, start, end, "javascript");
  assert.equal(commented.ok, true);
  assert.equal(commented.changed, true);
  assert.equal(commented.action, "comment");
  assert.equal(commented.text, "if (a) {\n  // run();\n  // stop();\n}");
  const restored = tools.toggleLineComment(
    commented.text,
    commented.selectionStart,
    commented.selectionEnd,
    "javascript"
  );
  assert.equal(restored.action, "uncomment");
  assert.equal(restored.text, text);
});

test("toggle line comment handles hash, SQL and block-style comments", () => {
  const py = tools.toggleLineComment("print(1)\nprint(2)", 0, 19, "python");
  assert.equal(py.text, "# print(1)\n# print(2)");
  assert.equal(tools.toggleLineComment(py.text, 0, py.text.length, "python").text, "print(1)\nprint(2)");

  const sql = tools.toggleLineComment("select 1;\nselect 2;", 0, 19, "sql");
  assert.equal(sql.text, "-- select 1;\n-- select 2;");

  const html = tools.toggleLineComment("<div>hi</div>", 0, 13, "html");
  assert.equal(html.text, "<!-- <div>hi</div> -->");
  assert.equal(tools.toggleLineComment(html.text, 0, html.text.length, "html").text, "<div>hi</div>");
});

test("toggle comment skips empty lines and preserves CRLF", () => {
  const text = "a\r\n\r\nb\r\n";
  const result = tools.toggleLineComment(text, 0, text.length, "shell");
  assert.equal(result.text, "# a\r\n\r\n# b\r\n");
  assert.equal(tools.toggleLineComment(result.text, 0, result.text.length, "shell").text, text);
  const empty = tools.toggleLineComment("\r\n\r\n", 0, 4, "shell");
  assert.equal(empty.changed, false);
  assert.equal(empty.action, "none");
});

test("indent and outdent operate on selected lines and preserve selection", () => {
  const text = "a\nb\nc\n";
  const indented = tools.indentLines(text, 0, 3, {
    direction: "indent",
    indentText: "  "
  });
  assert.equal(indented.text, "  a\n  b\nc\n");
  assert.equal(indented.changed, true);
  const outdented = tools.indentLines(indented.text, indented.selectionStart, indented.selectionEnd, {
    direction: "outdent",
    indentText: "  "
  });
  assert.equal(outdented.text, text);
  const tabs = tools.indentLines("x\ny", 0, 1, { indentText: "    " });
  assert.equal(tabs.text, "    x\ny");
  const noChange = tools.indentLines("a", 0, 1, { direction: "outdent" });
  assert.equal(noChange.changed, false);
});

test("duplicate lines handles EOF newline state and selects the copy", () => {
  const noNewline = tools.duplicateLines("a\nb", 0, 1);
  assert.equal(noNewline.text, "a\na\nb");
  assert.equal(noNewline.text.slice(noNewline.selectionStart, noNewline.selectionEnd), "a");

  const lastLine = tools.duplicateLines("a\nb", 2, 3);
  assert.equal(lastLine.text, "a\nb\nb");
  assert.equal(lastLine.text.slice(lastLine.selectionStart, lastLine.selectionEnd), "b");

  const withNewline = tools.duplicateLines("a\nb\n", 2, 4);
  assert.equal(withNewline.text, "a\nb\nb\n");
  const sentinel = tools.duplicateLines("a\n", 2, 2);
  assert.equal(sentinel.changed, false);
});

test("move lines swaps content within fixed newline slots and respects boundaries", () => {
  const base = "a\r\nb\r\nc";
  const movedUp = tools.moveLines(base, 3, 3, "up");
  assert.equal(movedUp.text, "b\r\na\r\nc");
  assert.equal(movedUp.text.slice(movedUp.selectionStart, movedUp.selectionEnd), "b");
  const movedBack = tools.moveLines(movedUp.text, movedUp.selectionStart, movedUp.selectionEnd, "down");
  assert.equal(movedBack.text, base);

  const down = tools.moveLines("a\nb\nc\n", 0, 1, "down");
  assert.equal(down.text, "b\na\nc\n");
  assert.equal(tools.moveLines("a", 0, 1, "up").changed, false);
  assert.equal(tools.moveLines("a", 0, 1, "down").changed, false);
  const multi = tools.moveLines("a\nb\nc\nd\n", 2, 5, "down");
  assert.equal(multi.text, "a\nd\nb\nc\n");
  assert.equal(multi.text.slice(multi.selectionStart, multi.selectionEnd), "b\nc");
});

test("editor UI wires bracket highlights and quick editing shortcuts", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "editor-advanced.css"),
    "utf8"
  );
  assert.match(desktop, /data-od-editor-bracket-layer/);
  assert.match(desktop, /renderBracketHighlights/);
  assert.match(desktop, /findMatchingBracket/);
  assert.match(desktop, /toggleLineComment/);
  assert.match(desktop, /indentLines/);
  assert.match(desktop, /duplicateLines/);
  assert.match(desktop, /moveLines/);
  assert.match(desktop, /event\.code === "Backslash"/);
  assert.match(desktop, /event\.shiftKey &&\s*event\.key\.toLowerCase\(\) === "d"/);
  assert.match(css, /\.od-bracket-layer\s*\{/);
  assert.match(css, /\.od-bracket-match\.is-unmatched\s*\{/);
});
