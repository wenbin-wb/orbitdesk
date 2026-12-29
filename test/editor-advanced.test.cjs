const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const {
  VERSION,
  LIMITS,
  diffText,
  createMultiCursorModel,
  columnSelections,
  lineColumnAtOffset,
  rectangularPastePlan,
  normalizeSelections,
  escapeHtml,
  utf8ByteLength
} = require("../src/renderer/editor-advanced.js");

const rendererPath = path.join(__dirname, "..", "src", "renderer");

test("diffText returns structured LCS hunks, line numbers and safe HTML", () => {
  const oldText = [
    `const title = "<b>Old</b>";`,
    "function greet() {",
    `  return "hi";`,
    "}",
    "// unchanged"
  ].join("\n");
  const newText = [
    `const title = "<b>Old</b>";`,
    "function greet(name) {",
    `  return "hi";`,
    `  console.log("<script>alert(1)</script>");`,
    "}",
    "// unchanged"
  ].join("\n");
  const result = diffText(oldText, newText, { contextLines: 1 });
  assert.equal(result.ok, true);
  assert.equal(result.fallback, false);
  assert.equal(result.truncated, false);
  assert.equal(result.limit, "");
  assert.equal(result.allEqual, false);
  assert.equal(result.stats.algorithm, "lcs");
  assert.equal(result.stats.oldLines, 5);
  assert.equal(result.stats.newLines, 6);
  assert.equal(result.stats.addedLines, 2);
  assert.equal(result.stats.removedLines, 1);
  assert.equal(result.stats.equalLines, 4);
  assert.equal(result.hunks.length, 1);
  const hunk = result.hunks[0];
  assert.equal(hunk.id, "hunk-1");
  assert.equal(hunk.oldStart, 1);
  assert.equal(hunk.oldCount, 4);
  assert.equal(hunk.newStart, 1);
  assert.equal(hunk.newCount, 5);
  assert.equal(hunk.header, "@@ -1,4 +1,5 @@");
  assert.deepEqual(
    hunk.lines.map((line) => line.type),
    ["equal", "remove", "add", "equal", "add", "equal"]
  );
  assert.deepEqual(
    hunk.lines.map((line) => [line.oldLine, line.newLine]),
    [
      [1, 1],
      [2, null],
      [null, 2],
      [3, 3],
      [null, 4],
      [4, 5]
    ]
  );
  assert.equal(result.lines.length, hunk.lines.length);
  assert.equal(result.lines[0].hunkIndex, 0);
  assert.equal(result.lines[3].text, `  return "hi";`);
  assert.equal(result.lines[4].text, `  console.log("<script>alert(1)</script>");`);
  assert.match(result.lines[4].html, /&lt;script&gt;alert\(1\)&lt;\/script&gt;/);

  assert.match(result.html, /data-diff-fallback="false"/);
  assert.match(result.html, /class="od-diff-hunks"/);
  assert.match(result.html, /data-diff-type="remove"/);
  assert.match(result.html, /data-diff-type="add"/);
  assert.doesNotMatch(result.html, /<script[^>]*>alert\(1\)<\/script>/i);
  assert.doesNotMatch(result.html, /<b>Old<\/b>/i);
  assert.match(result.html, /&lt;b&gt;Old&lt;\/b&gt;/);
  assert.equal(result.stats.outputBytes, Buffer.byteLength(result.html, "utf8"));
});

