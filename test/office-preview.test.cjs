const assert = require("node:assert/strict");
const test = require("node:test");
const zlib = require("node:zlib");
const {
  extractOfficeText,
  createZipReader,
  MAX_INPUT_BYTES
} = require("../src/office-preview.cjs");

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function buildZip(entries, options = {}) {
  const chunks = [];
  const central = [];
  let offset = 0;
  for (const entry of entries) {
    const name = Buffer.from(String(entry.name), "utf8");
    const raw = Buffer.isBuffer(entry.data)
      ? Buffer.from(entry.data)
      : Buffer.from(String(entry.data || ""), "utf8");
    const compression = entry.deflate ? 8 : 0;
    const compressed = entry.deflate ? zlib.deflateRawSync(raw) : raw;
    const flags = 0x0800 | (entry.flags || 0);
    const crc = entry.corruptCrc ? 0 : crc32(raw);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(flags, 6);
    local.writeUInt16LE(compression, 8);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(compressed.length, 18);
    local.writeUInt32LE(raw.length, 22);
    local.writeUInt16LE(name.length, 26);
    chunks.push(local, name, compressed);
    const header = Buffer.alloc(46);
    header.writeUInt32LE(0x02014b50, 0);
    header.writeUInt16LE(20, 4);
    header.writeUInt16LE(20, 6);
    header.writeUInt16LE(flags, 8);
    header.writeUInt16LE(compression, 10);
    header.writeUInt32LE(crc, 16);
    header.writeUInt32LE(compressed.length, 20);
    header.writeUInt32LE(raw.length, 24);
    header.writeUInt16LE(name.length, 28);
    header.writeUInt32LE(offset, 42);
    central.push(header, name);
    offset += local.length + name.length + compressed.length;
  }
  const centralBuffer = Buffer.concat(central);
  chunks.push(centralBuffer);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(options.zip64 ? 0xffff : entries.length, 10);
  eocd.writeUInt32LE(centralBuffer.length, 12);
  eocd.writeUInt32LE(offset, 16);
  chunks.push(eocd);
  return Buffer.concat(chunks);
}

function buildXlsx(options = {}) {
  return buildZip([
    {
      name: "xl/workbook.xml",
      data: `<?xml version="1.0"?><workbook xmlns:r="r"><sheets><sheet name="Sales" sheetId="1" r:id="rId1"/><sheet name="Summary" sheetId="2" r:id="rId2"/></sheets></workbook>`,
      deflate: options.deflate
    },
    {
      name: "xl/_rels/workbook.xml.rels",
      data: `<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="worksheets/sheet2.xml"/></Relationships>`
    },
    {
      name: "xl/sharedStrings.xml",
      data: `<sst><si><t>Apple</t></si><si><t>Pear</t></si><si><t>Total</t></si></sst>`,
      deflate: options.deflateShared
    },
    {
      name: "xl/worksheets/sheet1.xml",
      data: `<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="inlineStr"><is><t>12</t></is></c></row><row r="2"><c r="A2" t="s"><v>1</v></c><c r="B2"><v>7.5</v></c></row></sheetData></worksheet>`
    },
    {
      name: "xl/worksheets/sheet2.xml",
      data: `<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>2</v></c><c r="B1" t="b"><v>1</v></c></row></sheetData></worksheet>`,
      deflate: options.deflateSheet
    }
  ], options);
}

function buildPptx(options = {}) {
  return buildZip([
    {
      name: "ppt/slides/slide2.xml",
      data: `<p:sld><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Second slide</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>`,
      deflate: options.deflateSecond
    },
    {
      name: "ppt/slides/slide1.xml",
      data: `<p:sld><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Hello </a:t></a:r><a:r><a:t>World</a:t></a:r></a:p><a:p><a:r><a:t>Line two</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>`,
      deflate: options.deflateFirst
    }
  ], options);
}

