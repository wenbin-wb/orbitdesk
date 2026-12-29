const assert = require("node:assert/strict");
const test = require("node:test");
const zlib = require("node:zlib");
const { extractOfficeLayout } = require("../src/office-preview.cjs");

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

function buildZip(entries) {
  const chunks = [];
  const central = [];
  let offset = 0;
  for (const entry of entries) {
    const name = Buffer.from(String(entry.name), "utf8");
    const raw = Buffer.from(String(entry.data || ""), "utf8");
    const compressed = zlib.deflateRawSync(raw);
    const crc = crc32(raw);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6);
    local.writeUInt16LE(8, 8);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(compressed.length, 18);
    local.writeUInt32LE(raw.length, 22);
    local.writeUInt16LE(name.length, 26);
    chunks.push(local, name, compressed);
    const header = Buffer.alloc(46);
    header.writeUInt32LE(0x02014b50, 0);
    header.writeUInt16LE(20, 4);
    header.writeUInt16LE(20, 6);
    header.writeUInt16LE(0x0800, 8);
    header.writeUInt16LE(8, 10);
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
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralBuffer.length, 12);
  eocd.writeUInt32LE(offset, 16);
  chunks.push(eocd);
  return Buffer.concat(chunks);
}

function chartXml(options = {}) {
  const kind = options.kind || "bar";
  const chartTag = kind === "line"
    ? "lineChart"
    : kind === "pie"
      ? "pieChart"
      : kind === "scatter"
        ? "scatterChart"
        : "barChart";
  const title = options.title || "Revenue & <Growth>";
  const series = options.series || [
    {
      name: "Revenue <img src=x onerror=alert(1)>",
      categories: ["Q1", "Q2 <script>alert(2)</script>", "Q3"],
      values: ["12.5", "-3", "18"]
    },
    {
      name: "Cost",
      categories: ["Q1", "Q2", "Q3"],
      values: ["7", "8.5", "9"]
    }
  ];
  const tag = kind === "scatter" ? "xVal" : "cat";
  const valTag = kind === "scatter" ? "yVal" : "val";
  const seriesXml = series.map((item) => {
    const categories = item.categories.map((value, index) =>
      `<pt idx="${index}"><v>${value.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")}</v></pt>`
    ).join("");
    const values = item.values.map((value, index) =>
      `<pt idx="${index}"><v>${value}</v></pt>`
    ).join("");
    return `<c:ser><c:idx val="0"/><c:order val="0"/>
      <c:tx><c:strRef><c:strCache><c:pt idx="0"><c:v>${item.name.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")}</c:v></c:pt></c:strCache></c:strRef></c:tx>
      <c:${tag}><c:strRef><c:strCache>${categories}</c:strCache></c:strRef></c:${tag}>
      <c:${valTag}><c:numRef><c:numCache>${values}</c:numCache></c:numRef></c:${valTag}>
    </c:ser>`;
  }).join("");
  return `<c:chartSpace>
    <c:chart>
      <c:title><c:tx><c:rich><a:p><a:r><a:t>${title.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")}</a:t></a:r></a:p></c:rich></c:tx></c:title>
      <c:plotArea><c:${chartTag}>${seriesXml}</c:${chartTag}></c:plotArea>
    </c:chart>
  </c:chartSpace>`;
}

function buildXlsxWithChart(options = {}) {
  const rowCount = options.rowCount || 80;
  const rows = Array.from({ length: rowCount }, (_, index) => {
    const row = index + 1;
    return `<row r="${row}"><c r="A${row}" t="inlineStr"><is><t>Row ${row}</t></is></c><c r="B${row}"><v>${row * 2}</v></c></row>`;
  }).join("");
  const entries = [
    {
      name: "xl/workbook.xml",
      data: `<workbook><sheets><sheet name="Sales" sheetId="1" r:id="rId1"/></sheets></workbook>`
    },
    {
      name: "xl/_rels/workbook.xml.rels",
      data: `<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"/></Relationships>`
    },
    {
      name: "xl/worksheets/sheet1.xml",
      data: `<worksheet><sheetData>${rows}</sheetData></worksheet>`
    },
    {
      name: "xl/worksheets/_rels/sheet1.xml.rels",
      data: `<Relationships><Relationship Id="rId1" Target="../drawings/drawing1.xml" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing"/></Relationships>`
    },
    {
      name: "xl/drawings/drawing1.xml",
      data: `<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"/>`
    },
    {
      name: "xl/drawings/_rels/drawing1.xml.rels",
      data: `<Relationships><Relationship Id="rId1" Target="../charts/chart1.xml" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart"/></Relationships>`
    }
  ];
  if (!options.malformedChart) {
    entries.push({
      name: "xl/charts/chart1.xml",
      data: options.chartXml || chartXml({ kind: "bar" })
    });
  } else {
    entries.push({
      name: "xl/charts/chart1.xml",
      data: "<c:chartSpace><broken"
    });
  }
  return buildZip(entries);
}

