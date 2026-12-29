const assert = require("node:assert/strict");
const test = require("node:test");
const tools = require("../src/renderer/terminal-editor-tools.js");

function byteString(bytes) {
  let output = "";
  for (const byte of bytes) output += String.fromCharCode(byte);
  return output;
}

function expectInvalidBase64(value) {
  assert.throws(
    () => tools.base64ToBytes(value),
    (error) =>
      error instanceof TypeError &&
      error.message === "INVALID_BASE64"
  );
}

test("text encoding options normalize values and detect BOM and strict UTF-8", () => {
  assert.deepEqual(
    tools.TEXT_ENCODING_OPTIONS.map((option) => option.id),
    [
      "utf-8",
      "utf-8-bom",
      "utf-16le",
      "utf-16be",
      "windows-1252",
      "gb18030",
      "shift_jis",
      "euc-jp",
      "big5"
    ]
  );
  assert.equal(
    tools.TEXT_ENCODING_OPTIONS.every((option) =>
      typeof option.label === "string" && option.label.length > 0
    ),
    true
  );
  assert.equal(tools.normalizeTextEncoding(" UTF8 "), "utf-8");
  assert.equal(tools.normalizeTextEncoding("utf-8-le"), "utf-8");
  assert.equal(tools.normalizeTextEncoding("utf-16-le"), "utf-16le");
  assert.equal(tools.normalizeTextEncoding("UTF16BE"), "utf-16be");
  assert.equal(tools.normalizeTextEncoding("cp1252"), "windows-1252");
  assert.equal(tools.normalizeTextEncoding("windows1252"), "windows-1252");
  assert.equal(tools.normalizeTextEncoding(null), "utf-8");
  assert.equal(tools.normalizeTextEncoding("latin-1"), "utf-8");

  assert.deepEqual(
    tools.detectTextEncoding(byteString([0xFF, 0xFE, 0x41, 0x00])),
    { encoding: "utf-16le", bom: true, confidence: "bom" }
  );
  assert.deepEqual(
    tools.detectTextEncoding(byteString([0xFE, 0xFF, 0x00, 0x41])),
    { encoding: "utf-16be", bom: true, confidence: "bom" }
  );
  assert.deepEqual(
    tools.detectTextEncoding(byteString([0xEF, 0xBB, 0xBF, 0x41])),
    { encoding: "utf-8-bom", bom: true, confidence: "bom" }
  );
  assert.deepEqual(
    tools.detectTextEncoding("\uFEFFhello"),
    { encoding: "utf-8-bom", bom: true, confidence: "bom" }
  );

  for (const text of [
    "plain ASCII",
    byteString([0x00, 0x41]),
    byteString([0xC2, 0x80]),
    byteString([0xE0, 0xA0, 0x80]),
    byteString([0xED, 0x9F, 0xBF]),
    byteString([0xF0, 0x90, 0x80, 0x80]),
    byteString([0xF4, 0x8F, 0xBF, 0xBF]),
    "中文😀"
  ]) {
    assert.deepEqual(
      tools.detectTextEncoding(text),
      { encoding: "utf-8", bom: false, confidence: "strict" },
      JSON.stringify(text)
    );
  }

  const invalidUtf8 = [
    [[0xC2], "shift_jis"],
    [[0xE2, 0x82], "gb18030"],
    [[0xF0, 0x9F, 0x98], "windows-1252"],
    [[0x80], "windows-1252"],
    [[0xBF], "shift_jis"],
    [[0xC0, 0xAF], "gb18030"],
    [[0xC1, 0xBF], "gb18030"],
    [[0xE0, 0x9F, 0xBF], "shift_jis"],
    [[0xF0, 0x8F, 0xBF, 0xBF], "gb18030"],
    [[0xED, 0xA0, 0x80], "gb18030"],
    [[0xF4, 0x90, 0x80, 0x80], "gb18030"],
    [[0xF5, 0x80, 0x80, 0x80], "gb18030"],
    [[0xE2, 0x28, 0xA1], "windows-1252"],
    [[0xEF, 0xBF, 0xBE], "windows-1252"],
    [[0xEF, 0xBF, 0xBF], "windows-1252"]
  ];
  for (const [bytes, expected] of invalidUtf8) {
    assert.deepEqual(
      tools.detectTextEncoding(byteString(bytes)),
      {
        encoding: expected,
        bom: false,
        confidence: expected === "windows-1252" ? "fallback" : "heuristic"
      },
      bytes.join(",")
    );
  }
});