test("extracts XLSX sheets, shared strings, inline strings and numbers", () => {
  const result = extractOfficeText(buildXlsx({ deflate: true, deflateShared: true, deflateSheet: true }), ".xlsx");
  assert.equal(result.kind, "xlsx");
  assert.equal(result.sheetCount, 2);
  assert.deepEqual(result.sheetNames, ["Sales", "Summary"]);
  assert.match(result.text, /^Sheet: Sales/m);
  assert.match(result.text, /A1: Apple \| B1: 12/);
  assert.match(result.text, /A2: Pear \| B2: 7\.5/);
  assert.match(result.text, /Sheet: Summary/);
  assert.match(result.text, /A1: Total \| B1: TRUE/);
  assert.ok(result.text.indexOf("Sheet: Sales") < result.text.indexOf("Sheet: Summary"));
  assert.equal(result.truncated, false);
  assert.equal(extractOfficeText(buildXlsx(), ".xlsm").kind, "xlsx");
});

test("extracts PowerPoint slides in numeric order with paragraph text", () => {
  const result = extractOfficeText(buildPptx({ deflateSecond: true }), ".pptx");
  assert.equal(result.kind, "pptx");
  assert.equal(result.slideCount, 2);
  assert.match(result.text, /^Slide 1\nHello World\nLine two/m);
  assert.match(result.text, /Slide 2\nSecond slide/);
  assert.ok(result.text.indexOf("Slide 1") < result.text.indexOf("Slide 2"));
  assert.equal(result.truncated, false);
  assert.equal(extractOfficeText(buildPptx(), ".pptm").kind, "pptx");
});

test("rejects unsafe, malformed, encrypted and oversized Office archives", () => {
  assert.throws(() => extractOfficeText(Buffer.alloc(0), ".xlsx"), /为空/);
  assert.throws(() => extractOfficeText(Buffer.alloc(32), ".xlsx"), /ZIP|文件头|损坏/);
  assert.throws(() => extractOfficeText(Buffer.alloc(MAX_INPUT_BYTES + 1), ".xlsx"), /安全上限/);
  assert.throws(() => extractOfficeText(buildXlsx(), ".txt"), /仅支持/);
  assert.throws(() => extractOfficeText(buildZip([{ name: "../evil.xml", data: "x" }]), ".xlsx"), /不安全/);
  assert.throws(() => extractOfficeText(buildZip([
    { name: "a.xml", data: "a" },
    { name: "a.xml", data: "b" }
  ]), ".xlsx"), /重复/);
  assert.throws(() => extractOfficeText(buildZip([
    { name: "a.xml", data: "a", flags: 0x0001 }
  ]), ".xlsx"), /加密/);
  const badCrc = buildZip([
    {
      name: "xl/workbook.xml",
      data: `<workbook><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>`,
      corruptCrc: true
    },
    { name: "xl/worksheets/sheet1.xml", data: "<worksheet><sheetData/></worksheet>" }
  ]);
  assert.throws(() => extractOfficeText(badCrc, ".xlsx"), /CRC|解压|损坏/);
  assert.throws(() => extractOfficeText(buildZip([
    { name: "a.xml", data: "a" }
  ], { zip64: true }), ".xlsx"), /ZIP64/);
  const reader = createZipReader(buildXlsx({ deflateShared: true }));
  const shared = reader.readText("xl/sharedStrings.xml");
  assert.match(shared, /Apple/);
});

test("returns a clear empty error for Office documents without text", () => {
  const emptyXlsx = buildZip([
    { name: "xl/workbook.xml", data: `<workbook><sheets><sheet name="Empty" sheetId="1"/></sheets></workbook>` },
    { name: "xl/worksheets/sheet1.xml", data: "<worksheet><sheetData/></worksheet>" }
  ]);
  assert.throws(() => extractOfficeText(emptyXlsx, ".xlsx"), /没有可读取的文本/);
  assert.throws(() => extractOfficeText(buildZip([
    { name: "ppt/slides/slide1.xml", data: "<p:sld><p:cSld/></p:sld>" }
  ]), ".pptx"), /没有可读取的文本/);
});
