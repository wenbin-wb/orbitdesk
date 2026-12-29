const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const {
  LIMITS,
  detectFoldRanges,
  buildFoldedTextModel,
  toggleFoldStart,
  foldStateForLine
} = require("../src/renderer/editor-advanced.js");

function rangeTuples(ranges) {
  return Array.from(ranges, (range) => [
    range.startLine,
    range.endLine,
    range.depth,
    range.kind
  ]);
}

test("detectFoldRanges folds Python and YAML indentation blocks in source order", () => {
  const python = [
    "def build():",
    "    if ready:",
    "        run()",
    "    return 1"
  ].join("\n");
  assert.deepEqual(
    detectFoldRanges(python, { language: "python" }),
    {
      ok: true,
      ranges: [
        { startLine: 1, endLine: 4, depth: 0, kind: "indent" },
        { startLine: 2, endLine: 3, depth: 1, kind: "indent" }
      ],
      lineCount: 4,
      truncated: false
    }
  );

  const yaml = [
    "services:",
    "  web:",
    "    image: nginx",
    "    ports:",
    "      - \"80:80\"",
    "  db:",
    "    image: postgres"
  ].join("\n");
  assert.deepEqual(
    rangeTuples(detectFoldRanges(yaml, { language: "yaml" }).ranges),
    [
      [1, 7, 0, "indent"],
      [2, 5, 1, "indent"],
      [4, 5, 2, "indent"],
      [6, 7, 1, "indent"]
    ]
  );

  const markdown = "- root\n  - child\n- sibling";
  assert.deepEqual(
    rangeTuples(detectFoldRanges(markdown, { language: "markdown" }).ranges),
    [[1, 2, 0, "indent"]]
  );
});

test("detectFoldRanges skips blank lines while applying comment indentation", () => {
  const text = [
    "root:",
    "  # indented note",
    "  child:",
    "",
    "next:",
    "  leaf"
  ].join("\n");
  assert.deepEqual(
    rangeTuples(detectFoldRanges(text, { language: "yaml" }).ranges),
    [
      [1, 3, 0, "indent"],
      [5, 6, 0, "indent"]
    ]
  );
  const blankOnly = "root:\n  \n\t\nnext";
  assert.deepEqual(
    detectFoldRanges(blankOnly, { language: "yaml" }).ranges,
    []
  );
});

test("detectFoldRanges finds nested JavaScript, TypeScript and JSON bracket blocks", () => {
  const javascript = [
    "function outer() {",
    "  if (ready) {",
    "    return [1, 2];",
    "  }",
    "}"
  ].join("\n");
  assert.deepEqual(
    rangeTuples(detectFoldRanges(javascript, { language: "javascript" }).ranges),
    [
      [1, 5, 0, "brace"],
      [2, 4, 1, "brace"]
    ]
  );

  const typescript = [
    "class Box<T> {",
    "  value: T[] = [];",
    "  get(): T {",
    "    return this.value[0];",
    "  }",
    "}"
  ].join("\n");
  assert.deepEqual(
    rangeTuples(detectFoldRanges(typescript, { language: "ts" }).ranges),
    [
      [1, 6, 0, "brace"],
      [3, 5, 1, "brace"]
    ]
  );

  const json = [
    "{",
    "  \"items\": [",
    "    1,",
    "    2",
    "  ]",
    "}"
  ].join("\n");
  assert.deepEqual(
    rangeTuples(detectFoldRanges(json, { language: "json" }).ranges),
    [
      [1, 6, 0, "brace"],
      [2, 5, 1, "brace"]
    ]
  );
  const automatic = detectFoldRanges("outer {\n  inner []\n}");
  assert.equal(automatic.ranges.some((range) =>
    range.startLine === 1 &&
    range.endLine === 3 &&
    range.kind === "brace"
  ), true);
});

