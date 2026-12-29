const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const {
  mergeThreeWayText
} = require("../src/renderer/editor-advanced.js");
const tools = require("../src/renderer/terminal-editor-tools.js");

const terminalToolsPath = path.join(
  __dirname,
  "..",
  "src",
  "renderer",
  "terminal-editor-tools.js"
);

function byteString(bytes) {
  let output = "";
  for (const byte of bytes) output += String.fromCharCode(byte);
  return output;
}

function loadTerminalTools(globals = {}) {
  const source = fs.readFileSync(terminalToolsPath, "utf8");
  const context = {
    window: {},
    console,
    TextDecoder: undefined,
    TextEncoder: undefined,
    ...globals
  };
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "terminal-editor-tools.js" });
  return context.window.OrbitTerminalEditorTools;
}

let hasNativeGb18030 = false;
try {
  const decoder = new TextDecoder("gb18030", { fatal: true });
  hasNativeGb18030 =
    decoder.encoding === "gb18030" &&
    decoder.decode(Uint8Array.from([0xD6, 0xD0])) === "中";
} catch {}

test("GB18030 option normalization and fatal CJK detection heuristics", {
  skip: !hasNativeGb18030
}, () => {
  const option = tools.TEXT_ENCODING_OPTIONS.find(
    (item) => item.id === "gb18030"
  );
  assert.ok(option);
  assert.equal(option.label, "GB18030 / GBK");
  assert.equal(option.label.length <= 24, true);
  assert.equal(tools.normalizeTextEncoding("gbk"), "gb18030");
  assert.equal(tools.normalizeTextEncoding(" GB18030 "), "gb18030");

  const gbkChinese = byteString([0xD6, 0xD0, 0xCE, 0xC4]);
  assert.deepEqual(tools.detectTextEncoding(gbkChinese), {
    encoding: "gb18030",
    bom: false,
    confidence: "heuristic"
  });
  assert.deepEqual(
    tools.detectTextEncoding(byteString([0xA3, 0xA1])),
    { encoding: "gb18030", bom: false, confidence: "heuristic" }
  );
  assert.deepEqual(
    tools.detectTextEncoding(byteString([0xA1, 0xA1])),
    { encoding: "gb18030", bom: false, confidence: "heuristic" }
  );
  assert.deepEqual(
    tools.detectTextEncoding(byteString([0xFF, 0x41])),
    { encoding: "windows-1252", bom: false, confidence: "fallback" }
  );
  assert.deepEqual(
    tools.detectTextEncoding(byteString([0x80, 0x41])),
    { encoding: "windows-1252", bom: false, confidence: "fallback" }
  );

  const utf8Chinese = tools.encodeTextBytes("中文", "utf-8");
  assert.deepEqual(
    tools.detectTextEncoding(byteString(Array.from(utf8Chinese))),
    { encoding: "utf-8", bom: false, confidence: "strict" }
  );
  assert.deepEqual(
    tools.detectTextEncoding(byteString([0x41, 0x00, 0xE9, 0x00])),
    { encoding: "utf-16le", bom: false, confidence: "heuristic" }
  );
});

