(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  if (root && typeof root === "object") root.OrbitTerminalShellIntegration = api;
})(typeof window !== "undefined" ? window : globalThis, function () {
  "use strict";

  function parseOsc7(data) {
    const text = String(data ?? "").trim();
    if (!/^file:\/\//i.test(text)) return "";
    const rest = text.slice("file://".length);
    const slash = rest.indexOf("/");
    if (slash < 0) return "";
    let pathPart = rest.slice(slash);
    try {
      pathPart = decodeURIComponent(pathPart);
    } catch {
      pathPart = rest.slice(slash);
    }
    if (!pathPart.startsWith("/") || /[\u0000-\u001f\u007f]/.test(pathPart)) {
      return "";
    }
    const segments = [];
    for (const segment of pathPart.split("/")) {
      if (!segment || segment === ".") continue;
      if (segment === "..") {
        segments.pop();
        continue;
      }
      segments.push(segment);
    }
    return `/${segments.join("/")}`;
  }

  function parseOsc133(data) {
    const parts = String(data ?? "").split(";");
    const kind = String(parts.shift() || "").trim().toUpperCase();
    if (!["A", "B", "C", "D"].includes(kind)) return null;
    let exitCode = null;
    if (kind === "D" && parts.length) {
      const raw = String(parts[0] || "").trim();
      if (/^-?\d+$/.test(raw)) {
        const numeric = Number(raw);
        if (Number.isInteger(numeric)) {
          exitCode = Math.max(0, Math.min(255, numeric));
        }
      }
    }
    return { kind, exitCode };
  }

  function normalizeShell(value) {
    const raw = String(value ?? "").trim().toLowerCase();
    if (!raw) return "";
    const base = raw.split(/[\\/]/).pop().replace(/^[+_-]+/, "");
    if (base === "fish") return "fish";
    if (base === "zsh") return "zsh";
    if (base === "bash") return "bash";
    if (["sh", "dash", "ash", "ksh", "mksh"].includes(base)) return "posix";
    if (/\b(?:fish)\b/.test(raw)) return "fish";
    if (/\b(?:zsh)\b/.test(raw)) return "zsh";
    if (/\b(?:bash)\b/.test(raw)) return "bash";
    if (/\b(?:sh|dash|ash|ksh|mksh)\b/.test(raw)) return "posix";
    return "";
  }

  function buildIntegrationScript(shellHint) {
    const shell = normalizeShell(shellHint);
    if (!shell) return "";
    if (shell === "fish") {
      return [
        "if not functions -q __od_osc7;",
        "function __od_osc7 --on-event fish_prompt; printf '\\e]133;A\\a\\e]7;file://%s%s\\a' (hostname 2>/dev/null; or echo localhost) \"$PWD\"; end;",
        "function __od_preexec --on-event fish_preexec; printf '\\e]133;C\\a'; end;",
        "function __od_postexec --on-event fish_postexec; printf '\\e]133;D;%s\\a' \"$status\"; end;",
        "end"
      ].join(" ");
    }
    return [
      "if [ -z \"${__od_shell_integration_installed:-}\" ]; then",
      "__od_shell_integration_installed=1;",
      "__od_osc7(){ printf '\\033]7;file://%s%s\\007' \"${HOSTNAME:-${HOST:-localhost}}\" \"$PWD\"; };",
      "__od_precmd(){ local __od_ec=$?; printf '\\033]133;D;%s\\007' \"$__od_ec\"; __od_osc7; printf '\\033]133;A\\007'; };",
      "__od_preexec(){ case \"${BASH_COMMAND:-}\" in __od_precmd*|PROMPT_COMMAND*) return;; esac; printf '\\033]133;C\\007'; };",
      "if [ -n \"${ZSH_VERSION:-}\" ]; then",
      "autoload -Uz add-zsh-hook 2>/dev/null; add-zsh-hook precmd __od_precmd 2>/dev/null; add-zsh-hook preexec __od_preexec 2>/dev/null;",
      "PROMPT=\"${PROMPT}%{$(printf '\\033]133;B\\007')%}\";",
      "elif [ -n \"${BASH_VERSION:-}\" ]; then",
      "PROMPT_COMMAND=\"__od_precmd${PROMPT_COMMAND:+;$PROMPT_COMMAND}\";",
      "PS1=\"${PS1}\\[\\033]133;B\\007\\]\";",
      "trap '__od_preexec' DEBUG;",
      "else",
      "PROMPT_COMMAND=\"__od_precmd${PROMPT_COMMAND:+;$PROMPT_COMMAND}\";",
      "fi;",
      "fi"
    ].join(" ");
  }

  function createTracker() {
    const state = {
      active: false,
      cwd: "",
      cwdKnown: false,
      commandRunning: false,
      lastExitCode: null,
      promptKind: ""
    };
    return {
      state,
      handleOsc(identifier, data) {
        const id = Number(identifier);
        if (id === 7) {
          const path = parseOsc7(data);
          if (!path) return false;
          state.active = true;
          state.cwd = path;
          state.cwdKnown = true;
          return true;
        }
        if (id === 133) {
          const event = parseOsc133(data);
          if (!event) return false;
          state.active = true;
          if (event.kind === "A") {
            state.promptKind = "prompt-start";
          } else if (event.kind === "B") {
            state.promptKind = "prompt-end";
          } else if (event.kind === "C") {
            state.promptKind = "command";
            state.commandRunning = true;
          } else if (event.kind === "D") {
            state.promptKind = "finished";
            state.commandRunning = false;
            state.lastExitCode = event.exitCode;
          }
          return true;
        }
        return false;
      }
    };
  }

  return {
    parseOsc7,
    parseOsc133,
    normalizeShell,
    buildIntegrationScript,
    createTracker
  };
});