test("detectFoldRanges ignores brackets in strings, escapes, and line or block comments", () => {
  const javascript = [
    "/*",
    "{",
    "}",
    "*/",
    "const escaped = \"escaped \\\" { [ still string\"; // { [",
    "const single = '} ]';",
    "const real = {",
    "  // ] } fake",
    "  nested: [",
    "    1,",
    "    2",
    "  ]",
    "  /* ] } fake */",
    "};"
  ].join("\n");
  assert.deepEqual(
    rangeTuples(detectFoldRanges(javascript, { language: "javascript" }).ranges),
    [
      [7, 14, 0, "brace"],
      [9, 12, 1, "brace"]
    ]
  );

  const python = [
    "# fake }",
    "data = {",
    "    # } fake",
    "    \"items\": [",
    "        1,",
    "    ],",
    "}"
  ].join("\n");
  const pythonBraceRanges = detectFoldRanges(
    python,
    { language: "python" }
  ).ranges.filter((range) => range.kind === "brace");
  assert.deepEqual(
    rangeTuples(pythonBraceRanges),
    [
      [2, 7, 0, "brace"],
      [4, 6, 2, "brace"]
    ]
  );

  const shell = [
    "# fake }",
    "echo \"} [ { fake\"",
    "deploy() {",
    "  echo ok # }",
    "}"
  ].join("\n");
  assert.deepEqual(
    rangeTuples(
      detectFoldRanges(shell, { language: "shell" }).ranges
        .filter((range) => range.kind === "brace")
    ),
    [[3, 5, 0, "brace"]]
  );
});

test("detectFoldRanges skips single-line blocks and does not infer HTML tags", () => {
  assert.deepEqual(
    detectFoldRanges("const value = { list: [1, 2] };", {
      language: "javascript"
    }).ranges,
    []
  );
  assert.deepEqual(
    detectFoldRanges("{\"list\":[1,2]}", { language: "json" }).ranges,
    []
  );
  const html = [
    "<div class=\"root\">",
    "  <span data-value=\"[not code\">text</span>",
    "  <section>",
    "    body",
    "  </section>",
    "</div>"
  ].join("\n");
  assert.deepEqual(detectFoldRanges(html, { language: "html" }).ranges, []);
});

test("detectFoldRanges deduplicates brace ranges over indentation and sorts depths", () => {
  const shell = [
    "root {",
    "  child",
    "  }"
  ].join("\n");
  const result = detectFoldRanges(shell, { language: "shell" });
  assert.deepEqual(result.ranges, [
    { startLine: 1, endLine: 3, depth: 0, kind: "brace" }
  ]);

  const mixed = [
    "outer {",
    "  inner [",
    "    1,",
    "  ]",
    "}"
  ].join("\n");
  const ranges = detectFoldRanges(mixed, { language: "javascript" }).ranges;
  for (let index = 1; index < ranges.length; index += 1) {
    const previous = ranges[index - 1];
    const current = ranges[index];
    assert.equal(
      previous.startLine < current.startLine ||
        (previous.startLine === current.startLine &&
          previous.endLine >= current.endLine),
      true
    );
  }
  assert.equal(ranges.some((range) => range.depth < 0), false);
});

test("detectFoldRanges enforces UTF-8, line, range and control-character limits safely", () => {
  const twoMiB = 2 * 1024 * 1024;
  const oversizedAscii = "a".repeat(twoMiB + 1);
  assert.deepEqual(
    detectFoldRanges(oversizedAscii, { language: "plain" }),
    {
      ok: true,
      ranges: [],
      truncated: true,
      reason: "text-limit"
    }
  );
  const oversizedUtf8 = "你".repeat(Math.floor(twoMiB / 3) + 1);
  assert.equal(
    detectFoldRanges(oversizedUtf8, { language: "plain" }).reason,
    "text-limit"
  );
  const tooManyLines = Array.from(
    { length: LIMITS.folding.lines + 1 },
    (_item, index) => `line-${index}`
  ).join("\n");
  assert.equal(
    detectFoldRanges(tooManyLines, { language: "plain" }).reason,
    "text-limit"
  );

  const blocks = Array.from(
    { length: LIMITS.folding.ranges + 101 },
    (_item, index) => [
      `const block${index} = {`,
      `  value: ${index}`,
      "};"
    ].join("\n")
  ).join("\n");
  const limited = detectFoldRanges(blocks, { language: "javascript" });
  assert.equal(limited.ok, true);
  assert.equal(limited.truncated, true);
  assert.equal(limited.reason, "range-limit");
  assert.equal(limited.ranges.length, LIMITS.folding.ranges);
  assert.deepEqual(limited.ranges[0], {
    startLine: 1,
    endLine: 3,
    depth: 0,
    kind: "brace"
  });

  assert.deepEqual(
    detectFoldRanges("", { language: "plain" }),
    { ok: true, ranges: [], lineCount: 1, truncated: false }
  );
  const controlText = "\u0000\n  \u0001\r\nnext";
  assert.equal(
    detectFoldRanges(controlText, { language: "plain" }).ok,
    true
  );
  assert.equal(detectFoldRanges(null).ok, false);
});