test("GB18030 encode, decode, transport and replacements round-trip correctly", {
  skip: !hasNativeGb18030
}, () => {
  assert.deepEqual(
    Array.from(tools.encodeTextBytes("中文ABC", "gb18030")),
    [0xD6, 0xD0, 0xCE, 0xC4, 0x41, 0x42, 0x43]
  );
  assert.equal(
    tools.decodeTextBytes([0xD6, 0xD0, 0xCE, 0xC4], "gbk"),
    "中文"
  );
  const mixed = "中文ABC\r\n第二行\n€";
  const bytes = tools.encodeTextBytes(mixed, "gb18030");
  assert.equal(tools.decodeTextBytes(bytes, "gb18030"), mixed);
  assert.deepEqual(
    Array.from(tools.encodeTextBytes("中😀中", "gb18030")),
    [0xD6, 0xD0, 0x3F, 0xD6, 0xD0]
  );
  assert.equal(
    tools.decodeTextBytes(
      tools.encodeTextBytes("中😀中", "gb18030"),
      "gb18030"
    ),
    "中?中"
  );
  assert.deepEqual(
    Array.from(tools.encodeTextBytes("ASCII\r\n", "gb18030")),
    [0x41, 0x53, 0x43, 0x49, 0x49, 0x0D, 0x0A]
  );
  assert.equal(
    tools.decodeTextBytes([0xFF], "gb18030"),
    "\uFFFD"
  );

  const transport = tools.encodeTextForTransport("中文\n", "gbk");
  assert.deepEqual(Object.keys(transport).sort(), ["base64", "bytes", "encoding"]);
  assert.equal(transport.encoding, "gb18030");
  assert.equal(
    tools.decodeTextBytes(
      tools.base64ToBytes(transport.base64),
      transport.encoding
    ),
    "中文\n"
  );

  const inspected = tools.inspectTextEncoding(
    byteString([0xD6, 0xD0, 0xCE, 0xC4])
  );
  assert.equal(inspected.encoding, "utf-8");
  assert.deepEqual(inspected.detectedEncoding, {
    encoding: "gb18030",
    bom: false,
    confidence: "heuristic"
  });
  assert.equal(inspected.gb18030, true);
  assert.equal(inspected.windows1252, false);

  const oversized = tools.encodeTextForTransport(
    "a".repeat(8 * 1024 * 1024 + 1),
    "gb18030"
  );
  assert.equal(oversized.ok, false);
  assert.equal(oversized.reason, "text-limit");
  assert.equal(oversized.encoding, "gb18030");
  assert.equal(oversized.bytes.length, 0);
  assert.equal(oversized.base64, "");
});

test("GB18030 falls back when codecs are missing and respects TextEncoder support", () => {
  const missing = loadTerminalTools();
  const gbkChinese = byteString([0xD6, 0xD0, 0xCE, 0xC4]);
  const fallbackDetection = missing.detectTextEncoding(gbkChinese);
  assert.equal(fallbackDetection.encoding, "windows-1252");
  assert.equal(fallbackDetection.bom, false);
  assert.equal(fallbackDetection.confidence, "fallback");
  assert.deepEqual(
    Array.from(missing.encodeTextBytes("中文€", "gb18030")),
    [0x3F, 0x3F, 0x80]
  );
  assert.equal(
    missing.decodeTextBytes([0xD6, 0xD0, 0xCE, 0xC4], "gb18030"),
    "ÖÐÎÄ"
  );
  const fallbackTransport = missing.encodeTextForTransport(
    "中文",
    "gb18030"
  );
  assert.equal(fallbackTransport.encoding, "gb18030");
  assert.deepEqual(Array.from(fallbackTransport.bytes), [0x3F, 0x3F]);

  function MockGbEncoder() {
    this.encoding = "gb18030";
  }
  MockGbEncoder.prototype.encode = function encode(text) {
    return [0xAA, ...Array.from(text, (char) => char.charCodeAt(0) & 0x7F)];
  };
  const injected = loadTerminalTools({
    TextEncoder: MockGbEncoder,
    TextDecoder: undefined
  });
  assert.deepEqual(
    Array.from(injected.encodeTextBytes("中A", "gb18030")),
    [0xAA, 0x2D, 0x41]
  );

  function FakeUtf8Encoder() {
    this.encoding = "utf-8";
  }
  FakeUtf8Encoder.prototype.encode = () => [0xE4, 0xB8, 0xAD];
  const ignoredUtf8Encoder = loadTerminalTools({
    TextEncoder: FakeUtf8Encoder,
    TextDecoder: undefined
  });
  assert.deepEqual(
    Array.from(ignoredUtf8Encoder.encodeTextBytes("中", "gb18030")),
    [0x3F]
  );
});

