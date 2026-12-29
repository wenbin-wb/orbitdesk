const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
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

function supportsEncoding(label) {
  try {
    const decoder = new TextDecoder(label, { fatal: true });
    return decoder.encoding === label;
  } catch {
    return false;
  }
}

const SUPPORT = {
  shift_jis: supportsEncoding("shift_jis"),
  "euc-jp": supportsEncoding("euc-jp"),
  big5: supportsEncoding("big5")
};

const CJK_SAMPLES = {
  shift_jis: [0xFA, 0xA1],
  "euc-jp": [0xA1, 0xE1],
  big5: [0xA2, 0xE0]
};

test("CJK multibyte options, aliases and labels are exposed consistently", () => {
  const byId = new Map(
    tools.TEXT_ENCODING_OPTIONS.map((option) => [option.id, option])
  );
  assert.equal(byId.get("shift_jis").label, "Shift_JIS / CP932");
  assert.equal(byId.get("euc-jp").label, "EUC-JP");
  assert.equal(byId.get("big5").label, "Big5");

  for (const alias of ["sjis", "CP932", "Windows-31J", "shift-jis"]) {
    assert.equal(tools.normalizeTextEncoding(alias), "shift_jis", alias);
  }
  for (const alias of ["eucjp", "EUC_JP", " euc-jp "]) {
    assert.equal(tools.normalizeTextEncoding(alias), "euc-jp", alias);
  }
  for (const alias of ["cp950", "BIG5-HKSCS", " big5 "]) {
    assert.equal(tools.normalizeTextEncoding(alias), "big5", alias);
  }
  assert.equal(tools.normalizeTextEncoding("gbk"), "gb18030");
  assert.equal(tools.normalizeTextEncoding("unknown"), "utf-8");
});

test("detectTextEncoding applies CJK decoder heuristics in priority order", () => {
  const fallback = {
    encoding: "windows-1252",
    bom: false,
    confidence: "fallback"
  };
  assert.deepEqual(tools.detectTextEncoding(byteString([0x80, 0x41])), fallback);
  assert.deepEqual(tools.detectTextEncoding(byteString([0xFF, 0x41])), fallback);
  assert.deepEqual(
    tools.detectTextEncoding("plain ASCII"),
    { encoding: "utf-8", bom: false, confidence: "strict" }
  );
  assert.deepEqual(
    tools.detectTextEncoding(byteString([0xD6, 0xD0, 0xCE, 0xC4])),
    { encoding: "gb18030", bom: false, confidence: "heuristic" }
  );

  for (const [encoding, bytes] of Object.entries(CJK_SAMPLES)) {
    if (!SUPPORT[encoding]) continue;
    assert.deepEqual(
      tools.detectTextEncoding(byteString(bytes)),
      { encoding, bom: false, confidence: "heuristic" },
      encoding
    );
  }
  if (SUPPORT.shift_jis && SUPPORT["euc-jp"]) {
    assert.equal(
      tools.detectTextEncoding(byteString([0xFA, 0xA1])).encoding,
      "shift_jis"
    );
  }
  if (SUPPORT["euc-jp"] && SUPPORT.big5) {
    assert.equal(
      tools.detectTextEncoding(byteString([0xA1, 0xE3])).encoding,
      "euc-jp"
    );
  }
  if (SUPPORT.shift_jis) {
    assert.equal(
      tools.detectTextEncoding(byteString(CJK_SAMPLES.shift_jis)).encoding,
      "shift_jis"
    );
  } else {
    assert.deepEqual(
      tools.detectTextEncoding(byteString(CJK_SAMPLES.shift_jis)),
      fallback
    );
  }
  if (SUPPORT["euc-jp"]) {
    assert.equal(
      tools.detectTextEncoding(byteString(CJK_SAMPLES["euc-jp"])).encoding,
      "euc-jp"
    );
  } else {
    assert.deepEqual(
      tools.detectTextEncoding(byteString(CJK_SAMPLES["euc-jp"])),
      fallback
    );
  }
  if (SUPPORT.big5) {
    assert.equal(
      tools.detectTextEncoding(byteString(CJK_SAMPLES.big5)).encoding,
      "big5"
    );
  } else {
    assert.deepEqual(
      tools.detectTextEncoding(byteString(CJK_SAMPLES.big5)),
      fallback
    );
  }
});