test("buildFoldedTextModel replaces internal lines with indented placeholders", () => {
  const text = [
    "root:",
    "  child:",
    "    deep",
    "next"
  ].join("\n");
  const ranges = detectFoldRanges(text, { language: "yaml" }).ranges;
  const outer = buildFoldedTextModel(text, ranges, new Set([1, 2]));
  assert.equal(outer.ok, true);
  assert.equal(outer.truncated, false);
  assert.equal(outer.displayText, "root:\n⋯ 2 行\nnext");
  assert.deepEqual(outer.lineMap, [1, 1, 4]);
  assert.deepEqual(outer.lineNumbers, [1, 3, 4]);
  assert.equal(outer.hiddenLines, 2);
  assert.equal(outer.foldedCount, 1);
  assert.deepEqual(outer.collapsedRanges, [
    {
      startLine: 1,
      endLine: 3,
      displayLine: 1,
      depth: 0,
      kind: "indent"
    }
  ]);

  const inner = buildFoldedTextModel(text, ranges, [2]);
  assert.equal(inner.displayText, "root:\n  child:\n  ⋯ 1 行\nnext");
  assert.deepEqual(inner.lineMap, [1, 2, 2, 4]);
  assert.deepEqual(inner.lineNumbers, [1, 2, 3, 4]);
  assert.equal(inner.hiddenLines, 1);
  assert.equal(inner.foldedCount, 1);
  assert.deepEqual(inner.collapsedRanges, [
    {
      startLine: 2,
      endLine: 3,
      displayLine: 2,
      depth: 1,
      kind: "indent"
    }
  ]);
});

test("buildFoldedTextModel preserves mixed newline styles and untouched line endings", () => {
  const text = "root:\r\n  child\n  sibling\rnext:\n  leaf";
  const ranges = [
    { startLine: 1, endLine: 3, depth: 0, kind: "indent" },
    { startLine: 4, endLine: 5, depth: 0, kind: "indent" }
  ];
  const outer = buildFoldedTextModel(text, ranges, [1]);
  assert.equal(outer.displayText, "root:\r\n⋯ 2 行\rnext:\n  leaf");
  assert.deepEqual(outer.lineMap, [1, 1, 4, 5]);
  assert.deepEqual(outer.lineNumbers, [1, 3, 4, 5]);
  assert.equal(outer.hiddenLines, 2);

  const both = buildFoldedTextModel(text, ranges, new Set([1, 4]));
  assert.equal(both.displayText, "root:\r\n⋯ 2 行\rnext:\n⋯ 1 行");
  assert.deepEqual(both.lineMap, [1, 1, 4, 4]);
  assert.deepEqual(both.lineNumbers, [1, 3, 4, 5]);
  assert.deepEqual(
    both.collapsedRanges.map((range) => [
      range.startLine,
      range.endLine,
      range.displayLine
    ]),
    [
      [1, 3, 1],
      [4, 5, 3]
    ]
  );
  assert.equal(both.hiddenLines, 3);
  assert.equal(both.foldedCount, 2);

  const crlf = "root:\r\n  child\r\nnext";
  const folded = buildFoldedTextModel(
    crlf,
    [{ startLine: 1, endLine: 2, depth: 0, kind: "indent" }],
    [1]
  );
  assert.equal(folded.displayText, "root:\r\n⋯ 1 行\r\nnext");
  assert.deepEqual(folded.lineNumbers, [1, 2, 3]);
  assert.equal(folded.collapsedRanges[0].displayLine, 1);
});

test("buildFoldedTextModel returns an exact identity model without folds", () => {
  const text = "a\r\nb\nc\rd\n";
  for (const collapsed of [[], new Set(), [99]]) {
    const model = buildFoldedTextModel(text, [], collapsed);
    assert.equal(model.ok, true);
    assert.equal(model.displayText, text);
    assert.deepEqual(model.lineMap, [1, 2, 3, 4, 5]);
    assert.deepEqual(model.lineNumbers, [1, 2, 3, 4, 5]);
    assert.equal(model.hiddenLines, 0);
    assert.equal(model.foldedCount, 0);
    assert.deepEqual(model.collapsedRanges, []);
    assert.equal(model.truncated, false);
  }
});

