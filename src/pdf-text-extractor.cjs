"use strict";

const zlib = require("node:zlib");
const { createAppError } = require("./shared/errors.cjs");

const DEFAULT_MAX_INPUT_BYTES = 16 * 1_048_576;
const DEFAULT_MAX_STREAM_BYTES = 8 * 1_048_576;
const DEFAULT_MAX_TOTAL_DECOMPRESSED_BYTES = 32 * 1_048_576;
const DEFAULT_MAX_OBJECTS = 20_000;
const DEFAULT_MAX_PAGES = 5_000;
const DEFAULT_MAX_TEXT_CHARS = 2_000_000;
const DEFAULT_MAX_CMAP_ENTRIES = 100_000;
const PDF_HEADER_SCAN_BYTES = 1_024;

const PDF_WHITESPACE = new Set([0, 9, 10, 12, 13, 32]);
const PDF_DELIMITERS = new Set([40, 41, 60, 62, 91, 93, 123, 125, 47, 37]);

function pdfError(code, message, details = {}) {
  return createAppError(code, message, details);
}

function normalizeLimit(value, fallback, min = 1) {
  const number = Number(value);
  if (!Number.isFinite(number)) return fallback;
  return Math.max(min, Math.floor(number));
}

function isWhitespaceByte(byte) {
  return PDF_WHITESPACE.has(byte);
}

function isDelimiterByte(byte) {
  return PDF_DELIMITERS.has(byte);
}

function skipWhitespaceAndComments(text, start = 0) {
  let index = start;
  const length = text.length;
  while (index < length) {
    const code = text.charCodeAt(index);
    if (isWhitespaceByte(code)) {
      index += 1;
      continue;
    }
    if (code === 37) {
      while (index < length) {
        const next = text.charCodeAt(index);
        if (next === 10 || next === 13) break;
        index += 1;
      }
      continue;
    }
    break;
  }
  return index;
}

function readPdfLiteralRaw(text, start) {
  if (text.charCodeAt(start) !== 40) return null;
  let depth = 1;
  let index = start + 1;
  while (index < text.length) {
    const code = text.charCodeAt(index);
    if (code === 92) {
      index += 2;
      continue;
    }
    if (code === 40) depth += 1;
    else if (code === 41) {
      depth -= 1;
      if (depth === 0) {
        return { inner: text.slice(start + 1, index), next: index + 1 };
      }
    }
    index += 1;
  }
  return null;
}

function readBalancedAngleRaw(text, start) {
  if (!text.startsWith("<<", start)) return null;
  let depth = 1;
  let index = start + 2;
  while (index < text.length) {
    const code = text.charCodeAt(index);
    if (code === 37) {
      while (index < text.length && ![10, 13].includes(text.charCodeAt(index))) {
        index += 1;
      }
      continue;
    }
    if (code === 40) {
      const literal = readPdfLiteralRaw(text, index);
      if (!literal) return null;
      index = literal.next;
      continue;
    }
    if (code === 60 && text.charCodeAt(index + 1) === 60) {
      depth += 1;
      index += 2;
      continue;
    }
    if (code === 62 && text.charCodeAt(index + 1) === 62) {
      depth -= 1;
      index += 2;
      if (depth === 0) {
        return { inner: text.slice(start + 2, index - 2), next: index };
      }
      continue;
    }
    if (code === 60) {
      const hexEnd = text.indexOf(">", index + 1);
      if (hexEnd < 0) return null;
      index = hexEnd + 1;
      continue;
    }
    index += 1;
  }
  return null;
}

function readBalancedBracketRaw(text, start) {
  if (text.charCodeAt(start) !== 91) return null;
  let depth = 1;
  let index = start + 1;
  while (index < text.length) {
    const code = text.charCodeAt(index);
    if (code === 37) {
      while (index < text.length && ![10, 13].includes(text.charCodeAt(index))) {
        index += 1;
      }
      continue;
    }
    if (code === 40) {
      const literal = readPdfLiteralRaw(text, index);
      if (!literal) return null;
      index = literal.next;
      continue;
    }
    if (code === 60 && text.charCodeAt(index + 1) === 60) {
      const dictionary = readBalancedAngleRaw(text, index);
      if (!dictionary) return null;
      index = dictionary.next;
      continue;
    }
    if (code === 91) depth += 1;
    else if (code === 93) {
      depth -= 1;
      if (depth === 0) {
        return { inner: text.slice(start + 1, index), next: index + 1 };
      }
    }
    index += 1;
  }
  return null;
}

function decodePdfName(rawName) {
  return String(rawName || "").replace(/#([0-9A-Fa-f]{2})/g, (_match, hex) =>
    String.fromCharCode(Number.parseInt(hex, 16))
  );
}

function readNameToken(text, start) {
  let index = start + 1;
  let raw = "";
  while (index < text.length) {
    const code = text.charCodeAt(index);
    if (isWhitespaceByte(code) || isDelimiterByte(code)) break;
    raw += text[index];
    index += 1;
  }
  return { value: decodePdfName(raw), next: index };
}

