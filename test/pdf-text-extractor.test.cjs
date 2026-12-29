const assert = require("node:assert/strict");
const test = require("node:test");
const zlib = require("node:zlib");
const {
  extractPdfText,
  parseToUnicodeCMap,
  decodePdfLiteralBytes,
  decodePdfLiteralString,
  decodeAsciiHex,
  decodeAscii85
} = require("../src/pdf-text-extractor.cjs");

function buildPdf(objects, trailerExtra = "") {
  const chunks = [Buffer.from("%PDF-1.7\n%\xE2\xE3\xCF\xD3\n", "latin1")];
  const offsets = [];
  let maxObject = 0;
  for (const [number, body] of objects) {
    maxObject = Math.max(maxObject, number);
    offsets[number] = chunks.reduce((total, chunk) => total + chunk.length, 0);
    const bodyBuffer = Buffer.isBuffer(body) ? body : Buffer.from(body, "latin1");
    chunks.push(
      Buffer.from(`${number} 0 obj\n`, "latin1"),
      bodyBuffer,
      Buffer.from("\nendobj\n", "latin1")
    );
  }
  const xrefOffset = chunks.reduce((total, chunk) => total + chunk.length, 0);
  const size = maxObject + 1;
  const xrefRows = ["0000000000 65535 f "];
  for (let number = 1; number < size; number += 1) {
    xrefRows.push(`${String(offsets[number] || 0).padStart(10, "0")} 00000 n `);
  }
  chunks.push(Buffer.from(
    `xref\n0 ${size}\n${xrefRows.join("\n")}\ntrailer\n<< /Size ${size} /Root 1 0 R ${trailerExtra}>>\nstartxref\n${xrefOffset}\n%%EOF\n`,
    "latin1"
  ));
  return Buffer.concat(chunks);
}

function streamObject(content, options = {}) {
  const source = Buffer.isBuffer(content) ? content : Buffer.from(content, "latin1");
  let data = source;
  let filter = "";
  if (options.flate) {
    data = zlib.deflateSync(source);
    filter = "/Filter /FlateDecode ";
  }
  if (options.hex) {
    data = Buffer.from(`${source.toString("hex")}>`, "latin1");
    filter = "/Filter /ASCIIHexDecode ";
  }
  return Buffer.concat([
    Buffer.from(`<< ${filter}/Length ${data.length} >>\nstream\n`, "latin1"),
    data,
    Buffer.from("\nendstream", "latin1")
  ]);
}

function basicObjects(pageContents, options = {}) {
  const pages = pageContents.map((_, index) => `${index + 3} 0 R`).join(" ");
  const objects = [
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, `<< /Type /Pages /Kids [${pages}] /Count ${pageContents.length} >>`]
  ];
  pageContents.forEach((content, index) => {
    const pageNumber = index + 3;
    const contentNumber = 20 + index;
    objects.push([
      pageNumber,
      `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 50 0 R >> >> /Contents ${contentNumber} 0 R >>`
    ]);
    objects.push([contentNumber, content]);
  });
  objects.push([50, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]);
  return objects;
}

test("extracts uncompressed and Flate text from multiple pages", () => {
  const first = streamObject(
    "BT /F1 12 Tf 72 720 Td (Hello PDF) Tj 0 -14 Td (Second line) Tj ET"
  );
  const second = streamObject(
    "BT /F1 12 Tf 72 720 Td (Third page) Tj T* (Fourth line) Tj ET",
    { flate: true }
  );
  const result = extractPdfText(buildPdf(basicObjects([first, second])));
  assert.equal(result.pageCount, 2);
  assert.match(result.text, /Hello PDF\nSecond line/);
  assert.match(result.text, /Third page\nFourth line/);
  assert.equal(result.encrypted, false);
  assert.equal(result.pdfVersion, "1.7");
});

test("supports TJ arrays, escaped literals, hex strings and UTF-16BE", () => {
  const content = [
    "BI /W 1 /H 1 /CS /G /BPC 8 ID ",
    "\x00",
    " EI",
    " BT /F1 12 Tf 72 720 Td [(Hello) -180 (World)] TJ",
    " 0 -20 Td (Escaped \\(paren\\) \\\\ slash \\101) Tj",
    " 0 -20 Td <48657820737472696e67> Tj",
    " 0 -20 Td <FEFF4E2D65876D4B8BD5> Tj ET"
  ].join("");
  const pdf = buildPdf(basicObjects([streamObject(content)]));
  const result = extractPdfText(pdf);
  assert.match(result.text, /Hello World/);
  assert.match(result.text, /Escaped \(paren\) \\ slash A/);
  assert.match(result.text, /Hex string/);
  assert.match(result.text, /中文测试/);
});