test("GB18030 reverse mapping is built lazily once and cached", {
  skip: !hasNativeGb18030
}, () => {
  let decodeCalls = 0;
  function CountingDecoder(label, options) {
    this.inner = new TextDecoder(label, options);
  }
  CountingDecoder.prototype.decode = function decode(input, options) {
    decodeCalls += 1;
    return this.inner.decode(input, options);
  };
  Object.defineProperty(CountingDecoder.prototype, "encoding", {
    get() {
      return this.inner.encoding;
    }
  });
  const isolated = loadTerminalTools({
    TextDecoder: CountingDecoder,
    TextEncoder: undefined
  });
  assert.equal(decodeCalls, 0);
  assert.equal(
    isolated.decodeTextBytes(
      isolated.encodeTextBytes("中文", "gb18030"),
      "gb18030"
    ),
    "中文"
  );
  const firstBuildCalls = decodeCalls;
  assert.equal(firstBuildCalls >= 23_900 && firstBuildCalls <= 24_100, true);
  isolated.encodeTextBytes("第二行", "gb18030");
  isolated.encodeTextBytes("third", "gb18030");
  assert.equal(decodeCalls, firstBuildCalls);
});

test("mergeThreeWayText handles identity, one-sided changes and identical edits", () => {
  const base = "alpha\nbeta\ngamma\n";
  const identity = mergeThreeWayText(base, base, base);
  assert.deepEqual(identity, {
    ok: true,
    mergedLines: ["alpha", "beta", "gamma"],
    mergedText: base,
    conflictCount: 0,
    blocks: [{
      kind: "unchanged",
      baseStart: 0,
      baseEnd: 3,
      remoteStart: 0,
      remoteEnd: 3,
      localStart: 0,
      localEnd: 3
    }],
    truncated: false
  });

  const remoteOnly = mergeThreeWayText(
    "a\nb\nc",
    "a\nREMOTE\nc",
    "a\nb\nc"
  );
  assert.equal(remoteOnly.mergedText, "a\nREMOTE\nc");
  assert.equal(remoteOnly.conflictCount, 0);
  assert.deepEqual(remoteOnly.blocks, [
    {
      kind: "unchanged",
      baseStart: 0,
      baseEnd: 1,
      remoteStart: 0,
      remoteEnd: 1,
      localStart: 0,
      localEnd: 1
    },
    {
      kind: "remote",
      baseStart: 1,
      baseEnd: 2,
      remoteStart: 1,
      remoteEnd: 2,
      localStart: 1,
      localEnd: 2
    },
    {
      kind: "unchanged",
      baseStart: 2,
      baseEnd: 3,
      remoteStart: 2,
      remoteEnd: 3,
      localStart: 2,
      localEnd: 3
    }
  ]);

  const localOnly = mergeThreeWayText(
    "a\nb\nc",
    "a\nb\nc",
    "a\nLOCAL\nc"
  );
  assert.equal(localOnly.mergedText, "a\nLOCAL\nc");
  assert.deepEqual(
    localOnly.blocks.map((block) => block.kind),
    ["unchanged", "local", "unchanged"]
  );

  const both = mergeThreeWayText(
    "a\nb\nc",
    "a\nSAME\nc",
    "a\nSAME\nc"
  );
  assert.equal(both.mergedText, "a\nSAME\nc");
  assert.equal(both.conflictCount, 0);
  assert.deepEqual(
    both.blocks.map((block) => block.kind),
    ["unchanged", "both", "unchanged"]
  );

  const inserted = mergeThreeWayText(
    "A\nB\nC",
    "X\nA\nB\nC",
    "A\nB\nC\nY"
  );
  assert.equal(inserted.mergedText, "X\nA\nB\nC\nY");
  assert.deepEqual(inserted.blocks, [
    {
      kind: "remote",
      baseStart: 0,
      baseEnd: 0,
      remoteStart: 0,
      remoteEnd: 1,
      localStart: 0,
      localEnd: 0
    },
    {
      kind: "unchanged",
      baseStart: 0,
      baseEnd: 3,
      remoteStart: 1,
      remoteEnd: 4,
      localStart: 0,
      localEnd: 3
    },
    {
      kind: "local",
      baseStart: 3,
      baseEnd: 3,
      remoteStart: 4,
      remoteEnd: 4,
      localStart: 3,
      localEnd: 4
    }
  ]);
});

