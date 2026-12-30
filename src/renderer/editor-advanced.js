(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  if (root && typeof root === "object") root.OrbitEditorAdvanced = api;
})(typeof window !== "undefined" ? window : globalThis, function () {
  "use strict";

  const Utils = typeof window !== "undefined" ? window.OrbitUtils : null;
  const MAX_TEXT_BYTES = 2 * 1024 * 1024;
  const MAX_CURSORS = 200;
  const DEFAULT_DIFF_OPTIONS = Object.freeze({
    maxTextBytes: MAX_TEXT_BYTES,
    maxLines: 10_000,
    maxCells: 1_000_000,
    maxOperations: 20_000,
    maxOutputLines: 3_000,
    maxOutputBytes: 512 * 1024,
    maxHunks: 500,
    maxLineChars: 4_000,
    contextLines: 3
  });
  const HARD_DIFF_LIMITS = Object.freeze({
    maxTextBytes: MAX_TEXT_BYTES,
    maxLines: 20_000,
    maxCells: 2_000_000,
    maxOperations: 40_000,
    maxOutputLines: 10_000,
    maxOutputBytes: 2 * 1024 * 1024,
    maxHunks: 2_000,
    maxLineChars: 10_000,
    contextLines: 20
  });
  const MIN_OUTPUT_BYTES = 256;
  const DEFAULT_HISTORY_LIMIT = 100;
  const DEFAULT_HISTORY_BYTES = 16 * 1024 * 1024;
  const HARD_HISTORY_LIMIT = 200;
  const HARD_HISTORY_BYTES = 32 * 1024 * 1024;
  const MAX_FOLD_LINES = 20_000;
  const MAX_FOLD_RANGES = 2_000;
  const DEFAULT_FOLD_TAB_SIZE = 4;
  const FOLD_LANGUAGE_ALIASES = Object.freeze({
    bash: "shell",
    docker: "dockerfile",
    htm: "html",
    js: "javascript",
    jsonc: "json",
    md: "markdown",
    py: "python",
    sh: "shell",
    toml: "ini",
    ts: "typescript",
    xml: "html",
    yml: "yaml",
    zsh: "shell"
  });
  const FOLD_LANGUAGE_RULES = Object.freeze({
    auto: {
      indent: true,
      brace: true,
      lineComments: ["//", "#", "--"],
      blockComments: [["/*", "*/"], ["<!--", "-->"]],
      quotes: "'\"`",
      singleLineQuotes: "'\"",
      tripleQuotes: true
    },
    plain: { indent: true, brace: false },
    markdown: { indent: true, brace: false },
    yaml: { indent: true, brace: false },
    ini: { indent: true, brace: false },
    dockerfile: { indent: true, brace: false },
    python: {
      indent: true,
      brace: true,
      lineComments: ["#"],
      blockComments: [],
      quotes: "'\"",
      singleLineQuotes: "'\"",
      tripleQuotes: true
    },
    shell: {
      indent: true,
      brace: true,
      lineComments: ["#"],
      blockComments: [],
      quotes: "'\"`",
      singleLineQuotes: "",
      tripleQuotes: false
    },
    javascript: {
      indent: false,
      brace: true,
      lineComments: ["//"],
      blockComments: [["/*", "*/"]],
      quotes: "'\"`",
      singleLineQuotes: "'\"",
      tripleQuotes: false
    },
    typescript: {
      indent: false,
      brace: true,
      lineComments: ["//"],
      blockComments: [["/*", "*/"]],
      quotes: "'\"`",
      singleLineQuotes: "'\"",
      tripleQuotes: false
    },
    json: {
      indent: false,
      brace: true,
      lineComments: ["//"],
      blockComments: [["/*", "*/"]],
      quotes: '"',
      singleLineQuotes: '"',
      tripleQuotes: false
    },
    css: {
      indent: false,
      brace: true,
      lineComments: ["//"],
      blockComments: [["/*", "*/"]],
      quotes: "'\"",
      singleLineQuotes: "'\"",
      tripleQuotes: false
    },
    sql: {
      indent: false,
      brace: true,
      lineComments: ["--", "//"],
      blockComments: [["/*", "*/"]],
      quotes: "'\"`",
      singleLineQuotes: "",
      tripleQuotes: false,
      doubledQuote: "'"
    },
    html: {
      indent: false,
      brace: true,
      lineComments: ["//"],
      blockComments: [["<!--", "-->"], ["/*", "*/"]],
      quotes: "'\"",
      singleLineQuotes: "'\"",
      tripleQuotes: false
    }
  });
  const WORD_CHAR = /[\p{L}\p{N}\p{M}_]/u;

  function makeError(ErrorType, code, message) {
    const error = new ErrorType(message);
    error.code = code;
    return error;
  }

  function invalidText(message = "文本必须是字符串") {
    return makeError(TypeError, "INVALID_TEXT", message);
  }

  function invalidSelection(message = "光标范围无效") {
    return makeError(RangeError, "INVALID_SELECTION", message);
  }

  function clampInt(value, min, max, fallback) {
    if (value === undefined || value === null || value === "") return fallback;
    const numeric = Number(value);
    if (!Number.isFinite(numeric)) return fallback;
    return Math.min(max, Math.max(min, Math.trunc(numeric)));
  }

  function escapeHtml(value) {
    if (Utils?.escapeHtml) return Utils.escapeHtml(value);
    return String(value ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function utf8ByteLength(value, stopAfter = Number.POSITIVE_INFINITY) {
    const text = String(value ?? "");
    let bytes = 0;
    for (let index = 0; index < text.length; index += 1) {
      const code = text.charCodeAt(index);
      if (code <= 0x7f) {
        bytes += 1;
      } else if (code <= 0x7ff) {
        bytes += 2;
      } else if (code >= 0xd800 && code <= 0xdbff &&
          index + 1 < text.length &&
          text.charCodeAt(index + 1) >= 0xdc00 &&
          text.charCodeAt(index + 1) <= 0xdfff) {
        bytes += 4;
        index += 1;
      } else {
        bytes += 3;
      }
      if (bytes > stopAfter) return stopAfter + 1;
    }
    return bytes;
  }

  function boundedUtf8Bytes(value, limit) {
    const measured = utf8ByteLength(value, limit);
    if (measured > limit) return { bytes: limit + 1, exceeded: true };
    return { bytes: measured, exceeded: false };
  }

  function normalizeDiffOptions(options) {
    const source = options && typeof options === "object" ? options : {};
    return {
      maxTextBytes: clampInt(
        source.maxTextBytes ?? source.textLimitBytes,
        1,
        HARD_DIFF_LIMITS.maxTextBytes,
        DEFAULT_DIFF_OPTIONS.maxTextBytes
      ),
      maxLines: clampInt(
        source.maxLines,
        1,
        HARD_DIFF_LIMITS.maxLines,
        DEFAULT_DIFF_OPTIONS.maxLines
      ),
      maxCells: clampInt(
        source.maxCells,
        1,
        HARD_DIFF_LIMITS.maxCells,
        DEFAULT_DIFF_OPTIONS.maxCells
      ),
      maxOperations: clampInt(
        source.maxOperations,
        1,
        HARD_DIFF_LIMITS.maxOperations,
        DEFAULT_DIFF_OPTIONS.maxOperations
      ),
      maxOutputLines: clampInt(
        source.maxOutputLines,
        1,
        HARD_DIFF_LIMITS.maxOutputLines,
        DEFAULT_DIFF_OPTIONS.maxOutputLines
      ),
      maxOutputBytes: clampInt(
        source.maxOutputBytes,
        MIN_OUTPUT_BYTES,
        HARD_DIFF_LIMITS.maxOutputBytes,
        DEFAULT_DIFF_OPTIONS.maxOutputBytes
      ),
      maxHunks: clampInt(
        source.maxHunks,
        1,
        HARD_DIFF_LIMITS.maxHunks,
        DEFAULT_DIFF_OPTIONS.maxHunks
      ),
      maxLineChars: clampInt(
        source.maxLineChars,
        32,
        HARD_DIFF_LIMITS.maxLineChars,
        DEFAULT_DIFF_OPTIONS.maxLineChars
      ),
      contextLines: clampInt(
        source.contextLines ?? source.context,
        0,
        HARD_DIFF_LIMITS.contextLines,
        DEFAULT_DIFF_OPTIONS.contextLines
      )
    };
  }

  function splitLinesBounded(text, maxLines) {
    const lines = [];
    let start = 0;
    let index = 0;
    let endsWithNewline = false;
    while (index < text.length) {
      const code = text.charCodeAt(index);
      if (code !== 13 && code !== 10) {
        index += 1;
        endsWithNewline = false;
        continue;
      }
      lines.push(text.slice(start, index));
      if (lines.length > maxLines) {
        lines.length = maxLines;
        return { lines, endsWithNewline: false, overLimit: true };
      }
      if (code === 13 && text.charCodeAt(index + 1) === 10) index += 2;
      else index += 1;
      start = index;
      endsWithNewline = true;
    }
    if (start < text.length) {
      lines.push(text.slice(start));
      if (lines.length > maxLines) {
        lines.length = maxLines;
        return { lines, endsWithNewline: false, overLimit: true };
      }
      endsWithNewline = false;
    }
    return {
      lines,
      endsWithNewline: endsWithNewline && text.length > 0,
      overLimit: false
    };
  }

  function fallbackPreviewLines(text, options) {
    const scanChars = Math.min(text.length, 256 * 1024);
    const preview = text.slice(0, scanChars);
    const lineLimit = Math.min(options.maxLines, options.maxOutputLines, 200);
    const split = splitLinesBounded(preview, lineLimit);
    return {
      lines: split.lines,
      sampled: scanChars < text.length || split.overLimit
    };
  }

  function truncateDisplayLine(text, maxChars) {
    if (text.length <= maxChars) {
      return { text, truncated: false, fullLength: text.length };
    }
    let index = 0;
    let count = 0;
    while (index < text.length && count < maxChars) {
      const code = text.codePointAt(index);
      index += code > 0xffff ? 2 : 1;
      count += 1;
    }
    if (index >= text.length) {
      return { text, truncated: false, fullLength: text.length };
    }
    return {
      text: `${text.slice(0, index)}…`,
      truncated: true,
      fullLength: text.length
    };
  }

  function renderDiffLineHtml(line) {
    const type = ["equal", "add", "remove"].includes(line.type)
      ? line.type
      : "equal";
    const marker = type === "add" ? "+" : type === "remove" ? "-" : " ";
    const oldLine = Number.isInteger(line.oldLine) ? String(line.oldLine) : "";
    const newLine = Number.isInteger(line.newLine) ? String(line.newLine) : "";
    return `<div class="od-diff-line is-${type}" role="listitem" data-diff-type="${type}" data-old-line="${oldLine}" data-new-line="${newLine}">` +
      `<span class="od-diff-marker" aria-hidden="true">${marker}</span>` +
      `<span class="od-diff-numbers" aria-hidden="true"><span>${oldLine}</span><span>${newLine}</span></span>` +
      `<code class="od-diff-text">${escapeHtml(line.text)}</code>` +
      "</div>";
  }

  function renderDiffHtml(result) {
    const stats = result.stats;
    const stateClass = result.allEqual
      ? "is-empty"
      : result.truncated
        ? "is-truncated"
        : "is-ready";
    const summary = `<div class="od-diff-summary">` +
      `<strong>文本差异</strong>` +
      `<span>新增 ${Number(stats.addedLines) || 0} 行 · 删除 ${Number(stats.removedLines) || 0} 行 · ${Number(result.hunks.length) || 0} 个差异块</span>` +
      `</div>`;
    const notice = result.truncated
      ? `<div class="od-diff-limit" role="status">差异已简化或截断${result.limit ? ` · 限制：${escapeHtml(result.limit)}` : ""}</div>`
      : "";
    let body = "";
    if (result.hunks.length) {
      body = `<div class="od-diff-hunks">${result.hunks.map((hunk) => {
        const oldStart = Number(hunk.oldStart) || 0;
        const oldCount = Number(hunk.oldCount) || 0;
        const newStart = Number(hunk.newStart) || 0;
        const newCount = Number(hunk.newCount) || 0;
        const header = `@@ -${oldStart},${oldCount} +${newStart},${newCount} @@`;
        return `<section class="od-diff-hunk" data-hunk-id="${escapeHtml(hunk.id)}">` +
          `<div class="od-diff-hunk-head">${escapeHtml(header)}</div>` +
          `<div class="od-diff-lines" role="list">${hunk.lines.map((line) => line.html).join("")}</div>` +
          "</section>";
      }).join("")}</div>`;
    } else if (result.allEqual) {
      body = `<div class="od-diff-empty">两侧文本没有行级差异</div>`;
    } else {
      body = `<div class="od-diff-empty">没有可显示的差异行</div>`;
    }
    return `<section class="od-diff-panel ${stateClass}" data-diff-fallback="${result.fallback ? "true" : "false"}" data-diff-truncated="${result.truncated ? "true" : "false"}" aria-label="文本差异">` +
      `${summary}${notice}${body}</section>`;
  }

  function createDiffLine(type, oldLine, newLine, text) {
    const line = {
      type,
      oldLine: Number.isInteger(oldLine) ? oldLine : null,
      newLine: Number.isInteger(newLine) ? newLine : null,
      text
    };
    line.html = renderDiffLineHtml(line);
    return line;
  }

  function finalizeHunk(hunk, index) {
    const lines = Array.isArray(hunk.lines) ? hunk.lines : [];
    const oldCount = lines.filter((line) => line.oldLine !== null).length;
    const newCount = lines.filter((line) => line.newLine !== null).length;
    const oldStart = Number.isInteger(hunk.oldStart) ? hunk.oldStart : 0;
    const newStart = Number.isInteger(hunk.newStart) ? hunk.newStart : 0;
    return {
      id: hunk.id || `hunk-${index + 1}`,
      oldStart,
      oldCount,
      newStart,
      newCount,
      header: `@@ -${oldStart},${oldCount} +${newStart},${newCount} @@`,
      lines
    };
  }

  function buildHunksFromOps(ops, contextLines) {
    if (!ops.some((line) => line.type !== "equal")) return [];
    const oldBefore = new Array(ops.length);
    const newBefore = new Array(ops.length);
    let oldSeen = 0;
    let newSeen = 0;
    for (let index = 0; index < ops.length; index += 1) {
      oldBefore[index] = oldSeen;
      newBefore[index] = newSeen;
      if (ops[index].oldLine !== null) oldSeen += 1;
      if (ops[index].newLine !== null) newSeen += 1;
    }
    const ranges = [];
    let cursor = 0;
    while (cursor < ops.length) {
      while (cursor < ops.length && ops[cursor].type === "equal") cursor += 1;
      if (cursor >= ops.length) break;
      const changeStart = cursor;
      while (cursor < ops.length && ops[cursor].type !== "equal") cursor += 1;
      const changeEnd = cursor;
      const start = Math.max(0, changeStart - contextLines);
      const end = Math.min(ops.length, changeEnd + contextLines);
      if (ranges.length && start <= ranges[ranges.length - 1].end) {
        ranges[ranges.length - 1].end = Math.max(ranges[ranges.length - 1].end, end);
      } else {
        ranges.push({ start, end });
      }
    }
    return ranges.map((range, index) => {
      const lines = ops.slice(range.start, range.end).map((line) => ({
        ...line
      }));
      const oldCount = lines.filter((line) => line.oldLine !== null).length;
      const newCount = lines.filter((line) => line.newLine !== null).length;
      const oldStart = oldCount > 0 ? oldBefore[range.start] + 1 : oldBefore[range.start];
      const newStart = newCount > 0 ? newBefore[range.start] + 1 : newBefore[range.start];
      return {
        id: `hunk-${index + 1}`,
        oldStart,
        newStart,
        oldCount,
        newCount,
        lines
      };
    });
  }

  function lcsLineOps(oldLines, newLines) {
    const oldCount = oldLines.length;
    const newCount = newLines.length;
    if (oldCount === 0) {
      return newLines.map((text) => ({ type: "add", text }));
    }
    if (newCount === 0) {
      return oldLines.map((text) => ({ type: "remove", text }));
    }
    const columns = newCount + 1;
    const table = new Uint32Array((oldCount + 1) * columns);
    for (let oldIndex = 1; oldIndex <= oldCount; oldIndex += 1) {
      const row = oldIndex * columns;
      const previousRow = (oldIndex - 1) * columns;
      const oldLine = oldLines[oldIndex - 1];
      for (let newIndex = 1; newIndex <= newCount; newIndex += 1) {
        if (oldLine === newLines[newIndex - 1]) {
          table[row + newIndex] = table[previousRow + newIndex - 1] + 1;
        } else {
          const removeScore = table[previousRow + newIndex];
          const addScore = table[row + newIndex - 1];
          table[row + newIndex] = removeScore >= addScore ? removeScore : addScore;
        }
      }
    }
    const reversed = [];
    let oldIndex = oldCount;
    let newIndex = newCount;
    while (oldIndex > 0 || newIndex > 0) {
      if (oldIndex > 0 && newIndex > 0 &&
          oldLines[oldIndex - 1] === newLines[newIndex - 1]) {
        reversed.push({ type: "equal", text: oldLines[oldIndex - 1] });
        oldIndex -= 1;
        newIndex -= 1;
      } else if (oldIndex > 0 &&
          (newIndex === 0 ||
            table[(oldIndex - 1) * columns + newIndex] >
              table[oldIndex * columns + newIndex - 1])) {
        reversed.push({ type: "remove", text: oldLines[oldIndex - 1] });
        oldIndex -= 1;
      } else if (newIndex > 0) {
        reversed.push({ type: "add", text: newLines[newIndex - 1] });
        newIndex -= 1;
      } else {
        reversed.push({ type: "remove", text: oldLines[oldIndex - 1] });
        oldIndex -= 1;
      }
    }
    reversed.reverse();
    return reversed;
  }

  function assembleDiffOps(oldLines, newLines, prefixCount, suffixCount, middleOps) {
    const ops = [];
    for (let index = 0; index < prefixCount; index += 1) {
      ops.push({
        type: "equal",
        oldLine: index + 1,
        newLine: index + 1,
        text: oldLines[index]
      });
    }
    let oldNumber = prefixCount + 1;
    let newNumber = prefixCount + 1;
    for (const operation of middleOps) {
      if (operation.type === "equal") {
        ops.push({
          type: "equal",
          oldLine: oldNumber,
          newLine: newNumber,
          text: operation.text
        });
        oldNumber += 1;
        newNumber += 1;
      } else if (operation.type === "remove") {
        ops.push({
          type: "remove",
          oldLine: oldNumber,
          newLine: null,
          text: operation.text
        });
        oldNumber += 1;
      } else {
        ops.push({
          type: "add",
          oldLine: null,
          newLine: newNumber,
          text: operation.text
        });
        newNumber += 1;
      }
    }
    const oldSuffixStart = oldLines.length - suffixCount;
    const newSuffixStart = newLines.length - suffixCount;
    for (let offset = 0; offset < suffixCount; offset += 1) {
      ops.push({
        type: "equal",
        oldLine: oldSuffixStart + offset + 1,
        newLine: newSuffixStart + offset + 1,
        text: oldLines[oldSuffixStart + offset]
      });
    }
    return ops;
  }

  function applyStructuralOutputLimits(hunks, options, addLimit) {
    if (hunks.length > options.maxHunks) addLimit("output-hunks");
    const selected = hunks.slice(0, options.maxHunks);
    const output = [];
    let remaining = options.maxOutputLines;
    let lineCut = false;
    for (const hunk of selected) {
      if (remaining <= 0) {
        lineCut = true;
        break;
      }
      const lines = hunk.lines.slice(0, remaining);
      if (lines.length < hunk.lines.length) lineCut = true;
      if (lines.length) {
        output.push({
          ...hunk,
          lines
        });
      }
      remaining -= lines.length;
      if (lineCut) break;
    }
    if (lineCut) addLimit("output-lines");
    return output;
  }

  function applyDisplayTruncation(hunks, options, addLimit) {
    let anyTruncated = false;
    const result = hunks.map((hunk, hunkIndex) => ({
      ...hunk,
      id: `hunk-${hunkIndex + 1}`,
      lines: hunk.lines.map((line) => {
        const display = truncateDisplayLine(line.text, options.maxLineChars);
        if (display.truncated) anyTruncated = true;
        const next = createDiffLine(
          line.type,
          line.oldLine,
          line.newLine,
          display.text
        );
        next.textTruncated = display.truncated;
        if (display.truncated) next.fullLength = display.fullLength;
        return next;
      })
    }));
    if (anyTruncated) addLimit("line-length");
    return result;
  }

  function sliceHunkPrefix(hunks, maxLines) {
    if (maxLines <= 0) return [];
    const result = [];
    let remaining = maxLines;
    for (const hunk of hunks) {
      if (remaining <= 0) break;
      const lines = hunk.lines.slice(0, remaining);
      if (!lines.length) break;
      result.push({
        ...hunk,
        lines
      });
      remaining -= lines.length;
    }
    return result.map((hunk, index) => finalizeHunk(hunk, index));
  }

  function cloneLimits(limits) {
    return limits.slice();
  }

  function diffText(oldInput, newInput, optionsInput) {
    const options = normalizeDiffOptions(optionsInput);
    const oldText = oldInput === undefined || oldInput === null
      ? ""
      : String(oldInput);
    const newText = newInput === undefined || newInput === null
      ? ""
      : String(newInput);
    const oldByteInfo = boundedUtf8Bytes(oldText, options.maxTextBytes);
    const newByteInfo = boundedUtf8Bytes(newText, options.maxTextBytes);
    const limits = [];
    const addLimit = (reason) => {
      if (reason && !limits.includes(reason)) limits.push(reason);
    };
    let fallback = false;
    let sampled = false;
    let oldLines = [];
    let newLines = [];
    let oldEndsWithNewline = false;
    let newEndsWithNewline = false;
    let middleCells = 0;
    let operationCount = 0;
    let candidateHunks = [];
    let addedLines = 0;
    let removedLines = 0;
    let equalLines = 0;
    let allEqual = false;

    if (oldByteInfo.exceeded || newByteInfo.exceeded) {
      fallback = true;
      addLimit("input-size");
      const oldPreview = fallbackPreviewLines(oldText, options);
      const newPreview = fallbackPreviewLines(newText, options);
      oldLines = oldPreview.lines;
      newLines = newPreview.lines;
      sampled = oldPreview.sampled || newPreview.sampled;
    } else {
      const oldSplit = splitLinesBounded(oldText, options.maxLines);
      const newSplit = splitLinesBounded(newText, options.maxLines);
      oldEndsWithNewline = oldSplit.endsWithNewline;
      newEndsWithNewline = newSplit.endsWithNewline;
      if (oldSplit.overLimit || newSplit.overLimit) {
        fallback = true;
        addLimit("line-limit");
        oldLines = oldSplit.lines.slice(0, Math.min(options.maxOutputLines, 200));
        newLines = newSplit.lines.slice(0, Math.min(options.maxOutputLines, 200));
        sampled = oldSplit.lines.length >= options.maxLines ||
          newSplit.lines.length >= options.maxLines;
      } else {
        oldLines = oldSplit.lines;
        newLines = newSplit.lines;
      }
    }

    if (!fallback) {
      let prefix = 0;
      while (prefix < oldLines.length && prefix < newLines.length &&
          oldLines[prefix] === newLines[prefix]) {
        prefix += 1;
      }
      let suffix = 0;
      while (suffix < oldLines.length - prefix &&
          suffix < newLines.length - prefix &&
          oldLines[oldLines.length - 1 - suffix] ===
            newLines[newLines.length - 1 - suffix]) {
        suffix += 1;
      }
      const middleOld = oldLines.slice(prefix, oldLines.length - suffix);
      const middleNew = newLines.slice(prefix, newLines.length - suffix);
      middleCells = (middleOld.length + 1) * (middleNew.length + 1);
      operationCount = middleOld.length + middleNew.length;
      if (middleCells > options.maxCells) {
        fallback = true;
        addLimit("cell-limit");
      } else if (operationCount > options.maxOperations) {
        fallback = true;
        addLimit("complexity-limit");
      } else {
        const middleOps = lcsLineOps(middleOld, middleNew);
        const ops = assembleDiffOps(
          oldLines,
          newLines,
          prefix,
          suffix,
          middleOps
        );
        operationCount = ops.length;
        equalLines = ops.filter((line) => line.type === "equal").length;
        addedLines = ops.filter((line) => line.type === "add").length;
        removedLines = ops.filter((line) => line.type === "remove").length;
        allEqual = addedLines === 0 && removedLines === 0;
        if (!allEqual) {
          candidateHunks = buildHunksFromOps(ops, options.contextLines);
          candidateHunks = applyStructuralOutputLimits(
            candidateHunks,
            options,
            addLimit
          );
          candidateHunks = applyDisplayTruncation(
            candidateHunks,
            options,
            addLimit
          ).map((hunk, index) => finalizeHunk(hunk, index));
        }
      }
    }

    if (fallback) {
      addedLines = newLines.length;
      removedLines = oldLines.length;
      equalLines = 0;
      allEqual = false;
      operationCount = oldLines.length + newLines.length;
      const displayLines = [];
      let remaining = options.maxOutputLines;
      let cut = false;
      for (let index = 0; index < oldLines.length; index += 1) {
        if (remaining <= 0) {
          cut = true;
          break;
        }
        const display = truncateDisplayLine(oldLines[index], options.maxLineChars);
        if (display.truncated) addLimit("line-length");
        const line = createDiffLine("remove", index + 1, null, display.text);
        line.textTruncated = display.truncated;
        if (display.truncated) line.fullLength = display.fullLength;
        displayLines.push(line);
        remaining -= 1;
      }
      for (let index = 0; index < newLines.length; index += 1) {
        if (remaining <= 0) {
          cut = true;
          break;
        }
        const display = truncateDisplayLine(newLines[index], options.maxLineChars);
        if (display.truncated) addLimit("line-length");
        const line = createDiffLine("add", null, index + 1, display.text);
        line.textTruncated = display.truncated;
        if (display.truncated) line.fullLength = display.fullLength;
        displayLines.push(line);
        remaining -= 1;
      }
      if (cut) addLimit("output-lines");
      if (displayLines.length) {
        candidateHunks = [finalizeHunk({
          id: "hunk-1",
          oldStart: oldLines.length ? 1 : 0,
          newStart: newLines.length ? 1 : 0,
          lines: displayLines
        }, 0)];
      }
    }

    const baseStats = {
      algorithm: fallback ? "coarse-fallback" : "lcs",
      oldLines: oldLines.length,
      newLines: newLines.length,
      equalLines,
      addedLines,
      removedLines,
      changedLines: addedLines + removedLines,
      cells: middleCells,
      operations: operationCount,
      oldBytes: oldByteInfo.bytes,
      newBytes: newByteInfo.bytes,
      oldEndsWithNewline,
      newEndsWithNewline,
      eofNewlineChanged: oldEndsWithNewline !== newEndsWithNewline,
      sampled
    };

    function finalizeResult(hunksInput, limitList) {
      const hunks = hunksInput.map((hunk, index) => finalizeHunk(hunk, index));
      const truncated = Boolean(fallback || limitList.length);
      const limit = limitList[0] || "";
      const lines = [];
      let truncatedTextLines = 0;
      hunks.forEach((hunk, hunkIndex) => {
        hunk.lines.forEach((line) => {
          if (line.textTruncated) truncatedTextLines += 1;
          lines.push({ ...line, hunkIndex });
        });
      });
      const stats = {
        ...baseStats,
        hunks: hunks.length,
        outputHunks: hunks.length,
        outputLines: lines.length,
        outputBytes: 0,
        truncatedTextLines
      };
      const result = {
        ok: true,
        fallback,
        truncated,
        limit,
        limits: cloneLimits(limitList),
        allEqual,
        hunks,
        lines,
        stats,
        html: ""
      };
      result.html = renderDiffHtml(result);
      result.stats.outputBytes = utf8ByteLength(result.html);
      return result;
    }

    const full = finalizeResult(candidateHunks, limits);
    if (full.stats.outputBytes <= options.maxOutputBytes) {
      return full;
    }
    const totalCandidateLines = candidateHunks.reduce(
      (sum, hunk) => sum + hunk.lines.length,
      0
    );
    const byteLimits = cloneLimits(limits);
    addLimitTo(byteLimits, "output-bytes");

    let low = 0;
    let high = Math.max(-1, totalCandidateLines - 1);
    let best = null;
    while (low <= high) {
      const middle = Math.floor((low + high) / 2);
      const candidate = finalizeResult(
        sliceHunkPrefix(candidateHunks, middle),
        byteLimits
      );
      if (candidate.stats.outputBytes <= options.maxOutputBytes) {
        best = candidate;
        low = middle + 1;
      } else {
        high = middle - 1;
      }
    }
    if (best) return best;

    if (allEqual) {
      const emptyHtml = `<section class="od-diff-panel is-empty is-truncated" data-diff-fallback="${fallback ? "true" : "false"}" data-diff-truncated="true"><div class="od-diff-empty">两侧文本没有行级差异</div></section>`;
      return {
        ok: true,
        fallback,
        truncated: true,
        limit: byteLimits[0] || "output-bytes",
        limits: byteLimits,
        allEqual: true,
        hunks: [],
        lines: [],
        stats: {
          ...baseStats,
          hunks: 0,
          outputHunks: 0,
          outputLines: 0,
          outputBytes: utf8ByteLength(emptyHtml),
          truncatedTextLines: 0
        },
        html: emptyHtml
      };
    }

    const minimalHtml = `<section class="od-diff-panel is-truncated" data-diff-fallback="${fallback ? "true" : "false"}" data-diff-truncated="true"><div class="od-diff-empty">差异输出已截断</div></section>`;
    const minimalStats = {
      ...baseStats,
      hunks: 0,
      outputHunks: 0,
      outputLines: 0,
      outputBytes: utf8ByteLength(minimalHtml),
      truncatedTextLines: 0
    };
    return {
      ok: true,
      fallback,
      truncated: true,
      limit: byteLimits[0] || "output-bytes",
      limits: byteLimits,
      allEqual: false,
      hunks: [],
      lines: [],
      stats: minimalStats,
      html: minimalHtml
    };
  }

  function addLimitTo(list, reason) {
    if (!list.includes(reason)) list.push(reason);
  }

  function normalizeSelections(selections, textLengthInput, options = {}) {
    if (typeof textLengthInput === "string" &&
        utf8ByteLength(textLengthInput, MAX_TEXT_BYTES) > MAX_TEXT_BYTES) {
      throw makeError(RangeError, "TEXT_LIMIT", "文本不能超过 2 MiB");
    }
    const textLength = typeof textLengthInput === "string"
      ? textLengthInput.length
      : Number(textLengthInput);
    if (!Number.isInteger(textLength) || textLength < 0) {
      throw invalidSelection("文本长度无效");
    }
    if (!Array.isArray(selections) || !selections.length) {
      throw invalidSelection("至少需要一个光标或选区");
    }
    const cursorLimit = clampInt(
      options.cursorLimit ?? options.maxCursors,
      1,
      MAX_CURSORS,
      MAX_CURSORS
    );
    if (selections.length > cursorLimit) {
      throw makeError(RangeError, "SELECTION_LIMIT", `光标数量不能超过 ${cursorLimit}`);
    }
    const normalized = selections.map((selection) => {
      if (!selection || typeof selection !== "object" || Array.isArray(selection)) {
        throw invalidSelection();
      }
      let start;
      let end;
      if ("anchor" in selection || "head" in selection) {
        start = selection.anchor;
        end = selection.head;
      } else {
        start = selection.start;
        end = selection.end;
      }
      if (!Number.isInteger(start) || !Number.isInteger(end) ||
          start < 0 || end < 0 || start > textLength || end > textLength) {
        throw invalidSelection(`光标位置必须在 0-${textLength} 范围内`);
      }
      return { start: Math.min(start, end), end: Math.max(start, end) };
    });
    normalized.sort((left, right) => left.start - right.start || left.end - right.end);
    for (let index = 0; index < normalized.length; index += 1) {
      if (index === 0) continue;
      const previous = normalized[index - 1];
      const current = normalized[index];
      const previousEmpty = previous.start === previous.end;
      const currentEmpty = current.start === current.end;
      if (previousEmpty && currentEmpty && previous.start === current.start) {
        throw makeError(RangeError, "OVERLAPPING_SELECTIONS", "存在重复光标");
      }
      if (!previousEmpty && !currentEmpty) {
        if (current.start < previous.end) {
          throw makeError(RangeError, "OVERLAPPING_SELECTIONS", "选区不能相互重叠");
        }
      } else {
        const point = previousEmpty ? previous.start : current.start;
        const range = previousEmpty ? current : previous;
        if (point >= range.start && point <= range.end) {
          throw makeError(RangeError, "OVERLAPPING_SELECTIONS", "光标不能位于其他选区内");
        }
      }
    }
    return normalized;
  }

  function cloneSelections(selections) {
    return selections.map((selection) => ({
      start: selection.start,
      end: selection.end
    }));
  }

  function getLineInfos(text) {
    const lines = [];
    let start = 0;
    for (let index = 0; index < text.length; index += 1) {
      if (text.charCodeAt(index) !== 10) continue;
      const end = index > start && text.charCodeAt(index - 1) === 13
        ? index - 1
        : index;
      lines.push({ start, end });
      start = index + 1;
    }
    let finalEnd = text.length;
    if (finalEnd > start && text.charCodeAt(finalEnd - 1) === 13) finalEnd -= 1;
    lines.push({ start, end: finalEnd });
    return lines;
  }

  function offsetAtColumn(text, lineInfo, column) {
    let offset = lineInfo.start;
    let count = 0;
    while (offset < lineInfo.end && count < column) {
      const code = text.codePointAt(offset);
      offset += code > 0xffff ? 2 : 1;
      count += 1;
    }
    return offset;
  }

  function lineColumnAtOffset(textInput, offsetInput) {
    if (typeof textInput !== "string") throw invalidText();
    const text = textInput;
    if (utf8ByteLength(text, MAX_TEXT_BYTES) > MAX_TEXT_BYTES) {
      throw makeError(RangeError, "TEXT_LIMIT", "文本不能超过 2 MiB");
    }
    if (!Number.isInteger(offsetInput) || offsetInput < 0 || offsetInput > text.length) {
      throw makeError(RangeError, "INVALID_OFFSET", "文本偏移量无效");
    }
    let offset = offsetInput;
    if (offset > 0 && offset < text.length) {
      const code = text.charCodeAt(offset);
      const previous = text.charCodeAt(offset - 1);
      if (code >= 0xdc00 && code <= 0xdfff &&
          previous >= 0xd800 && previous <= 0xdbff) {
        offset -= 1;
      }
    }
    let line = 0;
    let lineStart = 0;
    for (let index = 0; index < offset; index += 1) {
      if (text.charCodeAt(index) === 10) {
        line += 1;
        lineStart = index + 1;
      }
    }
    let column = 0;
    let cursor = lineStart;
    while (cursor < offset) {
      const code = text.codePointAt(cursor);
      cursor += code > 0xffff ? 2 : 1;
      column += 1;
    }
    return { line, column, offset };
  }

  function columnSelections(textInput, rangeInput, options = {}) {
    if (typeof textInput !== "string") throw invalidText();
    const text = textInput;
    if (utf8ByteLength(text, MAX_TEXT_BYTES) > MAX_TEXT_BYTES) {
      throw makeError(RangeError, "TEXT_LIMIT", "文本不能超过 2 MiB");
    }
    if (!rangeInput || typeof rangeInput !== "object") {
      throw makeError(RangeError, "INVALID_RANGE", "列选择范围无效");
    }
    let startLine;
    let endLine;
    let startColumn;
    let endColumn;
    if (rangeInput.from && rangeInput.to &&
        typeof rangeInput.from === "object" &&
        typeof rangeInput.to === "object") {
      startLine = rangeInput.from.line;
      startColumn = rangeInput.from.column;
      endLine = rangeInput.to.line;
      endColumn = rangeInput.to.column;
    } else {
      startLine = rangeInput.startLine;
      endLine = rangeInput.endLine;
      startColumn = rangeInput.startColumn;
      endColumn = rangeInput.endColumn;
    }
    if (![startLine, endLine, startColumn, endColumn].every(Number.isInteger) ||
        startLine < 0 || endLine < 0 || startColumn < 0 || endColumn < 0) {
      throw makeError(RangeError, "INVALID_RANGE", "列选择行列必须是非负整数");
    }
    const cursorLimit = clampInt(
      options.cursorLimit ?? options.maxCursors,
      1,
      MAX_CURSORS,
      MAX_CURSORS
    );
    const fromLine = Math.min(startLine, endLine);
    const toLine = Math.max(startLine, endLine);
    const fromColumn = Math.min(startColumn, endColumn);
    const toColumn = Math.max(startColumn, endColumn);
    const lines = getLineInfos(text);
    if (toLine >= lines.length) {
      throw makeError(RangeError, "INVALID_RANGE", "列选择行号超出文本范围");
    }
    const lineCount = toLine - fromLine + 1;
    if (lineCount > cursorLimit) {
      throw makeError(RangeError, "SELECTION_LIMIT", `光标数量不能超过 ${cursorLimit}`);
    }
    const selections = [];
    for (let line = fromLine; line <= toLine; line += 1) {
      const lineInfo = lines[line];
      selections.push({
        start: offsetAtColumn(text, lineInfo, fromColumn),
        end: offsetAtColumn(text, lineInfo, toColumn)
      });
    }
    return selections;
  }

  function rectangularPastePlan(
    textInput,
    selectionsInput,
    clipboardInput,
    options = {}
  ) {
    if (typeof textInput !== "string") throw invalidText();
    const text = textInput;
    if (utf8ByteLength(text, MAX_TEXT_BYTES) > MAX_TEXT_BYTES) {
      throw makeError(RangeError, "TEXT_LIMIT", "文本不能超过 2 MiB");
    }
    if (typeof clipboardInput !== "string") {
      throw makeError(TypeError, "INVALID_CLIPBOARD", "剪贴板内容必须是字符串");
    }
    if (utf8ByteLength(clipboardInput, MAX_TEXT_BYTES) > MAX_TEXT_BYTES) {
      throw makeError(RangeError, "TEXT_LIMIT", "剪贴板内容不能超过 2 MiB");
    }
    const cursorLimit = clampInt(
      options.cursorLimit ?? options.maxCursors,
      1,
      MAX_CURSORS,
      MAX_CURSORS
    );
    const selections = normalizeSelections(selectionsInput, text.length, {
      cursorLimit
    });
    const normalizedClipboard = clipboardInput.replace(/\r\n?/g, "\n");
    const lines = normalizedClipboard.split("\n");
    const lineCount = lines.length;
    const selectionCount = selections.length;
    const multiline = lineCount > 1;
    const assignments = selections.map((selection, index) => {
      let replacement = "";
      let skip = false;
      if (!multiline) {
        replacement = lines[0];
      } else if (index < selectionCount - 1) {
        if (index < lineCount) replacement = lines[index];
        else skip = true;
      } else if (index < lineCount) {
        replacement = lines.slice(index).join("\n");
      } else {
        skip = true;
      }
      const position = lineColumnAtOffset(text, selection.start);
      return {
        selectionIndex: index,
        selection: { start: selection.start, end: selection.end },
        line: position.line,
        column: position.column,
        text: replacement,
        skip,
        selectedLength: selection.end - selection.start
      };
    });
    const appendedCount = multiline && lineCount > selectionCount
      ? lineCount - selectionCount
      : 0;
    const skippedCount = assignments.filter((assignment) => assignment.skip).length;
    return {
      ok: true,
      multiline,
      lineCount,
      selectionCount,
      appendedCount,
      skippedCount,
      assignments
    };
  }

  function previousCodePointStart(text, offset) {
    if (offset <= 0) return 0;
    const low = text.charCodeAt(offset - 1);
    if (offset >= 2 && low >= 0xdc00 && low <= 0xdfff) {
      const high = text.charCodeAt(offset - 2);
      if (high >= 0xd800 && high <= 0xdbff) return offset - 2;
    }
    return offset - 1;
  }

  function nextCodePointEnd(text, offset) {
    if (offset >= text.length) return text.length;
    const code = text.charCodeAt(offset);
    if (code >= 0xd800 && code <= 0xdbff && offset + 1 < text.length) {
      const low = text.charCodeAt(offset + 1);
      if (low >= 0xdc00 && low <= 0xdfff) return offset + 2;
    }
    return offset + 1;
  }

  function isWordOffset(text, offset) {
    if (offset < 0 || offset >= text.length) return false;
    const code = text.codePointAt(offset);
    return WORD_CHAR.test(String.fromCodePoint(code));
  }

  function scanWordForward(text, offset) {
    let end = offset;
    while (end < text.length && isWordOffset(text, end)) {
      end = nextCodePointEnd(text, end);
    }
    return end;
  }

  function scanWordBackward(text, offset) {
    let start = offset;
    while (start > 0) {
      const previous = previousCodePointStart(text, start);
      if (!isWordOffset(text, previous)) break;
      start = previous;
    }
    return start;
  }

  function wordRangeAt(text, offset) {
    if (!text) return null;
    if (isWordOffset(text, offset)) {
      return {
        start: scanWordBackward(text, offset),
        end: scanWordForward(text, offset)
      };
    }
    if (offset > 0) {
      const previous = previousCodePointStart(text, offset);
      if (isWordOffset(text, previous)) {
        return {
          start: scanWordBackward(text, previous),
          end: scanWordForward(text, previous)
        };
      }
    }
    let cursor = offset;
    while (cursor < text.length && !isWordOffset(text, cursor)) {
      cursor = nextCodePointEnd(text, cursor);
    }
    if (cursor >= text.length) return null;
    return {
      start: cursor,
      end: scanWordForward(text, cursor)
    };
  }

  function createMultiCursorModel(initialText = "", optionsInput = {}) {
    if (typeof initialText !== "string") throw invalidText();
    const options = optionsInput && typeof optionsInput === "object"
      ? optionsInput
      : {};
    const textLimit = clampInt(
      options.maxTextBytes ?? options.textLimitBytes,
      1,
      MAX_TEXT_BYTES,
      MAX_TEXT_BYTES
    );
    const cursorLimit = clampInt(
      options.cursorLimit ?? options.maxCursors,
      1,
      MAX_CURSORS,
      MAX_CURSORS
    );
    const historyLimit = clampInt(
      options.historyLimit,
      1,
      HARD_HISTORY_LIMIT,
      DEFAULT_HISTORY_LIMIT
    );
    const historyByteLimit = clampInt(
      options.historyByteLimit,
      1,
      HARD_HISTORY_BYTES,
      DEFAULT_HISTORY_BYTES
    );
    let text = initialText;
    if (utf8ByteLength(text, textLimit) > textLimit) {
      throw makeError(RangeError, "TEXT_LIMIT", "文本超过允许的大小上限");
    }
    let selections = options.selections === undefined
      ? [{ start: 0, end: 0 }]
      : normalizeSelections(options.selections, text.length, { cursorLimit });
    let revision = 0;
    let undoStack = [];
    let redoStack = [];

    function snapshotCurrent() {
      return {
        text,
        selections: cloneSelections(selections),
        bytes: utf8ByteLength(text)
      };
    }

    function pruneStack(stack) {
      let total = stack.reduce((sum, item) => sum + item.bytes, 0);
      while (stack.length > historyLimit ||
          (stack.length > 1 && total > historyByteLimit)) {
        const removed = stack.shift();
        total -= removed.bytes;
      }
    }

    function stateSnapshot(extra = {}) {
      return {
        ok: true,
        text,
        selections: cloneSelections(selections),
        canUndo: undoStack.length > 0,
        canRedo: redoStack.length > 0,
        revision,
        ...extra
      };
    }

    function pushUndo() {
      undoStack.push(snapshotCurrent());
      pruneStack(undoStack);
      redoStack = [];
    }

    function applyOperations(operations, extra = {}, preservedOffsets = []) {
      let output = "";
      let sourceCursor = 0;
      const cursors = [];
      for (const operation of operations) {
        if (operation.start < sourceCursor) {
          throw makeError(RangeError, "OVERLAPPING_SELECTIONS", "编辑范围发生重叠");
        }
        output += text.slice(sourceCursor, operation.start);
        const insertionStart = output.length;
        const inserted = String(operation.insert ?? "");
        output += inserted;
        if (operation.cursor === "keep") {
          cursors.push({
            start: insertionStart,
            end: insertionStart + inserted.length
          });
        } else {
          const cursorOffset = operation.cursor === "start"
            ? insertionStart
            : insertionStart + inserted.length;
          cursors.push({ start: cursorOffset, end: cursorOffset });
        }
        sourceCursor = operation.end;
      }
      output += text.slice(sourceCursor);
      if (utf8ByteLength(output, textLimit) > textLimit) {
        throw makeError(RangeError, "TEXT_LIMIT", "编辑后的文本超过大小上限");
      }
      for (const originalOffset of preservedOffsets) {
        let mapped = originalOffset;
        let delta = 0;
        for (const operation of operations) {
          if (mapped < operation.start) break;
          if (mapped >= operation.end) {
            delta += String(operation.insert ?? "").length -
              (operation.end - operation.start);
            continue;
          }
          mapped = operation.start + delta;
          delta = 0;
          break;
        }
        const position = mapped + delta;
        cursors.push({ start: position, end: position });
      }
      const nextSelections = [];
      for (const cursor of cursors.sort((left, right) => left.start - right.start)) {
        const last = nextSelections[nextSelections.length - 1];
        if (last && last.start === cursor.start && last.end === cursor.end) continue;
        nextSelections.push(cursor);
      }
      if (!nextSelections.length) {
        nextSelections.push({ start: 0, end: 0 });
      }
      let changed = output !== text;
      if (changed) {
        pushUndo();
        text = output;
      }
      selections = nextSelections;
      if (changed) revision += 1;
      return stateSnapshot({
        ...extra,
        changed
      });
    }

    function setSelections(nextSelections) {
      const normalized = normalizeSelections(nextSelections, text.length, {
        cursorLimit
      });
      const before = JSON.stringify(selections);
      const changed = before !== JSON.stringify(normalized);
      selections = normalized;
      if (changed) revision += 1;
      return stateSnapshot({ changed });
    }

    function replacementResolver(replacement) {
      if (typeof replacement === "string") {
        return () => replacement;
      }
      if (Array.isArray(replacement)) {
        if (replacement.length !== selections.length ||
            replacement.some((item) => typeof item !== "string")) {
          throw makeError(
            TypeError,
            "INVALID_REPLACEMENT",
            "替换数组长度必须与选区数量一致且全部为字符串"
          );
        }
        return (_selection, index) => replacement[index];
      }
      if (typeof replacement === "function") {
        return (selection, index) => {
          const value = replacement({ ...selection }, index, text);
          if (typeof value !== "string") {
            throw makeError(
              TypeError,
              "INVALID_REPLACEMENT",
              "替换回调必须返回字符串"
            );
          }
          return value;
        };
      }
      throw makeError(
        TypeError,
        "INVALID_REPLACEMENT",
        "替换内容必须是字符串、字符串数组或回调"
      );
    }

    function replaceSelections(replacement) {
      const resolve = replacementResolver(replacement);
      const operations = selections.map((selection, index) => ({
        start: selection.start,
        end: selection.end,
        insert: resolve(selection, index),
        cursor: "end"
      }));
      return applyOperations(operations, { operation: "replace" });
    }

    function pasteRectangular(clipboardText) {
      const plan = rectangularPastePlan(text, selections, clipboardText, {
        cursorLimit
      });
      const operations = plan.assignments.map((assignment) => {
        const selection = selections[assignment.selectionIndex];
        const inserted = assignment.skip
          ? text.slice(selection.start, selection.end)
          : assignment.text;
        return {
          start: selection.start,
          end: selection.end,
          insert: inserted,
          cursor: assignment.skip ? "keep" : "end"
        };
      });
      return applyOperations(operations, {
        operation: "paste-rectangular",
        paste: plan
      });
    }

    function insertText(value) {
      if (typeof value !== "string") {
        throw makeError(TypeError, "INVALID_TEXT", "插入内容必须是字符串");
      }
      return replaceSelections(value);
    }

    function deleteSelections(deleteOptions = {}) {
      const direction = deleteOptions.direction === undefined
        ? (deleteOptions.forward === true ? "forward" : "backward")
        : deleteOptions.direction;
      if (!["backward", "forward"].includes(direction)) {
        throw makeError(RangeError, "INVALID_ARGUMENT", "删除方向无效");
      }
      const ranges = [];
      const preservedOffsets = [];
      for (const selection of selections) {
        if (selection.end > selection.start) {
          ranges.push({ start: selection.start, end: selection.end });
          continue;
        }
        if (direction === "forward") {
          const end = nextCodePointEnd(text, selection.start);
          if (end > selection.start) {
            ranges.push({ start: selection.start, end });
          } else {
            preservedOffsets.push(selection.start);
          }
        } else {
          const start = previousCodePointStart(text, selection.start);
          if (start < selection.start) {
            ranges.push({ start, end: selection.start });
          } else {
            preservedOffsets.push(selection.start);
          }
        }
      }
      if (!ranges.length) {
        return stateSnapshot({ changed: false, deletedRanges: 0 });
      }
      ranges.sort((left, right) => left.start - right.start || left.end - right.end);
      const merged = [];
      for (const range of ranges) {
        const previous = merged[merged.length - 1];
        if (previous && range.start <= previous.end) {
          previous.end = Math.max(previous.end, range.end);
        } else {
          merged.push({ ...range });
        }
      }
      const operations = merged.map((range) => ({
        start: range.start,
        end: range.end,
        insert: "",
        cursor: "start"
      }));
      const deletedCharacters = merged.reduce(
        (sum, range) => sum + range.end - range.start,
        0
      );
      return applyOperations(operations, {
        operation: "delete",
        deletedRanges: merged.length,
        deletedCharacters
      }, preservedOffsets);
    }

    function overlapsAny(range) {
      return selections.some((selection) => {
        if (selection.start === selection.end) {
          return selection.start >= range.start && selection.start <= range.end;
        }
        return range.start < selection.end && range.end > selection.start;
      });
    }

    function findOccurrence(target, from) {
      let index = text.indexOf(target, from);
      while (index !== -1) {
        const range = { start: index, end: index + target.length };
        if (!overlapsAny(range)) return range;
        index = text.indexOf(target, index + 1);
      }
      return null;
    }

    function addNextOccurrence(occurrenceOptions = {}) {
      const wrap = occurrenceOptions.wrap !== false;
      const nonEmpty = selections.filter((selection) => selection.end > selection.start);
      if (!nonEmpty.length) {
        const rightmost = selections[selections.length - 1];
        const word = wordRangeAt(text, rightmost.start);
        if (!word || word.end <= word.start) {
          return stateSnapshot({
            added: false,
            changed: false,
            target: "",
            operation: "next-occurrence"
          });
        }
        selections = [{ start: word.start, end: word.end }];
        revision += 1;
        return stateSnapshot({
          added: true,
          changed: true,
          target: text.slice(word.start, word.end),
          operation: "next-occurrence"
        });
      }
      const anchor = nonEmpty[nonEmpty.length - 1];
      const target = text.slice(anchor.start, anchor.end);
      if (!target) {
        return stateSnapshot({
          added: false,
          changed: false,
          target,
          operation: "next-occurrence"
        });
      }
      let nextRange = findOccurrence(target, anchor.end);
      if (!nextRange && wrap) {
        nextRange = findOccurrence(target, 0);
      }
      if (!nextRange) {
        return stateSnapshot({
          added: false,
          changed: false,
          target,
          operation: "next-occurrence"
        });
      }
      if (selections.length >= cursorLimit) {
        throw makeError(RangeError, "SELECTION_LIMIT", `光标数量不能超过 ${cursorLimit}`);
      }
      selections = normalizeSelections(
        [...selections, nextRange],
        text.length,
        { cursorLimit }
      );
      revision += 1;
      return stateSnapshot({
        added: true,
        changed: true,
        target,
        operation: "next-occurrence"
      });
    }

    function selectColumns(range, columnOptions = {}) {
      const requestedLimit = Math.min(
        cursorLimit,
        clampInt(
          columnOptions.cursorLimit ?? columnOptions.maxCursors,
          1,
          MAX_CURSORS,
          cursorLimit
        )
      );
      const next = columnSelections(text, range, {
        cursorLimit: requestedLimit
      });
      return setSelections(next);
    }

    function undo() {
      if (!undoStack.length) {
        return stateSnapshot({ changed: false, operation: "undo" });
      }
      const current = snapshotCurrent();
      const previous = undoStack.pop();
      redoStack.push(current);
      pruneStack(redoStack);
      text = previous.text;
      selections = cloneSelections(previous.selections);
      revision += 1;
      return stateSnapshot({ changed: true, operation: "undo" });
    }

    function redo() {
      if (!redoStack.length) {
        return stateSnapshot({ changed: false, operation: "redo" });
      }
      const current = snapshotCurrent();
      const next = redoStack.pop();
      undoStack.push(current);
      pruneStack(undoStack);
      text = next.text;
      selections = cloneSelections(next.selections);
      revision += 1;
      return stateSnapshot({ changed: true, operation: "redo" });
    }

    return {
      getState: () => stateSnapshot(),
      getText: () => text,
      getSelections: () => cloneSelections(selections),
      setSelections,
      addNextOccurrence,
      selectNextOccurrence: addNextOccurrence,
      selectColumns,
      insertText,
      replaceSelections,
      pasteRectangular,
      deleteSelections,
      undo,
      redo,
      canUndo: () => undoStack.length > 0,
      canRedo: () => redoStack.length > 0,
      clearHistory() {
        undoStack = [];
        redoStack = [];
        revision += 1;
        return stateSnapshot({ changed: true });
      }
    };
  }

  function normalizeMergeOptions(optionsInput) {
    const source = optionsInput &&
      typeof optionsInput === "object" &&
      !Array.isArray(optionsInput)
      ? optionsInput
      : {};
    return {
      maxTextBytes: clampInt(
        source.maxTextBytes ?? source.textLimitBytes,
        1,
        MAX_TEXT_BYTES,
        MAX_TEXT_BYTES
      ),
      maxLines: clampInt(
        source.maxLines,
        1,
        HARD_DIFF_LIMITS.maxLines,
        HARD_DIFF_LIMITS.maxLines
      ),
      maxCells: clampInt(
        source.maxCells,
        1,
        HARD_DIFF_LIMITS.maxCells,
        HARD_DIFF_LIMITS.maxCells
      ),
      markers: source.markers !== false
    };
  }

  function splitMergeInput(text, maxLines) {
    const lines = [];
    if (!text.length) {
      return { lines, trailingNewline: false, overLimit: false };
    }
    const trailingNewline = text.charCodeAt(text.length - 1) === 10;
    let start = 0;
    for (let index = 0; index < text.length; index += 1) {
      if (text.charCodeAt(index) !== 10) continue;
      if (lines.length >= maxLines) {
        return { lines, trailingNewline, overLimit: true };
      }
      lines.push(text.slice(start, index));
      start = index + 1;
    }
    if (!trailingNewline) {
      if (lines.length >= maxLines) {
        return { lines, trailingNewline, overLimit: true };
      }
      lines.push(text.slice(start));
    }
    return { lines, trailingNewline, overLimit: false };
  }

  function mergeTextOutput(lines, trailingNewline) {
    const body = lines.join("\n");
    return trailingNewline ? `${body}\n` : body;
  }

  function mergeTrailingNewline(baseFlag, remoteFlag, localFlag) {
    if (remoteFlag === localFlag) return remoteFlag;
    if (remoteFlag === baseFlag) return localFlag;
    return remoteFlag;
  }

  function stringArraysEqual(left, right) {
    if (left.length !== right.length) return false;
    for (let index = 0; index < left.length; index += 1) {
      if (left[index] !== right[index]) return false;
    }
    return true;
  }

  function buildMergeChanges(baseLines, sideLines) {
    const operations = lcsLineOps(baseLines, sideLines);
    const changes = [];
    let baseIndex = 0;
    let sideIndex = 0;
    let operationIndex = 0;
    while (operationIndex < operations.length) {
      if (operations[operationIndex].type === "equal") {
        baseIndex += 1;
        sideIndex += 1;
        operationIndex += 1;
        continue;
      }
      const baseStart = baseIndex;
      const sideStart = sideIndex;
      while (operationIndex < operations.length &&
          operations[operationIndex].type !== "equal") {
        if (operations[operationIndex].type === "remove") baseIndex += 1;
        else sideIndex += 1;
        operationIndex += 1;
      }
      changes.push({
        baseStart,
        baseEnd: baseIndex,
        sideStart,
        sideEnd: sideIndex
      });
    }
    return changes;
  }

  function mergeChangeOverlapsCluster(change, cluster) {
    const changeIsPoint = change.baseStart === change.baseEnd;
    const clusterIsPoint = cluster.start === cluster.end;
    if (changeIsPoint && clusterIsPoint) {
      return change.baseStart === cluster.start;
    }
    if (changeIsPoint) {
      return change.baseStart > cluster.start &&
        change.baseStart < cluster.end;
    }
    if (clusterIsPoint) return false;
    return change.baseStart < cluster.end;
  }

  function buildMergeClusters(remoteChanges, localChanges) {
    const changes = [
      ...remoteChanges.map((change, index) => ({
        ...change,
        side: "remote",
        sideOrder: index
      })),
      ...localChanges.map((change, index) => ({
        ...change,
        side: "local",
        sideOrder: index
      }))
    ];
    changes.sort((left, right) => {
      if (left.baseStart !== right.baseStart) {
        return left.baseStart - right.baseStart;
      }
      const leftPoint = left.baseStart === left.baseEnd;
      const rightPoint = right.baseStart === right.baseEnd;
      if (leftPoint !== rightPoint) return leftPoint ? -1 : 1;
      if (left.baseEnd !== right.baseEnd) return left.baseEnd - right.baseEnd;
      if (left.side !== right.side) return left.side === "remote" ? -1 : 1;
      return left.sideOrder - right.sideOrder;
    });
    const clusters = [];
    for (const change of changes) {
      const current = clusters[clusters.length - 1];
      if (!current || !mergeChangeOverlapsCluster(change, current)) {
        clusters.push({
          start: change.baseStart,
          end: change.baseEnd,
          entries: [change]
        });
        continue;
      }
      current.start = Math.min(current.start, change.baseStart);
      current.end = Math.max(current.end, change.baseEnd);
      current.entries.push(change);
    }
    return clusters.map((cluster) => ({
      start: cluster.start,
      end: cluster.end,
      remote: cluster.entries
        .filter((entry) => entry.side === "remote")
        .sort((left, right) =>
          left.baseStart - right.baseStart ||
          left.sideStart - right.sideStart
        ),
      local: cluster.entries
        .filter((entry) => entry.side === "local")
        .sort((left, right) =>
          left.baseStart - right.baseStart ||
          left.sideStart - right.sideStart
        )
    }));
  }

  function mergeSegmentForRange(
    baseLines,
    sideLines,
    changes,
    start,
    end
  ) {
    const segment = [];
    let cursor = start;
    for (const change of changes) {
      if (change.baseStart > cursor) {
        appendMergeLines(segment, baseLines.slice(cursor, change.baseStart));
      }
      appendMergeLines(segment, sideLines.slice(change.sideStart, change.sideEnd));
      cursor = Math.max(cursor, change.baseEnd);
    }
    if (cursor < end) appendMergeLines(segment, baseLines.slice(cursor, end));
    return segment;
  }

  function appendMergeLines(target, lines) {
    for (const line of lines) target.push(line);
  }

  function appendMergeConflict(
    target,
    remoteSegment,
    localSegment,
    markers
  ) {
    if (markers) target.push("<<<<<<< 远端");
    appendMergeLines(target, remoteSegment);
    if (markers) target.push("=======");
    appendMergeLines(target, localSegment);
    if (markers) target.push(">>>>>>> 本地");
  }

  function mergeBlock(kind, baseStart, baseEnd, remoteStart, remoteEnd,
    localStart, localEnd) {
    return {
      kind,
      baseStart,
      baseEnd,
      remoteStart,
      remoteEnd,
      localStart,
      localEnd
    };
  }

  function mergeEmptyBaseLines(remoteInfo, localInfo, options) {
    const remoteLines = remoteInfo.lines;
    const localLines = localInfo.lines;
    const mergedLines = [];
    const blocks = [];
    let conflictCount = 0;
    if (stringArraysEqual(remoteLines, localLines)) {
      appendMergeLines(mergedLines, remoteLines);
      if (remoteLines.length) {
        blocks.push(mergeBlock(
          "both",
          0,
          0,
          0,
          remoteLines.length,
          0,
          localLines.length
        ));
      }
    } else {
      const cells =
        (remoteLines.length + 1) * (localLines.length + 1);
      if (cells > options.maxCells) return null;
      const operations = lcsLineOps(remoteLines, localLines);
      let remoteIndex = 0;
      let localIndex = 0;
      let operationIndex = 0;
      while (operationIndex < operations.length) {
        const remoteStart = remoteIndex;
        const localStart = localIndex;
        if (operations[operationIndex].type === "equal") {
          while (operationIndex < operations.length &&
              operations[operationIndex].type === "equal") {
            remoteIndex += 1;
            localIndex += 1;
            operationIndex += 1;
          }
          appendMergeLines(
            mergedLines,
            remoteLines.slice(remoteStart, remoteIndex)
          );
          blocks.push(mergeBlock(
            "both",
            0,
            0,
            remoteStart,
            remoteIndex,
            localStart,
            localIndex
          ));
          continue;
        }
        while (operationIndex < operations.length &&
            operations[operationIndex].type !== "equal") {
          if (operations[operationIndex].type === "remove") remoteIndex += 1;
          else localIndex += 1;
          operationIndex += 1;
        }
        const remoteSegment = remoteLines.slice(remoteStart, remoteIndex);
        const localSegment = localLines.slice(localStart, localIndex);
        let kind;
        if (!remoteSegment.length) {
          kind = "local";
          appendMergeLines(mergedLines, localSegment);
        } else if (!localSegment.length) {
          kind = "remote";
          appendMergeLines(mergedLines, remoteSegment);
        } else if (stringArraysEqual(remoteSegment, localSegment)) {
          kind = "both";
          appendMergeLines(mergedLines, remoteSegment);
        } else {
          kind = "conflict";
          conflictCount += 1;
          appendMergeConflict(
            mergedLines,
            remoteSegment,
            localSegment,
            options.markers
          );
        }
        blocks.push(mergeBlock(
          kind,
          0,
          0,
          remoteStart,
          remoteIndex,
          localStart,
          localIndex
        ));
      }
    }
    const trailingNewline = mergeTrailingNewline(
      false,
      remoteInfo.trailingNewline,
      localInfo.trailingNewline
    );
    const mergedText = mergeTextOutput(mergedLines, trailingNewline);
    if (boundedUtf8Bytes(mergedText, options.maxTextBytes).exceeded) {
      return null;
    }
    return {
      ok: true,
      mergedLines,
      mergedText,
      conflictCount,
      blocks,
      truncated: false
    };
  }

  function mergeThreeWayText(
    baseInput,
    remoteInput,
    localInput,
    optionsInput = {}
  ) {
    const baseText = baseInput === undefined || baseInput === null
      ? ""
      : String(baseInput);
    const remoteText = remoteInput === undefined || remoteInput === null
      ? ""
      : String(remoteInput);
    const localText = localInput === undefined || localInput === null
      ? ""
      : String(localInput);
    const options = normalizeMergeOptions(optionsInput);
    for (const text of [baseText, remoteText, localText]) {
      if (boundedUtf8Bytes(text, options.maxTextBytes).exceeded) {
        return { ok: false, reason: "limit", mergedText: "" };
      }
    }
    const baseInfo = splitMergeInput(baseText, options.maxLines);
    const remoteInfo = splitMergeInput(remoteText, options.maxLines);
    const localInfo = splitMergeInput(localText, options.maxLines);
    if (baseInfo.overLimit || remoteInfo.overLimit || localInfo.overLimit) {
      return { ok: false, reason: "limit", mergedText: "" };
    }
    if (baseText === remoteText && baseText === localText) {
      const count = baseInfo.lines.length;
      return {
        ok: true,
        mergedLines: baseInfo.lines.slice(),
        mergedText: baseText,
        conflictCount: 0,
        blocks: count
          ? [mergeBlock("unchanged", 0, count, 0, count, 0, count)]
          : [],
        truncated: false
      };
    }

    if (!baseInfo.lines.length) {
      const emptyBaseMerge = mergeEmptyBaseLines(
        remoteInfo,
        localInfo,
        options
      );
      return emptyBaseMerge ||
        { ok: false, reason: "limit", mergedText: "" };
    }

    const remoteNeedsDiff =
      !stringArraysEqual(baseInfo.lines, remoteInfo.lines);
    const localNeedsDiff =
      !stringArraysEqual(baseInfo.lines, localInfo.lines);
    let cells = 0;
    if (remoteNeedsDiff) {
      cells += (baseInfo.lines.length + 1) * (remoteInfo.lines.length + 1);
    }
    if (localNeedsDiff) {
      cells += (baseInfo.lines.length + 1) * (localInfo.lines.length + 1);
    }
    if (cells > options.maxCells) {
      return { ok: false, reason: "limit", mergedText: "" };
    }

    const remoteChanges = remoteNeedsDiff
      ? buildMergeChanges(baseInfo.lines, remoteInfo.lines)
      : [];
    const localChanges = localNeedsDiff
      ? buildMergeChanges(baseInfo.lines, localInfo.lines)
      : [];
    const clusters = buildMergeClusters(remoteChanges, localChanges);
    const mergedLines = [];
    const blocks = [];
    let conflictCount = 0;
    let baseCursor = 0;
    let remoteCursor = 0;
    let localCursor = 0;

    for (const cluster of clusters) {
      if (cluster.start > baseCursor) {
        const gap = baseInfo.lines.slice(baseCursor, cluster.start);
        appendMergeLines(mergedLines, gap);
        blocks.push(mergeBlock(
          "unchanged",
          baseCursor,
          cluster.start,
          remoteCursor,
          remoteCursor + gap.length,
          localCursor,
          localCursor + gap.length
        ));
        remoteCursor += gap.length;
        localCursor += gap.length;
        baseCursor = cluster.start;
      }

      const remoteStart = remoteCursor;
      const localStart = localCursor;
      const remoteSegment = mergeSegmentForRange(
        baseInfo.lines,
        remoteInfo.lines,
        cluster.remote,
        cluster.start,
        cluster.end
      );
      const localSegment = mergeSegmentForRange(
        baseInfo.lines,
        localInfo.lines,
        cluster.local,
        cluster.start,
        cluster.end
      );
      const remoteChanged = cluster.remote.length > 0;
      const localChanged = cluster.local.length > 0;
      let kind;
      if (remoteChanged && !localChanged) {
        kind = "remote";
        appendMergeLines(mergedLines, remoteSegment);
      } else if (!remoteChanged && localChanged) {
        kind = "local";
        appendMergeLines(mergedLines, localSegment);
      } else if (stringArraysEqual(remoteSegment, localSegment)) {
        kind = "both";
        appendMergeLines(mergedLines, remoteSegment);
      } else {
        kind = "conflict";
        conflictCount += 1;
        appendMergeConflict(
          mergedLines,
          remoteSegment,
          localSegment,
          options.markers
        );
      }
      blocks.push(mergeBlock(
        kind,
        baseCursor,
        cluster.end,
        remoteStart,
        remoteStart + remoteSegment.length,
        localStart,
        localStart + localSegment.length
      ));
      baseCursor = cluster.end;
      remoteCursor = remoteStart + remoteSegment.length;
      localCursor = localStart + localSegment.length;
    }

    if (baseCursor < baseInfo.lines.length) {
      const gap = baseInfo.lines.slice(baseCursor);
      appendMergeLines(mergedLines, gap);
      blocks.push(mergeBlock(
        "unchanged",
        baseCursor,
        baseInfo.lines.length,
        remoteCursor,
        remoteCursor + gap.length,
        localCursor,
        localCursor + gap.length
      ));
    }
    const trailingNewline = mergeTrailingNewline(
      baseInfo.trailingNewline,
      remoteInfo.trailingNewline,
      localInfo.trailingNewline
    );
    const mergedText = mergeTextOutput(mergedLines, trailingNewline);
    if (boundedUtf8Bytes(mergedText, options.maxTextBytes).exceeded) {
      return { ok: false, reason: "limit", mergedText: "" };
    }
    return {
      ok: true,
      mergedLines,
      mergedText,
      conflictCount,
      blocks,
      truncated: false
    };
  }

  function normalizeFoldLanguage(input) {
    if (input === undefined || input === null || input === "") return "auto";
    const raw = String(input).trim().toLowerCase();
    if (!raw) return "auto";
    const aliased = FOLD_LANGUAGE_ALIASES[raw] || raw;
    return FOLD_LANGUAGE_RULES[aliased]
      ? aliased
      : "plain";
  }

  function foldNewlineEnd(text, index) {
    const code = text.charCodeAt(index);
    if (code === 13) {
      return text.charCodeAt(index + 1) === 10
        ? index + 2
        : index + 1;
    }
    return code === 10 ? index + 1 : index;
  }

  function countFoldLinesBounded(text, maxLines) {
    let lineCount = 1;
    let index = 0;
    while (index < text.length) {
      const newlineEnd = foldNewlineEnd(text, index);
      if (newlineEnd > index) {
        lineCount += 1;
        if (lineCount > maxLines) {
          return { lineCount, exceeded: true };
        }
        index = newlineEnd;
      } else {
        index += 1;
      }
    }
    return { lineCount, exceeded: false };
  }

  function splitFoldLines(text) {
    const lines = [];
    let start = 0;
    let index = 0;
    while (index < text.length) {
      const newlineEnd = foldNewlineEnd(text, index);
      if (newlineEnd > index) {
        lines.push({
          content: text.slice(start, index),
          eol: text.slice(index, newlineEnd)
        });
        start = newlineEnd;
        index = newlineEnd;
      } else {
        index += 1;
      }
    }
    lines.push({ content: text.slice(start), eol: "" });
    return lines;
  }

  function foldIndentMetrics(content, firstLine, tabSize) {
    let index = firstLine && content.charCodeAt(0) === 0xfeff ? 1 : 0;
    const start = index;
    let width = 0;
    while (index < content.length) {
      const code = content.charCodeAt(index);
      if (code === 32) {
        width += 1;
      } else if (code === 9) {
        width += tabSize - (width % tabSize);
      } else {
        break;
      }
      index += 1;
    }
    return {
      leading: content.slice(start, index),
      width,
      blank: index >= content.length
    };
  }

  function collectIndentFoldRanges(lines, tabSize) {
    const stack = [];
    const ranges = [];
    const popFrame = () => {
      const frame = stack.pop();
      if (frame.hasChild && frame.lastContentLine > frame.startLine) {
        ranges.push({
          startLine: frame.startLine,
          endLine: frame.lastContentLine,
          kind: "indent"
        });
      }
      if (stack.length) {
        const parent = stack[stack.length - 1];
        if (frame.lastContentLine > parent.lastContentLine) {
          parent.lastContentLine = frame.lastContentLine;
        }
      }
    };
    lines.forEach((line, index) => {
      const metrics = foldIndentMetrics(line.content, index === 0, tabSize);
      if (metrics.blank) return;
      const lineNumber = index + 1;
      while (stack.length && metrics.width <= stack[stack.length - 1].indent) {
        popFrame();
      }
      if (stack.length && metrics.width > stack[stack.length - 1].indent) {
        const parent = stack[stack.length - 1];
        parent.hasChild = true;
        if (lineNumber > parent.lastContentLine) {
          parent.lastContentLine = lineNumber;
        }
      }
      stack.push({
        indent: metrics.width,
        startLine: lineNumber,
        lastContentLine: lineNumber,
        hasChild: false
      });
    });
    while (stack.length) popFrame();
    return ranges;
  }

  function collectBraceFoldRanges(text, rules) {
    const ranges = [];
    const stack = [];
    let line = 1;
    let index = 0;
    let mode = "code";
    let quoteDelimiter = "";
    let quoteLength = 1;
    let quoteSingleLine = false;
    let quoteDoubled = false;
    let blockClose = "";

    while (index < text.length) {
      if (mode === "line-comment") {
        const newlineEnd = foldNewlineEnd(text, index);
        if (newlineEnd > index) {
          line += 1;
          index = newlineEnd;
          mode = "code";
        } else {
          index += 1;
        }
        continue;
      }
      if (mode === "block-comment") {
        if (text.startsWith(blockClose, index)) {
          index += blockClose.length;
          blockClose = "";
          mode = "code";
          continue;
        }
        const newlineEnd = foldNewlineEnd(text, index);
        if (newlineEnd > index) {
          line += 1;
          index = newlineEnd;
        } else {
          index += 1;
        }
        continue;
      }
      if (mode === "quote") {
        const char = text[index];
        if (char === "\\" && index + 1 < text.length) {
          const next = text[index + 1];
          if (next === "\r" || next === "\n") {
            line += 1;
            index = foldNewlineEnd(text, index + 1);
          } else {
            index += 2;
          }
          continue;
        }
        if (quoteDoubled && char === quoteDelimiter &&
            text[index + 1] === quoteDelimiter) {
          index += 2;
          continue;
        }
        if (quoteLength === 3
          ? text.startsWith(quoteDelimiter, index)
          : char === quoteDelimiter) {
          index += quoteLength;
          quoteDelimiter = "";
          quoteLength = 1;
          quoteSingleLine = false;
          quoteDoubled = false;
          mode = "code";
          continue;
        }
        const newlineEnd = foldNewlineEnd(text, index);
        if (newlineEnd > index) {
          line += 1;
          index = newlineEnd;
          if (quoteSingleLine) {
            quoteDelimiter = "";
            quoteLength = 1;
            quoteSingleLine = false;
            quoteDoubled = false;
            mode = "code";
          }
        } else {
          index += 1;
        }
        continue;
      }

      const newlineEnd = foldNewlineEnd(text, index);
      if (newlineEnd > index) {
        line += 1;
        index = newlineEnd;
        continue;
      }
      let lineComment = "";
      for (const token of rules.lineComments || []) {
        if (token && text.startsWith(token, index)) {
          lineComment = token;
          break;
        }
      }
      if (lineComment) {
        index += lineComment.length;
        mode = "line-comment";
        continue;
      }
      let blockOpen = "";
      let closeToken = "";
      for (const pair of rules.blockComments || []) {
        if (pair && pair[0] && text.startsWith(pair[0], index)) {
          blockOpen = pair[0];
          closeToken = pair[1] || "";
          break;
        }
      }
      if (blockOpen) {
        index += blockOpen.length;
        blockClose = closeToken;
        mode = blockClose ? "block-comment" : "code";
        continue;
      }
      if (rules.tripleQuotes &&
          (text.startsWith('"""', index) ||
           text.startsWith("'''", index))) {
        quoteDelimiter = text.slice(index, index + 3);
        quoteLength = 3;
        quoteSingleLine = false;
        quoteDoubled = false;
        index += 3;
        mode = "quote";
        continue;
      }
      const char = text[index];
      if (rules.quotes && rules.quotes.includes(char)) {
        quoteDelimiter = char;
        quoteLength = 1;
        quoteSingleLine = Boolean(
          rules.singleLineQuotes && rules.singleLineQuotes.includes(char)
        );
        quoteDoubled = rules.doubledQuote === char;
        index += 1;
        mode = "quote";
        continue;
      }
      if (char === "{" || char === "[") {
        stack.push({ char, line });
        index += 1;
        continue;
      }
      if (char === "}" || char === "]") {
        const expectedOpener = char === "}" ? "{" : "[";
        if (stack.length && stack[stack.length - 1].char === expectedOpener) {
          const opener = stack.pop();
          if (opener.line < line) {
            ranges.push({
              startLine: opener.line,
              endLine: line,
              kind: "brace"
            });
          }
        }
        index += 1;
        continue;
      }
      index += 1;
    }
    return ranges;
  }

  function finalizeFoldRanges(rawRanges, lineCount, maxRanges) {
    const byPair = new Map();
    for (const raw of Array.isArray(rawRanges) ? rawRanges : []) {
      if (!raw ||
          !Number.isInteger(raw.startLine) ||
          !Number.isInteger(raw.endLine) ||
          raw.startLine < 1 ||
          raw.startLine >= raw.endLine ||
          raw.endLine > lineCount) {
        continue;
      }
      const kind = raw.kind === "brace" ? "brace" : "indent";
      const candidate = {
        startLine: raw.startLine,
        endLine: raw.endLine,
        depth: 0,
        kind
      };
      const key = `${candidate.startLine}:${candidate.endLine}`;
      const existing = byPair.get(key);
      if (!existing ||
          (existing.kind !== "brace" && candidate.kind === "brace")) {
        byPair.set(key, candidate);
      }
    }
    const sorted = [...byPair.values()].sort((left, right) =>
      left.startLine - right.startLine || right.endLine - left.endLine
    );
    const truncated = sorted.length > maxRanges;
    if (truncated) sorted.length = maxRanges;
    const stack = [];
    const ranges = sorted.map((range) => {
      while (stack.length &&
          (range.endLine > stack[stack.length - 1].endLine ||
           range.startLine < stack[stack.length - 1].startLine)) {
        stack.pop();
      }
      range.depth = stack.length;
      stack.push(range);
      return range;
    });
    return { ranges, truncated };
  }

  function detectFoldRanges(textInput, optionsInput = {}) {
    if (typeof textInput !== "string") {
      return {
        ok: false,
        ranges: [],
        lineCount: 0,
        truncated: false,
        reason: "invalid-text"
      };
    }
    const text = textInput;
    const options = optionsInput &&
      typeof optionsInput === "object" &&
      !Array.isArray(optionsInput)
      ? optionsInput
      : {};
    const maxTextBytes = clampInt(
      options.maxTextBytes ?? options.textLimitBytes,
      1,
      MAX_TEXT_BYTES,
      MAX_TEXT_BYTES
    );
    if (boundedUtf8Bytes(text, maxTextBytes).exceeded) {
      return {
        ok: true,
        ranges: [],
        truncated: true,
        reason: "text-limit"
      };
    }
    const maxLines = clampInt(
      options.maxLines,
      1,
      MAX_FOLD_LINES,
      MAX_FOLD_LINES
    );
    const lineInfo = countFoldLinesBounded(text, maxLines);
    if (lineInfo.exceeded) {
      return {
        ok: true,
        ranges: [],
        truncated: true,
        reason: "text-limit"
      };
    }
    const language = normalizeFoldLanguage(options.language);
    const rules = FOLD_LANGUAGE_RULES[language] || FOLD_LANGUAGE_RULES.plain;
    const rawRanges = [];
    const lines = splitFoldLines(text);
    if (rules.indent) {
      const tabSize = clampInt(
        options.tabSize,
        1,
        16,
        DEFAULT_FOLD_TAB_SIZE
      );
      rawRanges.push(...collectIndentFoldRanges(lines, tabSize));
    }
    if (rules.brace) {
      rawRanges.push(...collectBraceFoldRanges(text, rules));
    }
    const maxRanges = clampInt(
      options.maxRanges,
      1,
      MAX_FOLD_RANGES,
      MAX_FOLD_RANGES
    );
    const finalized = finalizeFoldRanges(
      rawRanges,
      lineInfo.lineCount,
      maxRanges
    );
    return {
      ok: true,
      ranges: finalized.ranges,
      lineCount: lineInfo.lineCount,
      truncated: finalized.truncated,
      ...(finalized.truncated ? { reason: "range-limit" } : {})
    };
  }

  function foldCollapsedStartSet(input) {
    const result = new Set();
    let values = [];
    try {
      if (Array.isArray(input)) {
        values = input;
      } else if (input &&
          typeof input !== "string" &&
          typeof input[Symbol.iterator] === "function") {
        values = Array.from(input);
      }
    } catch {
      return result;
    }
    for (const value of values) {
      if (Number.isInteger(value) && value > 0) result.add(value);
    }
    return result;
  }

  function validFoldRange(raw, lineCount) {
    return Boolean(
      raw &&
      typeof raw === "object" &&
      Number.isInteger(raw.startLine) &&
      Number.isInteger(raw.endLine) &&
      raw.startLine >= 1 &&
      raw.startLine < raw.endLine &&
      raw.endLine <= lineCount
    );
  }

  function cloneFoldRange(raw) {
    const range = {
      startLine: raw.startLine,
      endLine: raw.endLine
    };
    if (Number.isInteger(raw.displayLine) && raw.displayLine >= 0) {
      range.displayLine = raw.displayLine;
    }
    if (Number.isInteger(raw.depth) && raw.depth >= 0) {
      range.depth = raw.depth;
    }
    if (typeof raw.kind === "string" && raw.kind) {
      range.kind = raw.kind;
    }
    return range;
  }

  function normalizeFoldModelRanges(rangesInput, lineCount) {
    const byPair = new Map();
    for (const raw of Array.isArray(rangesInput) ? rangesInput : []) {
      if (!validFoldRange(raw, lineCount)) continue;
      const candidate = cloneFoldRange(raw);
      const key = `${candidate.startLine}:${candidate.endLine}`;
      const existing = byPair.get(key);
      if (!existing ||
          (existing.kind !== "brace" && candidate.kind === "brace")) {
        byPair.set(key, candidate);
      }
    }
    return [...byPair.values()]
      .sort((left, right) =>
        left.startLine - right.startLine || right.endLine - left.endLine
      )
      .slice(0, MAX_FOLD_RANGES);
  }

  function foldLineLeadingWhitespace(content, lineNumber) {
    let index = lineNumber === 1 && content.charCodeAt(0) === 0xfeff ? 1 : 0;
    const start = index;
    while (index < content.length) {
      const code = content.charCodeAt(index);
      if (code !== 32 && code !== 9) break;
      index += 1;
    }
    return content.slice(start, index);
  }

  function sanitizeFoldPlaceholder(value) {
    let output = "";
    for (let index = 0; index < value.length; index += 1) {
      const code = value.charCodeAt(index);
      if (code === 13) {
        if (value.charCodeAt(index + 1) === 10) index += 1;
        output += " ";
      } else if (code === 10) {
        output += " ";
      } else if (code < 32 && code !== 9) {
        continue;
      } else {
        output += value[index];
      }
    }
    return output;
  }

  function formatFoldPlaceholder(options, count, range) {
    const fallback = `⋯ ${count} 行`;
    let value;
    if (typeof options.placeholder === "function") {
      try {
        value = options.placeholder(count, cloneFoldRange(range));
      } catch {
        return fallback;
      }
      if (value === undefined || value === null) return fallback;
    } else if (typeof options.placeholder === "string") {
      value = options.placeholder;
    } else {
      return fallback;
    }
    return sanitizeFoldPlaceholder(String(value));
  }

  function foldLimitResult(text, reason = "text-limit") {
    const bounded = countFoldLinesBounded(text, MAX_FOLD_LINES);
    const identity = bounded.exceeded
      ? []
      : Array.from({ length: bounded.lineCount }, (_item, index) => index + 1);
    return {
      ok: true,
      displayText: text,
      lineMap: identity,
      lineNumbers: identity.slice(),
      hiddenLines: 0,
      foldedCount: 0,
      collapsedRanges: [],
      truncated: true,
      reason
    };
  }

  function buildFoldedTextModel(
    textInput,
    rangesInput,
    collapsedStartsInput,
    optionsInput = {}
  ) {
    if (typeof textInput !== "string") {
      return {
        ok: false,
        displayText: "",
        lineMap: [],
        lineNumbers: [],
        hiddenLines: 0,
        foldedCount: 0,
        collapsedRanges: [],
        truncated: false,
        reason: "invalid-text"
      };
    }
    const text = textInput;
    const options = optionsInput &&
      typeof optionsInput === "object" &&
      !Array.isArray(optionsInput)
      ? optionsInput
      : {};
    const maxTextBytes = clampInt(
      options.maxTextBytes ?? options.textLimitBytes,
      1,
      MAX_TEXT_BYTES,
      MAX_TEXT_BYTES
    );
    if (boundedUtf8Bytes(text, maxTextBytes).exceeded) {
      return foldLimitResult(text);
    }
    const maxLines = clampInt(
      options.maxLines,
      1,
      MAX_FOLD_LINES,
      MAX_FOLD_LINES
    );
    const lineInfo = countFoldLinesBounded(text, maxLines);
    if (lineInfo.exceeded) return foldLimitResult(text);

    const lines = splitFoldLines(text);
    const ranges = normalizeFoldModelRanges(rangesInput, lineInfo.lineCount);
    const collapsedStarts = foldCollapsedStartSet(collapsedStartsInput);
    const selected = [];
    for (const range of ranges) {
      if (!collapsedStarts.has(range.startLine)) continue;
      const previous = selected[selected.length - 1];
      if (previous && range.startLine <= previous.endLine) continue;
      selected.push(range);
    }
    if (!selected.length) {
      const identity = Array.from(
        { length: lineInfo.lineCount },
        (_item, index) => index + 1
      );
      return {
        ok: true,
        displayText: text,
        lineMap: identity,
        lineNumbers: identity.slice(),
        hiddenLines: 0,
        foldedCount: 0,
        collapsedRanges: [],
        truncated: false
      };
    }

    const foldsByStart = new Map(
      selected.map((range) => [range.startLine, range])
    );
    const output = [];
    const lineMap = [];
    const lineNumbers = [];
    let hiddenLines = 0;
    let lineIndex = 0;
    while (lineIndex < lines.length) {
      const lineNumber = lineIndex + 1;
      const range = foldsByStart.get(lineNumber);
      if (!range) {
        output.push(lines[lineIndex].content, lines[lineIndex].eol);
        lineMap.push(lineNumber);
        lineNumbers.push(lineNumber);
        lineIndex += 1;
        continue;
      }
      const startLine = lines[range.startLine - 1];
      const endLine = lines[range.endLine - 1];
      const count = range.endLine - range.startLine;
      const indent = foldLineLeadingWhitespace(
        startLine.content,
        range.startLine
      );
      const displayLine = lineMap.length + 1;
      const placeholder = formatFoldPlaceholder(options, count, range);
      range.displayLine = displayLine;
      output.push(
        startLine.content,
        startLine.eol,
        indent,
        placeholder,
        endLine.eol
      );
      lineMap.push(range.startLine, range.startLine);
      lineNumbers.push(range.startLine, range.endLine);
      hiddenLines += count;
      lineIndex = range.endLine;
    }
    const displayText = output.join("");
    if (boundedUtf8Bytes(displayText, maxTextBytes).exceeded) {
      return foldLimitResult(text);
    }
    return {
      ok: true,
      displayText,
      lineMap,
      lineNumbers,
      hiddenLines,
      foldedCount: selected.length,
      collapsedRanges: selected.map(cloneFoldRange),
      truncated: false
    };
  }

  function foldStateForLine(rangesInput, lineInput) {
    if (!Array.isArray(rangesInput) ||
        !Number.isInteger(lineInput) ||
        lineInput < 1) {
      return null;
    }
    let exact = null;
    let containing = null;
    for (const raw of rangesInput) {
      if (!raw ||
          typeof raw !== "object" ||
          !Number.isInteger(raw.startLine) ||
          !Number.isInteger(raw.endLine) ||
          raw.startLine < 1 ||
          raw.startLine >= raw.endLine) {
        continue;
      }
      if (raw.startLine === lineInput) {
        if (!exact || raw.endLine > exact.endLine) exact = raw;
        continue;
      }
      if (raw.startLine < lineInput && raw.endLine >= lineInput) {
        if (!containing ||
            raw.endLine - raw.startLine <
              containing.endLine - containing.startLine ||
            (raw.endLine - raw.startLine ===
              containing.endLine - containing.startLine &&
              raw.startLine > containing.startLine)) {
          containing = raw;
        }
      }
    }
    const found = exact || containing;
    return found ? cloneFoldRange(found) : null;
  }

  function toggleFoldStart(collapsedStartsInput, lineInput, rangesInput) {
    const starts = foldCollapsedStartSet(collapsedStartsInput);
    const sorted = () => [...starts].sort((left, right) => left - right);
    if (!Number.isInteger(lineInput) ||
        lineInput < 1 ||
        !Array.isArray(rangesInput)) {
      return sorted();
    }
    const hasStart = rangesInput.some((raw) =>
      raw &&
      typeof raw === "object" &&
      Number.isInteger(raw.startLine) &&
      Number.isInteger(raw.endLine) &&
      raw.startLine >= 1 &&
      raw.startLine < raw.endLine &&
      raw.startLine === lineInput
    );
    if (!hasStart) return sorted();
    if (starts.has(lineInput)) starts.delete(lineInput);
    else starts.add(lineInput);
    return sorted();
  }

  return {
    VERSION: "1.0.0",
    LIMITS: Object.freeze({
      textBytes: MAX_TEXT_BYTES,
      cursors: MAX_CURSORS,
      diff: HARD_DIFF_LIMITS,
      folding: Object.freeze({
        textBytes: MAX_TEXT_BYTES,
        lines: MAX_FOLD_LINES,
        ranges: MAX_FOLD_RANGES
      })
    }),
    diffText,
    mergeThreeWayText,
    createMultiCursorModel,
    columnSelections,
    lineColumnAtOffset,
    rectangularPastePlan,
    normalizeSelections,
    detectFoldRanges,
    buildFoldedTextModel,
    toggleFoldStart,
    foldStateForLine,
    escapeHtml,
    utf8ByteLength
  };
});