test("diffText handles identical text, CRLF and pure insert or delete line numbers", () => {
  const identical = diffText("a\r\nb\r\n", "a\nb\n");
  assert.equal(identical.allEqual, true);
  assert.equal(identical.truncated, false);
  assert.equal(identical.fallback, false);
  assert.deepEqual(identical.hunks, []);
  assert.deepEqual(identical.lines, []);
  assert.equal(identical.stats.equalLines, 2);
  assert.equal(identical.stats.eofNewlineChanged, false);
  assert.match(identical.html, /没有行级差异/);

  const newlineOnly = diffText("a", "a\n");
  assert.equal(newlineOnly.allEqual, true);
  assert.equal(newlineOnly.stats.eofNewlineChanged, true);
  assert.equal(newlineOnly.hunks.length, 0);

  const inserted = diffText("", "one\ntwo");
  assert.equal(inserted.hunks.length, 1);
  assert.equal(inserted.hunks[0].header, "@@ -0,0 +1,2 @@");
  assert.deepEqual(
    inserted.hunks[0].lines.map((line) => [line.type, line.oldLine, line.newLine]),
    [
      ["add", null, 1],
      ["add", null, 2]
    ]
  );

  const removed = diffText("one\ntwo", "");
  assert.equal(removed.hunks.length, 1);
  assert.equal(removed.hunks[0].header, "@@ -1,2 +0,0 @@");
  assert.deepEqual(
    removed.hunks[0].lines.map((line) => [line.type, line.oldLine, line.newLine]),
    [
      ["remove", 1, null],
      ["remove", 2, null]
    ]
  );

  const middleInsert = diffText("a\nb", "a\nx\nb", { contextLines: 0 });
  assert.equal(middleInsert.hunks[0].header, "@@ -1,0 +2,1 @@");
  const middleRemove = diffText("a\nx\nb", "a\nb", { contextLines: 0 });
  assert.equal(middleRemove.hunks[0].header, "@@ -2,1 +1,0 @@");

  const repeated = diffText("A\nB\nA\nC\nA", "A\nA\nB\nC\nA", {
    contextLines: 0
  });
  assert.equal(repeated.stats.equalLines, 4);
  assert.equal(repeated.stats.addedLines, 1);
  assert.equal(repeated.stats.removedLines, 1);
});

test("diffText splits and merges hunks according to context", () => {
  const original = Array.from({ length: 12 }, (_, index) => `line-${index}`);
  const changed = [...original];
  changed[1] = "line-one";
  changed[9] = "line-nine";
  const separated = diffText(original.join("\n"), changed.join("\n"), {
    contextLines: 1
  });
  assert.equal(separated.hunks.length, 2);
  assert.equal(separated.hunks[0].oldStart, 1);
  assert.equal(separated.hunks[0].lines.length, 4);
  assert.equal(separated.hunks[0].oldCount, 3);
  assert.equal(separated.hunks[0].newCount, 3);
  assert.equal(separated.hunks[1].oldStart, 9);
  assert.equal(separated.hunks[1].lines.length, 4);
  assert.equal(separated.hunks[1].oldCount, 3);
  assert.equal(separated.hunks[1].newCount, 3);

  const merged = diffText(original.join("\n"), changed.join("\n"), {
    contextLines: 4
  });
  assert.equal(merged.hunks.length, 1);
  assert.equal(merged.hunks[0].lines.length, 14);
  assert.equal(merged.hunks[0].oldCount, 12);
  assert.equal(merged.hunks[0].newCount, 12);
});

test("diffText falls back gracefully for size, line, cell and complexity limits", () => {
  const twoMiB = 2 * 1024 * 1024;
  assert.equal(LIMITS.textBytes, twoMiB);
  const large = "a".repeat(twoMiB);
  const identicalLarge = diffText(large, large);
  assert.equal(identicalLarge.fallback, false);
  assert.equal(identicalLarge.allEqual, true);

  const oversized = diffText(large, `${large}b`);
  assert.equal(oversized.fallback, true);
  assert.equal(oversized.truncated, true);
  assert.equal(oversized.limit, "input-size");
  assert.equal(oversized.limits.includes("input-size"), true);
  assert.equal(oversized.stats.oldBytes, twoMiB);
  assert.equal(oversized.stats.newBytes, twoMiB + 1);
  assert.equal(oversized.lines.some((line) => line.textTruncated), true);
  assert.match(oversized.html, /data-diff-fallback="true"/);
  assert.match(oversized.html, /data-diff-truncated="true"/);

  const smallLimit = diffText("1234567890", "1234567890", {
    maxTextBytes: 10
  });
  assert.equal(smallLimit.fallback, false);
  const lowerLimit = diffText("1234567890x", "1234567890y", {
    maxTextBytes: 10
  });
  assert.equal(lowerLimit.fallback, true);
  assert.equal(lowerLimit.limit, "input-size");

  const tooManyLines = diffText("1\n2\n3\n4", "1\n2\n3\n5", {
    maxLines: 3
  });
  assert.equal(tooManyLines.fallback, true);
  assert.equal(tooManyLines.truncated, true);
  assert.equal(tooManyLines.limit, "line-limit");
  assert.equal(tooManyLines.stats.sampled, true);
  assert.equal(tooManyLines.hunks.length, 1);

  const tooManyCells = diffText("a\nb\nc\nd", "w\nx\ny\nz", {
    maxCells: 10
  });
  assert.equal(tooManyCells.fallback, true);
  assert.equal(tooManyCells.limit, "cell-limit");
  assert.equal(tooManyCells.stats.cells, 25);
  assert.equal(tooManyCells.hunks.length, 1);
  assert.equal(tooManyCells.hunks[0].lines.length, 8);

  const tooComplex = diffText("a\nb\nc\nd", "w\nx\ny\nz", {
    maxOperations: 3
  });
  assert.equal(tooComplex.fallback, true);
  assert.equal(tooComplex.limit, "complexity-limit");
  assert.equal(tooComplex.hunks[0].lines.length, 8);
});