test("detectTextEncoding uses first-4096 zero-byte parity for BOM-less UTF-16", () => {
  assert.deepEqual(
    tools.detectTextEncoding(byteString([
      0x41, 0x00, 0xE9, 0x00, 0x42, 0x00
    ])),
    { encoding: "utf-16le", bom: false, confidence: "heuristic" }
  );
  assert.deepEqual(
    tools.detectTextEncoding(byteString([
      0x00, 0x41, 0x00, 0xE9, 0x00, 0x42
    ])),
    { encoding: "utf-16be", bom: false, confidence: "heuristic" }
  );
  for (const [bytes, expected] of [
    [[0x41, 0x00, 0x00, 0xE9], "windows-1252"],
    [[0xE9, 0xE9], "gb18030"],
    [[0x41, 0x00, 0xE9], "windows-1252"]
  ]) {
    assert.equal(
      tools.detectTextEncoding(byteString(bytes)).encoding,
      expected,
      bytes.join(",")
    );
  }
  const latePattern = `${"A".repeat(4096)}${byteString([
    0xE9, 0x00, 0xE9, 0x00
  ])}`;
  assert.deepEqual(
    tools.detectTextEncoding(latePattern),
    {
      encoding: "windows-1252",
      bom: false,
      confidence: "fallback"
    }
  );
});

test("Windows-1252 codec covers every high-byte mapping and replacement rule", () => {
  const decodedHigh = tools.decodeTextBytes(
    Array.from({ length: 32 }, (_item, index) => 0x80 + index),
    "windows-1252"
  );
  assert.equal(
    decodedHigh,
    "€\uFFFD‚ƒ„…†‡ˆ‰Š‹Œ\uFFFDŽ\uFFFD\uFFFD‘’“”•–—˜™š›œ\uFFFDžŸ"
  );

  const specials = [
    "€", null, "‚", "ƒ", "„", "…", "†", "‡",
    "ˆ", "‰", "Š", "‹", "Œ", null, "Ž", null,
    null, "‘", "’", "“", "”", "•", "–", "—",
    "˜", "™", "š", "›", "œ", null, "ž", "Ÿ"
  ];
  const specialText = specials.filter(Boolean).join("");
  const specialBytes = specials
    .map((value, index) => value === null ? null : 0x80 + index)
    .filter((value) => value !== null);
  assert.deepEqual(
    Array.from(tools.encodeTextBytes(specialText, "windows-1252")),
    specialBytes
  );
  assert.equal(
    tools.decodeTextBytes(specialBytes, "windows-1252"),
    specialText
  );

  assert.deepEqual(
    Array.from(tools.encodeTextBytes(
      "A中😀ŒœŸ€\u0081\uFFFE",
      "windows-1252"
    )),
    [0x41, 0x3F, 0x3F, 0x8C, 0x9C, 0x9F, 0x80, 0x3F, 0x3F]
  );
  const latinBytes = [0x41, 0x7F, 0xA0, 0xE9, 0xFF];
  assert.deepEqual(
    Array.from(tools.encodeTextBytes("A\u007F\u00A0éÿ", "windows-1252")),
    latinBytes
  );
  assert.equal(
    tools.decodeTextBytes(latinBytes, "windows-1252"),
    "A\u007F\u00A0éÿ"
  );
  assert.equal(
    tools.detectTextEncoding(byteString([0x80, 0x41])).encoding,
    "windows-1252"
  );
});