test("buildFoldedTextModel supports string and callback placeholders", () => {
  const text = "root:\n  child:\n    deep\nnext";
  const ranges = detectFoldRanges(text, { language: "yaml" }).ranges;
  const stringModel = buildFoldedTextModel(
    text,
    ranges,
    [2],
    { placeholder: "… hidden" }
  );
  assert.equal(stringModel.displayText, "root:\n  child:\n  … hidden\nnext");
  assert.deepEqual(stringModel.lineMap, [1, 2, 2, 4]);
  assert.deepEqual(stringModel.lineNumbers, [1, 2, 3, 4]);
  assert.equal(stringModel.collapsedRanges[0].displayLine, 2);

  const calls = [];
  const callbackModel = buildFoldedTextModel(
    text,
    ranges,
    [2],
    {
      placeholder(count) {
        calls.push(count);
        return `… ${count} hidden`;
      }
    }
  );
  assert.equal(
    callbackModel.displayText,
    "root:\n  child:\n  … 1 hidden\nnext"
  );
  assert.deepEqual(calls, [1]);
  assert.deepEqual(callbackModel.lineNumbers, [1, 2, 3, 4]);
  const fallback = buildFoldedTextModel(
    text,
    ranges,
    [2],
    {
      placeholder() {
        throw new Error("localization failed");
      }
    }
  );
  assert.match(fallback.displayText, /⋯ 1 行/);
  assert.deepEqual(fallback.lineNumbers, [1, 2, 3, 4]);
  const sanitized = buildFoldedTextModel(
    text,
    ranges,
    [2],
    { placeholder: "line one\nline two" }
  );
  assert.equal(sanitized.lineMap.length, 4);
  assert.equal(sanitized.lineNumbers.length, 4);
  assert.match(sanitized.displayText, /line one line two/);
});

test("buildFoldedTextModel ignores invalid ranges and safely degrades on limits", () => {
  const text = "a\nb\nc\nd";
  const ranges = [
    null,
    { startLine: 0, endLine: 2 },
    { startLine: 3, endLine: 2 },
    { startLine: 2, endLine: 99 },
    { startLine: 2, endLine: 3, depth: 0, kind: "indent" }
  ];
  const model = buildFoldedTextModel(
    text,
    ranges,
    new Set([2, 0, -1, "2", Number.NaN])
  );
  assert.equal(model.displayText, "a\nb\n⋯ 1 行\nd");
  assert.equal(model.foldedCount, 1);
  assert.deepEqual(model.lineMap, [1, 2, 2, 4]);
  assert.deepEqual(model.lineNumbers, [1, 2, 3, 4]);
  assert.equal(model.collapsedRanges[0].displayLine, 2);

  const twoMiB = 2 * 1024 * 1024;
  const oversized = `${"a".repeat(twoMiB)}b`;
  const oversizedModel = buildFoldedTextModel(oversized, [], []);
  assert.equal(oversizedModel.displayText, oversized);
  assert.equal(oversizedModel.truncated, true);
  assert.equal(oversizedModel.reason, "text-limit");
  assert.equal(oversizedModel.foldedCount, 0);
  assert.deepEqual(oversizedModel.lineMap, [1]);
  assert.deepEqual(oversizedModel.lineNumbers, [1]);

  const lineLimited = buildFoldedTextModel(
    "a\nb\nc\n",
    [],
    [],
    { maxLines: 2 }
  );
  assert.equal(lineLimited.displayText, "a\nb\nc\n");
  assert.equal(lineLimited.truncated, true);
  assert.deepEqual(lineLimited.lineNumbers, [1, 2, 3, 4]);

  const outputLimited = buildFoldedTextModel(
    "a\nb\nc",
    [{ startLine: 1, endLine: 3, depth: 0, kind: "indent" }],
    [1],
    { placeholder: "x".repeat(64), maxTextBytes: 32 }
  );
  assert.equal(outputLimited.displayText, "a\nb\nc");
  assert.equal(outputLimited.truncated, true);
  assert.equal(outputLimited.foldedCount, 0);
  assert.deepEqual(outputLimited.lineNumbers, [1, 2, 3]);

  assert.equal(buildFoldedTextModel(42, [], []).ok, false);
});

test("fold detection and folded models do not mutate caller inputs", () => {
  const text = "root:\n  child:\n    deep\nnext";
  const options = Object.freeze({
    language: "yaml",
    tabSize: 4,
    maxLines: 100
  });
  const detected = detectFoldRanges(text, options);
  detected.ranges.forEach((range) => Object.freeze(range));
  Object.freeze(detected.ranges);
  const collapsed = Object.freeze([2]);
  const modelOptions = Object.freeze({ placeholder: "…" });
  const before = JSON.stringify({
    options,
    ranges: detected.ranges,
    collapsed,
    modelOptions
  });
  buildFoldedTextModel(text, detected.ranges, collapsed, modelOptions);
  assert.equal(
    JSON.stringify({
      options,
      ranges: detected.ranges,
      collapsed,
      modelOptions
    }),
    before
  );
  assert.deepEqual(Array.from(collapsed), [2]);
});

