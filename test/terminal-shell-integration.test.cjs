const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const shellIntegration = require("../src/renderer/terminal-shell-integration.js");

test("OSC 7 parsing normalizes local file URLs safely", () => {
  assert.equal(shellIntegration.parseOsc7("file://server/srv/app"), "/srv/app");
  assert.equal(shellIntegration.parseOsc7("file://server/srv/My%20App"), "/srv/My App");
  assert.equal(shellIntegration.parseOsc7("file:///tmp//a/../b/"), "/tmp/b");
  assert.equal(shellIntegration.parseOsc7("file://server/"), "/");
  assert.equal(shellIntegration.parseOsc7("http://server/srv"), "");
  assert.equal(shellIntegration.parseOsc7("file://server"), "");
  assert.equal(shellIntegration.parseOsc7("file://server/%E0%A4%A"), "/%E0%A4%A");
  assert.equal(shellIntegration.parseOsc7("file://server/100%/tmp"), "/100%/tmp");
  assert.equal(shellIntegration.parseOsc7("file://server/%00bad"), "");
});

test("OSC 133 parsing recognizes prompt and command boundary events", () => {
  assert.deepEqual(shellIntegration.parseOsc133("A"), { kind: "A", exitCode: null });
  assert.deepEqual(shellIntegration.parseOsc133("B"), { kind: "B", exitCode: null });
  assert.deepEqual(shellIntegration.parseOsc133("C"), { kind: "C", exitCode: null });
  assert.deepEqual(shellIntegration.parseOsc133("D;0"), { kind: "D", exitCode: 0 });
  assert.deepEqual(shellIntegration.parseOsc133("D;127"), { kind: "D", exitCode: 127 });
  assert.equal(shellIntegration.parseOsc133("D;oops").exitCode, null);
  assert.equal(shellIntegration.parseOsc133("Z"), null);
  assert.equal(shellIntegration.parseOsc133(""), null);
});

test("shell detection and scripts cover bash, zsh, POSIX sh and fish", () => {
  assert.equal(shellIntegration.normalizeShell("/bin/bash"), "bash");
  assert.equal(shellIntegration.normalizeShell("/usr/bin/zsh"), "zsh");
  assert.equal(shellIntegration.normalizeShell("/bin/sh"), "posix");
  assert.equal(shellIntegration.normalizeShell("fish"), "fish");
  assert.equal(shellIntegration.normalizeShell("powershell.exe"), "");

  for (const hint of ["/bin/bash", "/bin/zsh", "/bin/sh"]) {
    const script = shellIntegration.buildIntegrationScript(hint);
    assert.match(script, /__od_shell_integration_installed/);
    assert.match(script, /133;A/);
    assert.match(script, /133;B/);
    assert.match(script, /133;C/);
    assert.match(script, /133;D/);
    assert.match(script, /\]7;file:\/\//);
    assert.equal(script.includes("\n"), false);
  }
  const fish = shellIntegration.buildIntegrationScript("/usr/bin/fish");
  assert.match(fish, /fish_prompt/);
  assert.match(fish, /fish_preexec/);
  assert.match(fish, /fish_postexec/);
  assert.match(fish, /133;D/);
  assert.equal(shellIntegration.buildIntegrationScript("tcsh"), "");
});

test("tracker updates cwd, command state and exit code from OSC sequences", () => {
  const tracker = shellIntegration.createTracker();
  assert.equal(tracker.state.active, false);
  assert.equal(tracker.handleOsc(7, "file://host/srv/app"), true);
  assert.equal(tracker.state.cwd, "/srv/app");
  assert.equal(tracker.state.cwdKnown, true);
  assert.equal(tracker.state.active, true);
  assert.equal(tracker.handleOsc(133, "C"), true);
  assert.equal(tracker.state.commandRunning, true);
  assert.equal(tracker.handleOsc(133, "D;7"), true);
  assert.equal(tracker.state.commandRunning, false);
  assert.equal(tracker.state.lastExitCode, 7);
  assert.equal(tracker.handleOsc(999, "anything"), false);
  assert.equal(tracker.handleOsc(7, "not-a-file-url"), false);
});

test("shell integration and terminal tab management are wired into the app", () => {
  const desktop = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.js"),
    "utf8"
  );
  const terminal = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "terminal.js"),
    "utf8"
  );
  const shell = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "terminal-shell-integration.js"),
    "utf8"
  );
  const main = fs.readFileSync(
    path.join(__dirname, "..", "src", "main.cjs"),
    "utf8"
  );
  const index = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "index.html"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop.css"),
    "utf8"
  );
  assert.match(index, /terminal-core\.js/);
  assert.match(index, /terminal-shell-integration\.js/);
  assert.match(main, /shellHint:\s*String\(machine\.loginShell/);
  assert.match(shell, /function createSessionController/);
  assert.match(desktop, /createSessionController/);
  assert.match(terminal, /createSessionController/);
  assert.match(desktop, /OrbitTerminalCore/);
  assert.match(terminal, /OrbitTerminalCore/);
  assert.match(desktop, /data-od-terminal-shell-integration/);
  assert.match(desktop, /data-od-terminal-integration/);
  assert.match(desktop, /data-od-terminal-tab-rename-input/);
  assert.match(desktop, /data-od-terminal-tab-item/);
  assert.match(desktop, /startRenamePane/);
  assert.match(desktop, /commitRenamePane/);
  assert.match(desktop, /movePane\(/);
  assert.match(desktop, /dragstart/);
  assert.match(desktop, /is-drop-before/);
  assert.match(css, /\.od-terminal-tab-rename\s*\{/);
  assert.match(css, /\.od-terminal-integration\s*\{/);
  assert.match(css, /\.od-terminal-tab\.is-drop-before/);
});
