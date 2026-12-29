const assert = require("node:assert/strict");
const test = require("node:test");
const zlib = require("node:zlib");
const {
  extractOfficeLayout,
  LAYOUT_HARD_LIMITS,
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

function buildDocx(options = {}) {
  const styles = options.styles || `
    <w:styles>
      <w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/></w:style>
      <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style>
      <w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/></w:style>
    </w:styles>`;
  const numbering = options.numbering || `
    <w:numbering>
      <w:abstractNum w:abstractNumId="0">
        <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/></w:lvl>
        <w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/></w:lvl>
      </w:abstractNum>
      <w:abstractNum w:abstractNumId="1">
        <w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl>
      </w:abstractNum>
      <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
      <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
    </w:numbering>`;
  const documentXml = options.documentXml || `
    <w:document>
      <w:body>
        <w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>Quarterly &amp; &lt;script&gt;alert(1)&lt;/script&gt; Report</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Overview</w:t></w:r></w:p>
        <w:p>
          <w:r><w:rPr><w:i/><w:u w:val="single"/><w:strike/></w:rPr><w:t>Styled "quoted" &amp; text</w:t></w:r>
          <w:hyperlink r:id="rId9"><w:r><w:t> Safe link text</w:t></w:r></w:hyperlink>
          <w:r><w:drawing><p:inline/></w:drawing></w:r>
        </w:p>
        <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet item</w:t></w:r></w:p>
        <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>First step</w:t></w:r></w:p>
        <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Nested bullet</w:t></w:r></w:p>
        <w:tbl>
          <w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:p><w:r><w:t>Name</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Value</w:t></w:r></w:p></w:tc></w:tr>
          <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Merged header</w:t></w:r></w:p></w:tc></w:tr>
          <w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>Span</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Top</w:t></w:r></w:p></w:tc></w:tr>
          <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>Bottom</w:t></w:r></w:p></w:tc></w:tr>
        </w:tbl>
      </w:body>
    </w:document>`;
  return buildZip([
    {
      name: "docProps/core.xml",
      data: `<cp:coreProperties><dc:title>Quarterly &amp; Plan</dc:title></cp:coreProperties>`,
      deflate: options.deflate
    },
    { name: "word/document.xml", data: documentXml, deflate: options.deflate },
    { name: "word/styles.xml", data: styles, deflate: options.deflate },
    { name: "word/numbering.xml", data: numbering, deflate: options.deflate }
  ], options);
}

function buildXlsx(options = {}) {
  const sheets = options.sheets || [
    {
      name: "Sales & <Q1>",
      path: "xl/worksheets/sheet1.xml",
      xml: `
        <worksheet>
          <sheetData>
            <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="inlineStr"><is><t>Price "USD"</t></is></c></row>
            <row r="2"><c r="A2" t="s"><v>1</v></c><c r="B2" s="1"><v>1</v></c><c r="C2"><f>B2*2</f><v>2</v></c></row>
            <row r="3"><c r="A3" t="b"><v>1</v></c><c r="B3" s="2"><v>0.25</v></c><c r="C3" t="e"><v>#DIV/0!</v></c></row>
            <row r="4"><c r="A4" s="1"><v>45292</v></c><c r="B4"><f>SUM(1,2)</f></c></row>
            <row r="6"><c r="A6" t="inlineStr"><is><t>Merged</t></is></c></row>
          </sheetData>
          <mergeCells count="1"><mergeCell ref="A6:B7"/></mergeCells>
        </worksheet>`
    },
    {
      name: "Summary",
      path: "xl/worksheets/sheet2.xml",
      xml: `
        <worksheet>
          <sheetData>
            <row r="1"><c r="A1" t="str"><v>&lt;b&gt;Bold&lt;/b&gt;</v></c><c r="B1" t="d"><v>2024-01-02</v></c></row>
          </sheetData>
        </worksheet>`
    }
  ];
  return buildZip([
    {
      name: "xl/workbook.xml",
      data: `<workbook><workbookPr date1904="0"/><sheets>${sheets.map((sheet, index) =>
        `<sheet name="${sheet.name.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;")}" sheetId="${index + 1}" r:id="rId${index + 1}"/>`
      ).join("")}</sheets></workbook>`,
      deflate: options.deflate
    },
    {
      name: "xl/_rels/workbook.xml.rels",
      data: `<Relationships>${sheets.map((sheet, index) =>
        `<Relationship Id="rId${index + 1}" Target="worksheets/sheet${index + 1}.xml"/>`
      ).join("")}</Relationships>`
    },
    {
      name: "xl/sharedStrings.xml",
      data: `<sst><si><t>Item</t></si><si><t>Widget &amp; &lt;script&gt;alert(1)&lt;/script&gt;</t></si></sst>`,
      deflate: options.deflate
    },
    {
      name: "xl/styles.xml",
      data: `<styleSheet>
        <numFmts count="2"><numFmt numFmtId="164" formatCode="yyyy-mm-dd"/><numFmt numFmtId="165" formatCode="0.00%"/></numFmts>
        <cellXfs count="3"><xf numFmtId="0"/><xf numFmtId="164"/><xf numFmtId="165"/></cellXfs>
      </styleSheet>`,
      deflate: options.deflate
    },
    ...sheets.map((sheet) => ({
      name: sheet.path,
      data: sheet.xml,
      deflate: options.deflate
    }))
  ], options);
}

function buildPptx(options = {}) {
  const slide1 = options.slide1 || `
    <p:sld>
      <p:cSld><p:spTree>
        <p:nvGrpSpPr/><p:grpSpPr/>
        <p:sp>
          <p:nvSpPr><p:cNvPr id="2" name="Title 1"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
          <p:spPr/>
          <p:txBody><a:bodyPr/><a:p><a:r><a:rPr b="1"/><a:t>First &lt;script&gt;alert(1)&lt;/script&gt; Slide</a:t></a:r></a:p></p:txBody>
        </p:sp>
        <p:pic><p:nvPicPr><p:cNvPr id="3" name="Picture 1"/></p:nvPicPr><p:blipFill/><p:spPr/></p:pic>
        <p:graphicFrame>
          <p:nvGraphicFramePr><p:cNvPr id="4" name="Chart 1"/></p:nvGraphicFramePr>
          <a:graphic><a:graphicData><c:chart r:id="rId3"/></a:graphicData></a:graphic>
        </p:graphicFrame>
      </p:spTree></p:cSld>
    </p:sld>`;
  const slide2 = options.slide2 || `
    <p:sld>
      <p:cSld><p:spTree>
        <p:nvGrpSpPr/><p:grpSpPr/>
        <p:sp>
          <p:nvSpPr><p:cNvPr id="2" name="Title 1"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
          <p:spPr/>
          <p:txBody><a:bodyPr/><a:p><a:r><a:rPr b="1"/><a:t>Second &amp; Slide</a:t></a:r></a:p></p:txBody>
        </p:sp>
        <p:sp>
          <p:nvSpPr><p:cNvPr id="3" name="Content"/></p:nvSpPr><p:spPr/>
          <p:txBody><a:bodyPr/>
            <a:p><a:pPr><a:buChar char="•"/></a:pPr><a:r><a:rPr b="1"/><a:t>Bullet &amp; one</a:t></a:r></a:p>
            <a:p><a:pPr><a:buAutoNum type="arabicPeriod"/></a:pPr><a:r><a:t>Numbered</a:t></a:r></a:p>
          </p:txBody>
        </p:sp>
        <p:graphicFrame>
          <p:nvGraphicFramePr><p:cNvPr id="4" name="Table 1"/></p:nvGraphicFramePr>
          <a:graphic><a:graphicData><a:tbl>
            <a:tr><a:tc gridSpan="2"><a:txBody><a:p><a:r><a:t>Span &amp; cell</a:t></a:r></a:p></a:txBody></a:tc></a:tr>
            <a:tr><a:tc><a:txBody><a:p><a:r><a:t>A</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>B</a:t></a:r></a:p></a:txBody></a:tc></a:tr>
          </a:tbl></a:graphicData></a:graphic>
        </p:graphicFrame>
      </p:spTree></p:cSld>
    </p:sld>`;
  return buildZip([
    {
      name: "ppt/presentation.xml",
      data: `<p:presentation><p:sldIdLst><p:sldId id="257" r:id="rId2"/><p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>`,
      deflate: options.deflate
    },
    {
      name: "ppt/_rels/presentation.xml.rels",
      data: `<Relationships><Relationship Id="rId1" Target="slides/slide1.xml"/><Relationship Id="rId2" Target="slides/slide2.xml"/></Relationships>`
    },
    { name: "ppt/slides/slide1.xml", data: slide1, deflate: options.deflate },
    { name: "ppt/slides/slide2.xml", data: slide2, deflate: options.deflate }
  ], options);
}

test("DOCX layout preserves headings, runs, lists, links as text, media and merged tables", () => {
  const layout = extractOfficeLayout(buildDocx({ deflate: true }), ".docx");
  assert.equal(layout.ok, true);
  assert.equal(layout.kind, "docx");
  assert.equal(layout.version, 1);
  assert.equal(layout.truncated, false);
  assert.equal(layout.sections.length, 1);
  const section = layout.sections[0];
  assert.equal(section.type, "document");
  assert.equal(section.title, "Quarterly & Plan");
  assert.match(section.html, /<h1 class="od-doc-title">Quarterly &amp; &lt;script&gt;alert\(1\)&lt;\/script&gt; Report<\/h1>/);
  assert.match(section.html, /<h1 class="od-doc-heading od-align-center od-heading-1"><strong>Overview<\/strong><\/h1>/);
  assert.match(section.html, /<em><u class="od-doc-underline"><s>Styled &quot;quoted&quot; &amp; text<\/s><\/u><\/em>/);
  assert.match(section.html, /od-doc-link-text[^>]*> Safe link text<\/span>/);
  assert.match(section.html, /od-doc-media[^>]*>\[image\]<\/span>/);
  assert.match(section.html, /<div class="od-doc-list" role="list">/);
  assert.match(section.html, /od-doc-list-marker">•<\/span>/);
  assert.match(section.html, /od-doc-list-marker">1\.<\/span>/);
  assert.match(section.html, /od-list-level-1/);
  assert.match(section.html, /<table class="od-doc-table">/);
  assert.match(section.html, /<thead><tr><th><p class="od-doc-paragraph">Name<\/p><\/th><th><p class="od-doc-paragraph">Value<\/p><\/th><\/tr><\/thead>/);
  assert.match(section.html, /colspan="2"/);
  assert.match(section.html, /rowspan="2"/);
  assert.equal(section.html.includes("<script>"), false);
  assert.equal(/<a\s+href=/i.test(section.html), false);
  assert.equal(layout.summary.paragraphCount, 13);
  assert.equal(layout.summary.tableCount, 1);
  assert.equal(layout.summary.mediaCount, 1);
  assert.equal(layout.summary.headingCount, 2);
  assert.ok(layout.summary.listCount >= 3);
  assert.ok(layout.summary.mergedCount >= 2);
});

test("XLSX layout renders sheets, formulas, percentages, dates, merges and escapes cells", () => {
  const layout = extractOfficeLayout(buildXlsx({ deflate: true }), ".xlsx");
  assert.equal(layout.ok, true);
  assert.equal(layout.kind, "xlsx");
  assert.equal(layout.sections.length, 2);
  assert.equal(layout.sections[0].type, "sheet");
  assert.equal(layout.sections[0].title, "Sales & <Q1>");
  assert.equal(layout.sections[1].title, "Summary");
  const sales = layout.sections[0].html;
  assert.match(sales, /<table class="od-sheet-table">/);
  assert.match(sales, /<th scope="col" class="od-sheet-column-header">A<\/th>/);
  assert.match(sales, /<th scope="col" class="od-sheet-column-header">C<\/th>/);
  assert.match(sales, /<td class="od-sheet-cell">Item<\/td>/);
  assert.match(sales, /Price &quot;USD&quot;/);
  assert.match(sales, /Widget &amp; &lt;script&gt;alert\(1\)&lt;\/script&gt;/);
  assert.match(sales, /2024-01-01/);
  assert.match(sales, /25(?:\.00)?%/);
  assert.match(sales, /#DIV\/0!/);
  assert.match(sales, /is-formula[^>]*><span class="od-sheet-formula-flag"[^>]*>ƒ<\/span>2/);
  assert.match(sales, /=SUM\(1,2\)/);
  assert.match(sales, /colspan="2"/);
  assert.match(sales, /rowspan="2"/);
  assert.match(sales, /Merged/);
  assert.equal(sales.includes("<script>"), false);
  const summary = layout.sections[1].html;
  assert.match(summary, /&lt;b&gt;Bold&lt;\/b&gt;/);
  assert.match(summary, /2024-01-02/);
  assert.equal(layout.summary.sheetCount, 2);
  assert.equal(layout.summary.formulaCount, 2);
  assert.equal(layout.summary.mergedCount, 1);
  assert.ok(layout.summary.rowCount >= 8);
});

test("PPTX layout follows presentation order and preserves titles, bullets, tables and placeholders", () => {
  const layout = extractOfficeLayout(buildPptx({ deflate: true }), ".pptx");
  assert.equal(layout.ok, true);
  assert.equal(layout.kind, "pptx");
  assert.equal(layout.sections.length, 2);
  assert.equal(layout.sections[0].type, "slide");
  assert.equal(layout.sections[0].title, "Second & Slide");
  assert.equal(layout.sections[0].slideNumber, 2);
  assert.equal(layout.sections[1].title, "First <script>alert(1)</script> Slide");
  assert.equal(layout.sections[1].slideNumber, 1);
  assert.ok(layout.sections[0].html.indexOf("Second &amp; Slide") >= 0);
  const first = layout.sections[0].html;
  assert.match(first, /<h2 class="od-slide-title"><strong>Second &amp; Slide<\/strong><\/h2>/);
  assert.match(first, /od-slide-list-marker">•<\/span>/);
  assert.match(first, /od-slide-list-marker">1\.<\/span>/);
  assert.match(first, /Bullet &amp; one/);
  assert.match(first, /<table class="od-slide-table">/);
  assert.match(first, /colspan="2"/);
  assert.match(first, /Span &amp; cell/);
  const second = layout.sections[1].html;
  assert.match(second, /First &lt;script&gt;alert\(1\)&lt;\/script&gt; Slide/);
  assert.match(second, /\[image\]/);
  assert.match(second, /\[chart\]/);
  assert.equal(second.includes("<script>"), false);
  assert.equal(layout.summary.slideCount, 2);
  assert.equal(layout.summary.tableCount, 1);
  assert.equal(layout.summary.mediaCount, 1);
  assert.equal(layout.summary.chartCount, 1);
  assert.ok(layout.summary.shapeCount >= 6);
  assert.ok(layout.summary.paragraphCount >= 6);
});

test("layout preview enforces count, text and HTML limits with explicit truncation", () => {
  const manyParagraphs = `<w:document><w:body>${Array.from({ length: 12 }, (_, index) =>
    `<w:p><w:r><w:t>Paragraph ${index + 1} ${"x".repeat(80)}</w:t></w:r></w:p>`
  ).join("")}</w:body></w:document>`;
  const docx = extractOfficeLayout(
    buildDocx({ documentXml: manyParagraphs }),
    ".docx",
    { maxParagraphs: 4, maxTextChars: 80, maxHtmlBytes: 1500 }
  );
  assert.equal(docx.truncated, true);
  assert.ok(docx.warnings.length >= 1);
  assert.ok(docx.summary.paragraphCount <= 4);
  assert.ok(docx.summary.htmlBytes <= 1600);
  assert.ok(docx.summary.textChars <= 80);

  const xlsx = extractOfficeLayout(buildXlsx(), ".xlsx", {
    maxSections: 1,
    maxRows: 2,
    maxColumns: 2,
    maxCells: 4,
    maxTextChars: 60
  });
  assert.equal(xlsx.truncated, true);
  assert.equal(xlsx.sections.length, 1);
  assert.ok(xlsx.summary.rowCount <= 2);
  assert.ok(xlsx.warnings.length >= 1);

  const pptx = extractOfficeLayout(buildPptx(), ".pptx", {
    maxSections: 1,
    maxShapesPerSlide: 1,
    maxTextChars: 40
  });
  assert.equal(pptx.truncated, true);
  assert.equal(pptx.sections.length, 1);
  assert.ok(pptx.summary.shapeCount <= 1);
  assert.ok(pptx.warnings.length >= 1);
  assert.ok(pptx.summary.htmlBytes <= LAYOUT_HARD_LIMITS.maxHtmlBytes);
});

test("layout preview rejects unsupported, malformed, encrypted and unsafe Office inputs", () => {
  assert.throws(
    () => extractOfficeLayout(Buffer.alloc(0), ".docx"),
    /为空/
  );
  assert.throws(
    () => extractOfficeLayout(buildDocx(), ".pptx"),
    /幻灯片/
  );
  assert.throws(
    () => extractOfficeLayout(buildPptx(), ".docx"),
    /document\.xml/
  );
  assert.throws(
    () => extractOfficeLayout(buildXlsx(), ".txt"),
    /仅支持 DOCX/
  );
  assert.throws(
    () => extractOfficeLayout(Buffer.alloc(32), ".docx"),
    /ZIP|文件头|损坏/
  );
  assert.throws(
    () => extractOfficeLayout(buildZip([{
      name: "../evil.xml",
      data: "x"
    }]), ".docx"),
    /不安全/
  );
  assert.throws(
    () => extractOfficeLayout(buildZip([{
      name: "word/document.xml",
      data: "<w:document/>",
      flags: 0x0001
    }]), ".docx"),
    /加密/
  );
  const brokenDocument = buildDocx({
    documentXml: `<w:document><w:body><w:p><w:r><w:t>safe</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p/></w:tc></w:tr></w:body></w:document>`
  });
  const result = extractOfficeLayout(brokenDocument, ".docx");
  assert.equal(result.ok, true);
  assert.equal(result.sections[0].html.includes("<script>"), false);
});

test("layout HTML escapes hostile tag-like content and never emits unsafe attributes", () => {
  const hostile = `<w:document><w:body>
    <w:p><w:r><w:t>&lt;img src=x onerror=alert(1)&gt; "quote" &amp; &lt;script&gt;x&lt;/script&gt;</w:t></w:r></w:p>
    <w:tbl>
      <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>&lt;iframe src="javascript:alert(1)"&gt;</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
  </w:body></w:document>`;
  const docx = extractOfficeLayout(buildDocx({ documentXml: hostile }), ".docx");
  const html = docx.sections[0].html;
  assert.ok(html.includes("&lt;img src=x onerror=alert(1)&gt;"));
  assert.ok(html.includes("&lt;iframe src=&quot;javascript:alert(1)&quot;&gt;"));
  assert.equal(/<[^>]*\bon[a-z]+\s*=/i.test(html), false);
  assert.equal(/<(?:script|iframe|object|embed)\b/i.test(html), false);
  assert.equal(/\sstyle\s*=/i.test(html), false);
  assert.equal(/\shref\s*=/i.test(html), false);

  const pptx = extractOfficeLayout(buildPptx({
    slide1: `<p:sld><p:cSld><p:spTree>
      <p:sp><p:nvSpPr><p:cNvPr id="1" name="Title"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr/>
      <p:txBody><a:bodyPr/><a:p><a:r><a:t>&lt;svg onload=alert(1)&gt;</a:t></a:r></a:p></p:txBody></p:sp>
    </p:spTree></p:cSld></p:sld>`
  }), ".pptx");
  const pptxHtml = pptx.sections.map((section) => section.html).join("");
  assert.match(pptxHtml, /&lt;svg onload=alert\(1\)&gt;/);
  assert.equal(/<[^>]*\bon[a-z]+\s*=/i.test(pptxHtml), false);
  assert.throws(
    () => extractOfficeLayout(Buffer.alloc(MAX_INPUT_BYTES + 1), ".docx"),
    /安全上限/
  );
  const corrupt = buildZip([
    { name: "word/document.xml", data: hostile, corruptCrc: true }
  ]);
  assert.throws(() => extractOfficeLayout(corrupt, ".docx"), /CRC|损坏/);
});