test("toggleFoldStart is pure, sorted and switches only valid range starts", () => {
  const ranges = [
    { startLine: 1, endLine: 5, depth: 0, kind: "brace" },
    { startLine: 2, endLine: 4, depth: 1, kind: "brace" },
    { startLine: 4, endLine: 8, depth: 0, kind: "brace" }
  ];
  const original = Object.freeze([4, 1]);
  const added = toggleFoldStart(original, 2, ranges);
  assert.deepEqual(added, [1, 2, 4]);
  assert.notEqual(added, original);
  assert.deepEqual(original, [4, 1]);
  assert.deepEqual(toggleFoldStart(added, 2, ranges), [1, 4]);
  assert.deepEqual(toggleFoldStart(added, 99, ranges), [1, 2, 4]);

  const set = new Set([4, 2]);
  assert.deepEqual(toggleFoldStart(set, 2, ranges), [4]);
  assert.deepEqual([...set], [4, 2]);
  assert.deepEqual(toggleFoldStart(set, 3, ranges), [2, 4]);
  assert.deepEqual(
    toggleFoldStart([0, -1, 1.5, Number.NaN, 2], 99, ranges),
    [2]
  );
  assert.deepEqual(toggleFoldStart(null, 1, null), []);
  assert.deepEqual(
    toggleFoldStart([1], 1, [{ startLine: 1, endLine: 1 }]),
    [1]
  );
});

test("foldStateForLine returns the outer start range and containing nested range", () => {
  const ranges = [
    { startLine: 1, endLine: 5, depth: 0, kind: "brace" },
    { startLine: 1, endLine: 3, depth: 1, kind: "brace" },
    { startLine: 2, endLine: 4, depth: 1, kind: "indent" }
  ];
  assert.deepEqual(foldStateForLine(ranges, 1), {
    startLine: 1,
    endLine: 5,
    depth: 0,
    kind: "brace"
  });
  assert.deepEqual(foldStateForLine(ranges, 2), {
    startLine: 2,
    endLine: 4,
    depth: 1,
    kind: "indent"
  });
  assert.deepEqual(foldStateForLine(ranges, 3), {
    startLine: 2,
    endLine: 4,
    depth: 1,
    kind: "indent"
  });
  assert.deepEqual(foldStateForLine(ranges, 4), {
    startLine: 2,
    endLine: 4,
    depth: 1,
    kind: "indent"
  });
  assert.deepEqual(foldStateForLine(ranges, 5), {
    startLine: 1,
    endLine: 5,
    depth: 0,
    kind: "brace"
  });
  assert.equal(foldStateForLine(ranges, 99), null);
  assert.equal(foldStateForLine(null, 1), null);
  assert.equal(foldStateForLine(ranges, "1"), null);
});

test("editor folding API stays browser-compatible and ships neutral gutter styles", () => {
  const modulePath = path.join(
    __dirname,
    "..",
    "src",
    "renderer",
    "editor-advanced.js"
  );
  const cssPath = path.join(
    __dirname,
    "..",
    "src",
    "renderer",
    "editor-advanced.css"
  );
  const source = fs.readFileSync(modulePath, "utf8");
  const css = fs.readFileSync(cssPath, "utf8");
  const context = { window: {}, console };
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "editor-advanced.js" });
  const api = context.window.OrbitEditorAdvanced;
  assert.equal(typeof api.detectFoldRanges, "function");
  assert.equal(typeof api.buildFoldedTextModel, "function");
  assert.equal(typeof api.toggleFoldStart, "function");
  assert.equal(typeof api.foldStateForLine, "function");
  assert.equal(api.detectFoldRanges("a:\n  b", { language: "yaml" }).ok, true);
  assert.deepEqual(LIMITS.folding, {
    textBytes: 2 * 1024 * 1024,
    lines: 20_000,
    ranges: 2_000
  });

  for (const selector of [
    ".od-editor-lines.is-foldable",
    ".od-editor-gutter-row",
    ".od-editor-fold-btn",
    ".od-editor-fold-btn.is-collapsed",
    ".od-editor-fold-btn:focus-visible",
    ".od-editor-fold-btn:disabled",
    ".od-editor-fold-spacer",
    ".od-editor-fold-hint"
  ]) {
    assert.equal(css.includes(selector), true, selector);
  }
  assert.match(css, /@media \(max-width:\s*720px\)/);
  assert.match(css, /prefers-reduced-motion:\s*reduce/);
  assert.match(css, /var\(--od-editor-font-size/);
  assert.doesNotMatch(source, /\brequire\s*\(/);
});