test("base64 conversion rejects malformed or non-canonical input", () => {
  assert.equal(tools.bytesToBase64([]), "");
  assert.equal(tools.bytesToBase64([77]), "TQ==");
  assert.equal(tools.bytesToBase64([77, 97]), "TWE=");
  assert.equal(tools.bytesToBase64([77, 97, 110]), "TWFu");
  assert.equal(tools.bytesToBase64([0, 1]), "AAE=");
  assert.deepEqual(Array.from(tools.base64ToBytes("AAE=")), [0, 1]);
  assert.deepEqual(
    Array.from(tools.base64ToBytes(tools.bytesToBase64([0, 1]))),
    [0, 1]
  );
  assert.deepEqual(Array.from(tools.base64ToBytes("")), []);

  const allBytes = Array.from({ length: 256 }, (_item, index) => index);
  const encoded = tools.bytesToBase64(allBytes);
  assert.equal(
    encoded.includes("\n"),
    false
  );
  assert.deepEqual(
    Array.from(tools.base64ToBytes(encoded)),
    allBytes
  );
  assert.equal(
    tools.bytesToBase64(new Uint8Array([0, 1])),
    "AAE="
  );

  for (const invalid of [
    null,
    123,
    "A",
    "AA",
    "AAA",
    "AAAAA",
    "AA=A",
    "A===",
    "====",
    "AA====",
    "AA==AA==",
    "AB==",
    "AAB=",
    "TQ==\n",
    "TQ ==",
    "TQ-_",
    "éé=="
  ]) {
    expectInvalidBase64(invalid);
  }
  assert.throws(
    () => tools.bytesToBase64([256]),
    (error) =>
      error instanceof TypeError &&
      error.message === "INVALID_BYTES"
  );
  assert.throws(
    () => tools.bytesToBase64([1.5]),
    (error) =>
      error instanceof TypeError &&
      error.message === "INVALID_BYTES"
  );
});

test("manual UTF-8 codec preserves valid text and replaces invalid sequences safely", () => {
  assert.deepEqual(
    Array.from(tools.encodeTextBytes("A¢€😀", "utf-8")),
    [0x41, 0xC2, 0xA2, 0xE2, 0x82, 0xAC, 0xF0, 0x9F, 0x98, 0x80]
  );
  assert.equal(
    tools.decodeTextBytes(
      [0x41, 0xC2, 0xA2, 0xE2, 0x82, 0xAC, 0xF0, 0x9F, 0x98, 0x80],
      "utf-8"
    ),
    "A¢€😀"
  );
  assert.deepEqual(
    Array.from(tools.encodeTextBytes("a\uD800b\uDC00", "utf-8")),
    [0x61, 0xEF, 0xBF, 0xBD, 0x62, 0xEF, 0xBF, 0xBD]
  );
  const maxScalar = String.fromCodePoint(0x10FFFF);
  const maxBytes = tools.encodeTextBytes(maxScalar, "utf-8");
  assert.deepEqual(Array.from(maxBytes), [0xF4, 0x8F, 0xBF, 0xBF]);
  assert.equal(tools.decodeTextBytes(maxBytes, "utf-8"), maxScalar);

  const cases = [
    [[0xE2, 0x82, 0x41, 0xE2, 0x82, 0xAC], "\uFFFDA€"],
    [[0xC2, 0x41], "\uFFFDA"],
    [[0x80, 0x41, 0xF0, 0x9F, 0x98, 0x80], "\uFFFDA😀"],
    [[0xE4, 0xB8], "\uFFFD"],
    [[0xF0, 0x9F, 0x98], "\uFFFD"],
    [[0xF0, 0x9F, 0x98, 0x41], "\uFFFDA"],
    [[0xC0, 0xAF, 0x41], "\uFFFD\uFFFDA"],
    [[0xED, 0xA0, 0x80, 0x41], "\uFFFD\uFFFD\uFFFDA"],
    [[0xEF, 0xBF, 0xBE], "\uFFFD"],
    [[0xEF, 0xBF, 0xBF], "\uFFFD"]
  ];
  for (const [bytes, expected] of cases) {
    assert.equal(
      tools.decodeTextBytes(bytes, "utf-8"),
      expected,
      bytes.join(",")
    );
  }

  const bomBytes = tools.encodeTextBytes("A", "utf-8-bom");
  assert.deepEqual(Array.from(bomBytes), [0xEF, 0xBB, 0xBF, 0x41]);
  assert.equal(tools.decodeTextBytes(bomBytes, "utf-8-bom"), "A");
  assert.equal(tools.decodeTextBytes(bomBytes, "utf-8"), "\uFEFFA");
  const existingBom = tools.encodeTextBytes("\uFEFFA", "utf-8-bom");
  assert.deepEqual(
    Array.from(existingBom),
    [0xEF, 0xBB, 0xBF, 0xEF, 0xBB, 0xBF, 0x41]
  );
  assert.equal(
    tools.decodeTextBytes(existingBom, "utf-8-bom"),
    "\uFEFFA"
  );
});

