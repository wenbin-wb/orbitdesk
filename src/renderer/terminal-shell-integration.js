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

  function stripTerminalControls(value) {
    return String(value ?? "")
      .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, "")
      .replace(/\x1b\[[0-9;?]*[A-Za-z]/g, "")
      .replace(/\r/g, "\n");
  }

  function looksLikeShellPrompt(value) {
    const plain = stripTerminalControls(value);
    const lines = plain.split("\n").filter((line) => line.trim());
    if (!lines.length) return false;
    const lastLine = lines[lines.length - 1];
    return lines.length > 0 && /[$#%>❯»]\s*$/.test(lastLine);
  }

  function buildBootstrapCommand(shellHint) {
    const shell = normalizeShell(shellHint);
    if (shell === "fish") {
      return " stty -echo 2>/dev/null; set -l __od_ready $status; printf '\\033]9999;OD_READY:%s\\007' $__od_ready\r";
    }
    return " stty -echo 2>/dev/null; __od_ready=$?; printf '\\033]9999;OD_READY:%s\\007' \"$__od_ready\"\r";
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

  function createSessionController(options = {}) {
    const tracker = createTracker();
    const disposables = [];
    const state = {
      connected: false,
      injected: false,
      userTyped: false,
      waitingBootstrap: false,
      shellHint: String(options.shellHint || "").trim(),
      disposed: false
    };
    let autoTimer = null;
    let bootstrapTimer = null;
    let pendingScript = "";
    let outputTail = "";
    let echoExpected = "";
    let echoMatched = 0;
    let echoTail = 0;
    let hidingEcho = false;

    const getTerm = () =>
      typeof options.term === "function" ? options.term() : options.term;

    const snapshot = () => ({
      ...tracker.state,
      connected: state.connected,
      injected: state.injected,
      waitingBootstrap: state.waitingBootstrap,
      shellHint: state.shellHint
    });

    const emit = () => {
      options.onStateChange?.(snapshot());
    };

    const clearAutoTimer = () => {
      if (autoTimer) {
        clearTimeout(autoTimer);
        autoTimer = null;
      }
    };

    const clearBootstrapTimer = () => {
      if (bootstrapTimer) {
        clearTimeout(bootstrapTimer);
        bootstrapTimer = null;
      }
    };

    const send = (text) => {
      if (state.disposed || typeof options.sendInput !== "function") return false;
      try {
        return options.sendInput(String(text)) !== false;
      } catch {
        return false;
      }
    };

    const finishBootstrap = () => {
      clearBootstrapTimer();
      state.waitingBootstrap = false;
      hidingEcho = false;
      echoExpected = "";
      echoMatched = 0;
      echoTail = 0;
      const script = pendingScript;
      pendingScript = "";
      if (!script) return;
      const command = `${script}; stty echo 2>/dev/null\r`;
      if (!send(command)) {
        state.injected = false;
        emit();
        return;
      }
      state.injected = true;
      emit();
    };

    const handleOsc = (identifier, data) => {
      if (state.disposed) return false;
      const id = Number(identifier);
      if (id === 9999) {
        const value = String(data ?? "").trim();
        if (!state.waitingBootstrap || !value.startsWith("OD_READY:")) {
          return true;
        }
        finishBootstrap();
        return true;
      }
      if (!tracker.handleOsc(id, data)) return false;
      const event = id === 133 ? parseOsc133(data) : null;
      if (id === 133 && event?.kind === "C") {
        options.onCommandStart?.({ term: getTerm(), state: snapshot() });
      } else if (id === 133 && event?.kind === "D") {
        options.onCommandEnd?.({
          term: getTerm(),
          state: snapshot(),
          exitCode: event.exitCode ?? tracker.state.lastExitCode
        });
      } else if (id === 7 && tracker.state.cwdKnown) {
        options.onCwdChange?.({
          term: getTerm(),
          state: snapshot(),
          cwd: tracker.state.cwd
        });
      }
      options.onOsc?.({
        identifier: id,
        data,
        event,
        state: snapshot(),
        term: getTerm()
      });
      emit();
      return true;
    };

    const attach = () => {
      if (state.disposed) return false;
      const term = getTerm();
      if (!term?.parser?.registerOscHandler) return false;
      if (disposables.length) return true;
      for (const identifier of [7, 133, 9999]) {
        try {
          const disposable = term.parser.registerOscHandler(
            identifier,
            (data) => handleOsc(identifier, data)
          );
          if (disposable) disposables.push(disposable);
        } catch {}
      }
      return disposables.length > 0;
    };

    const scheduleAuto = (delayMs) => {
      if (state.disposed || !state.connected || state.injected ||
          state.waitingBootstrap || state.userTyped) {
        return;
      }
      clearAutoTimer();
      autoTimer = setTimeout(() => {
        autoTimer = null;
        void install();
      }, Math.max(0, Number(delayMs) || 0));
      autoTimer.unref?.();
    };

    async function install(explicitHint = "", installOptions = {}) {
      const manual = installOptions.manual === true;
      if (state.disposed || !state.connected || state.injected ||
          state.waitingBootstrap) {
        return false;
      }
      if (!manual && state.userTyped) return false;
      if (explicitHint) state.shellHint = String(explicitHint).trim();
      clearAutoTimer();
      if (!normalizeShell(state.shellHint) &&
          typeof options.resolveShell === "function") {
        try {
          const resolved = await options.resolveShell(options.machineId);
          if (state.disposed) return false;
          const hint = String(resolved || "").trim();
          if (hint) {
            state.shellHint = hint;
            options.onShellHint?.(hint);
          }
        } catch {}
      }
      if (state.disposed || state.injected || state.waitingBootstrap) return false;
      if (!manual && state.userTyped) return false;
      const shell = normalizeShell(state.shellHint);
      const script = buildIntegrationScript(shell);
      if (!script) return false;
      pendingScript = script;
      state.waitingBootstrap = true;
      emit();
      const bootstrap = buildBootstrapCommand(shell);
      echoExpected = bootstrap.replace(/\r$/, "");
      echoMatched = 0;
      echoTail = 0;
      hidingEcho = true;
      if (!send(bootstrap)) {
        hidingEcho = false;
        state.waitingBootstrap = false;
        pendingScript = "";
        emit();
        return false;
      }
      clearBootstrapTimer();
      bootstrapTimer = setTimeout(() => {
        bootstrapTimer = null;
        if (!state.waitingBootstrap || state.disposed || state.injected) return;
        finishBootstrap();
      }, Number(options.bootstrapTimeoutMs) > 0
        ? Number(options.bootstrapTimeoutMs)
        : 1600);
      bootstrapTimer.unref?.();
      return true;
    }

    const filterOutput = (text) => {
      if (!hidingEcho) return String(text ?? "");
      let output = "";
      for (const char of String(text ?? "")) {
        if (echoMatched < echoExpected.length) {
          if (char === echoExpected[echoMatched]) {
            echoMatched += 1;
          } else {
            output += `${echoExpected.slice(0, echoMatched)}${char}`;
            hidingEcho = false;
            echoMatched = 0;
          }
          continue;
        }
        if (echoTail === 0) {
          if (char === "\r") {
            echoTail = 1;
            continue;
          }
          if (char === "\n") {
            hidingEcho = false;
            output += "\r\x1b[2K";
            continue;
          }
          output += char;
          hidingEcho = false;
        } else if (char === "\n") {
          hidingEcho = false;
          echoTail = 0;
          output += "\r\x1b[2K";
        } else {
          output += `\r${char}`;
          hidingEcho = false;
          echoTail = 0;
        }
      }
      return output;
    };

    const noteReady = (shellHint = "") => {
      if (state.disposed) return;
      state.connected = true;
      if (shellHint) state.shellHint = String(shellHint).trim();
      const promptVisible = looksLikeShellPrompt(outputTail);
      scheduleAuto(promptVisible ? 80 : 900);
      emit();
    };

    const noteOutput = (text) => {
      if (state.disposed) return;
      outputTail = `${outputTail}${String(text ?? "")}`.slice(-4096);
      if (state.connected && !state.injected && !state.waitingBootstrap &&
          !state.userTyped && looksLikeShellPrompt(outputTail)) {
        scheduleAuto(80);
      }
    };

    const noteUserInput = (data) => {
      if (state.disposed || !data || state.injected) return;
      state.userTyped = true;
      clearAutoTimer();
    };

    const dispose = () => {
      if (state.disposed) return;
      state.disposed = true;
      clearAutoTimer();
      clearBootstrapTimer();
      for (const disposable of disposables.splice(0)) {
        try {
          disposable?.dispose?.();
        } catch {}
      }
    };

    return {
      state,
      snapshot,
      attach,
      handleOsc,
      install,
      noteReady,
      noteOutput,
      noteUserInput,
      filterOutput,
      dispose,
      isInjected: () => state.injected,
      isWaitingBootstrap: () => state.waitingBootstrap
    };
  }

  return {
    parseOsc7,
    parseOsc133,
    normalizeShell,
    buildIntegrationScript,
    buildBootstrapCommand,
    looksLikeShellPrompt,
    createTracker,
    createSessionController
  };
});