test("CJK multibyte codecs round-trip text, replace unmapped chars and expose hints", () => {
  if (SUPPORT.shift_jis) {
    const sample = "中文 日本語 テスト あいう 漢字 ABC\r\nnext\n";
    const bytes = tools.encodeTextBytes(sample, "cp932");
    assert.equal(bytes instanceof Uint8Array, true);
    assert.equal(tools.decodeTextBytes(bytes, "shift_jis"), sample);
    assert.deepEqual(
      Array.from(tools.encodeTextBytes("あ", "shift_jis")),
      [0x82, 0xA0]
    );
    assert.equal(
      tools.decodeTextBytes(
        tools.encodeTextBytes("中文😀", "shift_jis"),
        "shift_jis"
      ),
      "中文?"
    );
    assert.deepEqual(
      Array.from(tools.encodeTextBytes("A\r\n", "shift_jis")),
      [0x41, 0x0D, 0x0A]
    );
    const inspected = tools.inspectTextEncoding(
      byteString(CJK_SAMPLES.shift_jis)
    );
    assert.equal(inspected.detectedEncoding.encoding, "shift_jis");
    assert.equal(inspected.shiftJis, true);
    assert.equal(inspected.eucJp, false);
    assert.equal(inspected.big5, false);
  }

  if (SUPPORT["euc-jp"]) {
    const sample = "中文 日本語 テスト あいう 漢字 ABC\r\nnext\n";
    const bytes = tools.encodeTextBytes(sample, "eucjp");
    assert.equal(bytes instanceof Uint8Array, true);
    assert.equal(tools.decodeTextBytes(bytes, "euc-jp"), sample);
    assert.deepEqual(
      Array.from(tools.encodeTextBytes("あ", "euc-jp")),
      [0xA4, 0xA2]
    );
    assert.equal(
      tools.decodeTextBytes(
        tools.encodeTextBytes("日本語😀", "euc-jp"),
        "euc-jp"
      ),
      "日本語?"
    );
    assert.deepEqual(
      Array.from(tools.encodeTextBytes("A\r\n", "euc-jp")),
      [0x41, 0x0D, 0x0A]
    );
    const inspected = tools.inspectTextEncoding(
      byteString(CJK_SAMPLES["euc-jp"])
    );
    assert.equal(inspected.detectedEncoding.encoding, "euc-jp");
    assert.equal(inspected.shiftJis, false);
    assert.equal(inspected.eucJp, true);
    assert.equal(inspected.big5, false);
  }

  if (SUPPORT.big5) {
    const sample = "繁體中文測試臺灣ABC\r\nnext\n";
    const bytes = tools.encodeTextBytes(sample, "cp950");
    assert.equal(bytes instanceof Uint8Array, true);
    assert.equal(tools.decodeTextBytes(bytes, "big5"), sample);
    assert.deepEqual(
      Array.from(tools.encodeTextBytes("中", "big5")),
      [0xA4, 0xA4]
    );
    assert.equal(
      tools.decodeTextBytes(
        tools.encodeTextBytes("中文😀", "big5"),
        "big5"
      ),
      "中文?"
    );
    assert.deepEqual(
      Array.from(tools.encodeTextBytes("A\r\n", "big5")),
      [0x41, 0x0D, 0x0A]
    );
    const inspected = tools.inspectTextEncoding(
      byteString(CJK_SAMPLES.big5)
    );
    assert.equal(inspected.detectedEncoding.encoding, "big5");
    assert.equal(inspected.shiftJis, false);
    assert.equal(inspected.eucJp, false);
    assert.equal(inspected.big5, true);
  }

  const supported = Object.keys(SUPPORT).filter((key) => SUPPORT[key]);
  for (const encoding of supported) {
    const text = encoding === "big5" ? "繁體中文" : "日本語";
    const transport = tools.encodeTextForTransport(text, encoding);
    assert.equal(transport.encoding, encoding);
    assert.equal(
      tools.decodeTextBytes(
        tools.base64ToBytes(transport.base64),
        encoding
      ),
      text
    );
  }

  const oversized = tools.encodeTextForTransport(
    "a".repeat(8 * 1024 * 1024 + 1),
    "shift_jis"
  );
  assert.equal(oversized.ok, false);
  assert.equal(oversized.reason, "text-limit");
  assert.equal(oversized.encoding, "shift_jis");
  assert.equal(oversized.bytes.length, 0);
  assert.equal(oversized.base64, "");
});