function buildPptxWithChart(options = {}) {
  const slide = `<p:sld><p:cSld><p:spTree>
    <p:nvGrpSpPr/><p:grpSpPr/>
    <p:sp><p:nvSpPr><p:cNvPr id="2" name="Title 1"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr/>
      <p:txBody><a:bodyPr/><a:p><a:r><a:t>Charts Slide</a:t></a:r></a:p></p:txBody></p:sp>
    <p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="3" name="Chart 1"/></p:nvGraphicFramePr>
      <a:graphic><a:graphicData><c:chart r:id="rIdChart"/></a:graphicData></a:graphic></p:graphicFrame>
  </p:spTree></p:cSld></p:sld>`;
  const entries = [
    {
      name: "ppt/presentation.xml",
      data: `<p:presentation><p:sldIdLst><p:sldId id="257" r:id="rId1"/></p:sldIdLst></p:presentation>`
    },
    {
      name: "ppt/_rels/presentation.xml.rels",
      data: `<Relationships><Relationship Id="rId1" Target="slides/slide1.xml" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide"/></Relationships>`
    },
    { name: "ppt/slides/slide1.xml", data: slide },
    {
      name: "ppt/slides/_rels/slide1.xml.rels",
      data: `<Relationships><Relationship Id="rIdChart" Target="../charts/chart1.xml" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart"/></Relationships>`
    },
    {
      name: "ppt/charts/chart1.xml",
      data: options.chartXml || chartXml({ kind: "line", title: "Trend" })
    }
  ];
  return buildZip(entries);
}

function buildDocxWithPagesAndChart(options = {}) {
  const paragraphs = [];
  for (let index = 0; index < (options.paragraphCount || 6); index += 1) {
    paragraphs.push(`<w:p><w:r><w:t>Paragraph ${index + 1} ${"x".repeat(options.repeat || 12)}</w:t></w:r></w:p>`);
  }
  const middleBreak = `<w:p><w:r><w:t>Before explicit break</w:t><w:br w:type="page"/><w:t>After explicit break</w:t></w:r></w:p>`;
  const beforeBreak = `<w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>Forced new page</w:t></w:r></w:p>`;
  const documentXml = `<w:document><w:body>
    ${paragraphs.join("")}
    ${middleBreak}
    ${beforeBreak}
    <w:p><w:r><w:drawing><c:chart r:id="rIdChart"/></w:drawing></w:r></w:p>
  </w:body></w:document>`;
  return buildZip([
    { name: "word/document.xml", data: documentXml },
    {
      name: "word/_rels/document.xml.rels",
      data: `<Relationships><Relationship Id="rIdChart" Target="charts/chart1.xml" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart"/></Relationships>`
    },
    {
      name: "word/charts/chart1.xml",
      data: options.chartXml || chartXml({ kind: "pie", title: "Share" })
    }
  ]);
}