function parseDictionaryValue(text, start) {
  let index = skipWhitespaceAndComments(text, start);
  if (index >= text.length) return { kind: "null", value: null, next: index };
  const code = text.charCodeAt(index);
  if (code === 60 && text.charCodeAt(index + 1) === 60) {
    const dictionary = readBalancedAngleRaw(text, index);
    if (!dictionary) return { kind: "invalid", value: null, next: text.length };
    return {
      kind: "dict",
      value: dictionary.inner,
      raw: text.slice(index, dictionary.next),
      next: dictionary.next
    };
  }
  if (code === 91) {
    const array = readBalancedBracketRaw(text, index);
    if (!array) return { kind: "invalid", value: null, next: text.length };
    return {
      kind: "array",
      value: array.inner,
      raw: text.slice(index, array.next),
      next: array.next
    };
  }
  if (code === 40) {
    const literal = readPdfLiteralRaw(text, index);
    if (!literal) return { kind: "invalid", value: null, next: text.length };
    return {
      kind: "string",
      value: decodePdfLiteralString(literal.inner),
      raw: text.slice(index, literal.next),
      next: literal.next
    };
  }
  if (code === 60) {
    const hexEnd = text.indexOf(">", index + 1);
    if (hexEnd < 0) return { kind: "invalid", value: null, next: text.length };
    const raw = text.slice(index + 1, hexEnd);
    return {
      kind: "string",
      value: decodeHexString(raw),
      raw: text.slice(index, hexEnd + 1),
      next: hexEnd + 1
    };
  }
  if (code === 47) {
    const name = readNameToken(text, index);
    return {
      kind: "name",
      value: name.value,
      raw: text.slice(index, name.next),
      next: name.next
    };
  }

  let end = index;
  while (end < text.length) {
    const nextCode = text.charCodeAt(end);
    if (isWhitespaceByte(nextCode) || isDelimiterByte(nextCode)) break;
    end += 1;
  }
  let token = text.slice(index, end);
  if (/^[+-]?(?:\d+\.?\d*|\.\d+)$/.test(token)) {
    const firstNumber = token;
    let refCursor = skipWhitespaceAndComments(text, end);
    let numberEnd = refCursor;
    while (numberEnd < text.length) {
      const nextCode = text.charCodeAt(numberEnd);
      if (isWhitespaceByte(nextCode) || isDelimiterByte(nextCode)) break;
      numberEnd += 1;
    }
    const secondNumber = text.slice(refCursor, numberEnd);
    if (/^\d+$/.test(firstNumber) && /^\d+$/.test(secondNumber)) {
      let keywordCursor = skipWhitespaceAndComments(text, numberEnd);
      if (text.charCodeAt(keywordCursor) === 82 &&
          (keywordCursor + 1 >= text.length ||
           isWhitespaceByte(text.charCodeAt(keywordCursor + 1)) ||
           isDelimiterByte(text.charCodeAt(keywordCursor + 1)))) {
        return {
          kind: "ref",
          number: Number(firstNumber),
          generation: Number(secondNumber),
          raw: text.slice(index, keywordCursor + 1),
          next: keywordCursor + 1
        };
      }
    }
    return {
      kind: "number",
      value: Number(token),
      raw: token,
      next: end
    };
  }
  if (token === "<<" || token === ">>") {
    return { kind: "literal", value: token, raw: token, next: end };
  }
  return { kind: "literal", value: token, raw: token, next: end };
}

function parseDictionary(dictText) {
  let text = String(dictText || "");
  const start = text.indexOf("<<");
  if (start >= 0) {
    const balanced = readBalancedAngleRaw(text, start);
    if (balanced) text = balanced.inner;
  }
  const entries = new Map();
  let index = 0;
  while (index < text.length) {
    index = skipWhitespaceAndComments(text, index);
    if (index >= text.length) break;
    if (text.charCodeAt(index) !== 47) {
      index += 1;
      continue;
    }
    const key = readNameToken(text, index);
    const value = parseDictionaryValue(text, key.next);
    if (!entries.has(key.value)) entries.set(key.value, value);
    index = value.next > key.next ? value.next : key.next;
  }
  return entries;
}

function parseRefsFromArray(arrayText) {
  const refs = [];
  const pattern = /(\d+)\s+(\d+)\s+R\b/g;
  let match;
  while ((match = pattern.exec(String(arrayText || ""))) !== null) {
    refs.push({ number: Number(match[1]), generation: Number(match[2]) });
  }
  return refs;
}

function parseNameListFromArray(arrayText) {
  const names = [];
  const pattern = /\/([A-Za-z0-9_.+#-]+)/g;
  let match;
  while ((match = pattern.exec(String(arrayText || ""))) !== null) {
    names.push(decodePdfName(match[1]));
  }
  return names;
}

function normalizeHexInput(value) {
  return String(value || "").replace(/\s+/g, "").replace(/[^0-9A-Fa-f]/g, "");
}

function decodeHexBytes(value) {
  let hex = normalizeHexInput(value);
  if (hex.length % 2 === 1) hex += "0";
  if (!hex) return Buffer.alloc(0);
  return Buffer.from(hex, "hex");
}

function hexKey(bytes) {
  return Buffer.from(bytes).toString("hex");
}

function decodePdfLiteralBytes(inner) {
  const bytes = [];
  const text = String(inner || "");
  for (let index = 0; index < text.length; index += 1) {
    const code = text.charCodeAt(index) & 255;
    if (code !== 92) {
      bytes.push(code);
      continue;
    }
    index += 1;
    if (index >= text.length) break;
    const escaped = text.charCodeAt(index);
    if (escaped === 110) bytes.push(10);
    else if (escaped === 114) bytes.push(13);
    else if (escaped === 116) bytes.push(9);
    else if (escaped === 98) bytes.push(8);
    else if (escaped === 102) bytes.push(12);
    else if (escaped === 40 || escaped === 41 || escaped === 92) bytes.push(escaped);
    else if (escaped === 13) {
      if (text.charCodeAt(index + 1) === 10) index += 1;
    } else if (escaped === 10) {
      // Line continuation.
    } else if (escaped >= 48 && escaped <= 55) {
      let octal = String.fromCharCode(escaped);
      for (let count = 0; count < 2; count += 1) {
        const next = text.charCodeAt(index + 1);
        if (next < 48 || next > 55) break;
        octal += text[index + 1];
        index += 1;
      }
      bytes.push(Number.parseInt(octal, 8) & 255);
    } else {
      bytes.push(escaped & 255);
    }
  }
  return Buffer.from(bytes);
}

function decodePdfLiteralString(inner) {
  return decodeBytesToPdfText(decodePdfLiteralBytes(inner));
}

function decodeHexString(hex) {
  return decodeBytesToPdfText(decodeHexBytes(hex));
}

function decodePdfDocEncoding(bytes) {
  if (!bytes.length) return "";
  if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    try {
      return new TextDecoder("utf-16be").decode(bytes.subarray(2));
    } catch {
      return "";
    }
  }
  if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
    try {
      return new TextDecoder("utf-8", { fatal: false }).decode(bytes.subarray(3));
    } catch {}
  }
  let asciiOnly = true;
  for (const byte of bytes) {
    if (byte >= 0x80) {
      asciiOnly = false;
      break;
    }
  }
  if (!asciiOnly) {
    try {
      return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    } catch {}
  }
  try {
    return new TextDecoder("windows-1252", { fatal: false }).decode(bytes);
  } catch {
    return bytes.toString("latin1");
  }
}

function decodeBytesToPdfText(bytes) {
  return decodePdfDocEncoding(Buffer.from(bytes || []));
}

function sanitizeExtractedText(value) {
  return String(value || "")
    .replace(/\u0000/g, "")
    .replace(/\r\n?/g, "\n");
}

function incrementUtf16Units(units, amount) {
  const result = units.slice();
  let carry = amount;
  for (let index = result.length - 1; index >= 0 && carry > 0; index -= 1) {
    const next = result[index] + carry;
    result[index] = next & 0xffff;
    carry = Math.floor(next / 0x10000);
  }
  return result;
}