test("mergeThreeWayText emits conflict markers and reports multiple conflicts", () => {
  const base = "line1\nbase2\nline3\nbase4\nline5";
  const remote = "line1\nremote2\nline3\nremote4\nline5";
  const local = "line1\nlocal2\nline3\nlocal4\nline5";
  const merged = mergeThreeWayText(base, remote, local);
  assert.deepEqual(merged.mergedLines, [
    "line1",
    "<<<<<<< 远端",
    "remote2",
    "=======",
    "local2",
    ">>>>>>> 本地",
    "line3",
    "<<<<<<< 远端",
    "remote4",
    "=======",
    "local4",
    ">>>>>>> 本地",
    "line5"
  ]);
  assert.equal(merged.conflictCount, 2);
  assert.equal(merged.truncated, false);
  assert.deepEqual(
    merged.blocks.map((block) => [
      block.kind,
      block.baseStart,
      block.baseEnd,
      block.remoteStart,
      block.remoteEnd,
      block.localStart,
      block.localEnd
    ]),
    [
      ["unchanged", 0, 1, 0, 1, 0, 1],
      ["conflict", 1, 2, 1, 2, 1, 2],
      ["unchanged", 2, 3, 2, 3, 2, 3],
      ["conflict", 3, 4, 3, 4, 3, 4],
      ["unchanged", 4, 5, 4, 5, 4, 5]
    ]
  );

  const withoutMarkers = mergeThreeWayText(
    "a\nb\nc",
    "a\nREMOTE\nc",
    "a\nLOCAL\nc",
    { markers: false }
  );
  assert.equal(withoutMarkers.conflictCount, 1);
  assert.equal(withoutMarkers.mergedText, "a\nREMOTE\nLOCAL\nc");
  assert.equal(withoutMarkers.mergedText.includes("<<<<<<<"), false);
  assert.equal(
    withoutMarkers.blocks[1].kind,
    "conflict"
  );

  const deletionConflict = mergeThreeWayText(
    "A\nB\nC",
    "A\nC",
    "A\nLOCAL\nC"
  );
  assert.equal(deletionConflict.conflictCount, 1);
  assert.deepEqual(deletionConflict.mergedLines, [
    "A",
    "<<<<<<< 远端",
    "=======",
    "LOCAL",
    ">>>>>>> 本地",
    "C"
  ]);
  assert.deepEqual(deletionConflict.blocks[1], {
    kind: "conflict",
    baseStart: 1,
    baseEnd: 2,
    remoteStart: 1,
    remoteEnd: 1,
    localStart: 1,
    localEnd: 2
  });
});

test("mergeThreeWayText uses remote/local LCS semantics for an empty base", () => {
  const merged = mergeThreeWayText(
    "",
    "common\nREMOTE\nshared",
    "common\nLOCAL\nshared"
  );
  assert.equal(merged.ok, true);
  assert.deepEqual(merged.mergedLines, [
    "common",
    "<<<<<<< 远端",
    "REMOTE",
    "=======",
    "LOCAL",
    ">>>>>>> 本地",
    "shared"
  ]);
  assert.equal(merged.conflictCount, 1);
  assert.deepEqual(merged.blocks, [
    {
      kind: "both",
      baseStart: 0,
      baseEnd: 0,
      remoteStart: 0,
      remoteEnd: 1,
      localStart: 0,
      localEnd: 1
    },
    {
      kind: "conflict",
      baseStart: 0,
      baseEnd: 0,
      remoteStart: 1,
      remoteEnd: 2,
      localStart: 1,
      localEnd: 2
    },
    {
      kind: "both",
      baseStart: 0,
      baseEnd: 0,
      remoteStart: 2,
      remoteEnd: 3,
      localStart: 2,
      localEnd: 3
    }
  ]);

  const remoteOnly = mergeThreeWayText("", "A\nB", "");
  assert.equal(remoteOnly.mergedText, "A\nB");
  assert.equal(remoteOnly.conflictCount, 0);
  assert.deepEqual(remoteOnly.blocks, [{
    kind: "remote",
    baseStart: 0,
    baseEnd: 0,
    remoteStart: 0,
    remoteEnd: 2,
    localStart: 0,
    localEnd: 0
  }]);

  const partial = mergeThreeWayText("", "A\nB", "A");
  assert.equal(partial.mergedText, "A\nB");
  assert.equal(partial.conflictCount, 0);
  assert.deepEqual(
    partial.blocks.map((block) => block.kind),
    ["both", "remote"]
  );

  const equal = mergeThreeWayText("", "A\n", "A");
  assert.equal(equal.mergedText, "A\n");
  assert.equal(equal.blocks[0].kind, "both");
});