test("maps glyph codes through ToUnicode CMaps including bfrange", () => {
  const cmap = [
    "/CIDInit /ProcSet findresource begin",
    "2 begincodespacerange",
    "<0000> <FFFF>",
    "endcodespacerange",
    "2 beginbfchar",
    "<0001> <4E2D>",
    "<0002> <6587>",
    "endbfchar",
    "1 beginbfrange",
    "<0003> <0005> <0041>",
    "endbfrange",
    "end"
  ].join("\n");
  const font = "<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /Identity-H /ToUnicode 60 0 R >>";
  const objects = [
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 50 0 R >> >> /Contents 20 0 R >>"],
    [20, streamObject("BT /F1 12 Tf <00010002> Tj 0 -20 Td <000300040005> Tj ET")],
    [50, font],
    [60, streamObject(cmap)]
  ];
  const result = extractPdfText(buildPdf(objects));
  assert.match(result.text, /中文/);
  assert.match(result.text, /ABC/);
  const parsed = parseToUnicodeCMap(cmap);
  assert.equal(parsed.mapping.get("0001"), "中");
  assert.equal(parsed.mapping.get("0005"), "C");
});

test("expands object streams and decodes ASCIIHex content", () => {
  const pageBody = "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>";
  const fontBody = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
  const header = `3 0 5 ${pageBody.length + 1}`;
  const objectStreamText = `${header}\n${pageBody}\n${fontBody}`;
  const compressed = zlib.deflateSync(Buffer.from(objectStreamText, "latin1"));
  const objects = [
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [6, streamObject("BT /F1 12 Tf (ASCIIHex page) Tj ET", { hex: true })],
    [10, Buffer.concat([
      Buffer.from(`<< /Type /ObjStm /N 2 /First ${header.length + 1} /Filter /FlateDecode /Length ${compressed.length} >>\nstream\n`, "latin1"),
      compressed,
      Buffer.from("\nendstream", "latin1")
    ])]
  ];
  const result = extractPdfText(buildPdf(objects));
  assert.equal(result.pageCount, 1);
  assert.match(result.text, /ASCIIHex page/);
});

test("rejects encrypted, malformed, empty and oversized PDF inputs", () => {
  const valid = buildPdf(basicObjects([
    streamObject("BT /F1 12 Tf (Safe PDF) Tj ET")
  ]));
  assert.throws(
    () => extractPdfText(buildPdf(
      basicObjects([streamObject("BT (Hidden) Tj ET")]),
      "/Encrypt 9 0 R "
    )),
    (error) => error.code === "KNOWLEDGE_UNSUPPORTED" && /加密/.test(error.message)
  );
  assert.throws(
    () => extractPdfText(Buffer.from("not a pdf")),
    (error) => error.code === "KNOWLEDGE_PDF_INVALID"
  );
  assert.throws(
    () => extractPdfText(Buffer.from("%PDF-1.7\n1 0 obj\n<<>>\nendobj\n")),
    (error) => error.code === "KNOWLEDGE_PDF_EMPTY"
  );
  assert.throws(
    () => extractPdfText(valid, { maxInputBytes: 10 }),
    (error) => error.code === "KNOWLEDGE_PDF_TOO_LARGE"
  );
  const hugeContent = streamObject(
    `BT /F1 12 Tf (${"A".repeat(50_000)}) Tj ET`,
    { flate: true }
  );
  assert.throws(
    () => extractPdfText(buildPdf(basicObjects([hugeContent])), {
      maxStreamBytes: 1024
    }),
    (error) => error.code === "KNOWLEDGE_PDF_TOO_LARGE"
  );
  assert.throws(
    () => extractPdfText(valid, { maxObjects: 2 }),
    (error) => error.code === "KNOWLEDGE_PDF_TOO_LARGE"
  );
  assert.throws(
    () => extractPdfText(valid, { maxTextChars: 3 }),
    (error) => error.code === "KNOWLEDGE_PDF_TOO_LARGE"
  );
});

test("decodes PDF literal bytes and ASCII filters safely", () => {
  assert.equal(decodePdfLiteralBytes("A\\101\\n").toString("latin1"), "AA\n");
  assert.equal(decodePdfLiteralString("\\050hi\\051"), "(hi)");
  assert.equal(decodeAsciiHex("48 69>").toString("latin1"), "Hi");
  assert.equal(decodeAscii85("87cURD]j7BEbo80~>").toString("latin1"), "Hello world!");
  assert.equal(decodeAscii85("87cURD]p8~>").toString("latin1"), "Hello!!");
  assert.throws(() => decodeAsciiHex("GG>"), {
    code: "KNOWLEDGE_PDF_INVALID"
  });
  assert.throws(() => decodeAscii85("!"), {
    code: "KNOWLEDGE_PDF_INVALID"
  });
});