function decodeDestinationHex(hex) {
  const bytes = decodeHexBytes(hex);
  if (!bytes.length) return "";
  if (bytes.length % 2 === 0) {
    const units = [];
    for (let offset = 0; offset < bytes.length; offset += 2) {
      units.push(bytes.readUInt16BE(offset));
    }
    if (units.length && units[0] === 0xfeff) units.shift();
    return String.fromCharCode(...units);
  }
  return decodePdfDocEncoding(bytes);
}

function parseToUnicodeCMap(input, options = {}) {
  const text = String(input || "");
  const mapping = new Map();
  const codespaces = [];
  const maxEntries = normalizeLimit(options.maxEntries, DEFAULT_MAX_CMAP_ENTRIES);

  const codeSpacePattern = /begincodespacerange([\s\S]*?)endcodespacerange/g;
  let codeSpaceMatch;
  while ((codeSpaceMatch = codeSpacePattern.exec(text)) !== null) {
    const pairPattern = /<([0-9A-Fa-f\s]+)>\s*<([0-9A-Fa-f\s]+)>/g;
    let pair;
    while ((pair = pairPattern.exec(codeSpaceMatch[1])) !== null) {
      const low = decodeHexBytes(pair[1]);
      const high = decodeHexBytes(pair[2]);
      if (!low.length || low.length !== high.length) continue;
      codespaces.push({
        length: low.length,
        low: low.readUIntBE(0, low.length),
        high: high.readUIntBE(0, high.length)
      });
    }
  }

  const charPattern = /beginbfchar([\s\S]*?)endbfchar/g;
  let charBlock;
  while ((charBlock = charPattern.exec(text)) !== null) {
    const pairPattern = /<([0-9A-Fa-f\s]+)>\s*<([0-9A-Fa-f\s]+)>/g;
    let pair;
    while ((pair = pairPattern.exec(charBlock[1])) !== null) {
      if (mapping.size >= maxEntries) break;
      const source = decodeHexBytes(pair[1]);
      if (!source.length) continue;
      mapping.set(hexKey(source), decodeDestinationHex(pair[2]));
    }
  }

  const rangePattern = /beginbfrange([\s\S]*?)endbfrange/g;
  let rangeBlock;
  while ((rangeBlock = rangePattern.exec(text)) !== null) {
    const entryPattern = /<([0-9A-Fa-f\s]+)>\s*<([0-9A-Fa-f\s]+)>\s*(?:<([0-9A-Fa-f\s]+)>|\[([^\]]*)\])/g;
    let entry;
    while ((entry = entryPattern.exec(rangeBlock[1])) !== null) {
      const startBytes = decodeHexBytes(entry[1]);
      const endBytes = decodeHexBytes(entry[2]);
      if (!startBytes.length || startBytes.length !== endBytes.length) continue;
      const start = startBytes.readUIntBE(0, startBytes.length);
      const end = endBytes.readUIntBE(0, endBytes.length);
      if (end < start) continue;
      const count = Math.min(end - start + 1, Math.max(0, maxEntries - mapping.size));
      if (count <= 0) continue;
      if (entry[3] !== undefined) {
        const destinationBytes = decodeHexBytes(entry[3]);
        const units = [];
        for (let offset = 0; offset + 1 < destinationBytes.length; offset += 2) {
          units.push(destinationBytes.readUInt16BE(offset));
        }
        if (!units.length) units.push(0);
        for (let offset = 0; offset < count; offset += 1) {
          const keyBytes = Buffer.alloc(startBytes.length);
          keyBytes.writeUIntBE(start + offset, 0, startBytes.length);
          mapping.set(
            hexKey(keyBytes),
            String.fromCharCode(...incrementUtf16Units(units, offset))
          );
        }
      } else if (entry[4] !== undefined) {
        const destinations = [...entry[4].matchAll(/<([0-9A-Fa-f\s]+)>/g)];
        for (let offset = 0; offset < count && offset < destinations.length; offset += 1) {
          const keyBytes = Buffer.alloc(startBytes.length);
          keyBytes.writeUIntBE(start + offset, 0, startBytes.length);
          mapping.set(hexKey(keyBytes), decodeDestinationHex(destinations[offset][1]));
        }
      }
    }
  }

  return { mapping, codespaces };
}

function matchCodeSpace(codespaces, bytes, position) {
  if (!codespaces.length) return 0;
  for (const space of codespaces) {
    if (position + space.length > bytes.length) continue;
    const value = bytes.readUIntBE(position, space.length);
    if (value >= space.low && value <= space.high) return space.length;
  }
  return 0;
}

function decodeTextString(bytes, font = null) {
  const buffer = Buffer.isBuffer(bytes) ? bytes : Buffer.from(bytes || []);
  if (!buffer.length) return "";
  if (buffer.length >= 2 && buffer[0] === 0xfe && buffer[1] === 0xff) {
    return sanitizeExtractedText(decodePdfDocEncoding(buffer));
  }
  if (font?.toUnicode?.mapping?.size) {
    let output = "";
    let position = 0;
    let fallbackLength = font.identity ? 2 : 1;
    while (position < buffer.length) {
      let matched = false;
      for (let length = 1; length <= 4 && position + length <= buffer.length; length += 1) {
        const key = hexKey(buffer.subarray(position, position + length));
        if (font.toUnicode.mapping.has(key)) {
          output += font.toUnicode.mapping.get(key);
          position += length;
          matched = true;
          break;
        }
      }
      if (matched) continue;
      const codeLength = matchCodeSpace(font.toUnicode.codespaces, buffer, position) ||
        Math.min(fallbackLength, buffer.length - position);
      const raw = buffer.subarray(position, position + Math.max(1, codeLength));
      if (raw.length === 1 && raw[0] >= 32) {
        output += String.fromCharCode(raw[0]);
      }
      position += Math.max(1, codeLength);
    }
    return sanitizeExtractedText(output);
  }
  if (font?.identity && buffer.length % 2 === 0) {
    const units = [];
    for (let offset = 0; offset < buffer.length; offset += 2) {
      units.push(buffer.readUInt16BE(offset));
    }
    return sanitizeExtractedText(String.fromCharCode(...units));
  }
  return sanitizeExtractedText(decodePdfDocEncoding(buffer));
}

function decodeAsciiHex(value) {
  let hex = "";
  for (const char of String(value || "")) {
    if (char === ">") break;
    if (/\s/.test(char)) continue;
    if (!/[0-9A-Fa-f]/.test(char)) {
      throw pdfError("KNOWLEDGE_PDF_INVALID", "PDF ASCIIHex 流包含非法字符");
    }
    hex += char;
  }
  if (hex.length % 2 === 1) hex += "0";
  return Buffer.from(hex, "hex");
}

