(function (root, factory) {
  const api = factory(root);
  if (typeof module === "object" && module.exports) module.exports = api;
  if (root && typeof root === "object") root.OrbitTerminalCore = api;
})(typeof window !== "undefined" ? window : globalThis, function (root) {
  "use strict";

  const TERMINAL_FONT_FAMILY =
    'ui-monospace, "SF Mono", Menlo, Monaco, Consolas, "Liberation Mono", monospace';
  const TERMINAL_THEME = Object.freeze({
    background: "#050b14",
    foreground: "#d9ede9",
    cursor: "#5eead4",
    cursorAccent: "#04111d",
    selectionBackground: "rgba(45, 212, 191, 0.34)",
    selectionInactiveBackground: "rgba(45, 212, 191, 0.18)",
    black: "#18222f",
    red: "#fb7185",
    green: "#34d399",
    yellow: "#fbbf24",
    blue: "#60a5fa",
    magenta: "#c084fc",
    cyan: "#2dd4bf",
    white: "#d8e4ee",
    brightBlack: "#70879a",
    brightRed: "#fda4af",
    brightGreen: "#6ee7b7",
    brightYellow: "#fde68a",
    brightBlue: "#93c5fd",
    brightMagenta: "#d8b4fe",
    brightCyan: "#99f6e4",
    brightWhite: "#f7fbff"
  });

  function createTerminalOptions(options = {}) {
    const fontSize = Number(options.fontSize);
    return {
      allowTransparency: true,
      convertEol: false,
      cursorBlink: true,
      cursorStyle: "block",
      disableStdin: false,
      drawBoldTextInBrightColors: true,
      fontFamily: TERMINAL_FONT_FAMILY,
      fontSize: Number.isFinite(fontSize) && fontSize > 0 ? fontSize : 12.5,
      fontWeight: "400",
      fontWeightBold: "700",
      letterSpacing: 0,
      lineHeight: 1.32,
      minimumContrastRatio: 1,
      rightClickSelectsWord: true,
      scrollback: 5000,
      smoothScrollDuration: 0,
      theme: TERMINAL_THEME,
      ...(options.overrides || {})
    };
  }

  function createTerminal(TerminalCtor, options = {}) {
    if (typeof TerminalCtor !== "function") return null;
    return new TerminalCtor(createTerminalOptions(options));
  }

  function terminalSelection(term) {
    try {
      return String(term?.getSelection?.() || "");
    } catch {
      return "";
    }
  }

  function terminalBufferText(term) {
    if (!term) return "";
    try {
      const buffer = term.buffer?.active;
      if (!buffer) return "";
      const lines = [];
      for (let index = 0; index < buffer.length; index += 1) {
        const line = buffer.getLine(index);
        lines.push(line ? line.translateToString(true) : "");
      }
      while (lines.length && !lines[lines.length - 1]) lines.pop();
      return lines.join("\n");
    } catch {
      return "";
    }
  }

  function terminalPlainText(term, options = {}) {
    const selected = terminalSelection(term);
    if (selected) return selected;
    if (options.selectionOnly) return "";
    return terminalBufferText(term);
  }

  async function copyText(value, dependencies = {}) {
    const text = String(value ?? "");
    if (!text) return false;
    if (typeof root?.OrbitUtils?.copyText === "function") {
      return root.OrbitUtils.copyText(text, dependencies);
    }
    const navigatorRef = dependencies.navigator || root?.navigator;
    const documentRef = dependencies.document || root?.document;
    try {
      if (typeof root?.orbit?.clipboardWrite === "function") {
        if (await root.orbit.clipboardWrite(text)) return true;
      }
    } catch {}
    try {
      if (navigatorRef?.clipboard?.writeText) {
        await navigatorRef.clipboard.writeText(text);
        return true;
      }
    } catch {}
    try {
      if (!documentRef?.createElement || !documentRef.body) return false;
      const textarea = documentRef.createElement("textarea");
      textarea.value = text;
      textarea.style.position = "fixed";
      textarea.style.opacity = "0";
      documentRef.body.appendChild(textarea);
      textarea.select();
      const copied = documentRef.execCommand?.("copy") !== false;
      textarea.remove?.();
      return copied;
    } catch {
      return false;
    }
  }

  function byteLength(text, encoder) {
    const value = String(text ?? "");
    try {
      if (encoder && typeof encoder.encode === "function") {
        return encoder.encode(value).byteLength;
      }
      return new TextEncoder().encode(value).byteLength;
    } catch {
      return value.length;
    }
  }

  return {
    TERMINAL_FONT_FAMILY,
    TERMINAL_THEME,
    createTerminalOptions,
    createTerminal,
    terminalSelection,
    terminalBufferText,
    terminalPlainText,
    copyText,
    byteLength
  };
});