test("manual UTF-16LE and UTF-16BE codecs handle BOMs, surrogate pairs and odd tails", () => {
  assert.deepEqual(
    Array.from(tools.encodeTextBytes("A😀", "utf-16le")),
    [0xFF, 0xFE, 0x41, 0x00, 0x3D, 0xD8, 0x00, 0xDE]
  );
  assert.deepEqual(
    Array.from(tools.encodeTextBytes("A😀", "utf-16be")),
    [0xFE, 0xFF, 0x00, 0x41, 0xD8, 0x3D, 0xDE, 0x00]
  );
  assert.equal(
    tools.decodeTextBytes(
      [0xFF, 0xFE, 0x41, 0x00, 0x3D, 0xD8, 0x00, 0xDE],
      "utf-16le"
    ),
    "A😀"
  );
  assert.equal(
    tools.decodeTextBytes(
      [0xFE, 0xFF, 0x00, 0x41, 0xD8, 0x3D, 0xDE, 0x00],
      "utf-16be"
    ),
    "A😀"
  );
  assert.equal(
    tools.decodeTextBytes([0x2D, 0x4E], "utf-16le"),
    "中"
  );
  assert.equal(
    tools.decodeTextBytes([0x4E, 0x2D], "utf-16be"),
    "中"
  );
  assert.equal(
    tools.decodeTextBytes([0x41, 0x00, 0xFF], "utf-16le"),
    "A\uFFFD"
  );
  assert.equal(
    tools.decodeTextBytes([0x00, 0x41, 0xFF], "utf-16be"),
    "A\uFFFD"
  );
  assert.equal(
    tools.decodeTextBytes([0x00, 0xD8, 0x41, 0x00], "utf-16le"),
    "\uFFFDA"
  );
  assert.equal(
    tools.decodeTextBytes([0x00, 0xDC], "utf-16le"),
    "\uFFFD"
  );
  assert.equal(
    tools.decodeTextBytes([0x00, 0xDE, 0x3D, 0xD8], "utf-16le"),
    "\uFFFD\uFFFD"
  );
  assert.deepEqual(
    Array.from(tools.encodeTextBytes("", "utf-16le")),
    [0xFF, 0xFE]
  );
  assert.equal(tools.decodeTextBytes([0xFF, 0xFE], "utf-16le"), "");
  assert.deepEqual(
    Array.from(tools.encodeTextBytes("\uD800", "utf-16le")),
    [0xFF, 0xFE, 0xFD, 0xFF]
  );
  const encodedNoncharacter = tools.encodeTextBytes("\uFFFE", "utf-16be");
  assert.deepEqual(
    Array.from(encodedNoncharacter),
    [0xFE, 0xFF, 0xFF, 0xFE]
  );
  assert.equal(
    tools.decodeTextBytes(encodedNoncharacter, "utf-16be"),
    "\uFFFE"
  );
});

test("all encodings round-trip text, newlines and transport payloads", () => {
  const unicodeSample = "中文😀 café\r\nline2\nline3\rline4";
  const windowsSample = "café €ŒœŸ\r\nline2\nline3\rline4";
  for (const encoding of [
    "utf-8",
    "utf-8-bom",
    "utf-16le",
    "utf-16be"
  ]) {
    const encoded = tools.encodeTextBytes(unicodeSample, encoding);
    assert.equal(encoded instanceof Uint8Array, true, encoding);
    assert.equal(
      tools.decodeTextBytes(encoded, encoding),
      unicodeSample,
      encoding
    );
  }
  for (const encoding of ["windows-1252"]) {
    const encoded = tools.encodeTextBytes(windowsSample, encoding);
    assert.equal(encoded instanceof Uint8Array, true);
    assert.equal(
      tools.decodeTextBytes(encoded, encoding),
      windowsSample
    );
  }
  assert.deepEqual(
    Array.from(tools.encodeTextBytes(unicodeSample, "utf-8-bom").slice(0, 3)),
    [0xEF, 0xBB, 0xBF]
  );
  assert.deepEqual(
    Array.from(tools.encodeTextBytes(unicodeSample, "utf-16le").slice(0, 2)),
    [0xFF, 0xFE]
  );
  assert.deepEqual(
    Array.from(tools.encodeTextBytes(unicodeSample, "utf-16be").slice(0, 2)),
    [0xFE, 0xFF]
  );

  const transport = tools.encodeTextForTransport(unicodeSample, "utf-16be");
  assert.deepEqual(Object.keys(transport).sort(), ["base64", "bytes", "encoding"]);
  assert.equal(transport.encoding, "utf-16be");
  assert.equal(transport.bytes instanceof Uint8Array, true);
  assert.equal(
    transport.base64,
    tools.bytesToBase64(transport.bytes)
  );
  assert.equal(
    tools.decodeTextBytes(
      tools.base64ToBytes(transport.base64),
      transport.encoding
    ),
    unicodeSample
  );
  assert.equal(
    tools.encodeTextForTransport("x", "not-an-encoding").encoding,
    "utf-8"
  );
});