function decodeAscii85(value) {
  let text = String(value || "").replace(/\s+/g, "");
  if (text.startsWith("<~")) text = text.slice(2);
  const end = text.indexOf("~>");
  if (end >= 0) text = text.slice(0, end);
  const output = [];
  let group = [];
  const flush = (count) => {
    let number = 0;
    for (let index = 0; index < 5; index += 1) {
      number = number * 85 + (group[index] ?? 84);
    }
    const bytes = [
      (number >>> 24) & 255,
      (number >>> 16) & 255,
      (number >>> 8) & 255,
      number & 255
    ];
    output.push(...bytes.slice(0, count - 1));
  };
  for (const char of text) {
    if (char === "z" && group.length === 0) {
      output.push(0, 0, 0, 0);
      continue;
    }
    const code = char.charCodeAt(0);
    if (code < 33 || code > 117) {
      throw pdfError("KNOWLEDGE_PDF_INVALID", "PDF ASCII85 流包含非法字符");
    }
    group.push(code - 33);
    if (group.length === 5) {
      flush(5);
      group = [];
    }
  }
  if (group.length === 1) {
    throw pdfError("KNOWLEDGE_PDF_INVALID", "PDF ASCII85 流不完整");
  }
  if (group.length > 1) flush(group.length);
  return Buffer.from(output);
}

function filterNames(entries) {
  const value = entries.get("Filter");
  if (!value) return [];
  if (value.kind === "name") return [value.value];
  if (value.kind === "array") return parseNameListFromArray(value.value);
  return [];
}

function decodeStreamRecord(record, context) {
  if (!record?.stream) return null;
  const entries = record.entries || parseDictionary(record.dictText || "");
  const filters = filterNames(entries);
  let data = Buffer.from(record.stream);
  if (data.length > context.maxStreamBytes) {
    throw pdfError("KNOWLEDGE_PDF_TOO_LARGE", "PDF 流超过安全上限");
  }
  for (const filter of filters) {
    const normalized = filter.replace(/^\/+/, "");
    if (["FlateDecode", "Fl"].includes(normalized)) {
      const remaining = context.maxTotalDecompressedBytes - context.totalDecompressedBytes;
      if (remaining <= 0) {
        throw pdfError("KNOWLEDGE_PDF_TOO_LARGE", "PDF 解压数据超过安全上限");
      }
      const maxOutputLength = Math.min(context.maxStreamBytes, remaining);
      let inflated;
      try {
        inflated = zlib.inflateSync(data, { maxOutputLength });
      } catch (firstError) {
        const firstMessage = String(firstError?.message || "").toLowerCase();
        if (firstError?.code === "ERR_BUFFER_TOO_LARGE" ||
            firstMessage.includes("larger than") ||
            firstMessage.includes("buffer")) {
          throw pdfError("KNOWLEDGE_PDF_TOO_LARGE", "PDF 解压数据超过安全上限");
        }
        try {
          inflated = zlib.inflateRawSync(data, { maxOutputLength });
        } catch (secondError) {
          const secondMessage = String(secondError?.message || "").toLowerCase();
          if (secondError?.code === "ERR_BUFFER_TOO_LARGE" ||
              secondMessage.includes("larger than") ||
              secondMessage.includes("buffer")) {
            throw pdfError("KNOWLEDGE_PDF_TOO_LARGE", "PDF 解压数据超过安全上限");
          }
          throw pdfError("KNOWLEDGE_PDF_INVALID", "PDF Flate 流解压失败");
        }
      }
      context.totalDecompressedBytes += inflated.length;
      data = Buffer.from(inflated);
    } else if (["ASCIIHexDecode", "AHx"].includes(normalized)) {
      data = decodeAsciiHex(data.toString("latin1"));
    } else if (["ASCII85Decode", "A85"].includes(normalized)) {
      data = decodeAscii85(data.toString("latin1"));
    } else if (normalized === "Identity" || normalized === "Crypt") {
      continue;
    } else {
      throw pdfError("KNOWLEDGE_PDF_UNSUPPORTED", `不支持的 PDF 流过滤器: ${normalized}`);
    }
    if (data.length > context.maxStreamBytes) {
      throw pdfError("KNOWLEDGE_PDF_TOO_LARGE", "PDF 流超过安全上限");
    }
  }
  return data;
}

function scanObjects(bytes, raw, maxObjects) {
  const objects = new Map();
  const pattern = /(\d+)\s+(\d+)\s+obj\b/g;
  const headerMatch = raw.slice(0, PDF_HEADER_SCAN_BYTES).match(/%PDF-(\d\.\d)/);
  pattern.lastIndex = headerMatch ? Math.max(headerMatch.index + headerMatch[0].length, 0) : 0;
  const findStreamStart = (start, limit) => {
    let cursor = start;
    while (cursor < raw.length) {
      const found = raw.indexOf("stream", cursor);
      if (found < 0 || (limit >= 0 && found > limit)) return null;
      const previous = found > 0 ? raw.charCodeAt(found - 1) : -1;
      const eol = raw.slice(found + 6, found + 8);
      const validEol = eol.startsWith("\r\n") || eol.startsWith("\n") || eol.startsWith("\r");
      const blockedPrevious =
        previous === 47 ||
        (previous >= 65 && previous <= 90) ||
        (previous >= 97 && previous <= 122) ||
        (previous >= 48 && previous <= 57);
      if (validEol && !blockedPrevious) {
        return {
          index: found,
          keywordLength: eol.startsWith("\r\n") ? 8 : 7
        };
      }
      cursor = found + 6;
    }
    return null;
  };
  let match;
  while ((match = pattern.exec(raw)) !== null) {
    if (objects.size >= maxObjects) {
      throw pdfError("KNOWLEDGE_PDF_TOO_LARGE", `PDF 对象数量超过安全上限 ${maxObjects}`);
    }
    const number = Number(match[1]);
    const generation = Number(match[2]);
    const bodyStart = pattern.lastIndex;
    const endobjIndex = raw.indexOf("endobj", bodyStart);
    const streamResult = findStreamStart(bodyStart, endobjIndex);
    const streamIndex = streamResult ? streamResult.index : -1;

    if (streamIndex >= 0) {
      const dictText = raw.slice(bodyStart, streamIndex);
      const entries = parseDictionary(dictText);
      const streamStart = streamResult.index + streamResult.keywordLength;
      let streamEnd = raw.indexOf("endstream", streamStart);
      const lengthValue = entries.get("Length");
      if (lengthValue?.kind === "number" &&
          Number.isInteger(lengthValue.value) &&
          lengthValue.value >= 0 &&
          streamStart + lengthValue.value <= bytes.length) {
        const declaredEnd = streamStart + lengthValue.value;
        const tail = raw.slice(declaredEnd, Math.min(raw.length, declaredEnd + 32));
        if (/^\s*endstream/.test(tail)) streamEnd = declaredEnd;
      }
      if (streamEnd < 0 || streamEnd < streamStart) streamEnd = streamStart;
      const record = {
        number,
        generation,
        dictText,
        entries,
        stream: bytes.subarray(streamStart, streamEnd)
      };
      objects.set(number, record);
      const afterStream = raw.indexOf("endobj", streamEnd + 9);
      pattern.lastIndex = afterStream >= 0 ? afterStream + 6 : streamEnd + 9;
    } else {
      const dictText = raw.slice(
        bodyStart,
        endobjIndex >= 0 ? endobjIndex : Math.min(raw.length, bodyStart + 65_536)
      );
      objects.set(number, {
        number,
        generation,
        dictText,
        entries: parseDictionary(dictText),
        stream: null
      });
      pattern.lastIndex = endobjIndex >= 0 ? endobjIndex + 6 : bodyStart + dictText.length;
    }
  }
  return objects;
}