test("diffText limits output lines, hunks, bytes and long display lines", () => {
  const oldText = Array.from({ length: 10 }, (_, index) => `old-${index}`).join("\n");
  const newText = Array.from({ length: 10 }, (_, index) => `new-${index}`).join("\n");

  const lineLimited = diffText(oldText, newText, {
    contextLines: 0,
    maxOutputLines: 3
  });
  assert.equal(lineLimited.truncated, true);
  assert.equal(lineLimited.limit, "output-lines");
  assert.equal(lineLimited.lines.length, 3);
  assert.equal(lineLimited.stats.outputLines, 3);
  assert.equal(lineLimited.limits.includes("output-lines"), true);

  const base = Array.from({ length: 12 }, (_, index) => `line-${index}`);
  const twoChanges = [...base];
  twoChanges[1] = "changed-one";
  twoChanges[9] = "changed-nine";
  const hunkLimited = diffText(base.join("\n"), twoChanges.join("\n"), {
    contextLines: 0,
    maxHunks: 1
  });
  assert.equal(hunkLimited.hunks.length, 1);
  assert.equal(hunkLimited.truncated, true);
  assert.equal(hunkLimited.limit, "output-hunks");
  assert.equal(hunkLimited.limits.includes("output-hunks"), true);

  const byteLimited = diffText(oldText, newText, {
    contextLines: 0,
    maxOutputBytes: 700
  });
  assert.equal(byteLimited.truncated, true);
  assert.equal(byteLimited.limits.includes("output-bytes"), true);
  assert.ok(byteLimited.stats.outputBytes <= 700);
  assert.equal(byteLimited.stats.outputBytes, Buffer.byteLength(byteLimited.html, "utf8"));
  assert.match(byteLimited.html, /差异已简化或截断/);

  const longLine = diffText("a".repeat(100), "b".repeat(100), {
    contextLines: 0,
    maxLineChars: 32
  });
  assert.equal(longLine.truncated, true);
  assert.equal(longLine.limit, "line-length");
  assert.equal(longLine.lines.length, 2);
  assert.equal(longLine.lines.every((line) => line.textTruncated), true);
  assert.equal(longLine.lines.every((line) => line.text.length === 33), true);
  assert.equal(longLine.lines.every((line) => line.fullLength === 100), true);
  assert.equal(longLine.lines.every((line) => line.text.endsWith("…")), true);

  const emojiLine = diffText("😀".repeat(40), "b".repeat(40), {
    contextLines: 0,
    maxLineChars: 32
  });
  const emojiText = emojiLine.lines.find((line) => line.text.startsWith("😀")).text;
  assert.equal(emojiText, `${"😀".repeat(32)}…`);
  assert.equal(Array.from(emojiText).length, 33);
});