test("inspectTextEncoding stays compatible and adds detected hints", () => {
  const legacy = tools.inspectTextEncoding("\uFEFFa\r\nb");
  assert.equal(legacy.hasBom, true);
  assert.equal(legacy.encoding, "utf-8-bom");
  assert.equal(legacy.newlineStyle, "crlf");
  assert.equal(legacy.label, "UTF-8 BOM");
  assert.deepEqual(legacy.detectedEncoding, {
    encoding: "utf-8-bom",
    bom: true,
    confidence: "bom"
  });
  assert.equal(legacy.windows1252, false);
  assert.equal(legacy.utf16, false);

  const rawUtf8Bom = tools.inspectTextEncoding(
    byteString([0xEF, 0xBB, 0xBF, 0x41, 0x0A])
  );
  assert.equal(rawUtf8Bom.hasBom, false);
  assert.equal(rawUtf8Bom.encoding, "utf-8");
  assert.equal(rawUtf8Bom.detectedEncoding.encoding, "utf-8-bom");
  assert.equal(rawUtf8Bom.detectedEncoding.confidence, "bom");

  const cp1252 = tools.inspectTextEncoding(byteString([0x80, 0x41]));
  assert.equal(cp1252.encoding, "utf-8");
  assert.equal(cp1252.detectedEncoding.encoding, "windows-1252");
  assert.equal(cp1252.windows1252, true);
  assert.equal(cp1252.utf16, false);

  const utf16 = tools.inspectTextEncoding(
    byteString([0xFF, 0xFE, 0x41, 0x00])
  );
  assert.equal(utf16.detectedEncoding.encoding, "utf-16le");
  assert.equal(utf16.utf16, true);
  assert.equal(utf16.windows1252, false);
});

test("encoding helpers safely fall back above the 8 MiB character guard", () => {
  const oversized = "a".repeat(8 * 1024 * 1024 + 1);
  const detected = tools.detectTextEncoding(oversized);
  assert.equal(detected.ok, false);
  assert.equal(detected.reason, "text-limit");
  assert.equal(detected.encoding, "utf-8");
  assert.equal(detected.confidence, "fallback");

  const inspected = tools.inspectTextEncoding(oversized);
  assert.equal(inspected.ok, false);
  assert.equal(inspected.reason, "text-limit");
  assert.equal(inspected.text, oversized);
  assert.equal(inspected.encoding, "utf-8");
  assert.equal(inspected.detectedEncoding.ok, false);
  assert.equal(inspected.newlineStyle, "none");

  const encoded = tools.encodeTextBytes(oversized, "utf-8");
  assert.equal(encoded instanceof Uint8Array, true);
  assert.equal(encoded.length, 0);

  const transport = tools.encodeTextForTransport(oversized, "utf-16le");
  assert.equal(transport.ok, false);
  assert.equal(transport.reason, "text-limit");
  assert.equal(transport.text, oversized);
  assert.equal(transport.encoding, "utf-16le");
  assert.equal(transport.bytes.length, 0);
  assert.equal(transport.base64, "");

  assert.equal(
    tools.decodeTextBytes(new Uint8Array(8 * 1024 * 1024 + 1), "utf-8"),
    ""
  );
});