test("CJK multibyte codecs fall back to Windows-1252 without native codecs", () => {
  const isolated = loadTerminalTools();
  for (const encoding of ["shift_jis", "euc-jp", "big5"]) {
    assert.equal(isolated.normalizeTextEncoding(encoding), encoding);
    assert.deepEqual(
      Array.from(isolated.encodeTextBytes("中文€", encoding)),
      [0x3F, 0x3F, 0x80],
      encoding
    );
    assert.equal(
      isolated.decodeTextBytes([0xD6, 0xD0], encoding),
      "ÖÐ",
      encoding
    );
    const detected = isolated.detectTextEncoding(
      byteString(CJK_SAMPLES[encoding])
    );
    assert.equal(detected.encoding, "windows-1252", encoding);
    assert.equal(detected.confidence, "fallback", encoding);
  }

  function FakeUtf8Encoder() {
    this.encoding = "utf-8";
  }
  FakeUtf8Encoder.prototype.encode = () => [0xE4, 0xB8, 0xAD];
  const fakeUtf8 = loadTerminalTools({
    TextEncoder: FakeUtf8Encoder,
    TextDecoder: undefined
  });
  for (const encoding of ["shift_jis", "euc-jp", "big5"]) {
    assert.deepEqual(
      Array.from(fakeUtf8.encodeTextBytes("中", encoding)),
      [0x3F],
      encoding
    );
  }
});

test("CJK encoders prefer matching TextEncoder support when available", () => {
  const createdLabels = [];
  function MockEncoder(label) {
    createdLabels.push(label);
    this.encoding = label;
  }
  MockEncoder.prototype.encode = function encode(text) {
    return [0xEE, ...Array.from(text, (char) => char.charCodeAt(0) & 0xFF)];
  };
  const isolated = loadTerminalTools({
    TextEncoder: MockEncoder,
    TextDecoder: undefined
  });
  assert.deepEqual(
    Array.from(isolated.encodeTextBytes("A", "cp932")),
    [0xEE, 0x41]
  );
  assert.deepEqual(
    Array.from(isolated.encodeTextBytes("B", "eucjp")),
    [0xEE, 0x42]
  );
  assert.deepEqual(
    Array.from(isolated.encodeTextBytes("C", "cp950")),
    [0xEE, 0x43]
  );
  assert.deepEqual(createdLabels, ["shift_jis", "euc-jp", "big5"]);
});

test("CJK reverse maps are built lazily once with bounded pair scans", {
  skip: Object.values(SUPPORT).some((supported) => !supported)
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
  const expectedPairs = {
    shift_jis: 11_280,
    "euc-jp": 8_836,
    big5: 13_973
  };
  assert.equal(decodeCalls, 0);
  let previousCalls = 0;
  for (const [encoding, pairs] of Object.entries(expectedPairs)) {
    const first = isolated.encodeTextBytes(
      encoding === "big5" ? "中" : "日本語",
      encoding
    );
    const afterFirst = decodeCalls;
    assert.equal(afterFirst - previousCalls, pairs, encoding);
    const second = isolated.encodeTextBytes("A", encoding);
    assert.equal(decodeCalls, afterFirst, encoding);
    assert.equal(
      Object.prototype.toString.call(first),
      "[object Uint8Array]"
    );
    assert.equal(
      Object.prototype.toString.call(second),
      "[object Uint8Array]"
    );
    previousCalls = afterFirst;
  }
  assert.equal(decodeCalls, 11_280 + 8_836 + 13_973);
});