test("diffText escapes hostile external text in every HTML fragment", () => {
  const oldText = [
    `<img src=x onerror='boom(&"x")'>`,
    `line </code></div><script>alert('X')</script>`,
    `& < > " ' \``
  ].join("\n");
  const newText = [
    `<svg/onload=alert(1)>`,
    `<script>alert("Y")</script>`,
    `& < > " ' \``
  ].join("\n");
  const result = diffText(oldText, newText, { contextLines: 1 });
  assert.equal(result.fallback, false);
  assert.equal(result.truncated, false);
  assert.doesNotMatch(result.html, /<script/i);
  assert.doesNotMatch(result.html, /<img/i);
  assert.doesNotMatch(result.html, /<svg/i);
  assert.match(result.html, /&lt;script&gt;alert\(&quot;Y&quot;\)&lt;\/script&gt;/);
  assert.match(result.html, /&lt;img src=x onerror=&#39;boom\(&amp;&quot;x&quot;\)&#39;&gt;/);
  assert.match(result.html, /&lt;svg\/onload=alert\(1\)&gt;/);
  assert.match(result.html, /&amp; &lt; &gt; &quot; &#39; `/);
  for (const line of result.lines) {
    assert.doesNotMatch(line.html, /<script/i);
    assert.doesNotMatch(line.html, /<img/i);
    assert.doesNotMatch(line.html, /<svg/i);
  }
  assert.equal(escapeHtml(`<a href="x">&'</a>`), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;&lt;/a&gt;");
});

test("columnSelections builds Unicode-safe rectangular ranges and validates input", () => {
  const text = "abcd\nxy\nabcdef";
  const selections = columnSelections(text, {
    startLine: 0,
    endLine: 2,
    startColumn: 1,
    endColumn: 3
  });
  assert.deepEqual(selections, [
    { start: 1, end: 3 },
    { start: 6, end: 7 },
    { start: 9, end: 11 }
  ]);
  assert.deepEqual(
    selections.map((selection) => text.slice(selection.start, selection.end)),
    ["bc", "y", "bc"]
  );

  const reversed = columnSelections(text, {
    from: { line: 2, column: 3 },
    to: { line: 0, column: 1 }
  });
  assert.deepEqual(reversed, selections);

  const emoji = "a😀b\nz";
  const emojiSelection = columnSelections(emoji, {
    startLine: 0,
    endLine: 0,
    startColumn: 1,
    endColumn: 2
  });
  assert.deepEqual(emojiSelection, [{ start: 1, end: 3 }]);
  assert.equal(emoji.slice(1, 3), "😀");

  const clamped = columnSelections("a\nabcd", {
    startLine: 0,
    endLine: 1,
    startColumn: 5,
    endColumn: 8
  });
  assert.deepEqual(clamped, [
    { start: 1, end: 1 },
    { start: 6, end: 6 }
  ]);

  const crlf = columnSelections("abc\r\ndef", {
    startLine: 0,
    endLine: 1,
    startColumn: 0,
    endColumn: 3
  });
  assert.equal("abc\r\ndef".slice(crlf[0].start, crlf[0].end), "abc");
  assert.equal("abc\r\ndef".slice(crlf[1].start, crlf[1].end), "def");

  assert.throws(
    () => columnSelections(123, { startLine: 0, endLine: 0, startColumn: 0, endColumn: 1 }),
    { code: "INVALID_TEXT" }
  );
  assert.throws(
    () => columnSelections(
      "a".repeat(2 * 1024 * 1024 + 1),
      { startLine: 0, endLine: 0, startColumn: 0, endColumn: 1 }
    ),
    { code: "TEXT_LIMIT" }
  );
  assert.throws(
    () => columnSelections(text, { startLine: -1, endLine: 0, startColumn: 0, endColumn: 1 }),
    { code: "INVALID_RANGE" }
  );
  assert.throws(
    () => columnSelections(text, { startLine: 0, endLine: 9, startColumn: 0, endColumn: 1 }),
    { code: "INVALID_RANGE" }
  );
  assert.throws(
    () => columnSelections(text, { startLine: 0, endLine: 0.5, startColumn: 0, endColumn: 1 }),
    { code: "INVALID_RANGE" }
  );
  assert.throws(
    () => columnSelections(text, { startLine: 0, endLine: 2, startColumn: 0, endColumn: 1 }, {
      cursorLimit: 2
    }),
    { code: "SELECTION_LIMIT" }
  );
});

test("lineColumnAtOffset maps Unicode-safe offsets to zero-based positions", () => {
  const text = "abcd\nxy\nabcdef";
  assert.deepEqual(lineColumnAtOffset(text, 0), { line: 0, column: 0, offset: 0 });
  assert.deepEqual(lineColumnAtOffset(text, 3), { line: 0, column: 3, offset: 3 });
  assert.deepEqual(lineColumnAtOffset(text, 5), { line: 1, column: 0, offset: 5 });
  assert.deepEqual(lineColumnAtOffset(text, 8), { line: 2, column: 0, offset: 8 });
  assert.deepEqual(lineColumnAtOffset(text, 14), { line: 2, column: 6, offset: 14 });
  assert.deepEqual(lineColumnAtOffset("a😀b", 3), { line: 0, column: 2, offset: 3 });
  assert.deepEqual(lineColumnAtOffset("a😀b", 2), { line: 0, column: 1, offset: 1 });
  assert.throws(() => lineColumnAtOffset(text, -1), { code: "INVALID_OFFSET" });
  assert.throws(() => lineColumnAtOffset(text, 15), { code: "INVALID_OFFSET" });
});

test("rectangularPastePlan distributes clipboard lines and preserves trailing newlines", () => {
  const text = "abcd\nxy\nabcdef";
  const selections = columnSelections(text, {
    startLine: 0,
    endLine: 2,
    startColumn: 1,
    endColumn: 3
  });
  const plan = rectangularPastePlan(text, selections, "11\r\n22\r\n33");
  assert.equal(plan.ok, true);
  assert.equal(plan.multiline, true);
  assert.equal(plan.lineCount, 3);
  assert.equal(plan.selectionCount, 3);
  assert.equal(plan.appendedCount, 0);
  assert.equal(plan.skippedCount, 0);
  assert.deepEqual(plan.assignments.map((item) => item.text), ["11", "22", "33"]);
  assert.deepEqual(
    plan.assignments.map((item) => [item.line, item.column]),
    [[0, 1], [1, 1], [2, 1]]
  );
  assert.deepEqual(plan.assignments[1].selection, { start: 6, end: 7 });

  const trailing = rectangularPastePlan(
    "abc\ndef",
    columnSelections("abc\ndef", {
      startLine: 0,
      endLine: 1,
      startColumn: 0,
      endColumn: 1
    }),
    "A\r\nB\r\n"
  );
  assert.deepEqual(trailing.assignments.map((item) => item.text), ["A", "B\n"]);
  assert.equal(trailing.appendedCount, 1);

  const fewer = rectangularPastePlan(
    "a\nb\nc",
    columnSelections("a\nb\nc", {
      startLine: 0,
      endLine: 2,
      startColumn: 0,
      endColumn: 1
    }),
    "X\nY"
  );
  assert.deepEqual(fewer.assignments.map((item) => item.text), ["X", "Y", ""]);
  assert.deepEqual(fewer.assignments.map((item) => item.skip), [false, false, true]);
  assert.equal(fewer.skippedCount, 1);

  const singleLine = rectangularPastePlan(
    "a\nb",
    columnSelections("a\nb", {
      startLine: 0,
      endLine: 1,
      startColumn: 0,
      endColumn: 1
    }),
    "Z"
  );
  assert.equal(singleLine.multiline, false);
  assert.deepEqual(singleLine.assignments.map((item) => item.text), ["Z", "Z"]);
  assert.equal(singleLine.skippedCount, 0);

  assert.throws(
    () => rectangularPastePlan(text, selections, 42),
    { code: "INVALID_CLIPBOARD" }
  );
  assert.throws(
    () => rectangularPastePlan(text, selections, "x".repeat(2 * 1024 * 1024 + 1)),
    { code: "TEXT_LIMIT" }
  );
});

test("multi-cursor model validates text, selections and hard limits", () => {
  assert.equal(VERSION, "1.0.0");
  assert.equal(LIMITS.cursors, 200);
  assert.throws(() => createMultiCursorModel(42), { code: "INVALID_TEXT" });
  assert.throws(
    () => createMultiCursorModel("a".repeat(2 * 1024 * 1024 + 1)),
    { code: "TEXT_LIMIT" }
  );
  assert.throws(
    () => createMultiCursorModel("abc", { selections: [{ start: -1, end: 0 }] }),
    { code: "INVALID_SELECTION" }
  );
  assert.throws(
    () => createMultiCursorModel("abc", { selections: [{ start: 0, end: 4 }] }),
    { code: "INVALID_SELECTION" }
  );
  assert.throws(
    () => createMultiCursorModel("abc", { selections: [{ start: 0, end: 2 }, { start: 1, end: 3 }] }),
    { code: "OVERLAPPING_SELECTIONS" }
  );
  assert.throws(
    () => createMultiCursorModel("abc", { selections: [{ start: 1, end: 1 }, { start: 1, end: 1 }] }),
    { code: "OVERLAPPING_SELECTIONS" }
  );
  const tooMany = Array.from({ length: 201 }, (_, index) => ({
    start: index,
    end: index
  }));
  assert.throws(
    () => normalizeSelections(tooMany, " ".repeat(201)),
    { code: "SELECTION_LIMIT" }
  );
  assert.deepEqual(
    normalizeSelections([{ anchor: 4, head: 2 }], "abcdef"),
    [{ start: 2, end: 4 }]
  );
  assert.throws(
    () => normalizeSelections([], "abc"),
    { code: "INVALID_SELECTION" }
  );
  const initial = createMultiCursorModel("abc", {
    selections: [{ start: 1, end: 2 }, { start: 3, end: 3 }]
  }).getState();
  assert.equal(initial.text, "abc");
  assert.deepEqual(initial.selections, [
    { start: 1, end: 2 },
    { start: 3, end: 3 }
  ]);
  assert.equal(initial.canUndo, false);
  assert.equal(utf8ByteLength("é😀"), 6);
});

test("Cmd/Ctrl+D selects the word and appends next literal occurrences", () => {
  const model = createMultiCursorModel("foo bar foo baz foo");
  const first = model.addNextOccurrence();
  assert.equal(first.added, true);
  assert.equal(first.target, "foo");
  assert.deepEqual(first.selections, [{ start: 0, end: 3 }]);
  const second = model.addNextOccurrence();
  assert.deepEqual(second.selections, [
    { start: 0, end: 3 },
    { start: 8, end: 11 }
  ]);
  const third = model.addNextOccurrence();
  assert.deepEqual(third.selections, [
    { start: 0, end: 3 },
    { start: 8, end: 11 },
    { start: 16, end: 19 }
  ]);
  const exhausted = model.addNextOccurrence();
  assert.equal(exhausted.added, false);
  assert.equal(exhausted.changed, false);
  assert.deepEqual(exhausted.selections, third.selections);

  const inWord = createMultiCursorModel("one two", {
    selections: [{ start: 1, end: 1 }]
  });
  const word = inWord.addNextOccurrence();
  assert.equal(word.target, "one");
  assert.deepEqual(word.selections, [{ start: 0, end: 3 }]);

  const atWhitespace = createMultiCursorModel("  word", {
    selections: [{ start: 0, end: 0 }]
  });
  assert.deepEqual(atWhitespace.addNextOccurrence().selections, [
    { start: 2, end: 6 }
  ]);
  const punctuationOnly = createMultiCursorModel("---");
  assert.equal(punctuationOnly.addNextOccurrence().added, false);

  const noWrap = createMultiCursorModel("foo x foo", {
    selections: [{ start: 6, end: 9 }]
  });
  assert.equal(noWrap.addNextOccurrence({ wrap: false }).added, false);
  const wrap = createMultiCursorModel("foo x foo", {
    selections: [{ start: 6, end: 9 }]
  });
  assert.deepEqual(wrap.addNextOccurrence({ wrap: true }).selections, [
    { start: 0, end: 3 },
    { start: 6, end: 9 }
  ]);

  const caseSensitive = createMultiCursorModel("Foo foo", {
    selections: [{ start: 0, end: 3 }]
  });
  assert.equal(caseSensitive.addNextOccurrence().added, false);

  const limited = createMultiCursorModel("a a a", { cursorLimit: 2 });
  limited.addNextOccurrence();
  limited.addNextOccurrence();
  const before = limited.getState();
  assert.throws(
    () => limited.addNextOccurrence(),
    { code: "SELECTION_LIMIT" }
  );
  assert.deepEqual(limited.getState(), before);
});

test("batch insert, replace and delete update text and cursor ranges", () => {
  const model = createMultiCursorModel("foo bar foo", {
    selections: [{ start: 0, end: 3 }, { start: 8, end: 11 }]
  });
  const replaced = model.insertText("X");
  assert.equal(replaced.text, "X bar X");
  assert.deepEqual(replaced.selections, [
    { start: 1, end: 1 },
    { start: 7, end: 7 }
  ]);
  assert.equal(replaced.changed, true);
  assert.equal(replaced.canUndo, true);

  const undone = model.undo();
  assert.equal(undone.text, "foo bar foo");
  assert.deepEqual(undone.selections, [
    { start: 0, end: 3 },
    { start: 8, end: 11 }
  ]);
  assert.equal(undone.canUndo, false);
  assert.equal(undone.canRedo, true);
  const redone = model.redo();
  assert.equal(redone.text, "X bar X");
  assert.deepEqual(redone.selections, [
    { start: 1, end: 1 },
    { start: 7, end: 7 }
  ]);

  const arrayModel = createMultiCursorModel("ab cd", {
    selections: [{ start: 0, end: 2 }, { start: 3, end: 5 }]
  });
  const arrayReplaced = arrayModel.replaceSelections(["one", "two!"]);
  assert.equal(arrayReplaced.text, "one two!");
  assert.deepEqual(arrayReplaced.selections, [
    { start: 3, end: 3 },
    { start: 8, end: 8 }
  ]);
  const callbackModel = createMultiCursorModel("ab ab", {
    selections: [{ start: 0, end: 2 }, { start: 3, end: 5 }]
  });
  assert.equal(
    callbackModel.replaceSelections((_selection, index) => String(index)).text,
    "0 1"
  );
  assert.throws(
    () => arrayModel.replaceSelections(["only-one"]),
    { code: "INVALID_REPLACEMENT" }
  );
  assert.throws(
    () => arrayModel.replaceSelections(12),
    { code: "INVALID_REPLACEMENT" }
  );
  assert.throws(
    () => callbackModel.replaceSelections(() => 1),
    { code: "INVALID_REPLACEMENT" }
  );
  assert.throws(
    () => arrayModel.insertText(null),
    { code: "INVALID_TEXT" }
  );

  const collapsed = createMultiCursorModel("ab", {
    selections: [{ start: 0, end: 0 }, { start: 2, end: 2 }]
  });
  const inserted = collapsed.insertText("X");
  assert.equal(inserted.text, "XabX");
  assert.deepEqual(inserted.selections, [
    { start: 1, end: 1 },
    { start: 4, end: 4 }
  ]);

  const deletion = createMultiCursorModel("abcdef", {
    selections: [{ start: 1, end: 3 }, { start: 5, end: 6 }]
  });
  const deleted = deletion.deleteSelections();
  assert.equal(deleted.text, "ade");
  assert.deepEqual(deleted.selections, [
    { start: 1, end: 1 },
    { start: 3, end: 3 }
  ]);
  assert.equal(deleted.deletedCharacters, 3);

  const emojiBack = createMultiCursorModel("a😀b", {
    selections: [{ start: 3, end: 3 }]
  });
  assert.equal(emojiBack.deleteSelections().text, "ab");
  const emojiForward = createMultiCursorModel("a😀b", {
    selections: [{ start: 1, end: 1 }]
  });
  assert.equal(
    emojiForward.deleteSelections({ direction: "forward" }).text,
    "ab"
  );

  const boundary = createMultiCursorModel("ab", {
    selections: [{ start: 0, end: 0 }, { start: 2, end: 2 }]
  });
  const boundaryDeleted = boundary.deleteSelections({ direction: "forward" });
  assert.equal(boundaryDeleted.text, "b");
  assert.deepEqual(boundaryDeleted.selections, [
    { start: 0, end: 0 },
    { start: 1, end: 1 }
  ]);
  assert.throws(
    () => boundary.deleteSelections({ direction: "sideways" }),
    { code: "INVALID_ARGUMENT" }
  );
});

test("undo and redo stacks restore snapshots and respect history limits", () => {
  const model = createMultiCursorModel("a", { historyLimit: 2 });
  model.setSelections([{ start: 1, end: 1 }]);
  model.insertText("b");
  model.insertText("c");
  model.insertText("d");
  assert.equal(model.getText(), "abcd");
  const undo1 = model.undo();
  assert.equal(undo1.text, "abc");
  const undo2 = model.undo();
  assert.equal(undo2.text, "ab");
  const undo3 = model.undo();
  assert.equal(undo3.changed, false);
  assert.equal(undo3.text, "ab");
  assert.equal(model.canUndo(), false);
  assert.equal(model.canRedo(), true);
  assert.equal(model.redo().text, "abc");
  assert.equal(model.redo().text, "abcd");
  assert.equal(model.redo().changed, false);

  model.undo();
  const branched = model.insertText("X");
  assert.equal(branched.text, "abcX");
  assert.equal(branched.canRedo, false);
  assert.equal(model.redo().changed, false);
  model.clearHistory();
  assert.equal(model.canUndo(), false);
  assert.equal(model.canRedo(), false);

  const limited = createMultiCursorModel("abcd", { maxTextBytes: 4 });
  limited.setSelections([{ start: 0, end: 0 }]);
  assert.throws(() => limited.insertText("x"), { code: "TEXT_LIMIT" });
  assert.equal(limited.getText(), "abcd");
  assert.equal(limited.canUndo(), false);
});

test("column selection integrates with batching, cursor limits and undo", () => {
  const model = createMultiCursorModel("abcd\nabcd\nabcd");
  const selected = model.selectColumns({
    startLine: 0,
    endLine: 2,
    startColumn: 1,
    endColumn: 3
  });
  assert.equal(selected.changed, true);
  assert.equal(selected.canUndo, false);
  assert.deepEqual(selected.selections, [
    { start: 1, end: 3 },
    { start: 6, end: 8 },
    { start: 11, end: 13 }
  ]);
  const replaced = model.insertText("_");
  assert.equal(replaced.text, "a_d\na_d\na_d");
  assert.deepEqual(replaced.selections, [
    { start: 2, end: 2 },
    { start: 6, end: 6 },
    { start: 10, end: 10 }
  ]);
  const restored = model.undo();
  assert.equal(restored.text, "abcd\nabcd\nabcd");
  assert.deepEqual(restored.selections, [
    { start: 1, end: 3 },
    { start: 6, end: 8 },
    { start: 11, end: 13 }
  ]);

  const limited = createMultiCursorModel("a\nb\nc", { cursorLimit: 2 });
  assert.throws(
    () => limited.selectColumns({
      startLine: 0,
      endLine: 2,
      startColumn: 0,
      endColumn: 1
    }),
    { code: "SELECTION_LIMIT" }
  );
  const invalidSet = createMultiCursorModel("abc");
  assert.throws(
    () => invalidSet.setSelections([{ start: 0, end: 2 }, { start: 1, end: 3 }]),
    { code: "OVERLAPPING_SELECTIONS" }
  );
});

test("multi-cursor model pastes rectangular text and preserves untouched selections", () => {
  const model = createMultiCursorModel("abcd\nxy\nabcdef");
  model.selectColumns({
    startLine: 0,
    endLine: 2,
    startColumn: 1,
    endColumn: 3
  });
  const pasted = model.pasteRectangular("11\r\n22\r\n33");
  assert.equal(pasted.changed, true);
  assert.equal(pasted.operation, "paste-rectangular");
  assert.equal(pasted.text, "a11d\nx22\na33def");
  assert.deepEqual(pasted.selections, [
    { start: 3, end: 3 },
    { start: 8, end: 8 },
    { start: 12, end: 12 }
  ]);
  const undone = model.undo();
  assert.equal(undone.text, "abcd\nxy\nabcdef");
  assert.deepEqual(undone.selections, [
    { start: 1, end: 3 },
    { start: 6, end: 7 },
    { start: 9, end: 11 }
  ]);
  const redone = model.redo();
  assert.equal(redone.text, "a11d\nx22\na33def");

  const partial = createMultiCursorModel("abc\ndef\nghi");
  partial.selectColumns({
    startLine: 0,
    endLine: 2,
    startColumn: 0,
    endColumn: 1
  });
  const partialPaste = partial.pasteRectangular("X\nY");
  assert.equal(partialPaste.text, "Xbc\nYef\nghi");
  assert.deepEqual(partialPaste.selections, [
    { start: 1, end: 1 },
    { start: 5, end: 5 },
    { start: 8, end: 9 }
  ]);

  const single = createMultiCursorModel("a\nb");
  single.selectColumns({
    startLine: 0,
    endLine: 1,
    startColumn: 0,
    endColumn: 1
  });
  assert.equal(single.pasteRectangular("Z").text, "Z\nZ");
  assert.throws(() => single.pasteRectangular(42), { code: "INVALID_CLIPBOARD" });
});

test("advanced module exposes pure browser API and CSS supports diff and multi-cursor", () => {
  const source = fs.readFileSync(path.join(rendererPath, "editor-advanced.js"), "utf8");
  const css = fs.readFileSync(path.join(rendererPath, "editor-advanced.css"), "utf8");
  assert.doesNotMatch(source, /\brequire\s*\(/);
  assert.doesNotMatch(source, /\beval\s*\(|new Function\b/);
  const context = { window: {}, console };
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "editor-advanced.js" });
  const browserApi = context.window.OrbitEditorAdvanced;
  assert.equal(typeof browserApi.diffText, "function");
  assert.equal(typeof browserApi.createMultiCursorModel, "function");
  assert.equal(typeof browserApi.columnSelections, "function");
  assert.equal(typeof browserApi.lineColumnAtOffset, "function");
  assert.equal(typeof browserApi.rectangularPastePlan, "function");
  assert.equal(browserApi.diffText("a", "b").ok, true);

  assert.match(css, /\.od-diff-panel/);
  assert.match(css, /\.od-diff-summary/);
  assert.match(css, /\.od-diff-line\.is-add/);
  assert.match(css, /\.od-diff-line\.is-remove/);
  assert.match(css, /\.od-diff-hunk-head/);
  assert.match(css, /\.od-multicursor-layer/);
  assert.match(css, /\.od-multicursor-selection/);
  assert.match(css, /\.od-multicursor-caret/);
  assert.match(css, /\.od-editor-paste-preview/);
  assert.match(css, /\.od-paste-preview-row/);
  assert.match(css, /pointer-events:\s*none/);
  assert.match(css, /prefers-reduced-motion:\s*reduce/);
  assert.match(css, /var\(--od-editor-font-size/);
  assert.doesNotMatch(css, /@import\b/);
  assert.doesNotMatch(css, /url\(\s*["']?https?:/i);
});