test("XLSX layout paginates rows, repeats headers and renders native charts safely", () => {
  const layout = extractOfficeLayout(buildXlsxWithChart(), ".xlsx");
  assert.equal(layout.ok, true);
  assert.equal(layout.sections.length, 1);
  const section = layout.sections[0];
  assert.ok(section.pages.length >= 4);
  assert.equal(section.pageCount, section.pages.length);
  assert.equal(section.pages[0].number, 1);
  assert.match(section.pages[0].html, /<thead><tr><th class="od-sheet-corner"/);
  assert.match(section.pages[0].html, /od-sheet-row-number">1</);
  assert.match(section.pages[1].html, /<thead><tr><th class="od-sheet-corner"/);
  assert.match(section.pages[1].html, /od-sheet-row-number">37</);
  assert.match(section.pages[2].html, /od-sheet-row-number">73</);
  const chartPage = section.pages[section.pages.length - 1];
  assert.match(chartPage.html, /class="od-layout-chart"/);
  assert.match(chartPage.html, /data-chart-kind="bar"/);
  assert.match(chartPage.html, /Revenue &amp; &lt;Growth&gt;/);
  assert.match(chartPage.html, /&lt;img src=x onerror=alert\(1\)&gt;/);
  assert.match(chartPage.html, /&lt;script&gt;alert\(2\)&lt;\/script&gt;/);
  assert.match(chartPage.html, /<svg viewBox="0 0 480 240" role="img"/);
  assert.match(chartPage.html, /Data table/);
  assert.equal(chartPage.html.includes("<script>"), false);
  assert.equal(chartPage.html.includes("<img"), false);
  assert.equal(layout.summary.chartCount, 1);
  assert.ok(layout.summary.pageCount >= 4);
});

test("PPTX layout replaces chart placeholders with parsed native charts and keeps one page per slide", () => {
  const layout = extractOfficeLayout(buildPptxWithChart(), ".pptx");
  assert.equal(layout.ok, true);
  assert.equal(layout.sections.length, 1);
  const slide = layout.sections[0];
  assert.equal(slide.pages.length, 1);
  assert.match(slide.html, /od-layout-chart/);
  assert.match(slide.html, /data-chart-kind="line"/);
  assert.match(slide.html, /Trend/);
  assert.equal(slide.html.includes("[chart]"), false);
  assert.match(slide.html, /<path d="M /);
  assert.equal(layout.summary.chartCount, 1);
  assert.equal(layout.summary.pageCount, 1);

  const fallback = extractOfficeLayout(buildPptxWithChart({
    chartXml: "<c:chartSpace><broken"
  }), ".pptx");
  assert.equal(fallback.ok, true);
  assert.match(fallback.sections[0].html, /\[chart\]/);
  assert.equal(fallback.summary.chartCount, 1);
  assert.ok(fallback.warnings.length >= 1);
});

test("DOCX layout honors explicit page breaks, auto-paginates long documents and appends native charts", () => {
  const layout = extractOfficeLayout(buildDocxWithPagesAndChart({
    paragraphCount: 30,
    repeat: 120
  }), ".docx");
  assert.equal(layout.ok, true);
  const section = layout.sections[0];
  assert.ok(section.pages.length >= 3);
  assert.equal(section.pageCount, section.pages.length);
  for (const page of section.pages) {
    assert.equal(page.html.includes("<!--OD_LAYOUT_PAGE-->"), false);
    assert.ok(page.html.length > 0);
  }
  const joined = section.pages.map((page) => page.html).join("\n");
  assert.match(joined, /Before explicit break/);
  assert.match(joined, /After explicit break/);
  assert.match(joined, /Forced new page/);
  const beforePage = section.pages.find((page) => page.html.includes("Before explicit break"));
  const afterPage = section.pages.find((page) => page.html.includes("After explicit break"));
  assert.ok(beforePage);
  assert.ok(afterPage);
  assert.notEqual(beforePage.number, afterPage.number);
  const lastPage = section.pages[section.pages.length - 1];
  assert.match(lastPage.html, /od-layout-chart/);
  assert.match(lastPage.html, /data-chart-kind="pie"/);
  assert.match(lastPage.html, /Share/);
  assert.equal(layout.summary.chartCount, 1);
  assert.ok(layout.summary.pageCount >= 3);
});

test("Native chart parsing tolerates broken or oversized chart series without breaking the layout", () => {
  const malformed = extractOfficeLayout(buildXlsxWithChart({
    rowCount: 3,
    malformedChart: true
  }), ".xlsx");
  assert.equal(malformed.ok, true);
  assert.equal(malformed.sections[0].pages.length, 1);
  assert.equal(malformed.summary.chartCount, 0);
  assert.ok(malformed.warnings.some((warning) => /图表/.test(warning)));

  const manySeries = Array.from({ length: 12 }, (_, seriesIndex) => ({
    name: `Series ${seriesIndex + 1}`,
    categories: Array.from({ length: 60 }, (__, pointIndex) => `P${pointIndex + 1}`),
    values: Array.from({ length: 60 }, (__, pointIndex) => String(seriesIndex + pointIndex + 1))
  }));
  const bounded = extractOfficeLayout(buildXlsxWithChart({
    rowCount: 2,
    chartXml: chartXml({ kind: "bar", series: manySeries })
  }), ".xlsx");
  assert.equal(bounded.ok, true);
  const html = bounded.sections[0].pages[bounded.sections[0].pages.length - 1].html;
  assert.match(html, /8 series · 320 points/);
  assert.equal((html.match(/class="od-layout-chart-legend-item"/g) || []).length, 8);
  assert.ok(bounded.warnings.some((warning) => /图表系列或数据点/.test(warning)));
});