test("normalizeFindHistory trims, sanitizes, deduplicates, sorts and limits entries", () => {
  assert.equal(tools.MAX_FIND_HISTORY, 30);
  assert.equal(tools.MAX_FIND_QUERY_CHARS, 200);
  assert.deepEqual(tools.normalizeFindHistory(null), []);
  assert.deepEqual(tools.normalizeFindHistory("not-an-array"), []);

  const overlong = "x".repeat(205);
  const input = [
    { query: "  first  ", at: 10 },
    { query: "second\u0000\n", at: 30 },
    "legacy",
    { query: "first", at: 20 },
    { query: "second\u0007", at: 40 },
    { query: "", at: 99 },
    { query: 123, at: 100 },
    null,
    { query: overlong, at: 5 },
    { query: "  ", at: 1 },
    { query: "emoji😀", at: 20 },
    { query: "emoji😀", at: 15 }
  ];
  Object.freeze(input);
  input.forEach((item) => {
    if (item && typeof item === "object") Object.freeze(item);
  });
  const normalized = tools.normalizeFindHistory(input);
  assert.deepEqual(normalized, [
    { query: "second", at: 40 },
    { query: "first", at: 20 },
    { query: "emoji😀", at: 20 },
    { query: overlong.slice(0, 200), at: 5 },
    { query: "legacy", at: 0 }
  ]);
  assert.notEqual(normalized[0], input[4]);
  assert.deepEqual(tools.normalizeFindHistory(input, 2), [
    { query: "second", at: 40 },
    { query: "first", at: 20 }
  ]);
  assert.deepEqual(tools.normalizeFindHistory(input, 0), []);

  const surrogateBoundary = [
    { query: `${"a".repeat(199)}😀`, at: 2 },
    { query: `${"b".repeat(198)}😀`, at: 1 }
  ];
  const truncated = tools.normalizeFindHistory(surrogateBoundary);
  assert.equal(truncated[0].query, "a".repeat(199));
  assert.equal(truncated[1].query, `${"b".repeat(198)}😀`);
  assert.equal(
    /[\uD800-\uDFFF]/.test(
      truncated[0].query.slice(-1)
    ),
    false
  );

  const many = Array.from({ length: 35 }, (_item, index) => ({
    query: `q${index}`,
    at: index
  }));
  const limited = tools.normalizeFindHistory(many);
  assert.equal(limited.length, tools.MAX_FIND_HISTORY);
  assert.equal(limited[0].query, "q34");
  assert.equal(limited[29].query, "q5");
});

test("recordFindQuery and findHistoryQuery preserve purity and newest-first semantics", () => {
  const history = Object.freeze([
    Object.freeze({ query: "alpha", at: 100 }),
    Object.freeze({ query: "beta", at: 90 })
  ]);
  const added = tools.recordFindQuery(history, "  gamma\u0000 ", 110);
  assert.deepEqual(added, [
    { query: "gamma", at: 110 },
    { query: "alpha", at: 100 },
    { query: "beta", at: 90 }
  ]);
  assert.deepEqual(history, [
    { query: "alpha", at: 100 },
    { query: "beta", at: 90 }
  ]);
  assert.notEqual(added, history);

  const promoted = tools.recordFindQuery(added, "alpha", 120);
  assert.deepEqual(promoted, [
    { query: "alpha", at: 120 },
    { query: "gamma", at: 110 },
    { query: "beta", at: 90 }
  ]);
  const tied = tools.recordFindQuery(promoted, "delta", 120);
  assert.equal(tied[0].query, "delta");
  assert.equal(tied.filter((entry) => entry.query === "delta").length, 1);

  const emptyRecord = tools.recordFindQuery(promoted, " \u0000 ", 130);
  assert.deepEqual(emptyRecord, promoted);
  assert.notEqual(emptyRecord, promoted);

  const fromStrings = tools.recordFindQuery(["old", "older"], " fresh ", 5);
  assert.deepEqual(fromStrings, [
    { query: "fresh", at: 5 },
    { query: "old", at: 0 },
    { query: "older", at: 0 }
  ]);

  const seeded = Array.from({ length: 30 }, (_item, index) => ({
    query: `q${index}`,
    at: 100 - index
  }));
  const capped = tools.recordFindQuery(seeded, "new", 200);
  assert.equal(capped.length, 30);
  assert.equal(capped[0].query, "new");
  assert.equal(capped.at(-1).query, "q28");

  assert.deepEqual(
    tools.findHistoryQuery(added, " gamma "),
    { query: "gamma", at: 110 }
  );
  assert.equal(tools.findHistoryQuery(added, "missing"), null);
  assert.equal(tools.findHistoryQuery(added, "  "), null);
});