function expandObjectStreams(objects, context) {
  let expanded = 0;
  for (const record of [...objects.values()]) {
    const type = record.entries.get("Type")?.value;
    if (type !== "ObjStm") continue;
    let decoded;
    try {
      decoded = decodeStreamRecord(record, context);
    } catch (error) {
      if (String(error?.code || "").startsWith("KNOWLEDGE_PDF_TOO_LARGE")) throw error;
      continue;
    }
    if (!decoded) continue;
    const countValue = record.entries.get("N")?.value;
    const firstValue = record.entries.get("First")?.value;
    const count = Number(countValue);
    const first = Number(firstValue);
    if (!Number.isInteger(count) || count <= 0 || count > context.maxObjects ||
        !Number.isInteger(first) || first < 0) {
      continue;
    }
    const text = decoded.toString("latin1");
    const pairs = [];
    let cursor = 0;
    for (let index = 0; index < count; index += 1) {
      cursor = skipWhitespaceAndComments(text, cursor);
      let numberEnd = cursor;
      while (numberEnd < text.length && /[0-9]/.test(text[numberEnd])) numberEnd += 1;
      const objectNumber = Number(text.slice(cursor, numberEnd));
      cursor = skipWhitespaceAndComments(text, numberEnd);
      let offsetEnd = cursor;
      while (offsetEnd < text.length && /[0-9]/.test(text[offsetEnd])) offsetEnd += 1;
      const offset = Number(text.slice(cursor, offsetEnd));
      cursor = offsetEnd;
      if (!Number.isInteger(objectNumber) || !Number.isInteger(offset) || offset < 0) break;
      pairs.push({ objectNumber, offset });
    }
    if (pairs.length !== count || objects.size + count > context.maxObjects) continue;
    for (let index = 0; index < pairs.length; index += 1) {
      const start = first + pairs[index].offset;
      const end = index + 1 < pairs.length
        ? first + pairs[index + 1].offset
        : text.length;
      if (start < first || end <= start || end > text.length) continue;
      const body = text.slice(start, end);
      if (!objects.has(pairs[index].objectNumber)) {
        objects.set(pairs[index].objectNumber, {
          number: pairs[index].objectNumber,
          generation: 0,
          dictText: body,
          entries: parseDictionary(body),
          stream: null
        });
        expanded += 1;
      }
    }
  }
  return expanded;
}

function hasPdfEncryption(raw, objects) {
  for (const record of objects.values()) {
    if (record.entries.has("Encrypt")) return true;
  }
  let cursor = 0;
  while (cursor < raw.length) {
    const trailerIndex = raw.indexOf("trailer", cursor);
    if (trailerIndex < 0) break;
    let dictIndex = skipWhitespaceAndComments(raw, trailerIndex + 7);
    if (raw.startsWith("<<", dictIndex)) {
      const dictionary = readBalancedAngleRaw(raw, dictIndex);
      if (dictionary && parseDictionary(dictionary.raw || raw.slice(dictIndex, dictionary.next)).has("Encrypt")) {
        return true;
      }
    }
    cursor = trailerIndex + 7;
  }
  return false;
}

function resourceEntriesFromValue(value, objects) {
  if (!value) return null;
  if (value.kind === "dict") {
    return parseDictionary(value.raw || `<<${value.value || ""}>>`);
  }
  if (value.kind === "ref") {
    const object = objects.get(value.number);
    if (!object) return null;
    return object.entries;
  }
  return null;
}

function collectPages(objects, context) {
  const pages = [];
  const catalog = [...objects.values()].find((record) =>
    record.entries.get("Type")?.value === "Catalog"
  );
  const rootPagesRef = catalog?.entries.get("Pages");
  const visited = new Set();

  const walk = (ref, inheritedResources, depth = 0) => {
    if (!ref || ref.kind !== "ref" || depth > 64 || pages.length >= context.maxPages) return;
    if (visited.has(ref.number)) return;
    visited.add(ref.number);
    const record = objects.get(ref.number);
    if (!record) return;
    const type = record.entries.get("Type")?.value;
    const resources = record.entries.get("Resources");
    const currentResources = resources
      ? resourceEntriesFromValue(resources, objects)
      : inheritedResources;
    if (type === "Page") {
      pages.push({ record, resources: currentResources });
      return;
    }
    if (type === "Pages") {
      const kids = record.entries.get("Kids");
      const refs = kids?.kind === "array" ? parseRefsFromArray(kids.value) : [];
      for (const kid of refs) walk({ kind: "ref", ...kid }, currentResources, depth + 1);
    }
  };

  if (rootPagesRef?.kind === "ref") {
    walk(rootPagesRef, null);
  }
  if (!pages.length) {
    const fallback = [...objects.values()]
      .filter((record) => record.entries.get("Type")?.value === "Page")
      .sort((left, right) => left.number - right.number);
    for (const record of fallback) {
      if (pages.length >= context.maxPages) break;
      pages.push({
        record,
        resources: resourceEntriesFromValue(record.entries.get("Resources"), objects)
      });
    }
  }
  return pages;
}

