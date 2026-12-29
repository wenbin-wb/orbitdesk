"use strict";

const path = require("node:path");
const zlib = require("node:zlib");

const MAX_INPUT_BYTES = 2 * 1024 * 1024;
const MAX_UNCOMPRESSED_BYTES = 8 * 1024 * 1024;
const MAX_ENTRIES = 2000;
const MAX_TEXT_CHARS = 200_000;
const MAX_SHEET_TEXT_CHARS = 200_000;

function officeError(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

function crc32Buffer(buffer) {
  if (zlib && typeof zlib.crc32 === "function") {
    return zlib.crc32(buffer) >>> 0;
  }
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function findEndOfCentralDirectory(bytes) {
  const minimum = Math.max(0, bytes.length - 65_557);
  for (let offset = bytes.length - 22; offset >= minimum; offset -= 1) {
    if (bytes.readUInt32LE(offset) === 0x06054b50) return offset;
  }
  return -1;
}

function normalizeZipName(value) {
  const name = String(value || "").replace(/\\/g, "/");
  if (!name ||
      name.includes("\u0000") ||
      name.startsWith("/") ||
      /^[A-Za-z]:/.test(name)) {
    return null;
  }
  const parts = name.split("/");
  if (parts.some((part) => part === "..")) return null;
  return name.replace(/^\.\//, "");
}

function decodeXmlEntities(text) {
  return String(text ?? "").replace(
    /&(#x[0-9a-f]+|#\d+|amp|apos|gt|lt|quot);/gi,
    (match, entity) => {
      const normalized = entity.toLowerCase();
      if (normalized === "amp") return "&";
      if (normalized === "apos") return "'";
      if (normalized === "gt") return ">";
      if (normalized === "lt") return "<";
      if (normalized === "quot") return "\"";
      const codePoint = normalized.startsWith("#x")
        ? Number.parseInt(normalized.slice(2), 16)
        : Number.parseInt(normalized.slice(1), 10);
      if (!Number.isInteger(codePoint) ||
          codePoint <= 0 ||
          codePoint > 0x10ffff ||
          (codePoint >= 0xd800 && codePoint <= 0xdfff) ||
          codePoint === 0xfffe ||
          codePoint === 0xffff ||
          ![9, 10, 13].includes(codePoint) && codePoint < 32) {
        return match;
      }
      return String.fromCodePoint(codePoint);
    }
  );
}

function sanitizeText(value) {
  return String(value ?? "")
    .replace(/\r\n?/g, "\n")
    .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, "")
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

function parseAttributes(source) {
  const attributes = {};
  const pattern = /([A-Za-z_:][A-Za-z0-9_.:-]*)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
  let match;
  while ((match = pattern.exec(String(source || ""))) !== null) {
    attributes[match[1]] = decodeXmlEntities(match[2] ?? match[3] ?? "");
  }
  return attributes;
}

function createZipReader(input) {
  if (!Buffer.isBuffer(input)) {
    throw officeError("OFFICE_INVALID", "Office 文件输入必须是字节缓冲区");
  }
  if (!input.length) throw officeError("OFFICE_INVALID", "Office 文件为空");
  if (input.length > MAX_INPUT_BYTES) {
    throw officeError(
      "OFFICE_TOO_LARGE",
      `Office 文件超过安全上限 ${MAX_INPUT_BYTES} 字节`
    );
  }
  if (input.length < 22) {
    throw officeError("OFFICE_INVALID", "Office 文件头不完整");
  }
  if (input.length >= 20 &&
      input.readUInt32LE(input.length - 20) === 0x06064b50) {
    throw officeError("OFFICE_UNSUPPORTED", "不支持 ZIP64 Office 文档");
  }
  const eocd = findEndOfCentralDirectory(input);
  if (eocd < 0 || eocd + 22 > input.length) {
    throw officeError("OFFICE_INVALID", "Office 文件缺少 ZIP central directory");
  }
  const diskNumber = input.readUInt16LE(eocd + 4);
  const centralDisk = input.readUInt16LE(eocd + 6);
  const entryCount = input.readUInt16LE(eocd + 10);
  const centralSize = input.readUInt32LE(eocd + 12);
  const centralOffset = input.readUInt32LE(eocd + 16);
  if (diskNumber !== 0 || centralDisk !== 0) {
    throw officeError("OFFICE_INVALID", "不支持多卷 Office/ZIP 文件");
  }
  if (entryCount === 0xffff ||
      centralSize === 0xffffffff ||
      centralOffset === 0xffffffff) {
    throw officeError("OFFICE_UNSUPPORTED", "不支持 ZIP64 Office 文档");
  }
  if (entryCount > MAX_ENTRIES) {
    throw officeError(
      "OFFICE_TOO_LARGE",
      `Office 文档条目超过安全上限 ${MAX_ENTRIES}`
    );
  }
  if (centralOffset + centralSize > eocd) {
    throw officeError("OFFICE_INVALID", "Office central directory 越界");
  }
  if (centralOffset + centralSize !== eocd) {
    throw officeError("OFFICE_INVALID", "Office central directory 边界不一致");
  }

  const descriptors = new Map();
  let cursor = centralOffset;
  const centralEnd = centralOffset + centralSize;
  for (let index = 0; index < entryCount; index += 1) {
    if (cursor + 46 > centralEnd || input.readUInt32LE(cursor) !== 0x02014b50) {
      throw officeError("OFFICE_INVALID", "Office ZIP 条目结构损坏");
    }
    const flags = input.readUInt16LE(cursor + 8);
    const compression = input.readUInt16LE(cursor + 10);
    const crc = input.readUInt32LE(cursor + 16);
    const compressedSize = input.readUInt32LE(cursor + 20);
    const uncompressedSize = input.readUInt32LE(cursor + 24);
    const nameLength = input.readUInt16LE(cursor + 28);
    const extraLength = input.readUInt16LE(cursor + 30);
    const commentLength = input.readUInt16LE(cursor + 32);
    const localOffset = input.readUInt32LE(cursor + 42);
    const nameStart = cursor + 46;
    const nameEnd = nameStart + nameLength;
    if (nameEnd + extraLength + commentLength > centralEnd) {
      throw officeError("OFFICE_INVALID", "Office ZIP 条目元数据越界");
    }
    const decodedName = input
      .subarray(nameStart, nameEnd)
      .toString(flags & 0x0800 ? "utf8" : "latin1");
    const name = normalizeZipName(decodedName);
    if (!name) {
      throw officeError("OFFICE_INVALID", "Office ZIP 条目名称不安全");
    }
    if (descriptors.has(name)) {
      throw officeError("OFFICE_INVALID", "Office ZIP 包含重复条目");
    }
    if (flags & 0x0001) {
      throw officeError("OFFICE_UNSUPPORTED", "不支持加密的 Office 文档");
    }
    if (![0, 8].includes(compression)) {
      throw officeError("OFFICE_UNSUPPORTED", "Office 文档使用了不支持的压缩方式");
    }
    if (uncompressedSize > MAX_UNCOMPRESSED_BYTES ||
        compressedSize > MAX_INPUT_BYTES) {
      throw officeError(
        "OFFICE_TOO_LARGE",
        `Office 条目超过安全上限：${name}`
      );
    }
    if (compressedSize === 0xffffffff || uncompressedSize === 0xffffffff ||
        localOffset === 0xffffffff) {
      throw officeError("OFFICE_UNSUPPORTED", "不支持 ZIP64 Office 文档");
    }
    descriptors.set(name, {
      name,
      flags,
      compression,
      crc,
      compressedSize,
      uncompressedSize,
      localOffset
    });
    cursor = nameEnd + extraLength + commentLength;
  }
  if (cursor !== centralEnd) {
    throw officeError("OFFICE_INVALID", "Office ZIP 目录长度不一致");
  }

  const cache = new Map();
  let extractedBytes = 0;

  function readEntry(nameInput) {
    const name = String(nameInput || "");
    if (cache.has(name)) return cache.get(name);
    const entry = descriptors.get(name);
    if (!entry) return null;
    if (name.endsWith("/")) {
      cache.set(name, Buffer.alloc(0));
      return cache.get(name);
    }
    const local = entry.localOffset;
    if (local + 30 > input.length || input.readUInt32LE(local) !== 0x04034b50) {
      throw officeError("OFFICE_INVALID", `Office 条目头损坏：${name}`);
    }
    const localFlags = input.readUInt16LE(local + 6);
    const localCompression = input.readUInt16LE(local + 8);
    const localNameLength = input.readUInt16LE(local + 26);
    const localExtraLength = input.readUInt16LE(local + 28);
    const localNameStart = local + 30;
    const localNameEnd = localNameStart + localNameLength;
    if (localNameEnd + localExtraLength > input.length) {
      throw officeError("OFFICE_INVALID", `Office 条目头越界：${name}`);
    }
    const localName = normalizeZipName(
      input
        .subarray(localNameStart, localNameEnd)
        .toString(localFlags & 0x0800 ? "utf8" : "latin1")
    );
    if (localName !== name || localCompression !== entry.compression) {
      throw officeError("OFFICE_INVALID", "Office local header 与目录不一致");
    }
    const dataStart = localNameEnd + localExtraLength;
    const dataEnd = dataStart + entry.compressedSize;
    if (dataEnd > input.length) {
      throw officeError("OFFICE_INVALID", `Office 条目数据越界：${name}`);
    }
    const compressed = input.subarray(dataStart, dataEnd);
    let data;
    if (entry.compression === 0) {
      data = Buffer.from(compressed);
    } else {
      const limit = Math.min(
        MAX_UNCOMPRESSED_BYTES + 1,
        entry.uncompressedSize > 0
          ? entry.uncompressedSize + 1
          : MAX_UNCOMPRESSED_BYTES + 1
      );
      try {
        data = Buffer.from(zlib.inflateRawSync(compressed, { maxOutputLength: limit }));
      } catch (error) {
        const message = String(error?.message || "").toLowerCase();
        if (error?.code === "Z_BUF_ERROR" || message.includes("buffer")) {
          throw officeError("OFFICE_TOO_LARGE", `Office 条目解压超限：${name}`);
        }
        throw officeError("OFFICE_INVALID", `Office 条目解压失败：${name}`);
      }
    }
    if (data.length > MAX_UNCOMPRESSED_BYTES ||
        (entry.uncompressedSize > 0 && data.length !== entry.uncompressedSize)) {
      throw officeError("OFFICE_INVALID", `Office 条目长度不一致：${name}`);
    }
    if (crc32Buffer(data) !== entry.crc) {
      throw officeError("OFFICE_INVALID", `Office 条目 CRC 校验失败：${name}`);
    }
    extractedBytes += data.length;
    if (extractedBytes > MAX_UNCOMPRESSED_BYTES) {
      throw officeError("OFFICE_TOO_LARGE", "Office 解压总量超过安全上限");
    }
    cache.set(name, data);
    return data;
  }

  function readText(name) {
    const data = readEntry(name);
    if (data === null) return null;
    if (data.length === 0) return "";
    try {
      const text = new TextDecoder("utf-8", { fatal: true }).decode(data);
      return text.replace(/^\uFEFF/, "");
    } catch {
      throw officeError("OFFICE_INVALID", `Office XML 编码无效：${name}`);
    }
  }

  return {
    entries: () => [...descriptors.keys()],
    has: (name) => descriptors.has(name),
    readEntry,
    readText
  };
}

function clampText(text, maxLength = MAX_TEXT_CHARS) {
  const value = String(text || "");
  return {
    text: value.length > maxLength ? value.slice(0, maxLength) : value,
    truncated: value.length > maxLength
  };
}

function extractAllTextTags(xml, tagName = "t") {
  const escaped = String(tagName).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const parts = [];
  const pattern = new RegExp(
    `<${escaped}\\b[^>]*>([\\s\\S]*?)<\\/${escaped}>`,
    "gi"
  );
  let match;
  while ((match = pattern.exec(String(xml || ""))) !== null) {
    parts.push(decodeXmlEntities(match[1]));
  }
  return parts.join("");
}

function extractParagraphText(xml, tagName, textTagName = "t") {
  const paragraphs = [];
  const paragraphPattern = new RegExp(
    `<${tagName}\\b[^>]*>([\\s\\S]*?)<\\/${tagName}>`,
    "gi"
  );
  let paragraph;
  while ((paragraph = paragraphPattern.exec(String(xml || ""))) !== null) {
    const text = extractAllTextTags(paragraph[1], textTagName);
    if (text.trim()) paragraphs.push(text);
  }
  if (!paragraphs.length) {
    const fallback = extractAllTextTags(xml, textTagName);
    if (fallback.trim()) paragraphs.push(fallback);
  }
  return paragraphs.join("\n");
}

function parseSharedStrings(xml) {
  const strings = [];
  const pattern = /<si\b[^>]*>([\s\S]*?)<\/si>/gi;
  let match;
  while ((match = pattern.exec(String(xml || ""))) !== null) {
    strings.push(extractAllTextTags(match[1]));
    if (strings.length > 100_000) {
      throw officeError("OFFICE_TOO_LARGE", "Excel 共享字符串数量超过安全上限");
    }
  }
  return strings;
}

function resolveWorkbookSheetPath(target) {
  const raw = String(target || "").trim();
  if (!raw) return "";
  const normalized = raw.startsWith("/")
    ? raw.replace(/^\/+/, "")
    : path.posix.normalize(`xl/${raw}`);
  if (!normalized.startsWith("xl/") || normalized.split("/").includes("..")) {
    return "";
  }
  return normalized;
}

function parseWorkbookSheets(zip) {
  const workbook = zip.readText("xl/workbook.xml");
  if (!workbook) {
    throw officeError("OFFICE_INVALID", "Excel 缺少 xl/workbook.xml");
  }
  const relationships = new Map();
  const rels = zip.readText("xl/_rels/workbook.xml.rels");
  if (rels) {
    const relPattern = /<Relationship\b([^>]*)\/?>/gi;
    let rel;
    while ((rel = relPattern.exec(rels)) !== null) {
      const attrs = parseAttributes(rel[1]);
      if (attrs.Id && attrs.Target) {
        relationships.set(attrs.Id, resolveWorkbookSheetPath(attrs.Target));
      }
    }
  }
  const sheets = [];
  const sheetPattern = /<sheet\b([^>]*)\/?>/gi;
  let match;
  while ((match = sheetPattern.exec(workbook)) !== null) {
    const attrs = parseAttributes(match[1]);
    const name = String(attrs.name || `Sheet${sheets.length + 1}`).slice(0, 120);
    const relationId = attrs["r:id"] || attrs.id || "";
    const target = relationships.get(relationId) ||
      `xl/worksheets/sheet${sheets.length + 1}.xml`;
    if (zip.has(target)) {
      sheets.push({ name, path: target });
    }
  }
  if (!sheets.length) {
    const fallback = zip
      .entries()
      .filter((name) => /^xl\/worksheets\/sheet\d+\.xml$/.test(name))
      .sort((left, right) => {
        const a = Number(left.match(/(\d+)\.xml$/)?.[1] || 0);
        const b = Number(right.match(/(\d+)\.xml$/)?.[1] || 0);
        return a - b;
      });
    fallback.forEach((target, index) => {
      sheets.push({ name: `Sheet${index + 1}`, path: target });
    });
  }
  if (!sheets.length) {
    throw officeError("OFFICE_INVALID", "Excel 文档缺少工作表");
  }
  return sheets.slice(0, 100);
}

function columnIndex(letters) {
  let value = 0;
  for (const char of String(letters || "").toUpperCase()) {
    const code = char.charCodeAt(0);
    if (code < 65 || code > 90) return -1;
    value = value * 26 + (code - 64);
  }
  return value - 1;
}

function parseSheetText(xml, sharedStrings, sheetName, budget) {
  const rows = new Map();
  const cellPattern = /<c\b([^>]*?)(?:\/>|>([\s\S]*?)<\/c>)/gi;
  let match;
  let cellIndex = 0;
  while ((match = cellPattern.exec(String(xml || ""))) !== null) {
    const attrs = parseAttributes(match[1]);
    const body = match[2] || "";
    const type = String(attrs.t || "").toLowerCase();
    let value = "";
    if (type === "inlinestr") {
      const inline = body.match(/<is\b[^>]*>([\s\S]*?)<\/is>/i);
      value = extractAllTextTags(inline ? inline[1] : body);
    } else {
      const valueMatch = body.match(/<v\b[^>]*>([\s\S]*?)<\/v>/i);
      const raw = valueMatch ? decodeXmlEntities(valueMatch[1]) : "";
      if (type === "s") {
        const index = Number(raw);
        value = Number.isInteger(index) && index >= 0 && index < sharedStrings.length
          ? sharedStrings[index]
          : "";
      } else if (type === "b") {
        value = raw === "1" ? "TRUE" : raw === "0" ? "FALSE" : raw;
      } else {
        value = raw;
      }
    }
    if (!value) {
      cellIndex += 1;
      continue;
    }
    const ref = String(attrs.r || "");
    const refMatch = ref.match(/^([A-Za-z]+)(\d+)$/);
    const column = refMatch ? columnIndex(refMatch[1]) : cellIndex;
    const row = refMatch ? Number(refMatch[2]) : 0;
    const key = refMatch ? row : 0;
    if (!rows.has(key)) rows.set(key, []);
    rows.get(key).push({
      column,
      ref: ref || `#${cellIndex + 1}`,
      value: sanitizeText(value).replace(/\n/g, " ")
    });
    cellIndex += 1;
  }
  if (!rows.size) return "";
  const lines = [`Sheet: ${sheetName}`];
  const sortedRows = [...rows.entries()].sort((a, b) => a[0] - b[0]);
  for (const [, cells] of sortedRows) {
    cells.sort((a, b) => a.column - b.column);
    const line = cells.map((cell) => `${cell.ref}: ${cell.value}`).join(" | ");
    if (line) lines.push(line);
    if (budget.truncated) break;
  }
  const text = lines.join("\n");
  if (text.length > budget.remaining) {
    budget.truncated = true;
    const clipped = text.slice(0, Math.max(0, budget.remaining));
    budget.remaining = 0;
    return clipped;
  }
  budget.remaining -= text.length + 1;
  return text;
}

function extractXlsx(bytes) {
  const zip = createZipReader(bytes);
  const sheets = parseWorkbookSheets(zip);
  const sharedStrings = zip.has("xl/sharedStrings.xml")
    ? parseSharedStrings(zip.readText("xl/sharedStrings.xml"))
    : [];
  const budget = { remaining: MAX_SHEET_TEXT_CHARS, truncated: false };
  const parts = [];
  for (const sheet of sheets) {
    if (budget.remaining <= 0) {
      budget.truncated = true;
      break;
    }
    const xml = zip.readText(sheet.path);
    if (!xml) continue;
    const text = parseSheetText(xml, sharedStrings, sheet.name, budget);
    if (text) parts.push(text);
  }
  const fullText = parts.join("\n\n");
  const clamped = clampText(fullText);
  const text = sanitizeText(clamped.text);
  if (!text) {
    throw officeError("OFFICE_EMPTY", "Excel 文档没有可读取的文本");
  }
  return {
    kind: "xlsx",
    text,
    truncated: clamped.truncated || budget.truncated,
    sheetCount: sheets.length,
    sheetNames: sheets.map((sheet) => sheet.name)
  };
}

function extractPptx(bytes) {
  const zip = createZipReader(bytes);
  const slides = zip
    .entries()
    .map((name) => {
      const match = name.match(/^ppt\/slides\/slide(\d+)\.xml$/);
      return match ? { name, number: Number(match[1]) } : null;
    })
    .filter(Boolean)
    .sort((left, right) => left.number - right.number)
    .slice(0, 500);
  if (!slides.length) {
    throw officeError("OFFICE_INVALID", "PowerPoint 文档缺少幻灯片");
  }
  const parts = [];
  let remaining = MAX_TEXT_CHARS;
  let truncated = false;
  for (const slide of slides) {
    if (remaining <= 0) {
      truncated = true;
      break;
    }
    const xml = zip.readText(slide.name);
    if (!xml) continue;
    const paragraphs = extractParagraphText(xml, "a:p", "a:t");
    const text = sanitizeText(paragraphs);
    if (!text) continue;
    const part = `Slide ${slide.number}\n${text}`;
    if (part.length > remaining) {
      parts.push(part.slice(0, remaining));
      remaining = 0;
      truncated = true;
      break;
    }
    parts.push(part);
    remaining -= part.length + 2;
  }
  const text = sanitizeText(parts.join("\n\n"));
  if (!text) {
    throw officeError("OFFICE_EMPTY", "PowerPoint 文档没有可读取的文本");
  }
  return {
    kind: "pptx",
    text,
    truncated,
    slideCount: slides.length
  };
}

const LAYOUT_HARD_LIMITS = Object.freeze({
  maxSections: 80,
  maxRows: 1200,
  maxColumns: 64,
  maxCells: 30_000,
  maxParagraphs: 6_000,
  maxTables: 300,
  maxShapesPerSlide: 500,
  maxTextChars: 300_000,
  maxHtmlBytes: 3 * 1024 * 1024,
  maxWarnings: 32
});

const LAYOUT_PAGE_MARKER = "<!--OD_LAYOUT_PAGE-->";
const LAYOUT_ROWS_PER_PAGE = 36;
const LAYOUT_DOCX_BLOCKS_PER_PAGE = 24;
const LAYOUT_DOCX_CHARS_PER_PAGE = 5600;
const LAYOUT_CHART_LIMIT = 24;
const LAYOUT_CHART_SERIES_LIMIT = 8;
const LAYOUT_CHART_POINT_LIMIT = 40;
const LAYOUT_CHART_COLORS = Object.freeze([
  "#38bdf8",
  "#2dd4bf",
  "#fbbf24",
  "#fb7185",
  "#a78bfa",
  "#34d399",
  "#f97316",
  "#60a5fa"
]);

function layoutLimit(options, key, min, hardMax) {
  const raw = options && typeof options === "object" ? options[key] : undefined;
  if (raw === undefined || raw === null || raw === "") {
    return LAYOUT_HARD_LIMITS[key] || hardMax;
  }
  const numeric = Number(raw);
  if (!Number.isFinite(numeric)) return LAYOUT_HARD_LIMITS[key] || hardMax;
  return Math.min(hardMax, Math.max(min, Math.trunc(numeric)));
}

function createLayoutBudget(options = {}) {
  const limits = {
    maxSections: layoutLimit(options, "maxSections", 1, LAYOUT_HARD_LIMITS.maxSections),
    maxRows: layoutLimit(options, "maxRows", 1, LAYOUT_HARD_LIMITS.maxRows),
    maxColumns: layoutLimit(options, "maxColumns", 1, LAYOUT_HARD_LIMITS.maxColumns),
    maxCells: layoutLimit(options, "maxCells", 1, LAYOUT_HARD_LIMITS.maxCells),
    maxParagraphs: layoutLimit(options, "maxParagraphs", 1, LAYOUT_HARD_LIMITS.maxParagraphs),
    maxTables: layoutLimit(options, "maxTables", 1, LAYOUT_HARD_LIMITS.maxTables),
    maxShapesPerSlide: layoutLimit(
      options,
      "maxShapesPerSlide",
      1,
      LAYOUT_HARD_LIMITS.maxShapesPerSlide
    ),
    maxTextChars: layoutLimit(options, "maxTextChars", 32, LAYOUT_HARD_LIMITS.maxTextChars),
    maxHtmlBytes: layoutLimit(
      options,
      "maxHtmlBytes",
      512,
      LAYOUT_HARD_LIMITS.maxHtmlBytes
    ),
    maxWarnings: layoutLimit(options, "maxWarnings", 1, LAYOUT_HARD_LIMITS.maxWarnings)
  };
  return {
    ...limits,
    textChars: 0,
    truncated: false,
    warnings: [],
    warningSet: new Set(),
    exhausted: false,
    chartParseCount: 0,
    stats: {
      paragraphCount: 0,
      headingCount: 0,
      listCount: 0,
      tableCount: 0,
      rowCount: 0,
      cellCount: 0,
      formulaCount: 0,
      mediaCount: 0,
      shapeCount: 0,
      chartCount: 0,
      mergedCount: 0
    }
  };
}

function markLayoutTruncated(budget, message = "内容超过版式预览上限，后续内容已截断") {
  if (!budget) return;
  budget.truncated = true;
  if (!message ||
      budget.warningSet.has(message) ||
      budget.warnings.length >= budget.maxWarnings) {
    return;
  }
  budget.warningSet.add(message);
  budget.warnings.push(message);
}

function addLayoutWarning(budget, message) {
  if (!budget || !message ||
      budget.warningSet.has(message) ||
      budget.warnings.length >= budget.maxWarnings) {
    return;
  }
  budget.warningSet.add(message);
  budget.warnings.push(message);
}

function splitLayoutHtmlPages(html) {
  const rawPages = String(html || "")
    .split(LAYOUT_PAGE_MARKER)
    .map((page) => page.trim())
    .filter(Boolean);
  const pages = rawPages.length ? rawPages : [""];
  return pages.map((pageHtml, index) => ({
    number: index + 1,
    html: pageHtml
  }));
}

function normalizeLayoutText(value) {
  return String(value ?? "")
    .replace(/\r\n?/g, "\n")
    .replace(/\u00a0/g, " ")
    .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, "");
}

function sanitizeLayoutLabel(value, maxLength = 140) {
  const cleaned = sanitizeText(value).replace(/\s+/g, " ").trim();
  return cleaned.length > maxLength
    ? `${cleaned.slice(0, Math.max(0, maxLength - 1))}…`
    : cleaned;
}

function consumeLayoutText(budget, value, perItemLimit = 20_000) {
  let text = normalizeLayoutText(value);
  if (!text) return "";
  let clipped = false;
  if (text.length > perItemLimit) {
    text = text.slice(0, perItemLimit);
    clipped = true;
  }
  const remaining = Math.max(0, budget.maxTextChars - budget.textChars);
  if (text.length > remaining) {
    text = text.slice(0, remaining);
    clipped = true;
  }
  budget.textChars += text.length;
  if (clipped) {
    markLayoutTruncated(budget, "长文本已截断以满足版式预览上限");
  }
  return text;
}

function escapeLayoutHtml(value) {
  return String(value ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function renderInlineLayoutText(text) {
  return escapeLayoutHtml(text)
    .replace(/\t/g, "&#160;&#160;&#160;&#160;")
    .replace(/\n/g, "<br>");
}

function localXmlName(name) {
  const value = String(name || "");
  const colon = value.lastIndexOf(":");
  return colon >= 0 ? value.slice(colon + 1) : value;
}

function tokenizeXml(xml) {
  const source = String(xml || "");
  const tokens = [];
  const length = source.length;
  let index = 0;
  while (index < length) {
    if (source[index] !== "<") {
      const next = source.indexOf("<", index);
      const end = next < 0 ? length : next;
      tokens.push({
        type: "text",
        value: decodeXmlEntities(source.slice(index, end))
      });
      index = end;
      continue;
    }
    if (source.startsWith("<!--", index)) {
      const end = source.indexOf("-->", index + 4);
      index = end < 0 ? length : end + 3;
      continue;
    }
    if (source.startsWith("<![CDATA[", index)) {
      const end = source.indexOf("]]>", index + 9);
      const raw = source.slice(index + 9, end < 0 ? length : end);
      tokens.push({ type: "text", value: raw });
      index = end < 0 ? length : end + 3;
      continue;
    }
    if (source.startsWith("<?", index)) {
      const end = source.indexOf("?>", index + 2);
      index = end < 0 ? length : end + 2;
      continue;
    }
    if (source.startsWith("<!", index)) {
      const end = source.indexOf(">", index + 2);
      index = end < 0 ? length : end + 1;
      continue;
    }
    if (source.startsWith("</", index)) {
      let cursor = index + 2;
      while (/\s/.test(source[cursor] || "")) cursor += 1;
      const start = cursor;
      while (cursor < length && !/[\s>]/.test(source[cursor])) cursor += 1;
      const name = source.slice(start, cursor);
      const end = source.indexOf(">", cursor);
      if (name) {
        tokens.push({
          type: "end",
          name,
          local: localXmlName(name),
          selfClosing: true
        });
      }
      index = end < 0 ? length : end + 1;
      continue;
    }
    let cursor = index + 1;
    while (/\s/.test(source[cursor] || "")) cursor += 1;
    const nameStart = cursor;
    while (cursor < length && !/[\s/>]/.test(source[cursor])) cursor += 1;
    const name = source.slice(nameStart, cursor);
    if (!name) {
      tokens.push({ type: "text", value: "<" });
      index += 1;
      continue;
    }
    const attrs = {};
    let selfClosing = false;
    while (cursor < length) {
      while (/\s/.test(source[cursor] || "")) cursor += 1;
      if (source[cursor] === "/" && source[cursor + 1] === ">") {
        selfClosing = true;
        cursor += 2;
        break;
      }
      if (source[cursor] === ">") {
        cursor += 1;
        break;
      }
      const attrStart = cursor;
      while (cursor < length && !/[\s=/>]/.test(source[cursor])) cursor += 1;
      const attrName = source.slice(attrStart, cursor);
      if (!attrName) {
        cursor += 1;
        continue;
      }
      while (/\s/.test(source[cursor] || "")) cursor += 1;
      if (source[cursor] !== "=") {
        attrs[attrName] = "";
        continue;
      }
      cursor += 1;
      while (/\s/.test(source[cursor] || "")) cursor += 1;
      const quote = source[cursor];
      if (quote === "\"" || quote === "'") {
        cursor += 1;
        const valueStart = cursor;
        while (cursor < length && source[cursor] !== quote) cursor += 1;
        attrs[attrName] = decodeXmlEntities(source.slice(valueStart, cursor));
        cursor += 1;
      } else {
        const valueStart = cursor;
        while (cursor < length && !/[\s>]/.test(source[cursor])) cursor += 1;
        attrs[attrName] = decodeXmlEntities(source.slice(valueStart, cursor));
      }
    }
    tokens.push({
      type: "start",
      name,
      local: localXmlName(name),
      attrs,
      selfClosing
    });
    index = cursor;
  }
  return tokens;
}

function xmlTokenAttr(token, ...names) {
  if (!token || !token.attrs) return "";
  for (const name of names) {
    if (Object.prototype.hasOwnProperty.call(token.attrs, name)) {
      return String(token.attrs[name] ?? "");
    }
  }
  return "";
}

function xmlPropertyEnabled(token) {
  if (!token) return false;
  if (token.selfClosing) return true;
  const value = xmlTokenAttr(token, "w:val", "val", "a:val");
  if (!value) return true;
  return !/^(?:0|false|off|none)$/i.test(value.trim());
}

function findTokenEnd(tokens, startIndex) {
  const start = tokens[startIndex];
  if (!start || start.type !== "start" || start.selfClosing) return startIndex;
  let depth = 1;
  for (let index = startIndex + 1; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (token.name === start.name) {
      if (token.type === "start" && !token.selfClosing) depth += 1;
      else if (token.type === "end") {
        depth -= 1;
        if (depth === 0) return index;
      }
    }
  }
  return tokens.length - 1;
}

function readSimpleElementText(tokens, startIndex) {
  if (tokens[startIndex]?.selfClosing) return "";
  const end = findTokenEnd(tokens, startIndex);
  let text = "";
  for (let index = startIndex + 1; index < end; index += 1) {
    if (tokens[index].type === "text") text += tokens[index].value;
  }
  return text;
}

function layoutCollector(budget) {
  const parts = [];
  let bytes = 0;
  return {
    add(html) {
      if (!html || budget.exhausted) return false;
      const length = String(html).length;
      if (bytes + length > budget.maxHtmlBytes) {
        budget.exhausted = true;
        markLayoutTruncated(budget, "HTML 版式内容超过安全大小上限");
        return false;
      }
      parts.push(String(html));
      bytes += length;
      return true;
    },
    close(html) {
      if (!html) return;
      parts.push(String(html));
      bytes += String(html).length;
    },
    toString() {
      return parts.join("");
    },
    get bytes() {
      return bytes;
    }
  };
}

function layoutParagraphHtmlFromRuns(runs, budget) {
  let html = "";
  for (const run of runs) {
    if (!run) continue;
    if (run.pageBreak) continue;
    if (run.placeholder) {
      html += `<span class="od-doc-media" aria-label="${run.placeholder === "object" ? "Embedded object" : "Embedded image"}">[${run.placeholder === "object" ? "object" : "image"}]</span>`;
      continue;
    }
    const text = consumeLayoutText(budget, run.text, 12_000);
    if (!text) continue;
    let piece = renderInlineLayoutText(text);
    if (run.vertAlign === "superscript") piece = `<sup>${piece}</sup>`;
    if (run.vertAlign === "subscript") piece = `<sub>${piece}</sub>`;
    if (run.strike) piece = `<s>${piece}</s>`;
    if (run.underline) piece = `<u class="od-doc-underline">${piece}</u>`;
    if (run.italic) piece = `<em>${piece}</em>`;
    if (run.bold) piece = `<strong>${piece}</strong>`;
    if (run.link) piece = `<span class="od-doc-link-text">${piece}</span>`;
    html += piece;
  }
  return html;
}

function layoutPlainRuns(runs) {
  return runs.map((run) => {
    if (!run || run.pageBreak) return "";
    return run.placeholder ? `[${run.placeholder}]` : String(run.text || "");
  }).join("");
}

function splitDocxRunsByPageBreak(runs) {
  const fragments = [[]];
  for (const run of Array.isArray(runs) ? runs : []) {
    if (run?.pageBreak) {
      fragments.push([]);
      continue;
    }
    fragments[fragments.length - 1].push(run);
  }
  return fragments;
}

function layoutNumber(value, min, max, fallback) {
  const numeric = Number(value);
  if (!Number.isInteger(numeric)) return fallback;
  return Math.max(min, Math.min(max, numeric));
}

function layoutColumnName(index) {
  let current = Math.max(1, Number(index) || 1);
  let result = "";
  while (current > 0) {
    const remainder = (current - 1) % 26;
    result = String.fromCharCode(65 + remainder) + result;
    current = Math.floor((current - 1) / 26);
  }
  return result;
}

function layoutDateParts(serial, date1904 = false) {
  let value = Number(serial);
  if (!Number.isFinite(value)) return null;
  if (date1904) value += 1462;
  if (value < 0 || value > 2_958_465) return null;
  const wholeDays = Math.floor(value);
  const fraction = Math.max(0, value - wholeDays);
  if (wholeDays === 60 && !date1904) {
    const totalSeconds = Math.round(fraction * 86_400);
    const hours = Math.floor(totalSeconds / 3600) % 24;
    const minutes = Math.floor(totalSeconds / 60) % 60;
    return {
      year: 1900,
      month: 2,
      day: 29,
      hours,
      minutes,
      seconds: totalSeconds % 60
    };
  }
  const adjustedDays = wholeDays < 60 && !date1904
    ? wholeDays + 1
    : wholeDays;
  const base = Date.UTC(1899, 11, 30) + adjustedDays * 86_400_000;
  const totalMilliseconds = base + Math.round(fraction * 86_400_000);
  const date = new Date(totalMilliseconds);
  if (Number.isNaN(date.getTime())) return null;
  return {
    year: date.getUTCFullYear(),
    month: date.getUTCMonth() + 1,
    day: date.getUTCDate(),
    hours: date.getUTCHours(),
    minutes: date.getUTCMinutes(),
    seconds: date.getUTCSeconds()
  };
}

function layoutPad2(value) {
  return String(value).padStart(2, "0");
}

function formatLayoutExcelDate(serial, formatCode, date1904 = false) {
  const parts = layoutDateParts(serial, date1904);
  if (!parts) return String(serial);
  const dateText = `${parts.year}-${layoutPad2(parts.month)}-${layoutPad2(parts.day)}`;
  const format = String(formatCode || "");
  const stripped = format
    .replace(/"[^"]*"/g, "")
    .replace(/\\./g, "")
    .replace(/\[[^\]]*\]/g, (match) =>
      /^\[(?:h+|m+|s+)\]$/i.test(match) ? match : ""
    );
  const hasTime = /h|s/i.test(stripped);
  if (!hasTime) return dateText;
  const timeText = `${layoutPad2(parts.hours)}:${layoutPad2(parts.minutes)}:${layoutPad2(parts.seconds)}`;
  return /y|d/i.test(stripped) ? `${dateText} ${timeText}` : timeText;
}

function parseDocxStyles(zip) {
  const xml = zip.readText("word/styles.xml");
  const styles = new Map();
  if (!xml) return styles;
  const tokens = tokenizeXml(xml);
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (token.type !== "start" || token.local !== "style") continue;
    const end = findTokenEnd(tokens, index);
    const styleId = xmlTokenAttr(token, "w:styleId", "styleId");
    const type = xmlTokenAttr(token, "w:type", "type");
    if (!styleId || (type && type !== "paragraph")) {
      index = end;
      continue;
    }
    let name = "";
    let basedOn = "";
    let outlineLevel = null;
    for (let cursor = index + 1; cursor < end; cursor += 1) {
      const child = tokens[cursor];
      if (child.type !== "start") continue;
      if (child.local === "name") {
        name = xmlTokenAttr(child, "w:val", "val");
      } else if (child.local === "basedOn") {
        basedOn = xmlTokenAttr(child, "w:val", "val");
      } else if (child.local === "pPr") {
        const pPrEnd = findTokenEnd(tokens, cursor);
        for (let inner = cursor + 1; inner < pPrEnd; inner += 1) {
          if (tokens[inner].type === "start" &&
              tokens[inner].local === "outlineLvl") {
            const numeric = Number(xmlTokenAttr(tokens[inner], "w:val", "val"));
            if (Number.isInteger(numeric) && numeric >= 0 && numeric <= 8) {
              outlineLevel = numeric;
            }
          }
        }
        cursor = pPrEnd;
      }
    }
    styles.set(styleId, { name, basedOn, outlineLevel });
    index = end;
  }
  return styles;
}

function parseDocxNumbering(zip) {
  const xml = zip.readText("word/numbering.xml");
  const result = new Map();
  if (!xml) return result;
  const tokens = tokenizeXml(xml);
  const abstracts = new Map();
  const nums = new Map();
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (token.type !== "start" || token.local !== "abstractNum") continue;
    const abstractId = xmlTokenAttr(token, "w:abstractNumId", "abstractNumId");
    const end = findTokenEnd(tokens, index);
    const levels = new Map();
    for (let cursor = index + 1; cursor < end; cursor += 1) {
      const child = tokens[cursor];
      if (child.type !== "start" || child.local !== "lvl") continue;
      const level = layoutNumber(xmlTokenAttr(child, "w:ilvl", "ilvl"), 0, 8, 0);
      const levelEnd = findTokenEnd(tokens, cursor);
      let numFmt = "";
      for (let inner = cursor + 1; inner < levelEnd; inner += 1) {
        if (tokens[inner].type === "start" && tokens[inner].local === "numFmt") {
          numFmt = xmlTokenAttr(tokens[inner], "w:val", "val");
          break;
        }
      }
      levels.set(level, numFmt);
      cursor = levelEnd;
    }
    if (abstractId) abstracts.set(String(abstractId), levels);
    index = end;
  }
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (token.type !== "start" || token.local !== "num") continue;
    const numId = xmlTokenAttr(token, "w:numId", "numId");
    if (!numId) continue;
    const end = findTokenEnd(tokens, index);
    let abstractId = "";
    for (let cursor = index + 1; cursor < end; cursor += 1) {
      if (tokens[cursor].type === "start" &&
          tokens[cursor].local === "abstractNumId") {
        abstractId = xmlTokenAttr(tokens[cursor], "w:val", "val");
        break;
      }
    }
    if (abstractId && abstracts.has(abstractId)) {
      result.set(String(numId), abstracts.get(abstractId));
    }
    index = end;
  }
  return result;
}

function resolveDocxStyleInfo(styleId, styles) {
  const labels = [];
  let outlineLevel = null;
  let current = String(styleId || "");
  const visited = new Set();
  for (let depth = 0; depth < 16 && current && !visited.has(current); depth += 1) {
    visited.add(current);
    labels.push(current);
    const style = styles.get(current);
    if (!style) break;
    if (style.name) labels.push(style.name);
    if (outlineLevel === null && Number.isInteger(style.outlineLevel)) {
      outlineLevel = style.outlineLevel;
    }
    current = style.basedOn;
  }
  return {
    label: labels.join(" "),
    outlineLevel
  };
}

function classifyDocxParagraphStyle(styleId, styles, directOutlineLevel = null) {
  const resolved = resolveDocxStyleInfo(styleId, styles);
  const label = resolved.label.replace(/\s+/g, " ").trim();
  if (/\bsubtitle\b/i.test(label)) {
    return { kind: "subtitle", level: 0 };
  }
  if (/\btitle\b/i.test(label)) {
    return { kind: "title", level: 1 };
  }
  const headingMatch = label.match(/heading\s*([1-6])(?:\b|$)/i) ||
    label.match(/\bheading\s*([1-6])(?:\b|$)/i);
  if (headingMatch) {
    return {
      kind: "heading",
      level: layoutNumber(headingMatch[1], 1, 6, 1)
    };
  }
  if (/\b(?:quote|intense quote|block text|citation)\b/i.test(label)) {
    return { kind: "quote", level: 0 };
  }
  const outline = directOutlineLevel !== null
    ? directOutlineLevel
    : resolved.outlineLevel;
  if (Number.isInteger(outline) && outline >= 0 && outline <= 8) {
    return {
      kind: "heading",
      level: Math.min(6, outline + 1)
    };
  }
  return { kind: "paragraph", level: 0 };
}

function docxAlignmentClass(value) {
  const normalized = String(value || "").toLowerCase();
  if (normalized === "center") return "od-align-center";
  if (normalized === "right" || normalized === "end") return "od-align-right";
  if (normalized === "both" || normalized === "distribute") {
    return "od-align-justify";
  }
  if (normalized === "left" || normalized === "start") return "od-align-left";
  return "";
}

function parseDocxParagraphProperties(tokens, start, end) {
  let styleId = "";
  let align = "";
  let outlineLevel = null;
  let numId = "";
  let listLevel = 0;
  const pPr = tokens[start + 1];
  if (pPr?.type === "start" && pPr.local === "pPr") {
    const pPrEnd = findTokenEnd(tokens, start + 1);
    for (let cursor = start + 2; cursor < pPrEnd; cursor += 1) {
      const child = tokens[cursor];
      if (child.type !== "start") continue;
      if (child.local === "pStyle") {
        styleId = xmlTokenAttr(child, "w:val", "val");
      } else if (child.local === "jc") {
        align = xmlTokenAttr(child, "w:val", "val");
      } else if (child.local === "outlineLvl") {
        const numeric = Number(xmlTokenAttr(child, "w:val", "val"));
        if (Number.isInteger(numeric) && numeric >= 0 && numeric <= 8) {
          outlineLevel = numeric;
        }
      } else if (child.local === "numPr") {
        const numEnd = findTokenEnd(tokens, cursor);
        for (let inner = cursor + 1; inner < numEnd; inner += 1) {
          if (tokens[inner].type !== "start") continue;
          if (tokens[inner].local === "ilvl") {
            listLevel = layoutNumber(
              xmlTokenAttr(tokens[inner], "w:val", "val"),
              0,
              8,
              0
            );
          } else if (tokens[inner].local === "numId") {
            numId = xmlTokenAttr(tokens[inner], "w:val", "val");
          }
        }
        cursor = numEnd;
      }
    }
  }
  return { styleId, align, outlineLevel, numId, listLevel };
}

function parseDocxRunProperties(tokens, start, end) {
  const props = {
    bold: false,
    italic: false,
    underline: false,
    strike: false,
    vertAlign: ""
  };
  const rPr = tokens[start + 1];
  if (rPr?.type === "start" && rPr.local === "rPr") {
    const rPrEnd = findTokenEnd(tokens, start + 1);
    for (let cursor = start + 2; cursor < rPrEnd; cursor += 1) {
      const child = tokens[cursor];
      if (child.type !== "start") continue;
      if (child.local === "b") {
        props.bold = xmlPropertyEnabled(child);
      } else if (child.local === "i") {
        props.italic = xmlPropertyEnabled(child);
      } else if (child.local === "u") {
        const value = xmlTokenAttr(child, "w:val", "val").toLowerCase();
        props.underline = value !== "none";
      } else if (child.local === "strike" || child.local === "dstrike") {
        props.strike = props.strike || xmlPropertyEnabled(child);
      } else if (child.local === "vertAlign") {
        const value = xmlTokenAttr(child, "w:val", "val").toLowerCase();
        if (value === "superscript" || value === "subscript") {
          props.vertAlign = value;
        }
      }
    }
  }
  return props;
}

function docxSubtreeContainsMedia(tokens, start, end) {
  for (let index = start; index <= end; index += 1) {
    const token = tokens[index];
    if (token.type === "start" &&
        ["drawing", "pict", "object"].includes(token.local)) {
      return true;
    }
  }
  return false;
}

function parseDocxRun(tokens, start, end, budget, context, link = false) {
  const props = parseDocxRunProperties(tokens, start, end);
  const runs = [];
  let text = "";
  const flush = () => {
    if (!text) return;
    runs.push({
      text,
      bold: props.bold,
      italic: props.italic,
      underline: props.underline,
      strike: props.strike,
      vertAlign: props.vertAlign,
      link
    });
    text = "";
  };
  let index = start + 1;
  while (index < end) {
    const token = tokens[index];
    if (token.type !== "start") {
      index += 1;
      continue;
    }
    if (token.local === "rPr") {
      index = findTokenEnd(tokens, index) + 1;
      continue;
    }
    if (token.local === "t") {
      text += readSimpleElementText(tokens, index);
      index = findTokenEnd(tokens, index) + 1;
      continue;
    }
    if (token.local === "tab") {
      text += "\t";
      index += 1;
      continue;
    }
    if (token.local === "br" || token.local === "cr") {
      const breakEnd = findTokenEnd(tokens, index);
      if (token.local === "br" &&
          xmlTokenAttr(token, "w:type", "type").toLowerCase() === "page") {
        flush();
        runs.push({ pageBreak: true });
      } else {
        text += "\n";
      }
      index = breakEnd + 1;
      continue;
    }
    if (token.local === "noBreakHyphen") {
      text += "-";
      index += 1;
      continue;
    }
    if (token.local === "instrText" || token.local === "delText") {
      index = findTokenEnd(tokens, index) + 1;
      continue;
    }
    if (token.local === "drawing" || token.local === "pict" ||
        token.local === "object") {
      flush();
      context.stats.mediaCount += 1;
      runs.push({ placeholder: token.local === "object" ? "object" : "image" });
      index = findTokenEnd(tokens, index) + 1;
      continue;
    }
    if (token.local === "AlternateContent") {
      const altEnd = findTokenEnd(tokens, index);
      if (docxSubtreeContainsMedia(tokens, index + 1, altEnd)) {
        flush();
        context.stats.mediaCount += 1;
        runs.push({ placeholder: "image" });
      }
      index = altEnd + 1;
      continue;
    }
    index += 1;
  }
  flush();
  return runs;
}

function collectDocxInline(tokens, start, end, budget, context, link, runs) {
  let index = start;
  while (index < end && !budget.exhausted) {
    const token = tokens[index];
    if (token.type !== "start") {
      index += 1;
      continue;
    }
    if (token.local === "r" && token.name.startsWith("w:")) {
      const runEnd = findTokenEnd(tokens, index);
      runs.push(...parseDocxRun(tokens, index, runEnd, budget, context, link));
      index = runEnd + 1;
      continue;
    }
    if (token.local === "hyperlink") {
      const hyperlinkEnd = findTokenEnd(tokens, index);
      collectDocxInline(tokens, index + 1, hyperlinkEnd, budget, context, true, runs);
      index = hyperlinkEnd + 1;
      continue;
    }
    if (token.local === "sdt") {
      const sdtEnd = findTokenEnd(tokens, index);
      let contentStart = -1;
      let contentEnd = -1;
      for (let cursor = index + 1; cursor < sdtEnd; cursor += 1) {
        if (tokens[cursor].type === "start" && tokens[cursor].local === "sdtContent") {
          contentStart = cursor + 1;
          contentEnd = findTokenEnd(tokens, cursor);
          break;
        }
      }
      if (contentStart >= 0) {
        collectDocxInline(tokens, contentStart, contentEnd, budget, context, link, runs);
      }
      index = sdtEnd + 1;
      continue;
    }
    if (["smartTag", "ins", "customXml", "moveTo"].includes(token.local)) {
      const containerEnd = findTokenEnd(tokens, index);
      collectDocxInline(tokens, index + 1, containerEnd, budget, context, link, runs);
      index = containerEnd + 1;
      continue;
    }
    if (["del", "moveFrom", "pPr", "rPr", "instrText", "delText"].includes(token.local)) {
      const skipEnd = findTokenEnd(tokens, index);
      index = skipEnd + 1;
      continue;
    }
    if (token.local === "drawing" || token.local === "pict" ||
        token.local === "object") {
      context.stats.mediaCount += 1;
      runs.push({ placeholder: token.local === "object" ? "object" : "image" });
      index = findTokenEnd(tokens, index) + 1;
      continue;
    }
    index += 1;
  }
}

function parseDocxParagraph(tokens, start, end, budget, context) {
  const properties = parseDocxParagraphProperties(tokens, start, end);
  const style = classifyDocxParagraphStyle(
    properties.styleId,
    context.styles,
    properties.outlineLevel
  );
  const runs = [];
  collectDocxInline(tokens, start + 1, end, budget, context, false, runs);
  let pageBreakBefore = false;
  for (let index = start + 1; index < end; index += 1) {
    const token = tokens[index];
    if (token.type !== "start") continue;
    if (token.local === "pageBreakBefore" && xmlPropertyEnabled(token)) {
      pageBreakBefore = true;
    }
  }
  const numberingFormats = properties.numId
    ? context.numbering.get(String(properties.numId))
    : null;
  const list = properties.numId && properties.numId !== "0"
    ? {
        level: layoutNumber(properties.listLevel, 0, 8, 0),
        ordered: Boolean(
          numberingFormats &&
          numberingFormats.get(properties.listLevel) &&
          !["bullet", "none"].includes(
            String(numberingFormats.get(properties.listLevel)).toLowerCase()
          )
        )
      }
    : null;
  const plainText = layoutPlainRuns(runs).trim();
  if (style.kind === "heading" || style.kind === "title") {
    context.stats.headingCount += 1;
  }
  if (list) context.stats.listCount += 1;
  return {
    type: "paragraph",
    styleKind: style.kind,
    headingLevel: style.level,
    alignClass: docxAlignmentClass(properties.align),
    runs,
    list,
    pageBreakBefore,
    plainText
  };
}

function parseDocxCell(tokens, start, end, budget, context, depth) {
  let colSpan = 1;
  let vMerge = "";
  for (let index = start + 1; index < end; index += 1) {
    const token = tokens[index];
    if (token.type !== "start" || token.local !== "tcPr") continue;
    const tcPrEnd = findTokenEnd(tokens, index);
    for (let cursor = index + 1; cursor < tcPrEnd; cursor += 1) {
      const child = tokens[cursor];
      if (child.type !== "start") continue;
      if (child.local === "gridSpan") {
        colSpan = layoutNumber(
          xmlTokenAttr(child, "w:val", "val"),
          1,
          budget.maxColumns,
          1
        );
      } else if (child.local === "vMerge") {
        const value = xmlTokenAttr(child, "w:val", "val").toLowerCase();
        vMerge = value === "restart" ? "restart" : "continue";
      }
    }
    break;
  }
  const blocks = parseDocxBlocks(tokens, start + 1, end, budget, context, depth + 1);
  return { colSpan, vMerge, blocks };
}

function parseDocxTableRow(tokens, start, end, budget, context, depth) {
  let header = false;
  const cells = [];
  let index = start + 1;
  while (index < end && !budget.exhausted) {
    const token = tokens[index];
    if (token.type !== "start") {
      index += 1;
      continue;
    }
    if (token.local === "trPr") {
      const trPrEnd = findTokenEnd(tokens, index);
      for (let cursor = index + 1; cursor < trPrEnd; cursor += 1) {
        if (tokens[cursor].type === "start" &&
            tokens[cursor].local === "tblHeader") {
          header = xmlPropertyEnabled(tokens[cursor]);
        }
      }
      index = trPrEnd + 1;
      continue;
    }
    if (token.local === "tc" && token.name === "w:tc") {
      if (cells.length >= budget.maxColumns ||
          context.stats.cellCount >= budget.maxCells) {
        markLayoutTruncated(budget, "表格单元格数量超过版式预览上限");
        break;
      }
      const cellEnd = findTokenEnd(tokens, index);
      const cell = parseDocxCell(tokens, index, cellEnd, budget, context, depth);
      context.stats.cellCount += 1;
      cells.push(cell);
      index = cellEnd + 1;
      continue;
    }
    index += 1;
  }
  return { header, cells };
}

function parseDocxTable(tokens, start, end, budget, context, depth) {
  if (depth > 6) {
    markLayoutTruncated(budget, "嵌套表格超过安全深度");
    return null;
  }
  const rows = [];
  let index = start + 1;
  while (index < end && !budget.exhausted) {
    const token = tokens[index];
    if (token.type === "start" && token.local === "tr" && token.name === "w:tr") {
      if (context.stats.rowCount >= budget.maxRows) {
        markLayoutTruncated(budget, "表格行数超过版式预览上限");
        break;
      }
      const rowEnd = findTokenEnd(tokens, index);
      const row = parseDocxTableRow(tokens, index, rowEnd, budget, context, depth);
      if (row.cells.length) {
        context.stats.rowCount += 1;
        rows.push(row);
      }
      index = rowEnd + 1;
      continue;
    }
    if (token.type === "start" && token.local === "tbl" && !token.selfClosing) {
      index = findTokenEnd(tokens, index) + 1;
      continue;
    }
    index += 1;
  }
  if (!rows.length) return null;
  context.stats.tableCount += 1;
  return { type: "table", rows };
}

function parseDocxBlocks(tokens, start, end, budget, context, depth = 0) {
  const blocks = [];
  if (depth > 6) {
    markLayoutTruncated(budget, "嵌套表格超过安全深度");
    return blocks;
  }
  let index = start;
  while (index < end && !budget.exhausted) {
    const token = tokens[index];
    if (token.type !== "start") {
      index += 1;
      continue;
    }
    if (token.local === "p" && token.name === "w:p") {
      if (context.stats.paragraphCount >= budget.maxParagraphs) {
        markLayoutTruncated(budget, "文档段落数量超过版式预览上限");
        break;
      }
      const paragraphEnd = findTokenEnd(tokens, index);
      const paragraph = parseDocxParagraph(
        tokens,
        index,
        paragraphEnd,
        budget,
        context
      );
      context.stats.paragraphCount += 1;
      blocks.push(paragraph);
      index = paragraphEnd + 1;
      continue;
    }
    if (token.local === "tbl" && token.name === "w:tbl") {
      if (context.stats.tableCount >= budget.maxTables) {
        markLayoutTruncated(budget, "表格数量超过版式预览上限");
        break;
      }
      const tableEnd = findTokenEnd(tokens, index);
      const table = parseDocxTable(
        tokens,
        index,
        tableEnd,
        budget,
        context,
        depth + 1
      );
      if (table) blocks.push(table);
      index = tableEnd + 1;
      continue;
    }
    if (token.local === "sdt") {
      const sdtEnd = findTokenEnd(tokens, index);
      let contentStart = -1;
      let contentEnd = -1;
      for (let cursor = index + 1; cursor < sdtEnd; cursor += 1) {
        if (tokens[cursor].type === "start" && tokens[cursor].local === "sdtContent") {
          contentStart = cursor + 1;
          contentEnd = findTokenEnd(tokens, cursor);
          break;
        }
      }
      if (contentStart >= 0) {
        blocks.push(...parseDocxBlocks(
          tokens,
          contentStart,
          contentEnd,
          budget,
          context,
          depth
        ));
      }
      index = sdtEnd + 1;
      continue;
    }
    if (token.local === "AlternateContent") {
      index = findTokenEnd(tokens, index) + 1;
      continue;
    }
    index += 1;
  }
  return blocks;
}

function renderDocxParagraphHtml(block, budget) {
  const inline = layoutParagraphHtmlFromRuns(block.runs, budget);
  if (!inline) return `<p class="od-doc-paragraph is-empty"><br></p>`;
  const classes = [];
  if (block.alignClass) classes.push(block.alignClass);
  if (block.styleKind === "title") {
    return `<h1 class="od-doc-title${classes.length ? ` ${classes.join(" ")}` : ""}">${inline}</h1>`;
  }
  if (block.styleKind === "subtitle") {
    return `<p class="od-doc-subtitle${classes.length ? ` ${classes.join(" ")}` : ""}">${inline}</p>`;
  }
  if (block.styleKind === "heading") {
    const level = layoutNumber(block.headingLevel, 1, 6, 1);
    classes.push(`od-heading-${level}`);
    return `<h${level} class="od-doc-heading ${classes.join(" ")}">${inline}</h${level}>`;
  }
  if (block.styleKind === "quote") {
    return `<blockquote class="od-doc-quote${classes.length ? ` ${classes.join(" ")}` : ""}">${inline}</blockquote>`;
  }
  const classText = ["od-doc-paragraph", ...classes].join(" ");
  return `<p class="${classText}">${inline}</p>`;
}

function renderDocxTableHtml(table, budget, context) {
  const activeFromPrevious = new Map();
  const renderedRows = [];
  for (const row of table.rows) {
    const activeNext = new Map();
    const placedCells = [];
    let cursor = 0;
    for (const cell of row.cells) {
      if (cursor >= budget.maxColumns) {
        markLayoutTruncated(budget, "表格列数超过版式预览上限");
        break;
      }
      const colSpan = Math.max(
        1,
        Math.min(cell.colSpan, budget.maxColumns - cursor)
      );
      if (cell.vMerge === "continue") {
        const target = activeFromPrevious.get(cursor) || null;
        if (target) {
          target.rowSpan += 1;
          for (let offset = 0; offset < colSpan; offset += 1) {
            activeNext.set(cursor + offset, target);
          }
        }
        cursor += colSpan;
        continue;
      }
      const cellHtml = renderDocxBlocks(cell.blocks, budget, context, {
        compact: true
      }) || "&nbsp;";
      const rendered = {
        colSpan,
        rowSpan: 1,
        html: cellHtml
      };
      placedCells.push(rendered);
      if (cell.vMerge === "restart") {
        for (let offset = 0; offset < colSpan; offset += 1) {
          activeNext.set(cursor + offset, rendered);
        }
      }
      cursor += colSpan;
    }
    renderedRows.push({ header: row.header, cells: placedCells });
    activeFromPrevious.clear();
    for (const [key, value] of activeNext.entries()) {
      activeFromPrevious.set(key, value);
    }
  }
  const headerRows = renderedRows.filter((row) => row.header);
  const bodyRows = renderedRows.filter((row) => !row.header);
  const renderRow = (row) => `<tr>${row.cells.map((cell) => {
    const tag = row.header ? "th" : "td";
    const attrs = [
      cell.colSpan > 1 ? ` colspan="${cell.colSpan}"` : "",
      cell.rowSpan > 1 ? ` rowspan="${cell.rowSpan}"` : ""
    ].join("");
    return `<${tag}${attrs}>${cell.html}</${tag}>`;
  }).join("")}</tr>`;
  let html = `<div class="od-doc-table-wrap"><table class="od-doc-table">`;
  if (headerRows.length) {
    html += `<thead>${headerRows.map(renderRow).join("")}</thead>`;
  }
  if (bodyRows.length) {
    html += `<tbody>${bodyRows.map(renderRow).join("")}</tbody>`;
  }
  html += "</table></div>";
  context.stats.mergedCount += renderedRows.reduce(
    (count, row) => count + row.cells.filter((cell) =>
      cell.colSpan > 1 || cell.rowSpan > 1
    ).length,
    0
  );
  return html;
}

function renderDocxBlocks(blocks, budget, context, options = {}) {
  const collector = layoutCollector(budget);
  let listOpen = false;
  let listCounters = {};
  const paginate = options.compact !== true;
  let hasRendered = false;
  let pageBlocks = 0;
  let pageChars = 0;
  const closeList = () => {
    if (!listOpen) return;
    collector.close("</div>");
    listOpen = false;
    listCounters = {};
  };
  const insertPageBreak = () => {
    if (!paginate) return true;
    if (!collector.add(LAYOUT_PAGE_MARKER)) return false;
    pageBlocks = 0;
    pageChars = 0;
    return true;
  };
  const maybeAutoBreak = () => {
    if (!paginate || !hasRendered) return true;
    if (pageBlocks < LAYOUT_DOCX_BLOCKS_PER_PAGE &&
        pageChars < LAYOUT_DOCX_CHARS_PER_PAGE) {
      return true;
    }
    closeList();
    return insertPageBreak();
  };
  const renderListBlock = (block, runs) => {
    const level = block.list.level;
    let marker;
    if (block.list.ordered) {
      listCounters[level] = (listCounters[level] || 0) + 1;
      for (const key of Object.keys(listCounters)) {
        if (Number(key) > level) delete listCounters[key];
      }
      marker = `${listCounters[level]}.`;
    } else {
      marker = "•";
    }
    const inline = layoutParagraphHtmlFromRuns(runs, budget) || "&nbsp;";
    const headingTag = block.styleKind === "heading"
      ? `h${layoutNumber(block.headingLevel, 1, 6, 1)}`
      : "";
    const content = headingTag
      ? `<${headingTag} class="od-doc-heading od-heading-${layoutNumber(block.headingLevel, 1, 6, 1)}">${inline}</${headingTag}>`
      : `<span class="od-doc-list-text">${inline}</span>`;
    const itemHtml = `<div class="od-doc-list-item od-list-level-${Math.min(level, 6)}" role="listitem"><span class="od-doc-list-marker">${escapeLayoutHtml(marker)}</span>${content}</div>`;
    return { html: itemHtml, chars: runs.reduce((sum, run) =>
      sum + String(run?.text || "").length, 0) };
  };
  for (const block of blocks) {
    if (budget.exhausted) break;
    if (block.type === "paragraph") {
      const fragments = splitDocxRunsByPageBreak(block.runs);
      const hasFragments = fragments.some((fragment) => fragment.length);
      if (!block.list && !hasFragments && fragments.length > 1) {
        closeList();
        if (hasRendered && paginate && !insertPageBreak()) break;
        continue;
      }
      const effectiveFragments = hasFragments ? fragments : [[]];
      if (block.list) {
        for (let index = 0; index < effectiveFragments.length; index += 1) {
          const runs = effectiveFragments[index];
          if (effectiveFragments.length > 1 && !runs.length) continue;
          const explicitBreak = (index === 0 && block.pageBreakBefore) || index > 0;
          if (explicitBreak) {
            closeList();
            if (hasRendered && paginate && !insertPageBreak()) break;
          } else if (!maybeAutoBreak()) {
            break;
          }
          if (!listOpen) {
            if (!collector.add(`<div class="od-doc-list" role="list">`)) break;
            listOpen = true;
            listCounters = {};
          }
          const rendered = renderListBlock(block, runs);
          if (!collector.add(rendered.html)) break;
          hasRendered = true;
          pageBlocks += 1;
          pageChars += rendered.chars;
        }
        continue;
      }
      closeList();
      for (let index = 0; index < effectiveFragments.length; index += 1) {
        const runs = effectiveFragments[index];
        if (effectiveFragments.length > 1 && !runs.length) continue;
        const explicitBreak = (index === 0 && block.pageBreakBefore) || index > 0;
        if (explicitBreak) {
          if (hasRendered && paginate && !insertPageBreak()) break;
        } else if (!maybeAutoBreak()) {
          break;
        }
        const html = renderDocxParagraphHtml({
          ...block,
          runs
        }, budget);
        if (!collector.add(html)) break;
        hasRendered = true;
        pageBlocks += 1;
        pageChars += Math.min(
          2200,
          runs.reduce((sum, run) => sum + String(run?.text || "").length, 0) +
            Math.floor(html.length / 6)
        );
      }
      continue;
    }
    closeList();
    if (!maybeAutoBreak()) break;
    if (block.type === "table") {
      const html = renderDocxTableHtml(block, budget, context);
      if (!collector.add(html)) break;
      hasRendered = true;
      pageBlocks += 1;
      const rowCount = (html.match(/<tr\b/gi) || []).length;
      pageChars += Math.min(4800, rowCount * 90 + Math.floor(html.length / 8));
    }
  }
  closeList();
  if (options.compact && collector.bytes === 0) return "&nbsp;";
  return collector.toString();
}

function extractDocxLayout(bytes, budget) {
  const zip = createZipReader(bytes);
  const documentXml = zip.readText("word/document.xml");
  if (!documentXml) {
    throw officeError("OFFICE_INVALID", "Word 文档缺少 word/document.xml");
  }
  const tokens = tokenizeXml(documentXml);
  let bodyStart = -1;
  let bodyEnd = -1;
  for (let index = 0; index < tokens.length; index += 1) {
    if (tokens[index].type === "start" &&
        tokens[index].local === "body" &&
        tokens[index].name === "w:body") {
      bodyStart = index + 1;
      bodyEnd = findTokenEnd(tokens, index);
      break;
    }
  }
  if (bodyStart < 0) {
    throw officeError("OFFICE_INVALID", "Word 文档缺少正文节点");
  }
  let title = "Document";
  const coreXml = zip.readText("docProps/core.xml");
  if (coreXml) {
    const titleMatch = coreXml.match(/<dc:title\b[^>]*>([\s\S]*?)<\/dc:title>/i);
    const cleaned = titleMatch
      ? sanitizeLayoutLabel(decodeXmlEntities(titleMatch[1]), 120)
      : "";
    if (cleaned) title = cleaned;
  }
  const context = {
    styles: parseDocxStyles(zip),
    numbering: parseDocxNumbering(zip),
    stats: budget.stats,
    chartCache: new Map(),
    renderedChartPaths: new Set()
  };
  const blocks = parseDocxBlocks(tokens, bodyStart, bodyEnd, budget, context);
  let html = renderDocxBlocks(blocks, budget, context);
  const chartPaths = collectDocxDocumentChartPaths(zip);
  const chartHtml = chartPaths.length
    ? renderOfficeCharts(zip, chartPaths, budget, context)
    : "";
  if (chartHtml) {
    if (!html) {
      html = chartHtml;
    } else if (html.length + chartHtml.length + LAYOUT_PAGE_MARKER.length <= budget.maxHtmlBytes) {
      html += `${LAYOUT_PAGE_MARKER}${chartHtml}`;
    } else {
      markLayoutTruncated(budget, "图表内容超过版式预览大小上限");
    }
  }
  return {
    sections: [{
      id: "document",
      type: "document",
      title,
      html: html || `<div class="od-doc-empty">Document has no visible content.</div>`
    }],
    summary: {
      sectionCount: 1,
      paragraphCount: context.stats.paragraphCount,
      headingCount: context.stats.headingCount,
      listCount: context.stats.listCount,
      tableCount: context.stats.tableCount,
      rowCount: context.stats.rowCount,
      cellCount: context.stats.cellCount,
      mediaCount: context.stats.mediaCount,
      chartCount: budget.stats.chartCount,
      mergedCount: context.stats.mergedCount
    }
  };
}

const XLSX_BUILTIN_DATE_FORMATS = Object.freeze({
  14: "m/d/yyyy",
  15: "d-mmm-yy",
  16: "d-mmm",
  17: "mmm-yy",
  18: "h:mm AM/PM",
  19: "h:mm:ss AM/PM",
  20: "h:mm",
  21: "h:mm:ss",
  22: "m/d/yyyy h:mm",
  45: "mm:ss",
  46: "[h]:mm:ss",
  47: "mm:ss.0"
});

function xlsxFormatIsDate(formatId, formatCode) {
  const id = Number(formatId);
  if (XLSX_BUILTIN_DATE_FORMATS[id]) return true;
  if ((id >= 27 && id <= 36) || (id >= 50 && id <= 58)) return true;
  const cleaned = String(formatCode || "")
    .replace(/"[^"]*"/g, "")
    .replace(/\\./g, "")
    .replace(/_.|\*./g, "")
    .replace(/\[[^\]]*\]/g, (match) =>
      /^\[(?:h+|m+|s+)\]$/i.test(match) ? match : ""
    );
  if (!cleaned || /^general$/i.test(cleaned.trim())) return false;
  if (/^[#0,.?E+\-()\s]+$/i.test(cleaned)) return false;
  return /[ymdhs]/i.test(cleaned);
}

function parseXlsxStyles(zip) {
  const xml = zip.readText("xl/styles.xml");
  if (!xml) return [];
  const customFormats = new Map();
  const numFmts = xml.match(/<numFmts\b[^>]*>([\s\S]*?)<\/numFmts>/i);
  if (numFmts) {
    const pattern = /<numFmt\b([^>]*?)\/?>/gi;
    let match;
    while ((match = pattern.exec(numFmts[1])) !== null) {
      const attrs = parseAttributes(match[1]);
      const id = Number(attrs.numFmtId);
      if (Number.isInteger(id) && id >= 0 && attrs.formatCode) {
        customFormats.set(id, String(attrs.formatCode).slice(0, 500));
      }
    }
  }
  const styles = [];
  const cellXfs = xml.match(/<cellXfs\b[^>]*>([\s\S]*?)<\/cellXfs>/i);
  if (!cellXfs) return styles;
  const pattern = /<xf\b([^>]*?)(?:\/>|>[\s\S]*?<\/xf>)/gi;
  let match;
  while ((match = pattern.exec(cellXfs[1])) !== null) {
    const attrs = parseAttributes(match[1]);
    const formatId = Number(attrs.numFmtId || 0);
    const formatCode = customFormats.get(formatId) ||
      XLSX_BUILTIN_DATE_FORMATS[formatId] ||
      (formatId === 9 ? "0%" : formatId === 10 ? "0.00%" : "");
    styles.push({
      formatId,
      formatCode,
      date: xlsxFormatIsDate(formatId, formatCode),
      percent: formatId === 9 || formatId === 10 ||
        String(formatCode).includes("%")
    });
    if (styles.length > 5000) {
      throw officeError("OFFICE_TOO_LARGE", "Excel 样式数量超过安全上限");
    }
  }
  return styles;
}

function parseXlsxCellRef(value) {
  const match = String(value || "").trim().match(/^\$?([A-Za-z]{1,3})\$?(\d{1,7})$/);
  if (!match) return null;
  return {
    column: columnIndex(match[1]) + 1,
    row: Number(match[2])
  };
}

function formatExcelPercent(value, formatCode = "") {
  const numeric = Number(value);
  if (!Number.isFinite(numeric)) return String(value);
  const percent = numeric * 100;
  const decimalsMatch = String(formatCode).match(/\.([0#]+)/);
  if (decimalsMatch) {
    const decimals = Math.min(6, decimalsMatch[1].length);
    return `${percent.toFixed(decimals)}%`;
  }
  const rounded = Math.round(percent * 10_000) / 10_000;
  return `${Number.isInteger(rounded) ? rounded : rounded.toFixed(4).replace(/0+$/, "").replace(/\.$/, "")}%`;
}

function parseXlsxCellDisplay(attrs, body, sharedStrings, style, date1904) {
  const type = String(attrs.t || "").toLowerCase();
  const valueMatch = String(body || "").match(/<v\b[^>]*>([\s\S]*?)<\/v>/i);
  const formulaMatch = String(body || "").match(/<f\b[^>]*>([\s\S]*?)<\/f>/i);
  const rawValue = valueMatch ? decodeXmlEntities(valueMatch[1]) : "";
  const formula = formulaMatch
    ? sanitizeLayoutLabel(decodeXmlEntities(formulaMatch[1]), 500)
    : "";
  let display = "";
  let kind = "text";
  if (type === "inlinestr") {
    const inline = String(body || "").match(/<is\b[^>]*>([\s\S]*?)<\/is>/i);
    display = inline ? extractAllTextTags(inline[1]) : "";
  } else if (type === "s") {
    const index = Number(rawValue);
    display = Number.isInteger(index) &&
      index >= 0 &&
      index < sharedStrings.length
      ? sharedStrings[index]
      : "";
  } else if (type === "b") {
    display = rawValue === "1" ? "TRUE" : rawValue === "0" ? "FALSE" : rawValue;
    kind = "boolean";
  } else if (type === "e") {
    display = rawValue;
    kind = "error";
  } else if (type === "str" || type === "d") {
    display = rawValue;
  } else {
    const numeric = Number(rawValue);
    if (rawValue !== "" && Number.isFinite(numeric)) {
      if (style?.date) {
        display = formatLayoutExcelDate(numeric, style.formatCode, date1904);
      } else if (style?.percent) {
        display = formatExcelPercent(numeric, style.formatCode);
      } else {
        display = rawValue;
      }
      kind = "number";
    } else {
      display = rawValue;
    }
  }
  display = normalizeLayoutText(display).trim();
  if (!display && formula) display = `=${formula}`;
  return {
    display,
    formula: Boolean(formula),
    kind
  };
}

function parseXlsxSheetLayout(zip, sheet, sharedStrings, styles, budget, context, chartPaths = []) {
  const xml = zip.readText(sheet.path);
  const cells = new Map();
  const rowSet = new Set();
  let maxColumnSeen = 0;
  let maxRowSeen = 0;
  let formulaCount = 0;
  let cellCount = 0;
  let mergedCount = 0;
  if (xml) {
    const rowPattern = /<row\b([^>]*?)(?:\/>|>([\s\S]*?)<\/row>)/gi;
    let rowMatch;
    let fallbackRow = 0;
    let stop = false;
    while (!stop && (rowMatch = rowPattern.exec(xml)) !== null) {
      fallbackRow += 1;
      const rowAttrs = parseAttributes(rowMatch[1]);
      const parsedRow = Number(rowAttrs.r);
      const rowNumber = Number.isInteger(parsedRow) && parsedRow > 0
        ? parsedRow
        : fallbackRow;
      const rowBody = rowMatch[2] || "";
      const cellPattern = /<c\b([^>]*?)(?:\/>|>([\s\S]*?)<\/c>)/gi;
      let cellMatch;
      let fallbackColumn = 0;
      while ((cellMatch = cellPattern.exec(rowBody)) !== null) {
        fallbackColumn += 1;
        const attrs = parseAttributes(cellMatch[1]);
        const ref = parseXlsxCellRef(attrs.r);
        const column = ref?.column || fallbackColumn;
        const row = ref?.row || rowNumber;
        if (!Number.isInteger(column) || column < 1 ||
            !Number.isInteger(row) || row < 1) {
          continue;
        }
        if (column > budget.maxColumns) {
          markLayoutTruncated(budget, "工作表列数超过版式预览上限");
          continue;
        }
        const style = styles[Number(attrs.s)] || null;
        const parsed = parseXlsxCellDisplay(
          attrs,
          cellMatch[2] || "",
          sharedStrings,
          style,
          context.date1904
        );
        if (!parsed.display) continue;
        if (!rowSet.has(row) && rowSet.size >= budget.maxRows) {
          markLayoutTruncated(budget, "工作表行数超过版式预览上限");
          stop = true;
          break;
        }
        if (context.stats.cellCount >= budget.maxCells) {
          markLayoutTruncated(budget, "工作表单元格总数超过版式预览上限");
          stop = true;
          break;
        }
        const display = consumeLayoutText(budget, parsed.display, 2000);
        const key = `${row}:${column}`;
        cells.set(key, {
          row,
          column,
          display,
          formula: parsed.formula,
          kind: parsed.kind
        });
        rowSet.add(row);
        maxColumnSeen = Math.max(maxColumnSeen, column);
        maxRowSeen = Math.max(maxRowSeen, row);
        cellCount += 1;
        context.stats.cellCount += 1;
        if (parsed.formula) formulaCount += 1;
      }
    }
  }
  const mergeMap = new Map();
  const covered = new Set();
  if (xml) {
    const mergePattern = /<mergeCell\b([^>]*?)\/?>/gi;
    let mergeMatch;
    while ((mergeMatch = mergePattern.exec(xml)) !== null) {
      const attrs = parseAttributes(mergeMatch[1]);
      const [startRaw, endRaw] = String(attrs.ref || "").split(":");
      const start = parseXlsxCellRef(startRaw);
      const end = parseXlsxCellRef(endRaw || startRaw);
      if (!start || !end || end.row < start.row || end.column < start.column) {
        addLayoutWarning(budget, "已忽略无效的单元格合并范围");
        continue;
      }
      if (start.column > budget.maxColumns || end.column > budget.maxColumns) {
        markLayoutTruncated(budget, "工作表合并列范围超过版式预览上限");
        continue;
      }
      if (end.row - start.row + 1 > budget.maxRows) {
        markLayoutTruncated(budget, "工作表合并行范围超过版式预览上限");
        continue;
      }
      let overlap = false;
      if (covered.has(`${start.row}:${start.column}`)) {
        overlap = true;
      }
      for (let row = start.row; row <= end.row && !overlap; row += 1) {
        for (let column = start.column; column <= end.column; column += 1) {
          if (row === start.row && column === start.column) continue;
          if (covered.has(`${row}:${column}`)) {
            overlap = true;
            break;
          }
        }
      }
      if (overlap) {
        addLayoutWarning(budget, "已忽略重叠的单元格合并范围");
        continue;
      }
      const key = `${start.row}:${start.column}`;
      if (!cells.has(key)) {
        cells.set(key, {
          row: start.row,
          column: start.column,
          display: "",
          formula: false,
          kind: "empty"
        });
      }
      rowSet.add(start.row);
      maxColumnSeen = Math.max(maxColumnSeen, end.column);
      maxRowSeen = Math.max(maxRowSeen, end.row);
      mergeMap.set(key, {
        rowSpan: end.row - start.row + 1,
        colSpan: end.column - start.column + 1
      });
      for (let row = start.row; row <= end.row; row += 1) {
        for (let column = start.column; column <= end.column; column += 1) {
          if (row === start.row && column === start.column) continue;
          covered.add(`${row}:${column}`);
        }
      }
      mergedCount += 1;
      context.stats.mergedCount += 1;
    }
  }
  const title = sanitizeLayoutLabel(sheet.name, 120) || `Sheet ${context.sheetIndex + 1}`;
  if (!cells.size || !rowSet.size) {
    let emptyHtml = `<div class="od-sheet-empty">Empty sheet</div>`;
    if (chartPaths.length) {
      const chartHtml = renderOfficeCharts(zip, chartPaths, budget, context);
      if (chartHtml) emptyHtml += `${LAYOUT_PAGE_MARKER}${chartHtml}`;
    }
    return {
      id: `sheet-${context.sheetIndex + 1}`,
      type: "sheet",
      title,
      html: emptyHtml,
      rows: 0,
      columns: 0,
      cells: 0,
      formulas: 0,
      merged: 0
    };
  }
  const minRow = Math.min(...rowSet);
  const maxAllowedRow = minRow + budget.maxRows - 1;
  const renderMaxRow = Math.min(maxRowSeen, maxAllowedRow);
  if (maxRowSeen > renderMaxRow) {
    markLayoutTruncated(budget, "工作表行数超过版式预览上限");
  }
  const maxColumns = Math.min(maxColumnSeen, budget.maxColumns);
  if (maxColumnSeen > maxColumns) {
    markLayoutTruncated(budget, "工作表列数超过版式预览上限");
  }
  const safeCells = new Map();
  for (const [key, cell] of cells.entries()) {
    if (cell.row < minRow || cell.row > renderMaxRow ||
        cell.column < 1 || cell.column > maxColumns) {
      continue;
    }
    safeCells.set(key, cell);
  }
  const safeMerges = new Map();
  const safeCovered = new Set();
  for (const [key, merge] of mergeMap.entries()) {
    const [row, column] = key.split(":").map(Number);
    if (row < minRow || row > renderMaxRow ||
        column < 1 || column > maxColumns) {
      continue;
    }
    const rowSpan = Math.min(merge.rowSpan, renderMaxRow - row + 1);
    const colSpan = Math.min(merge.colSpan, maxColumns - column + 1);
    if (rowSpan < 1 || colSpan < 1) continue;
    if (rowSpan < merge.rowSpan || colSpan < merge.colSpan) {
      markLayoutTruncated(budget, "工作表合并范围超出展示区域，已裁剪");
    }
    safeMerges.set(key, { rowSpan, colSpan });
    for (let r = row; r < row + rowSpan; r += 1) {
      for (let c = column; c < column + colSpan; c += 1) {
        if (r === row && c === column) continue;
        safeCovered.add(`${r}:${c}`);
      }
    }
  }
  const collector = layoutCollector(budget);
  const headerCells = [];
  for (let column = 1; column <= maxColumns; column += 1) {
    headerCells.push(
      `<th scope="col" class="od-sheet-column-header">${layoutColumnName(column)}</th>`
    );
  }
  const pageRanges = [];
  let pageStart = minRow;
  while (pageStart <= renderMaxRow) {
    let pageEnd = Math.min(renderMaxRow, pageStart + LAYOUT_ROWS_PER_PAGE - 1);
    let expanded = true;
    while (expanded) {
      expanded = false;
      for (const [key, merge] of safeMerges.entries()) {
        const [mergeRow] = key.split(":").map(Number);
        const mergeEnd = Math.min(
          renderMaxRow,
          mergeRow + Number(merge.rowSpan || 1) - 1
        );
        if (mergeRow <= pageEnd && mergeEnd > pageEnd) {
          pageEnd = mergeEnd;
          expanded = true;
        }
      }
    }
    pageRanges.push([pageStart, pageEnd]);
    pageStart = pageEnd + 1;
  }
  if (!pageRanges.length) pageRanges.push([minRow, renderMaxRow]);
  let renderedRows = 0;
  let pageStopped = false;
  for (let pageIndex = 0; pageIndex < pageRanges.length && !pageStopped; pageIndex += 1) {
    if (budget.exhausted) break;
    if (pageIndex > 0 && !collector.add(LAYOUT_PAGE_MARKER)) break;
    const [pageStartRow, pageEndRow] = pageRanges[pageIndex];
    const tableOpened = collector.add(
      `<div class="od-sheet-table-wrap"><table class="od-sheet-table"><thead><tr><th class="od-sheet-corner" aria-hidden="true"></th>${headerCells.join("")}</tr></thead><tbody>`
    );
    if (!tableOpened) break;
    for (let row = pageStartRow; row <= pageEndRow; row += 1) {
      const cellsHtml = [];
      for (let column = 1; column <= maxColumns; column += 1) {
        const key = `${row}:${column}`;
        if (safeCovered.has(key)) continue;
        const cell = safeCells.get(key);
        const merge = safeMerges.get(key);
        const classes = ["od-sheet-cell"];
        if (!cell || !cell.display) classes.push("is-empty");
        if (cell?.kind === "number") classes.push("is-number");
        if (cell?.kind === "error") classes.push("is-error");
        if (cell?.kind === "boolean") classes.push("is-boolean");
        if (cell?.formula) classes.push("is-formula");
        const attrs = [
          merge?.colSpan > 1 ? ` colspan="${merge.colSpan}"` : "",
          merge?.rowSpan > 1 ? ` rowspan="${merge.rowSpan}"` : ""
        ].join("");
        cellsHtml.push(
          `<td class="${classes.join(" ")}"${attrs}>${cell?.display ? `${
            cell.formula
              ? '<span class="od-sheet-formula-flag" aria-hidden="true">ƒ</span>'
              : ""
          }${renderInlineLayoutText(cell.display)}` : ""}</td>`
        );
      }
      const rowHtml = `<tr><th scope="row" class="od-sheet-row-number">${row}</th>${cellsHtml.join("")}</tr>`;
      if (!collector.add(rowHtml)) {
        pageStopped = true;
        break;
      }
      renderedRows += 1;
    }
    collector.close("</tbody></table></div>");
  }
  const chartHtml = chartPaths.length
    ? renderOfficeCharts(zip, chartPaths, budget, context)
    : "";
  let html = collector.toString();
  if (chartHtml) {
    if (html.length + chartHtml.length + LAYOUT_PAGE_MARKER.length <= budget.maxHtmlBytes) {
      html += `${LAYOUT_PAGE_MARKER}${chartHtml}`;
    } else {
      markLayoutTruncated(budget, "图表内容超过版式预览大小上限");
    }
  }
  return {
    id: `sheet-${context.sheetIndex + 1}`,
    type: "sheet",
    title,
    html,
    rows: renderedRows,
    columns: maxColumns,
    cells: cellCount,
    formulas: formulaCount,
    merged: mergedCount
  };
}

function extractXlsxLayout(bytes, budget) {
  const zip = createZipReader(bytes);
  const allSheets = parseWorkbookSheets(zip);
  const sheets = allSheets.slice(0, budget.maxSections);
  if (allSheets.length > sheets.length) {
    markLayoutTruncated(budget, "工作表数量超过版式预览上限");
  }
  const sharedStrings = zip.has("xl/sharedStrings.xml")
    ? parseSharedStrings(zip.readText("xl/sharedStrings.xml"))
    : [];
  const styles = parseXlsxStyles(zip);
  const workbookXml = zip.readText("xl/workbook.xml") || "";
  const date1904 = /<workbookPr\b[^>]*\bdate1904\s*=\s*(?:"1"|"true"|'1'|'true')/i
    .test(workbookXml);
  const context = {
    stats: budget.stats,
    date1904,
    sheetIndex: 0,
    chartCache: new Map(),
    renderedChartPaths: new Set()
  };
  const sections = [];
  for (let index = 0; index < sheets.length && !budget.exhausted; index += 1) {
    if (index > 0 && context.stats.cellCount >= budget.maxCells) {
      markLayoutTruncated(budget, "工作表单元格总数超过版式预览上限");
      break;
    }
    context.sheetIndex = index;
    sections.push(
      parseXlsxSheetLayout(
        zip,
        sheets[index],
        sharedStrings,
        styles,
        budget,
        context,
        collectXlsxSheetChartPaths(zip, sheets[index].path)
      )
    );
  }
  const summary = {
    sectionCount: sections.length,
    sheetCount: sections.length,
    sheetNames: sections.map((section) => section.title),
    rowCount: sections.reduce((sum, section) => sum + section.rows, 0),
    cellCount: budgetsSafeSum(sections, "cells"),
    formulaCount: budgetsSafeSum(sections, "formulas"),
    mergedCount: budgetsSafeSum(sections, "merged")
  };
  return { sections, summary };
}

function budgetsSafeSum(sections, field) {
  return sections.reduce((sum, section) => sum + (Number(section[field]) || 0), 0);
}

function parsePptxRelationships(xml) {
  const relationships = new Map();
  const pattern = /<Relationship\b([^>]*?)\/?>/gi;
  let match;
  while ((match = pattern.exec(String(xml || ""))) !== null) {
    const attrs = parseAttributes(match[1]);
    if (attrs.Id && attrs.Target) {
      relationships.set(String(attrs.Id), String(attrs.Target));
    }
  }
  return relationships;
}

function resolvePptxRelationshipTarget(zip, target, baseDirectory = "ppt") {
  const raw = String(target || "").trim().replace(/\\/g, "/");
  if (!raw || /^[a-z][a-z0-9+.-]*:/i.test(raw) || raw.includes("\u0000")) {
    return "";
  }
  let normalized;
  if (raw.startsWith("/")) {
    normalized = path.posix.normalize(raw.replace(/^\/+/, ""));
  } else {
    normalized = path.posix.normalize(
      path.posix.join(baseDirectory, raw)
    );
  }
  if (!normalized ||
      normalized.startsWith("../") ||
      normalized.split("/").includes("..") ||
      (!normalized.startsWith("ppt/") && !normalized.startsWith("xl/") &&
        !normalized.startsWith("word/"))) {
    return "";
  }
  return normalized;
}

function parseOfficeRelationships(xml) {
  const relationships = new Map();
  const pattern = /<Relationship\b([^>]*?)\/?>/gi;
  let match;
  while ((match = pattern.exec(String(xml || ""))) !== null) {
    const attrs = parseAttributes(match[1]);
    if (attrs.Id && attrs.Target) {
      relationships.set(String(attrs.Id), {
        id: String(attrs.Id),
        target: String(attrs.Target),
        type: String(attrs.Type || "")
      });
    }
  }
  return relationships;
}

function relationshipIsChart(relationship) {
  if (!relationship) return false;
  return /\/chart$/i.test(relationship.type) ||
    /(?:^|\/)charts\/chart[^/]*\.xml$/i.test(relationship.target);
}

function relationshipIsDrawing(relationship) {
  if (!relationship) return false;
  return /\/drawing$/i.test(relationship.type) ||
    /(?:^|\/)drawings\/[^/]+\.xml$/i.test(relationship.target);
}

function collectXlsxSheetChartPaths(zip, sheetPath) {
  const sheetDirectory = path.posix.dirname(sheetPath);
  const relsPath = path.posix.join(
    sheetDirectory,
    "_rels",
    `${path.posix.basename(sheetPath)}.rels`
  );
  const relationships = parseOfficeRelationships(zip.readText(relsPath));
  const chartPaths = [];
  const seen = new Set();
  const pushChart = (candidate) => {
    if (candidate && zip.has(candidate) && !seen.has(candidate)) {
      seen.add(candidate);
      chartPaths.push(candidate);
    }
  };
  for (const relationship of relationships.values()) {
    const resolved = resolvePptxRelationshipTarget(
      zip,
      relationship.target,
      sheetDirectory
    );
    if (!resolved) continue;
    if (relationshipIsChart(relationship)) {
      pushChart(resolved);
      continue;
    }
    if (!relationshipIsDrawing(relationship) ||
        !resolved.startsWith("xl/drawings/") ||
        !zip.has(resolved)) {
      continue;
    }
    const drawingDirectory = path.posix.dirname(resolved);
    const drawingRelsPath = path.posix.join(
      drawingDirectory,
      "_rels",
      `${path.posix.basename(resolved)}.rels`
    );
    const drawingRelationships = parseOfficeRelationships(
      zip.readText(drawingRelsPath)
    );
    for (const drawingRelationship of drawingRelationships.values()) {
      if (!relationshipIsChart(drawingRelationship)) continue;
      const chartPath = resolvePptxRelationshipTarget(
        zip,
        drawingRelationship.target,
        drawingDirectory
      );
      if (chartPath && chartPath.startsWith("xl/charts/")) {
        pushChart(chartPath);
      }
    }
  }
  return chartPaths;
}

function collectPptxSlideChartPaths(zip, slidePath) {
  const slideDirectory = path.posix.dirname(slidePath);
  const relsPath = path.posix.join(
    slideDirectory,
    "_rels",
    `${path.posix.basename(slidePath)}.rels`
  );
  const relationships = parseOfficeRelationships(zip.readText(relsPath));
  const byRelationId = new Map();
  for (const relationship of relationships.values()) {
    if (!relationshipIsChart(relationship)) continue;
    const chartPath = resolvePptxRelationshipTarget(
      zip,
      relationship.target,
      slideDirectory
    );
    if (chartPath && chartPath.startsWith("ppt/charts/") && zip.has(chartPath)) {
      byRelationId.set(relationship.id, chartPath);
    }
  }
  return byRelationId;
}

function collectDocxDocumentChartPaths(zip) {
  const documentXml = zip.readText("word/document.xml") || "";
  const relationships = parseOfficeRelationships(
    zip.readText("word/_rels/document.xml.rels")
  );
  const chartPaths = [];
  const seen = new Set();
  const pattern = /<(?:[A-Za-z_][\w.-]*:)?chart\b([^>]*?)\/?>/gi;
  let match;
  while ((match = pattern.exec(documentXml)) !== null) {
    const attrs = parseAttributes(match[1]);
    const relationId = attrs["r:id"] || attrs.id || "";
    const relationship = relationships.get(relationId);
    if (!relationship) continue;
    const chartPath = resolvePptxRelationshipTarget(
      zip,
      relationship.target,
      "word"
    );
    if (!chartPath ||
        !chartPath.startsWith("word/charts/") ||
        !zip.has(chartPath) ||
        seen.has(chartPath)) {
      continue;
    }
    seen.add(chartPath);
    chartPaths.push(chartPath);
  }
  return chartPaths;
}

function chartElementBody(xml, localName) {
  const tag = String(localName || "").replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const pattern = new RegExp(
    `<(?:[A-Za-z_][\\w.-]*:)?${tag}\\b[^>]*>([\\s\\S]*?)<\\/(?:[A-Za-z_][\\w.-]*:)?${tag}>`,
    "i"
  );
  const match = pattern.exec(String(xml || ""));
  return match ? match[1] : "";
}

function chartFirstValue(xml) {
  const match = chartElementBody(xml, "v");
  return match
    ? decodeXmlEntities(match.replace(/<[^>]*>/g, "")).trim()
    : "";
}

function chartPointValues(xml) {
  const values = [];
  const pattern = /<(?:[A-Za-z_][\w.-]*:)?pt\b[^>]*>([\s\S]*?)<\/(?:[A-Za-z_][\w.-]*:)?pt>/gi;
  let match;
  while ((match = pattern.exec(String(xml || ""))) !== null && values.length < 240) {
    const value = chartFirstValue(match[1]);
    if (value !== "") values.push(value);
  }
  if (!values.length) {
    const direct = chartFirstValue(xml);
    if (direct !== "") values.push(direct);
  }
  return values;
}

function chartTextContents(xml) {
  const parts = [];
  const pattern = /<(?:[A-Za-z_][\w.-]*:)?t\b[^>]*>([\s\S]*?)<\/(?:[A-Za-z_][\w.-]*:)?t>/gi;
  let match;
  while ((match = pattern.exec(String(xml || ""))) !== null) {
    parts.push(decodeXmlEntities(match[1].replace(/<[^>]*>/g, "")));
  }
  return parts.join("");
}

const CHART_KIND_BY_ELEMENT = Object.freeze({
  barChart: "bar",
  bar3DChart: "bar",
  lineChart: "line",
  line3DChart: "line",
  areaChart: "area",
  area3DChart: "area",
  pieChart: "pie",
  pie3DChart: "pie",
  doughnutChart: "doughnut",
  scatterChart: "scatter",
  bubbleChart: "scatter"
});

function parseNativeChartXml(xml, budget) {
  if (budget.chartParseCount >= LAYOUT_CHART_LIMIT) {
    addLayoutWarning(budget, "原生图表数量超过安全上限，其余图表已跳过");
    return null;
  }
  budget.chartParseCount += 1;
  const source = String(xml || "");
  if (!source || source.length > 1_000_000) {
    addLayoutWarning(budget, "图表数据过大或为空，已跳过");
    return null;
  }
  const typePattern = /<(?:[A-Za-z_][\w.-]*:)?(barChart|bar3DChart|lineChart|line3DChart|areaChart|area3DChart|pieChart|pie3DChart|doughnutChart|scatterChart|bubbleChart)\b[^>]*>([\s\S]*?)<\/(?:[A-Za-z_][\w.-]*:)?\1>/i;
  const typeMatch = typePattern.exec(source);
  if (!typeMatch) return null;
  const kind = CHART_KIND_BY_ELEMENT[typeMatch[1]] || "bar";
  const chartBody = typeMatch[2];
  const titleBlock = chartElementBody(source, "title");
  const title = sanitizeLayoutLabel(chartTextContents(titleBlock), 120) || "Chart";
  const series = [];
  const seriesPattern = /<(?:[A-Za-z_][\w.-]*:)?ser\b[^>]*>([\s\S]*?)<\/(?:[A-Za-z_][\w.-]*:)?ser>/gi;
  let seriesMatch;
  let truncated = false;
  while ((seriesMatch = seriesPattern.exec(chartBody)) !== null) {
    if (series.length >= LAYOUT_CHART_SERIES_LIMIT) {
      truncated = true;
      break;
    }
    const seriesBody = seriesMatch[1];
    const txBlock = chartElementBody(seriesBody, "tx");
    const seriesName = sanitizeLayoutLabel(
      chartFirstValue(txBlock) || chartTextContents(txBlock),
      80
    ) || `Series ${series.length + 1}`;
    const categoryBlock = kind === "scatter"
      ? chartElementBody(seriesBody, "xVal")
      : chartElementBody(seriesBody, "cat");
    const valueBlock = kind === "scatter"
      ? chartElementBody(seriesBody, "yVal")
      : (chartElementBody(seriesBody, "val") ||
        chartElementBody(seriesBody, "yVal"));
    const rawCategories = chartPointValues(categoryBlock);
    const rawValues = chartPointValues(valueBlock);
    const points = [];
    let pointsTruncated = false;
    for (let index = 0; index < rawValues.length; index += 1) {
      if (points.length >= LAYOUT_CHART_POINT_LIMIT) {
        pointsTruncated = true;
        break;
      }
      const value = Number(rawValues[index]);
      if (!Number.isFinite(value)) continue;
      const rawLabel = rawCategories[index] !== undefined
        ? rawCategories[index]
        : String(index + 1);
      const label = sanitizeLayoutLabel(rawLabel, 60) || String(points.length + 1);
      points.push({ label, value });
    }
    if (!points.length) continue;
    if (pointsTruncated) truncated = true;
    series.push({ name: seriesName, points });
  }
  if (!series.length) return null;
  if (truncated) {
    addLayoutWarning(budget, "图表系列或数据点超过预览上限，已截断");
  }
  return { title, kind, series, truncated };
}

function loadOfficeChart(zip, chartPath, budget, context) {
  if (!context.chartCache) context.chartCache = new Map();
  if (context.chartCache.has(chartPath)) return context.chartCache.get(chartPath);
  let chart = null;
  try {
    if (zip.has(chartPath)) {
      chart = parseNativeChartXml(zip.readText(chartPath), budget);
      if (!chart) {
        addLayoutWarning(budget, "图表缺少可解析的数据，已保留占位");
      }
    }
  } catch {
    addLayoutWarning(budget, "图表数据损坏，已跳过");
    chart = null;
  }
  context.chartCache.set(chartPath, chart);
  return chart;
}

function renderNativeChartHtml(chart, budget) {
  if (!chart || !Array.isArray(chart.series)) return "";
  const title = consumeLayoutText(
    budget,
    sanitizeLayoutLabel(chart.title || "Chart", 120),
    140
  ).trim() || "Chart";
  const series = [];
  for (let seriesIndex = 0; seriesIndex < Math.min(chart.series.length, LAYOUT_CHART_SERIES_LIMIT); seriesIndex += 1) {
    const source = chart.series[seriesIndex];
    const name = consumeLayoutText(
      budget,
      sanitizeLayoutLabel(source.name || `Series ${seriesIndex + 1}`, 80),
      90
    ).trim() || `Series ${seriesIndex + 1}`;
    const points = [];
    for (const point of Array.isArray(source.points) ? source.points : []) {
      if (points.length >= LAYOUT_CHART_POINT_LIMIT) break;
      const value = Number(point.value);
      if (!Number.isFinite(value)) continue;
      const label = consumeLayoutText(
        budget,
        sanitizeLayoutLabel(point.label || String(points.length + 1), 60),
        70
      ).trim() || String(points.length + 1);
      points.push({ label, value });
    }
    if (points.length) {
      series.push({
        name,
        points,
        color: LAYOUT_CHART_COLORS[seriesIndex % LAYOUT_CHART_COLORS.length]
      });
    }
  }
  if (!series.length || budget.exhausted) return "";
  const kind = ["bar", "line", "area", "pie", "doughnut", "scatter"].includes(chart.kind)
    ? chart.kind
    : "bar";
  const safeNumber = (value) => {
    const number = Number(value);
    if (!Number.isFinite(number)) return "0";
    const rounded = Math.round(number * 10) / 10;
    return String(rounded);
  };
  const escape = escapeLayoutHtml;
  const pointCount = series.reduce((sum, item) => sum + item.points.length, 0);
  const width = 480;
  const height = 240;
  const plotLeft = 46;
  const plotRight = 14;
  const plotTop = 24;
  const plotBottom = 44;
  const plotWidth = width - plotLeft - plotRight;
  const plotHeight = height - plotTop - plotBottom;
  const yBottom = plotTop + plotHeight;
  const svgParts = [];
  let legendItems = [];
  let dataHeaders = ["Category"];
  let dataRows = [];

  if (kind === "pie" || kind === "doughnut") {
    const first = series[0];
    const positive = first.points
      .map((point) => ({ ...point, value: Math.max(0, point.value) }))
      .filter((point) => point.value > 0);
    if (positive.length > 12) {
      const head = positive.slice(0, 11);
      const rest = positive.slice(11);
      const restTotal = rest.reduce((sum, point) => sum + point.value, 0);
      if (restTotal > 0) {
        head.push({ label: "Other", value: restTotal });
      }
      positive.length = 0;
      positive.push(...head);
    }
    const total = positive.reduce((sum, point) => sum + point.value, 0);
    const centerX = width / 2;
    const centerY = 116;
    const radius = 78;
    svgParts.push(`<circle cx="${centerX}" cy="${centerY}" r="${radius}" fill="#0a1a2b" stroke="rgba(148,163,184,0.22)" />`);
    if (total > 0) {
      let angle = -Math.PI / 2;
      positive.forEach((point, index) => {
        const fraction = point.value / total;
        const color = LAYOUT_CHART_COLORS[index % LAYOUT_CHART_COLORS.length];
        const endAngle = angle + fraction * Math.PI * 2;
        if (fraction >= 0.9999) {
          svgParts.push(`<circle cx="${centerX}" cy="${centerY}" r="${radius}" fill="${color}"><title>${escape(point.label)}: ${escape(safeNumber(point.value))}</title></circle>`);
        } else {
          const x1 = centerX + radius * Math.cos(angle);
          const y1 = centerY + radius * Math.sin(angle);
          const x2 = centerX + radius * Math.cos(endAngle);
          const y2 = centerY + radius * Math.sin(endAngle);
          const largeArc = endAngle - angle > Math.PI ? 1 : 0;
          svgParts.push(`<path d="M ${safeNumber(centerX)} ${safeNumber(centerY)} L ${safeNumber(x1)} ${safeNumber(y1)} A ${radius} ${radius} 0 ${largeArc} 1 ${safeNumber(x2)} ${safeNumber(y2)} Z" fill="${color}" stroke="#071423" stroke-width="1"><title>${escape(point.label)}: ${escape(safeNumber(point.value))}</title></path>`);
        }
        angle = endAngle;
      });
    } else {
      svgParts.push(`<text x="${centerX}" y="${centerY}" text-anchor="middle" fill="#8aa4b7" font-size="11">No positive numeric data</text>`);
    }
    if (kind === "doughnut") {
      svgParts.push(`<circle cx="${centerX}" cy="${centerY}" r="38" fill="#071423" />`);
    }
    legendItems = positive.map((point, index) => ({
      label: point.label,
      color: LAYOUT_CHART_COLORS[index % LAYOUT_CHART_COLORS.length]
    }));
    dataHeaders = ["Slice", "Value"];
    dataRows = positive.map((point) => [point.label, safeNumber(point.value)]);
  } else {
    const maxPoints = Math.max(...series.map((item) => item.points.length));
    if (!maxPoints) return "";
    const allValues = [];
    for (const item of series) {
      for (const point of item.points) allValues.push(point.value);
    }
    let yMin = Math.min(...allValues);
    let yMax = Math.max(...allValues);
    if (kind !== "scatter") {
      yMin = Math.min(0, yMin);
      yMax = Math.max(0, yMax);
    }
    if (yMin === yMax) {
      if (yMax === 0) yMax = 1;
      else {
        const span = Math.abs(yMax) * 0.15 || 1;
        yMin -= span;
        yMax += span;
      }
    }
    const span = yMax - yMin;
    const scaleY = (value) =>
      plotTop + plotHeight * ((yMax - value) / (yMax - yMin || 1));
    for (let step = 0; step <= 3; step += 1) {
      const value = yMin + (span * step) / 3;
      const y = plotTop + (plotHeight * (3 - step)) / 3;
      svgParts.push(`<line x1="${plotLeft}" y1="${safeNumber(y)}" x2="${width - plotRight}" y2="${safeNumber(y)}" stroke="rgba(148,163,184,0.16)" stroke-width="1" />`);
      svgParts.push(`<text x="${plotLeft - 7}" y="${safeNumber(y + 3)}" text-anchor="end" fill="#7994a8" font-size="8">${escape(safeNumber(value))}</text>`);
    }
    svgParts.push(`<line x1="${plotLeft}" y1="${plotTop}" x2="${plotLeft}" y2="${yBottom}" stroke="rgba(148,163,184,0.34)" stroke-width="1" />`);
    svgParts.push(`<line x1="${plotLeft}" y1="${yBottom}" x2="${width - plotRight}" y2="${yBottom}" stroke="rgba(148,163,184,0.34)" stroke-width="1" />`);
    const scatterUsesNumericX = kind === "scatter" &&
      series.every((item) => item.points.every((point) => Number.isFinite(Number(point.label))));
    let xMin = 0;
    let xMax = Math.max(1, maxPoints - 1);
    if (scatterUsesNumericX) {
      const xValues = series.flatMap((item) =>
        item.points.map((point) => Number(point.label))
      );
      xMin = Math.min(...xValues);
      xMax = Math.max(...xValues);
      if (xMin === xMax) {
        xMin -= 0.5;
        xMax += 0.5;
      }
    }
    const scaleXAt = (index) =>
      plotLeft + (maxPoints <= 1
        ? plotWidth / 2
        : plotWidth * (index / (maxPoints - 1)));
    const scaleXValue = (value) =>
      plotLeft + plotWidth * ((Number(value) - xMin) / (xMax - xMin || 1));
    if (kind === "bar") {
      const groupWidth = plotWidth / maxPoints;
      const barWidth = Math.max(2, (groupWidth * 0.78) / series.length);
      const zeroY = scaleY(0);
      series.forEach((item, seriesIndex) => {
        item.points.forEach((point, pointIndex) => {
          const groupStart = plotLeft + groupWidth * pointIndex +
            (groupWidth - barWidth * series.length) / 2;
          const x = groupStart + barWidth * seriesIndex;
          const valueY = scaleY(point.value);
          const y = Math.min(valueY, zeroY);
          const heightValue = Math.max(1, Math.abs(valueY - zeroY));
          svgParts.push(`<rect x="${safeNumber(x)}" y="${safeNumber(y)}" width="${safeNumber(Math.max(1, barWidth - 1))}" height="${safeNumber(heightValue)}" rx="1.5" fill="${item.color}"><title>${escape(point.label)} · ${escape(item.name)}: ${escape(safeNumber(point.value))}</title></rect>`);
        });
      });
    } else {
      series.forEach((item) => {
        const coords = item.points.map((point, index) => {
          const x = kind === "scatter"
            ? (scatterUsesNumericX ? scaleXValue(point.label) : scaleXAt(index))
            : scaleXAt(index);
          return [x, scaleY(point.value), point];
        });
        if (kind === "area" && coords.length > 1) {
          const baseline = scaleY(0);
          const areaPath = [
            `M ${safeNumber(coords[0][0])} ${safeNumber(baseline)}`,
            ...coords.map(([x, y]) => `L ${safeNumber(x)} ${safeNumber(y)}`),
            `L ${safeNumber(coords[coords.length - 1][0])} ${safeNumber(baseline)} Z`
          ].join(" ");
          svgParts.push(`<path d="${areaPath}" fill="${item.color}" fill-opacity="0.14" />`);
        }
        if (kind === "line" || kind === "area") {
          if (coords.length > 1) {
            const path = coords
              .map(([x, y], index) =>
                `${index === 0 ? "M" : "L"} ${safeNumber(x)} ${safeNumber(y)}`
              )
              .join(" ");
            svgParts.push(`<path d="${path}" fill="none" stroke="${item.color}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" />`);
          }
        }
        if (kind === "scatter" || coords.length <= 24) {
          coords.forEach(([x, y, point]) => {
            svgParts.push(`<circle cx="${safeNumber(x)}" cy="${safeNumber(y)}" r="${kind === "scatter" ? 3 : 2.4}" fill="${item.color}"><title>${escape(point.label)} · ${escape(item.name)}: ${escape(safeNumber(point.value))}</title></circle>`);
          });
        }
      });
    }
    const categorySource = series.reduce((best, item) =>
      item.points.length > best.points.length ? item : best
    , series[0]);
    const labelStep = Math.max(1, Math.ceil(maxPoints / 8));
    for (let index = 0; index < maxPoints; index += labelStep) {
      const label = categorySource.points[index]?.label ||
        String(index + 1);
      const display = label.length > 12 ? `${label.slice(0, 11)}…` : label;
      const x = kind === "bar"
        ? plotLeft + (plotWidth / maxPoints) * (index + 0.5)
        : (kind === "scatter" && scatterUsesNumericX && categorySource.points[index]
            ? scaleXValue(categorySource.points[index].label)
            : scaleXAt(index));
      svgParts.push(`<text x="${safeNumber(x)}" y="${height - 18}" text-anchor="middle" fill="#7994a8" font-size="8">${escape(display)}</text>`);
    }
    legendItems = series.map((item) => ({ label: item.name, color: item.color }));
    dataHeaders = ["Category", ...series.map((item) => item.name)];
    for (let index = 0; index < maxPoints; index += 1) {
      const label = categorySource.points[index]?.label || String(index + 1);
      const row = [label];
      for (const item of series) {
        const value = item.points[index]?.value;
        row.push(value === undefined ? "—" : safeNumber(value));
      }
      dataRows.push(row);
    }
  }
  const legend = legendItems.map((item) =>
    `<span class="od-layout-chart-legend-item"><i style="background:${item.color}"></i>${escape(item.label)}</span>`
  ).join("");
  const tableHead = dataHeaders.map((header) =>
    `<th scope="col">${escape(header)}</th>`
  ).join("");
  const tableBody = dataRows.map((row) =>
    `<tr>${row.map((cell, index) =>
      index === 0
        ? `<th scope="row">${escape(cell)}</th>`
        : `<td>${escape(cell)}</td>`
    ).join("")}</tr>`
  ).join("");
  return `<figure class="od-layout-chart" data-chart-kind="${escape(kind)}">
    <figcaption class="od-layout-chart-title">${escape(title)}</figcaption>
    <div class="od-layout-chart-meta">${escape(kind)} · ${escape(String(series.length))} series · ${escape(String(pointCount))} points</div>
    <div class="od-layout-chart-canvas">
      <svg viewBox="0 0 ${width} ${height}" role="img" aria-label="${escape(title)}">
        <title>${escape(title)}</title>
        ${svgParts.join("")}
      </svg>
    </div>
    <div class="od-layout-chart-legend">${legend}</div>
    <details class="od-layout-chart-data">
      <summary>Data table</summary>
      <div class="od-layout-chart-table-wrap">
        <table>
          <thead><tr>${tableHead}</tr></thead>
          <tbody>${tableBody}</tbody>
        </table>
      </div>
    </details>
  </figure>`;
}

function renderOfficeCharts(zip, chartPaths, budget, context) {
  if (!context.chartCache) context.chartCache = new Map();
  if (!context.renderedChartPaths) context.renderedChartPaths = new Set();
  const rendered = [];
  for (const chartPath of Array.isArray(chartPaths) ? chartPaths : []) {
    if (!chartPath || context.renderedChartPaths.has(chartPath)) continue;
    const chart = loadOfficeChart(zip, chartPath, budget, context);
    if (!chart) continue;
    context.renderedChartPaths.add(chartPath);
    const html = renderNativeChartHtml(chart, budget);
    if (!html) continue;
    budget.stats.chartCount += 1;
    rendered.push(html);
  }
  return rendered.length
    ? `<div class="od-layout-charts">${rendered.join("")}</div>`
    : "";
}

function parsePptxSlidePaths(zip, budget) {
  const ordered = [];
  const seen = new Set();
  const presentation = zip.readText("ppt/presentation.xml");
  const relationships = parsePptxRelationships(
    zip.readText("ppt/_rels/presentation.xml.rels")
  );
  if (presentation) {
    const pattern = /<(?:[A-Za-z_][\w.-]*:)?sldId\b([^>]*?)\/?>/gi;
    let match;
    while ((match = pattern.exec(presentation)) !== null) {
      const attrs = parseAttributes(match[1]);
      const relationId = attrs["r:id"] || attrs.id || "";
      const target = relationships.get(relationId);
      if (!target) continue;
      const resolved = resolvePptxRelationshipTarget(zip, target, "ppt");
      if (resolved && zip.has(resolved) && !seen.has(resolved)) {
        seen.add(resolved);
        ordered.push({
          name: resolved,
          number: Number(resolved.match(/slide(\d+)\.xml$/i)?.[1] || ordered.length + 1)
        });
      }
    }
  }
  if (!ordered.length) {
    for (const name of zip.entries()) {
      const match = name.match(/^ppt\/slides\/slide(\d+)\.xml$/i);
      if (!match || seen.has(name)) continue;
      seen.add(name);
      ordered.push({ name, number: Number(match[1]) });
    }
    ordered.sort((left, right) => left.number - right.number ||
      left.name.localeCompare(right.name));
  }
  const limited = ordered.slice(0, budget.maxSections);
  if (ordered.length > limited.length) {
    markLayoutTruncated(budget, "幻灯片数量超过版式预览上限");
  }
  return limited;
}

function pptxAlignmentClass(value) {
  const normalized = String(value || "").toLowerCase();
  if (normalized === "ctr") return "od-align-center";
  if (normalized === "r") return "od-align-right";
  if (normalized === "just" || normalized === "dist") {
    return "od-align-justify";
  }
  if (normalized === "l") return "od-align-left";
  return "";
}

function parsePptxParagraphProperties(tokens, start, end) {
  let level = 0;
  let align = "";
  let ordered = false;
  let bullet = false;
  const pPr = tokens[start + 1];
  if (pPr?.type === "start" && pPr.local === "pPr") {
    level = layoutNumber(xmlTokenAttr(pPr, "lvl", "a:lvl"), 0, 8, 0);
    align = xmlTokenAttr(pPr, "algn", "a:algn");
    const pPrEnd = findTokenEnd(tokens, start + 1);
    for (let cursor = start + 2; cursor < pPrEnd; cursor += 1) {
      const child = tokens[cursor];
      if (child.type !== "start") continue;
      if (child.local === "buAutoNum") ordered = true;
      if (child.local === "buChar" || child.local === "buBlip") bullet = true;
      if (child.local === "buAutoNum") bullet = true;
      if (child.local === "buNone") {
        bullet = false;
        ordered = false;
      }
    }
  }
  if (level > 0 && !ordered && !bullet) bullet = true;
  return { level, align, ordered, bullet };
}

function parsePptxRunProperties(tokens, start, end) {
  const props = {
    bold: false,
    italic: false,
    underline: false,
    strike: false,
    vertical: ""
  };
  const rPr = tokens[start + 1];
  if (rPr?.type === "start" && rPr.local === "rPr") {
    const boldValue = xmlTokenAttr(rPr, "b", "a:b").toLowerCase();
    const italicValue = xmlTokenAttr(rPr, "i", "a:i").toLowerCase();
    const underlineValue = xmlTokenAttr(rPr, "u", "a:u").toLowerCase();
    const strikeValue = xmlTokenAttr(rPr, "strike", "a:strike").toLowerCase();
    const baseline = Number(xmlTokenAttr(rPr, "baseline", "a:baseline"));
    props.bold = boldValue === "1" || boldValue === "true";
    props.italic = italicValue === "1" || italicValue === "true";
    props.underline = Boolean(underlineValue) && underlineValue !== "none";
    props.strike = Boolean(strikeValue) && strikeValue !== "nostrike";
    if (Number.isFinite(baseline) && baseline > 0) props.vertical = "superscript";
    else if (Number.isFinite(baseline) && baseline < 0) props.vertical = "subscript";
  }
  return props;
}

function parsePptxTextRun(tokens, start, end) {
  const props = parsePptxRunProperties(tokens, start, end);
  let text = "";
  for (let index = start + 1; index < end; index += 1) {
    const token = tokens[index];
    if (token.type !== "start") continue;
    if (token.local === "t") {
      text += readSimpleElementText(tokens, index);
      index = findTokenEnd(tokens, index);
    } else if (token.local === "br") {
      text += "\n";
    }
  }
  return text
    ? [{
        text,
        ...props
      }]
    : [];
}

function collectPptxParagraphRuns(tokens, start, end) {
  const runs = [];
  let index = start + 1;
  while (index < end) {
    const token = tokens[index];
    if (token.type !== "start") {
      index += 1;
      continue;
    }
    if (token.local === "r" || token.local === "fld") {
      const runEnd = findTokenEnd(tokens, index);
      runs.push(...parsePptxTextRun(tokens, index, runEnd));
      index = runEnd + 1;
      continue;
    }
    if (token.local === "br") {
      runs.push({
        text: "\n",
        bold: false,
        italic: false,
        underline: false,
        strike: false,
        vertical: ""
      });
      index += 1;
      continue;
    }
    if (token.local === "pPr" || token.local === "endParaRPr") {
      index = findTokenEnd(tokens, index) + 1;
      continue;
    }
    index += 1;
  }
  return runs;
}

function parsePptxParagraph(tokens, start, end) {
  const properties = parsePptxParagraphProperties(tokens, start, end);
  const runs = collectPptxParagraphRuns(tokens, start, end);
  return {
    runs,
    level: properties.level,
    ordered: properties.ordered,
    bullet: properties.bullet,
    alignClass: pptxAlignmentClass(properties.align),
    plainText: layoutPlainRuns(runs).trim()
  };
}

function findFirstPptxToken(tokens, start, end, locals, names = null) {
  for (let index = start + 1; index < end; index += 1) {
    const token = tokens[index];
    if (token.type !== "start") continue;
    if (locals.includes(token.local) &&
        (!names || names.some((name) => token.name.startsWith(name)))) {
      return index;
    }
  }
  return -1;
}

function parsePptxParagraphs(tokens, bodyStart, bodyEnd, budget, limit = 250) {
  const paragraphs = [];
  let index = bodyStart + 1;
  while (index < bodyEnd && !budget.exhausted) {
    const token = tokens[index];
    if (token.type === "start" && token.local === "p") {
      if (paragraphs.length >= limit) {
        markLayoutTruncated(budget, "幻灯片段落数量超过版式预览上限");
        break;
      }
      const paragraphEnd = findTokenEnd(tokens, index);
      paragraphs.push(parsePptxParagraph(tokens, index, paragraphEnd));
      budget.stats.paragraphCount += 1;
      index = paragraphEnd + 1;
      continue;
    }
    index += 1;
  }
  return paragraphs;
}

function renderPptxInlineRuns(runs, budget) {
  let html = "";
  for (const run of runs) {
    const text = consumeLayoutText(budget, run.text, 12_000);
    if (!text) continue;
    let piece = renderInlineLayoutText(text);
    if (run.vertical === "superscript") piece = `<sup>${piece}</sup>`;
    if (run.vertical === "subscript") piece = `<sub>${piece}</sub>`;
    if (run.strike) piece = `<s>${piece}</s>`;
    if (run.underline) piece = `<u>${piece}</u>`;
    if (run.italic) piece = `<em>${piece}</em>`;
    if (run.bold) piece = `<strong>${piece}</strong>`;
    html += piece;
  }
  return html;
}

function renderPptxParagraphs(paragraphs, budget, options = {}) {
  const collector = layoutCollector(budget);
  const kind = options.kind || "body";
  const counters = {};
  let titleRendered = false;
  for (const paragraph of paragraphs) {
    if (budget.exhausted) break;
    const inline = renderPptxInlineRuns(paragraph.runs, budget);
    const isList = (kind === "body" || kind === "table") &&
      (paragraph.bullet || paragraph.ordered);
    let html;
    if (kind === "title" && !titleRendered && inline) {
      html = `<h2 class="od-slide-title${paragraph.alignClass ? ` ${paragraph.alignClass}` : ""}">${inline}</h2>`;
      titleRendered = true;
    } else if (kind === "subtitle") {
      html = `<p class="od-slide-subtitle${paragraph.alignClass ? ` ${paragraph.alignClass}` : ""}">${inline || "&nbsp;"}</p>`;
    } else if (isList) {
      const level = Math.min(paragraph.level, 6);
      let marker = "•";
      if (paragraph.ordered) {
        counters[level] = (counters[level] || 0) + 1;
        for (const key of Object.keys(counters)) {
          if (Number(key) > level) delete counters[key];
        }
        marker = `${counters[level]}.`;
      }
      html = `<div class="od-slide-list-item od-slide-list-level-${level}" role="listitem"><span class="od-slide-list-marker">${escapeLayoutHtml(marker)}</span><span class="od-slide-list-text">${inline || "&nbsp;"}</span></div>`;
    } else {
      html = `<p class="od-slide-paragraph${paragraph.alignClass ? ` ${paragraph.alignClass}` : ""}${inline ? "" : " is-empty"}">${inline || "<br>"}</p>`;
    }
    if (!collector.add(html)) break;
    if (paragraph.bullet || paragraph.ordered) budget.stats.listCount += 1;
  }
  return collector.toString();
}

function parsePptxTable(tokens, start, end, budget) {
  const rows = [];
  let rowCount = 0;
  let index = start + 1;
  while (index < end && !budget.exhausted) {
    const token = tokens[index];
    if (token.type !== "start" || token.local !== "tr") {
      index += 1;
      continue;
    }
    if (rowCount >= budget.maxRows) {
      markLayoutTruncated(budget, "幻灯片表格行数超过版式预览上限");
      break;
    }
    const rowEnd = findTokenEnd(tokens, index);
    const cells = [];
    let cursor = index + 1;
    let columnCount = 0;
    while (cursor < rowEnd && !budget.exhausted) {
      const cellToken = tokens[cursor];
      if (cellToken.type !== "start" || cellToken.local !== "tc") {
        cursor += 1;
        continue;
      }
      const cellEnd = findTokenEnd(tokens, cursor);
      const gridSpan = layoutNumber(
        xmlTokenAttr(cellToken, "gridSpan", "a:gridSpan"),
        1,
        budget.maxColumns,
        1
      );
      const rowSpan = layoutNumber(
        xmlTokenAttr(cellToken, "rowSpan", "a:rowSpan"),
        1,
        budget.maxRows,
        1
      );
      const horizontalMerge = xmlTokenAttr(cellToken, "hMerge", "a:hMerge");
      const verticalMerge = xmlTokenAttr(cellToken, "vMerge", "a:vMerge");
      if (horizontalMerge === "1" || horizontalMerge === "true" ||
          verticalMerge === "1" || verticalMerge === "true") {
        cursor = cellEnd + 1;
        continue;
      }
      if (columnCount + gridSpan > budget.maxColumns) {
        markLayoutTruncated(budget, "幻灯片表格列数超过版式预览上限");
        break;
      }
      if (budget.stats.cellCount >= budget.maxCells) {
        markLayoutTruncated(budget, "幻灯片表格单元格总数超过版式预览上限");
        break;
      }
      const body = findFirstPptxToken(tokens, cursor, cellEnd, ["txBody"]);
      let html = "";
      if (body >= 0) {
        const paragraphs = parsePptxParagraphs(
          tokens,
          body,
          findTokenEnd(tokens, body),
          budget,
          100
        );
        html = renderPptxParagraphs(paragraphs, budget, { kind: "table" });
      }
      cells.push({
        rowSpan,
        colSpan: gridSpan,
        html: html || "&nbsp;"
      });
      columnCount += gridSpan;
      budget.stats.cellCount += 1;
      cursor = cellEnd + 1;
    }
    if (cells.length) {
      rows.push(cells);
      rowCount += 1;
      budget.stats.rowCount += 1;
    }
    index = rowEnd + 1;
  }
  if (!rows.length) return "";
  budget.stats.tableCount += 1;
  return `<div class="od-slide-table-wrap"><table class="od-slide-table"><tbody>${rows.map((cells) =>
    `<tr>${cells.map((cell) => {
      const attrs = [
        cell.colSpan > 1 ? ` colspan="${cell.colSpan}"` : "",
        cell.rowSpan > 1 ? ` rowspan="${cell.rowSpan}"` : ""
      ].join("");
      return `<td${attrs}>${cell.html}</td>`;
    }).join("")}</tr>`
  ).join("")}</tbody></table></div>`;
}

function parsePptxShape(tokens, start, end, budget, context, depth = 0) {
  const txBody = findFirstPptxToken(tokens, start, end, ["txBody"]);
  let placeholderType = "";
  let shapeName = "";
  for (let index = start + 1; index < end; index += 1) {
    const token = tokens[index];
    if (token.type !== "start") continue;
    if (!placeholderType && token.local === "ph") {
      placeholderType = xmlTokenAttr(token, "type", "p:type");
    }
    if (!shapeName && token.local === "cNvPr") {
      shapeName = xmlTokenAttr(token, "name", "p:name");
    }
  }
  if (txBody < 0) return null;
  const paragraphs = parsePptxParagraphs(
    tokens,
    txBody,
    findTokenEnd(tokens, txBody),
    budget,
    250
  );
  if (!paragraphs.some((paragraph) => paragraph.plainText)) return null;
  let kind = "body";
  if (placeholderType === "title" || placeholderType === "ctrTitle" ||
      /\btitle\b/i.test(shapeName)) {
    kind = "title";
  } else if (placeholderType === "subTitle" || /\bsubtitle\b/i.test(shapeName)) {
    kind = "subtitle";
  }
  const html = renderPptxParagraphs(paragraphs, budget, { kind });
  context.shapeCount += 1;
  budget.stats.shapeCount += 1;
  if (kind === "title") budget.stats.headingCount += 1;
  const text = paragraphs.map((paragraph) => paragraph.plainText).filter(Boolean).join(" ");
  return {
    type: "shape",
    kind,
    text,
    html: `<div class="od-slide-shape is-${kind}">${html}</div>`
  };
}

function parsePptxGraphicFrame(tokens, start, end, budget, context, depth = 0) {
  const tableStart = findFirstPptxToken(tokens, start, end, ["tbl"]);
  if (tableStart >= 0) {
    const tableHtml = parsePptxTable(
      tokens,
      tableStart,
      findTokenEnd(tokens, tableStart),
      budget
    );
    if (tableHtml) {
      context.shapeCount += 1;
      budget.stats.shapeCount += 1;
      return {
        type: "shape",
        kind: "table",
        text: "",
        html: `<div class="od-slide-shape is-table">${tableHtml}</div>`
      };
    }
  }
  let placeholder = "graphic";
  let counter = "";
  let chartRelationId = "";
  let isChart = false;
  for (let index = start + 1; index < end; index += 1) {
    const token = tokens[index];
    if (token.type !== "start") continue;
    if (token.local === "chart" || token.name.startsWith("c:")) {
      if (token.local === "chart") {
        placeholder = "chart";
        counter = "chartCount";
        isChart = true;
        chartRelationId = xmlTokenAttr(token, "r:id", "id");
        break;
      }
    }
    if (token.local === "relIds" && token.name.startsWith("dgm:")) {
      placeholder = "diagram";
      break;
    }
  }
  if (isChart && chartRelationId && context?.chartByRelId) {
    const chartPath = context.chartByRelId.get(chartRelationId);
    if (chartPath && !context.renderedChartPaths?.has(chartPath)) {
      const chart = loadOfficeChart(
        context.zip,
        chartPath,
        budget,
        context
      );
      if (chart) {
        context.renderedChartPaths.add(chartPath);
        const chartHtml = renderNativeChartHtml(chart, budget);
        if (chartHtml) {
          context.shapeCount += 1;
          budget.stats.shapeCount += 1;
          budget.stats.chartCount += 1;
          return {
            type: "shape",
            kind: "chart",
            text: chart.title || "",
            html: `<div class="od-slide-shape is-chart is-native">${chartHtml}</div>`
          };
        }
      }
    }
  }
  context.shapeCount += 1;
  budget.stats.shapeCount += 1;
  if (counter === "chartCount") budget.stats.chartCount += 1;
  return {
    type: "shape",
    kind: placeholder,
    text: "",
    html: `<div class="od-slide-shape is-${placeholder}"><div class="od-slide-placeholder">[${placeholder}]</div></div>`
  };
}

function parsePptxMedia(tokens, start, end, budget, context) {
  context.shapeCount += 1;
  budget.stats.shapeCount += 1;
  budget.stats.mediaCount += 1;
  return {
    type: "shape",
    kind: "media",
    text: "",
    html: `<div class="od-slide-shape is-media"><div class="od-slide-placeholder">[image]</div></div>`
  };
}

function parsePptxShapeTree(tokens, start, end, budget, context, depth = 0) {
  const blocks = [];
  if (depth > 6) {
    markLayoutTruncated(budget, "幻灯片组合形状超过安全嵌套深度");
    return blocks;
  }
  let index = start + 1;
  while (index < end && !budget.exhausted) {
    const token = tokens[index];
    if (token.type !== "start") {
      index += 1;
      continue;
    }
    if (["sp", "pic", "graphicFrame", "grpSp"].includes(token.local)) {
      if (context.shapeCount >= budget.maxShapesPerSlide) {
        markLayoutTruncated(budget, "单张幻灯片形状数量超过版式预览上限");
        break;
      }
      const elementEnd = findTokenEnd(tokens, index);
      let block = null;
      if (token.local === "sp") {
        block = parsePptxShape(tokens, index, elementEnd, budget, context, depth);
      } else if (token.local === "pic") {
        block = parsePptxMedia(tokens, index, elementEnd, budget, context);
      } else if (token.local === "graphicFrame") {
        block = parsePptxGraphicFrame(
          tokens,
          index,
          elementEnd,
          budget,
          context,
          depth
        );
      } else if (token.local === "grpSp") {
        block = {
          type: "group",
          children: parsePptxShapeTree(
            tokens,
            index,
            elementEnd,
            budget,
            context,
            depth + 1
          )
        };
      }
      if (block?.type === "group" && block.children.length) {
        blocks.push({
          type: "shape",
          kind: "group",
          text: "",
          children: block.children,
          html: `<div class="od-slide-group">${block.children.map((child) => child.html || "").join("")}</div>`
        });
      } else if (block?.html) {
        blocks.push(block);
      }
      index = elementEnd + 1;
      continue;
    }
    if (token.local === "AlternateContent") {
      index = findTokenEnd(tokens, index) + 1;
      continue;
    }
    if (["nvGrpSpPr", "grpSpPr", "extLst"].includes(token.local)) {
      index = findTokenEnd(tokens, index) + 1;
      continue;
    }
    index += 1;
  }
  return blocks;
}

function extractPptxLayout(bytes, budget) {
  const zip = createZipReader(bytes);
  const slides = parsePptxSlidePaths(zip, budget);
  if (!slides.length) {
    throw officeError("OFFICE_INVALID", "PowerPoint 文档缺少幻灯片");
  }
  const sections = [];
  const chartCache = new Map();
  const renderedChartPaths = new Set();
  for (let index = 0; index < slides.length && !budget.exhausted; index += 1) {
    const slide = slides[index];
    const xml = zip.readText(slide.name);
    let blocks = [];
    if (xml) {
      const tokens = tokenizeXml(xml);
      let treeStart = -1;
      let treeEnd = -1;
      for (let cursor = 0; cursor < tokens.length; cursor += 1) {
        if (tokens[cursor].type === "start" &&
            tokens[cursor].local === "spTree") {
          treeStart = cursor;
          treeEnd = findTokenEnd(tokens, cursor);
          break;
        }
      }
      if (treeStart >= 0) {
        const context = {
          shapeCount: 0,
          chartByRelId: collectPptxSlideChartPaths(zip, slide.name),
          chartCache,
          renderedChartPaths,
          zip
        };
        blocks = parsePptxShapeTree(
          tokens,
          treeStart,
          treeEnd,
          budget,
          context
        );
      }
    }
    const selectedBlocks = [];
    let contentBytes = 0;
    for (const block of blocks) {
      const blockHtml = String(block.html || "");
      if (contentBytes + blockHtml.length + 96 > budget.maxHtmlBytes) {
        markLayoutTruncated(budget, "幻灯片 HTML 内容超过安全大小上限");
        break;
      }
      selectedBlocks.push(block);
      contentBytes += blockHtml.length;
    }
    const findTitleBlock = (items) => {
      for (const item of items) {
        if (item.kind === "title" && item.text) return item;
        if (Array.isArray(item.children)) {
          const nested = findTitleBlock(item.children);
          if (nested) return nested;
        }
      }
      return null;
    };
    const titleBlock = findTitleBlock(selectedBlocks);
    const title = sanitizeLayoutLabel(
      titleBlock?.text || `Slide ${slide.number}`,
      120
    );
    const html = selectedBlocks.length
      ? `<div class="od-slide-content">${selectedBlocks.map((block) => block.html || "").join("")}</div>`
      : `<div class="od-slide-empty">Empty slide</div>`;
    sections.push({
      id: `slide-${index + 1}`,
      type: "slide",
      title,
      slideNumber: slide.number,
      html
    });
  }
  return {
    sections,
    summary: {
      sectionCount: sections.length,
      slideCount: sections.length,
      shapeCount: budget.stats.shapeCount,
      paragraphCount: budget.stats.paragraphCount,
      listCount: budget.stats.listCount,
      headingCount: budget.stats.headingCount,
      tableCount: budget.stats.tableCount,
      rowCount: budget.stats.rowCount,
      cellCount: budget.stats.cellCount,
      mediaCount: budget.stats.mediaCount,
      chartCount: budget.stats.chartCount
    }
  };
}

function extractOfficeLayout(bytes, extensionInput, options = {}) {
  const extension = String(extensionInput || "").trim().toLowerCase();
  const normalized = extension.startsWith(".") ? extension : `.${extension}`;
  if (![".docx", ".xlsx", ".xlsm", ".pptx", ".pptm"].includes(normalized)) {
    throw officeError(
      "OFFICE_UNSUPPORTED",
      "仅支持 DOCX/XLSX/XLSM/PPTX/PPTM 版式预览"
    );
  }
  const budget = createLayoutBudget(options);
  let result;
  let kind;
  if (normalized === ".docx") {
    kind = "docx";
    result = extractDocxLayout(bytes, budget);
  } else if (normalized === ".xlsx" || normalized === ".xlsm") {
    kind = "xlsx";
    result = extractXlsxLayout(bytes, budget);
  } else {
    kind = "pptx";
    result = extractPptxLayout(bytes, budget);
  }
  const sections = [];
  let htmlBytes = 0;
  for (const section of result.sections) {
    const html = String(section.html || "");
    if (sections.length && htmlBytes + html.length > budget.maxHtmlBytes) {
      markLayoutTruncated(budget, "版式预览 HTML 总量超过安全上限");
      break;
    }
    if (!sections.length && html.length > budget.maxHtmlBytes) {
      markLayoutTruncated(budget, "版式预览 HTML 总量超过安全上限");
    }
    const pages = splitLayoutHtmlPages(html);
    sections.push({
      ...section,
      html,
      pages,
      pageCount: pages.length
    });
    htmlBytes += html.length;
  }
  const pageCount = sections.reduce(
    (sum, section) => sum + Number(section.pageCount || 0),
    0
  );
  return {
    ok: true,
    version: 1,
    kind,
    sections,
    summary: {
      ...result.summary,
      sectionCount: sections.length,
      pageCount,
      htmlBytes,
      textChars: budget.textChars,
      chartCount: budget.stats.chartCount
    },
    warnings: [...budget.warnings],
    truncated: Boolean(budget.truncated)
  };
}

function extractOfficeText(bytes, extensionInput) {
  const extension = String(extensionInput || "").trim().toLowerCase();
  const normalized = extension.startsWith(".") ? extension : `.${extension}`;
  if (normalized === ".xlsx" || normalized === ".xlsm") {
    return extractXlsx(bytes);
  }
  if (normalized === ".pptx" || normalized === ".pptm") {
    return extractPptx(bytes);
  }
  throw officeError(
    "OFFICE_UNSUPPORTED",
    "仅支持 XLSX/XLSM/PPTX/PPTM 文本预览"
  );
}

module.exports = {
  MAX_INPUT_BYTES,
  MAX_UNCOMPRESSED_BYTES,
  MAX_ENTRIES,
  MAX_TEXT_CHARS,
  LAYOUT_HARD_LIMITS,
  extractOfficeLayout,
  extractOfficeText,
  createZipReader,
  parseSharedStrings,
  parseWorkbookSheets,
  parseSheetText,
  extractPptx
};