test("mergeThreeWayText preserves CRLF, blank lines and trailing newline semantics", () => {
  const crlfBase = "a\r\nb\r\nc\r\n";
  const crlfRemote = "a\r\nR\r\nc\r\n";
  const crlf = mergeThreeWayText(crlfBase, crlfRemote, crlfBase);
  assert.deepEqual(crlf.mergedLines, ["a\r", "R\r", "c\r"]);
  assert.equal(crlf.mergedText, "a\r\nR\r\nc\r\n");

  const crlfConflict = mergeThreeWayText(
    "a\r\nb\r\n",
    "a\r\nR\r\n",
    "a\r\nL\r\n"
  );
  assert.equal(
    crlfConflict.mergedText,
    "a\r\n<<<<<<< 远端\nR\r\n=======\nL\r\n>>>>>>> 本地\n"
  );

  const blank = mergeThreeWayText(
    "a\n\nb\n",
    "a\n\nR\n",
    "a\n\nb\n"
  );
  assert.equal(blank.mergedText, "a\n\nR\n");
  assert.deepEqual(blank.mergedLines, ["a", "", "R"]);

  assert.equal(
    mergeThreeWayText("a", "a\n", "a").mergedText,
    "a\n"
  );
  assert.equal(
    mergeThreeWayText("a\n", "a", "a\n").mergedText,
    "a"
  );
  assert.equal(
    mergeThreeWayText("a\n", "a", "a").mergedText,
    "a"
  );
  assert.equal(
    mergeThreeWayText("a", "a\n\n", "a").mergedText,
    "a\n\n"
  );

  const sameInsert = mergeThreeWayText(
    "A\nB",
    "A\nX\nB",
    "A\nX\nB"
  );
  assert.equal(sameInsert.mergedText, "A\nX\nB");
  assert.deepEqual(sameInsert.blocks[1], {
    kind: "both",
    baseStart: 1,
    baseEnd: 1,
    remoteStart: 1,
    remoteEnd: 2,
    localStart: 1,
    localEnd: 2
  });
});

test("mergeThreeWayText enforces hard limits and never mutates options", () => {
  const limitResult = { ok: false, reason: "limit", mergedText: "" };
  const twoMiB = 2 * 1024 * 1024;
  assert.deepEqual(
    mergeThreeWayText("a".repeat(twoMiB + 1), "", ""),
    limitResult
  );
  const tooManyLines = Array.from(
    { length: 20_001 },
    () => "x"
  ).join("\n");
  assert.deepEqual(
    mergeThreeWayText(tooManyLines, tooManyLines, tooManyLines),
    limitResult
  );
  assert.deepEqual(
    mergeThreeWayText(
      "a\nb\nc",
      "a\nX\nc",
      "a\nb\nY",
      { maxCells: 10 }
    ),
    limitResult
  );
  assert.deepEqual(
    mergeThreeWayText("aaa", "bbb", "bbb", { maxTextBytes: 2 }),
    limitResult
  );
  assert.deepEqual(
    mergeThreeWayText("a\nb\nc", "a\nb\nc", "a\nb\nX", { maxLines: 2 }),
    limitResult
  );
  assert.deepEqual(
    mergeThreeWayText("a", "R", "L", { maxTextBytes: 20 }),
    limitResult
  );

  const options = Object.freeze({
    markers: false,
    maxTextBytes: 1024,
    maxLines: 100,
    maxCells: 1000
  });
  const merged = mergeThreeWayText(
    "a\nb",
    "a\nR",
    "a\nL",
    options
  );
  assert.equal(merged.ok, true);
  assert.equal(merged.mergedText, "a\nR\nL");
  assert.deepEqual(options, {
    markers: false,
    maxTextBytes: 1024,
    maxLines: 100,
    maxCells: 1000
  });
});