function collectFonts(resources, context, depth = 0) {
  const fonts = new Map();
  if (!resources || depth > 4) return fonts;
  const fontValue = resources.get("Font");
  let fontEntries = null;
  if (fontValue?.kind === "ref") {
    fontEntries = context.objects.get(fontValue.number)?.entries || null;
  } else if (fontValue?.kind === "dict") {
    fontEntries = parseDictionary(fontValue.raw || `<<${fontValue.value || ""}>>`);
  }
  if (!fontEntries) return fonts;
  for (const [name, entry] of fontEntries) {
    const fontDict = entry.kind === "ref"
      ? context.objects.get(entry.number)?.entries
      : entry.kind === "dict"
        ? parseDictionary(entry.raw || `<<${entry.value || ""}>>`)
        : null;
    if (!fontDict) continue;
    const toUnicodeValue = fontDict.get("ToUnicode");
    let toUnicode = null;
    if (toUnicodeValue?.kind === "ref") {
      const cmapObject = context.objects.get(toUnicodeValue.number);
      if (cmapObject?.stream) {
        try {
          const cmapBytes = decodeStreamRecord(cmapObject, context);
          if (cmapBytes) {
            toUnicode = parseToUnicodeCMap(cmapBytes.toString("latin1"), {
              maxEntries: context.maxCmapEntries
            });
          }
        } catch (error) {
          if (String(error?.code || "").includes("TOO_LARGE")) throw error;
        }
      }
    }
    const encoding = fontDict.get("Encoding")?.value;
    const identity = /^Identity-[HV]$/.test(String(encoding || ""));
    fonts.set(name, {
      name,
      toUnicode,
      identity
    });
  }
  return fonts;
}

function collectXObjects(resources, context, depth = 0) {
  const result = new Map();
  if (!resources || depth > 4) return result;
  const value = resources.get("XObject");
  let entries = null;
  if (value?.kind === "ref") {
    entries = context.objects.get(value.number)?.entries || null;
  } else if (value?.kind === "dict") {
    entries = parseDictionary(value.raw || `<<${value.value || ""}>>`);
  }
  if (!entries) return result;
  for (const [name, entry] of entries) {
    if (entry.kind !== "ref") continue;
    const object = context.objects.get(entry.number);
    if (!object) continue;
    result.set(name, object);
  }
  return result;
}

function isTokenTerminator(code) {
  return isWhitespaceByte(code) || isDelimiterByte(code);
}

function readContentLiteral(text, start) {
  if (text.charCodeAt(start) !== 40) return null;
  let depth = 1;
  let index = start + 1;
  while (index < text.length) {
    const code = text.charCodeAt(index);
    if (code === 92) {
      index += 2;
      continue;
    }
    if (code === 40) depth += 1;
    else if (code === 41) {
      depth -= 1;
      if (depth === 0) {
        return {
          bytes: decodePdfLiteralBytes(text.slice(start + 1, index)),
          next: index + 1
        };
      }
    }
    index += 1;
  }
  return null;
}

function parseContentArray(text, start, depth = 0) {
  const items = [];
  if (depth > 16) return { items, next: text.length };
  let index = start + 1;
  while (index < text.length) {
    index = skipWhitespaceAndComments(text, index);
    if (index >= text.length) break;
    const code = text.charCodeAt(index);
    if (code === 93) {
      index += 1;
      break;
    }
    if (code === 40) {
      const literal = readContentLiteral(text, index);
      if (!literal) break;
      items.push({ type: "string", bytes: literal.bytes });
      index = literal.next;
      continue;
    }
    if (code === 60) {
      const hexEnd = text.indexOf(">", index + 1);
      if (hexEnd < 0) break;
      items.push({ type: "string", bytes: decodeHexBytes(text.slice(index + 1, hexEnd)) });
      index = hexEnd + 1;
      continue;
    }
    if (code === 91) {
      const nested = parseContentArray(text, index, depth + 1);
      items.push({ type: "array", items: nested.items });
      index = nested.next;
      continue;
    }
    if (code === 47) {
      const name = readNameToken(text, index);
      items.push({ type: "name", value: name.value });
      index = name.next;
      continue;
    }
    let end = index;
    while (end < text.length && !isTokenTerminator(text.charCodeAt(end))) end += 1;
    if (end === index) {
      index += 1;
      continue;
    }
    const token = text.slice(index, end);
    if (/^[+-]?(?:\d+\.?\d*|\.\d+)$/.test(token)) {
      items.push({ type: "number", value: Number(token) });
    } else {
      items.push({ type: "literal", value: token });
    }
    index = end;
  }
  return { items, next: index };
}

function contentTextExtractor(resources, context, depth = 0) {
  const fonts = collectFonts(resources, context);
  const xobjects = collectXObjects(resources, context);
  let output = "";
  let currentFont = null;
  let fontScale = 12;
  let matrixScale = 1;
  let cursorX = 0;
  let cursorY = 0;
  let lastX = null;
  let lastY = null;
  const maxChars = context.maxTextChars - context.totalTextChars;

  const append = (value) => {
    if (!value) return;
    const next = output + value;
    if (next.length > maxChars || context.totalTextChars + next.length > context.maxTextChars) {
      throw pdfError("KNOWLEDGE_PDF_TOO_LARGE", "PDF 提取文本超过安全上限");
    }
    output = next;
  };
  const breakLine = () => {
    if (output && !output.endsWith("\n")) append("\n");
  };
  const appendSpace = () => {
    if (output && !/[\s\n]$/.test(output)) append(" ");
  };
  const effectiveFontSize = () => Math.max(1, fontScale * matrixScale);
  const positionBeforeText = () => {
    if (lastX !== null && lastY !== null) {
      if (Math.abs(cursorY - lastY) > 0.5) {
        breakLine();
      } else {
        const threshold = Math.max(6, effectiveFontSize() * 1.5);
        if (Math.abs(cursorX - lastX) > threshold) appendSpace();
      }
    }
    lastX = cursorX;
    lastY = cursorY;
  };
  const appendShownText = (bytes) => {
    const decoded = decodeTextString(bytes, currentFont);
    if (!decoded) return;
    positionBeforeText();
    append(decoded);
  };

  const parseContent = (contentText) => {
    let index = 0;
    let operands = [];
    const dispatch = (operator) => {
      const last = operands[operands.length - 1];
      if (operator === "BT") {
        cursorX = 0;
        cursorY = 0;
        matrixScale = 1;
      } else if (operator === "Tf") {
        const nameOperand = [...operands].reverse().find((item) => item.type === "name");
        currentFont = nameOperand ? fonts.get(nameOperand.value) || null : null;
        const sizeOperand = [...operands].reverse().find((item) => item.type === "number");
        if (sizeOperand && Number.isFinite(sizeOperand.value) && sizeOperand.value > 0) {
          fontScale = sizeOperand.value;
        }
      } else if (operator === "Tj") {
        if (last?.type === "string") appendShownText(last.bytes);
      } else if (operator === "'") {
        breakLine();
        cursorY -= effectiveFontSize() * 1.2;
        lastX = cursorX;
        lastY = cursorY;
        if (last?.type === "string") appendShownText(last.bytes);
      } else if (operator === "\"") {
        breakLine();
        cursorY -= effectiveFontSize() * 1.2;
        lastX = cursorX;
        lastY = cursorY;
        const stringOperand = [...operands].reverse().find((item) => item.type === "string");
        if (stringOperand) appendShownText(stringOperand.bytes);
      } else if (operator === "TJ") {
        const array = operands.find((item) => item.type === "array");
        if (array) {
          for (const item of array.items) {
            if (item.type === "string") {
              appendShownText(item.bytes);
            } else if (item.type === "number" && item.value <= -120) {
              appendSpace();
            }
          }
        }
      } else if (operator === "Td" || operator === "TD") {
        const numbers = operands.filter((item) => item.type === "number");
        if (numbers.length >= 2) {
          const tx = numbers[numbers.length - 2].value;
          const ty = numbers[numbers.length - 1].value;
          cursorX += tx;
          cursorY += ty;
        }
      } else if (operator === "Tm") {
        const numbers = operands.filter((item) => item.type === "number");
        if (numbers.length >= 6) {
          const [a, b, c, d] = numbers.slice(-6).map((item) => item.value);
          const x = numbers[numbers.length - 2].value;
          const y = numbers[numbers.length - 1].value;
          const scale = Math.hypot(a, b) || Math.hypot(c, d) || 1;
          matrixScale = scale;
          cursorX = x;
          cursorY = y;
        }
      } else if (operator === "T*") {
        breakLine();
        cursorY -= effectiveFontSize() * 1.2;
        lastX = cursorX;
        lastY = cursorY;
      } else if (operator === "Do" && depth < 4) {
        const nameOperand = [...operands].reverse().find((item) => item.type === "name");
        const object = nameOperand ? xobjects.get(nameOperand.value) : null;
        if (object?.stream &&
            object.entries.get("Subtype")?.value === "Form" &&
            !context.visitedForms.has(object.number)) {
          context.visitedForms.add(object.number);
          try {
            const bytes = decodeStreamRecord(object, context);
            if (bytes) {
              const formResources = object.entries.get("Resources")
                ? resourceEntriesFromValue(object.entries.get("Resources"), context.objects)
                : resources;
              const nested = contentTextExtractor(formResources, context, depth + 1);
              const nestedText = nested.parse(bytes.toString("latin1"));
              if (nestedText) {
                if (output && !/\s$/.test(output)) appendSpace();
                append(nestedText);
              }
            }
          } catch (error) {
            if (String(error?.code || "").includes("TOO_LARGE")) throw error;
          } finally {
            context.visitedForms.delete(object.number);
          }
        }
      }
      operands = [];
    };

    while (index < contentText.length) {
      index = skipWhitespaceAndComments(contentText, index);
      if (index >= contentText.length) break;
      const code = contentText.charCodeAt(index);
      if (code === 40) {
        const literal = readContentLiteral(contentText, index);
        if (!literal) break;
        operands.push({ type: "string", bytes: literal.bytes });
        index = literal.next;
        continue;
      }
      if (code === 60) {
        if (contentText.charCodeAt(index + 1) === 60) {
          const dictionary = readBalancedAngleRaw(contentText, index);
          index = dictionary ? dictionary.next : contentText.length;
        } else {
          const hexEnd = contentText.indexOf(">", index + 1);
          if (hexEnd < 0) break;
          operands.push({
            type: "string",
            bytes: decodeHexBytes(contentText.slice(index + 1, hexEnd))
          });
          index = hexEnd + 1;
        }
        continue;
      }
      if (code === 91) {
        const array = parseContentArray(contentText, index);
        operands.push({ type: "array", items: array.items });
        index = array.next;
        continue;
      }
      if (code === 93 || code === 41 || code === 62) {
        index += 1;
        continue;
      }
      if (code === 47) {
        const name = readNameToken(contentText, index);
        operands.push({ type: "name", value: name.value });
        index = name.next;
        continue;
      }
      let end = index;
      while (end < contentText.length && !isTokenTerminator(contentText.charCodeAt(end))) {
        end += 1;
      }
      if (end === index) {
        index += 1;
        continue;
      }
      const token = contentText.slice(index, end);
      index = end;
      if (/^[+-]?(?:\d+\.?\d*|\.\d+)$/.test(token)) {
        operands.push({ type: "number", value: Number(token) });
        continue;
      }
      if (token === "BI") {
        const idMatch = /\bID[\s]/g;
        idMatch.lastIndex = index;
        const idResult = idMatch.exec(contentText);
        if (!idResult) {
          index = contentText.length;
          break;
        }
        const eiPattern = /\sEI(?=[\s<(\[\/]|$)/g;
        eiPattern.lastIndex = idResult.index + idResult[0].length;
        const eiResult = eiPattern.exec(contentText);
        index = eiResult ? eiResult.index + eiResult[0].length : contentText.length;
        operands = [];
        continue;
      }
      const knownOperand = ["true", "false", "null"].includes(token);
      if (knownOperand) {
        operands.push({ type: "literal", value: token });
        continue;
      }
      dispatch(token);
    }
  };

  return {
    parse(contentText) {
      parseContent(contentText);
      return output;
    }
  };
}

function normalizeExtractedPageText(value) {
  return sanitizeExtractedText(value)
    .normalize("NFKC")
    .split("\n")
    .map((line) => line.replace(/[ \t]+/g, " ").trim())
    .filter((line) => line.length > 0)
    .join("\n");
}

function ensurePdfHeader(bytes) {
  const head = bytes.subarray(0, Math.min(PDF_HEADER_SCAN_BYTES, bytes.length));
  const text = head.toString("latin1");
  const match = text.match(/%PDF-(\d\.\d)/);
  if (!match) {
    throw pdfError("KNOWLEDGE_PDF_INVALID", "文件不是有效的 PDF 文档");
  }
  return match[1];
}

function extractPdfText(input, options = {}) {
  if (!Buffer.isBuffer(input) && !(input instanceof Uint8Array)) {
    throw pdfError("KNOWLEDGE_PDF_INVALID", "PDF 输入必须是字节缓冲区");
  }
  const bytes = Buffer.isBuffer(input) ? input : Buffer.from(input);
  const maxInputBytes = normalizeLimit(options.maxInputBytes, DEFAULT_MAX_INPUT_BYTES);
  if (!bytes.length) {
    throw pdfError("KNOWLEDGE_PDF_INVALID", "PDF 文件为空");
  }
  if (bytes.length > maxInputBytes) {
    throw pdfError("KNOWLEDGE_PDF_TOO_LARGE", `PDF 文件超过安全上限 ${maxInputBytes} 字节`);
  }
  const pdfVersion = ensurePdfHeader(bytes);
  const raw = bytes.toString("latin1");
  const context = {
    bytes,
    maxObjects: normalizeLimit(options.maxObjects, DEFAULT_MAX_OBJECTS),
    maxPages: normalizeLimit(options.maxPages, DEFAULT_MAX_PAGES),
    maxStreamBytes: normalizeLimit(options.maxStreamBytes, DEFAULT_MAX_STREAM_BYTES),
    maxTotalDecompressedBytes: normalizeLimit(
      options.maxTotalDecompressedBytes,
      DEFAULT_MAX_TOTAL_DECOMPRESSED_BYTES
    ),
    totalDecompressedBytes: 0,
    maxTextChars: normalizeLimit(options.maxTextChars, DEFAULT_MAX_TEXT_CHARS),
    totalTextChars: 0,
    maxCmapEntries: normalizeLimit(options.maxCmapEntries, DEFAULT_MAX_CMAP_ENTRIES),
    visitedForms: new Set(),
    objects: null
  };

  const objects = scanObjects(bytes, raw, context.maxObjects);
  context.objects = objects;
  if (hasPdfEncryption(raw, objects)) {
    throw pdfError("KNOWLEDGE_UNSUPPORTED", "不支持加密的 PDF 文档");
  }
  expandObjectStreams(objects, context);
  if (hasPdfEncryption(raw, objects)) {
    throw pdfError("KNOWLEDGE_UNSUPPORTED", "不支持加密的 PDF 文档");
  }

  const pages = collectPages(objects, context);
  const warnings = [];
  const pageTexts = [];
  const resolveContentRefs = (objectNumber) => {
    const record = objects.get(objectNumber);
    if (!record) return [];
    if (record.stream) return [objectNumber];
    const trimmed = String(record.dictText || "").trim();
    if (trimmed.startsWith("[")) {
      return parseRefsFromArray(trimmed).map((ref) => ref.number);
    }
    return [];
  };

  for (let pageIndex = 0; pageIndex < pages.length; pageIndex += 1) {
    const page = pages[pageIndex];
    const contentValue = page.record.entries.get("Contents");
    const contentRefs = [];
    if (contentValue?.kind === "ref") {
      contentRefs.push(...resolveContentRefs(contentValue.number));
    } else if (contentValue?.kind === "array") {
      for (const ref of parseRefsFromArray(contentValue.value)) {
        contentRefs.push(...resolveContentRefs(ref.number));
      }
    }
    const chunks = [];
    for (const objectNumber of contentRefs) {
      const record = objects.get(objectNumber);
      if (!record?.stream) continue;
      try {
        const decoded = decodeStreamRecord(record, context);
        if (decoded) chunks.push(decoded);
      } catch (error) {
        const code = String(error?.code || "");
        if (code.includes("TOO_LARGE")) throw error;
        warnings.push(`第 ${pageIndex + 1} 页内容流无法解码: ${error?.message || "未知错误"}`);
      }
    }
    if (!chunks.length) continue;
    const combined = Buffer.concat(
      chunks.flatMap((chunk, index) => index === 0 ? [chunk] : [Buffer.from("\n"), chunk])
    );
    try {
      const extractor = contentTextExtractor(page.resources, context, 0);
      const text = normalizeExtractedPageText(extractor.parse(combined.toString("latin1")));
      context.totalTextChars += text.length;
      if (context.totalTextChars > context.maxTextChars) {
        throw pdfError("KNOWLEDGE_PDF_TOO_LARGE", "PDF 提取文本超过安全上限");
      }
      if (text) pageTexts.push(text);
    } catch (error) {
      if (String(error?.code || "").includes("TOO_LARGE")) throw error;
      warnings.push(`第 ${pageIndex + 1} 页文本解析失败: ${error?.message || "未知错误"}`);
    }
  }

  if (!pages.length) {
    const streamObjects = [...objects.values()].filter((record) => {
      if (!record.stream) return false;
      const type = record.entries.get("Type")?.value;
      const subtype = record.entries.get("Subtype")?.value;
      return !["ObjStm", "XRef", "Metadata"].includes(type) &&
        subtype !== "Image" &&
        subtype !== "Form";
    });
    const fallbackTexts = [];
    for (const record of streamObjects) {
      try {
        const decoded = decodeStreamRecord(record, context);
        if (!decoded || !decoded.includes(Buffer.from("BT"))) continue;
        const extractor = contentTextExtractor(null, context, 0);
        const text = normalizeExtractedPageText(extractor.parse(decoded.toString("latin1")));
        if (text) fallbackTexts.push(text);
      } catch (error) {
        if (String(error?.code || "").includes("TOO_LARGE")) throw error;
      }
    }
    if (fallbackTexts.length) {
      const text = fallbackTexts.join("\n");
      context.totalTextChars += text.length;
      if (context.totalTextChars > context.maxTextChars) {
        throw pdfError("KNOWLEDGE_PDF_TOO_LARGE", "PDF 提取文本超过安全上限");
      }
      pageTexts.push(text);
    }
  }

  const text = pageTexts.join("\n").replace(/\n{3,}/g, "\n\n").trim();
  if (!text) {
    throw pdfError("KNOWLEDGE_PDF_EMPTY", "PDF 文档没有可读取的正文文本");
  }
  if (text.length > context.maxTextChars) {
    throw pdfError("KNOWLEDGE_PDF_TOO_LARGE", "PDF 提取文本超过安全上限");
  }
  return {
    text,
    pageCount: pages.length || pageTexts.length,
    warnings,
    encrypted: false,
    pdfVersion
  };
}

module.exports = {
  extractPdfText,
  parseDictionary,
  parseToUnicodeCMap,
  decodePdfLiteralBytes,
  decodePdfLiteralString,
  decodeTextString,
  decodeAsciiHex,
  decodeAscii85,
  DEFAULT_MAX_INPUT_BYTES,
  DEFAULT_MAX_STREAM_BYTES,
  DEFAULT_MAX_OBJECTS,
  DEFAULT_MAX_TEXT_CHARS
};
