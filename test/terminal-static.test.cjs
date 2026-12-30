const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const rendererRoot = path.join(__dirname, "..", "src", "renderer");

function readRenderer(name) {
  return fs.readFileSync(path.join(rendererRoot, name), "utf8");
}

const terminalSource = readRenderer("terminal.js");
const terminalCss = readRenderer("terminal.css");
const filesSource = readRenderer("terminal-files.js");
const filesCss = readRenderer("terminal-files.css");
const indexSource = readRenderer("index.html");

function loadFilesModule() {
  const context = {
    window: {},
    document: {
      documentElement: { lang: "zh-CN" },
      getElementById: () => null
    },
    navigator: {},
    console,
    setTimeout,
    clearTimeout
  };
  vm.createContext(context);
  vm.runInContext(filesSource, context, { filename: "terminal-files.js" });
  return context.window.OrbitTerminalFiles;
}

test("terminal stack uses vendored MIT xterm.js and FitAddon", () => {
  const vendorRoot = path.join(rendererRoot, "vendor", "xterm");
  for (const file of [
    "xterm.js",
    "xterm.css",
    "addon-fit.js",
    "LICENSE-xterm.txt",
    "LICENSE-addon-fit.txt",
    "README.md"
  ]) {
    assert.equal(fs.existsSync(path.join(vendorRoot, file)), true, `${file} missing`);
  }
  const readme = fs.readFileSync(path.join(vendorRoot, "README.md"), "utf8");
  assert.match(readme, /@xterm\/xterm` `6\.0\.0`/);
  assert.match(readme, /@xterm\/addon-fit` `0\.11\.0`/);
  assert.match(readme, /MIT License/);

  assert.match(indexSource, /vendor\/xterm\/xterm\.css[\s\S]*terminal\.css[\s\S]*terminal-files\.css/);
  assert.match(indexSource, /vendor\/xterm\/xterm\.js[\s\S]*vendor\/xterm\/addon-fit\.js[\s\S]*terminal-files\.js[\s\S]*terminal\.js/);
  assert.match(terminalSource, /OrbitTerminalCore/);
  assert.match(terminalSource, /createTerminal\?\.\(TerminalCtor/);
  assert.match(terminalSource, /new FitCtor\(/);
  assert.match(terminalSource, /term\.onData\(/);
  assert.match(terminalSource, /term\.onResize\(/);
  assert.match(terminalSource, /fitAddon\.fit\(\)/);
  assert.match(terminalSource, /session\.term\.write\(displayText,/);
  assert.match(terminalSource, /session\.term\?\.dispose\?\.\(\)/);
  assert.match(terminalSource, /function allocateSessionId/);
  assert.match(terminalSource, /cryptoApi\.randomUUID/);
  assert.match(terminalSource, /function replaceSessionId/);
  assert.match(terminalSource, /result\?\.sessionId/);
  assert.match(terminalSource, /function acknowledgeOutput/);
  assert.match(terminalSource, /ackTerminal/);
  assert.match(terminalSource, /message\.type === "ready"/);
  assert.doesNotMatch(
    terminalSource,
    /isSupported\(\)\)[\s\S]{0,800}setStatus\(session, "connected"\)/
  );
});

test("terminal workspace implements resizable vertical terminal and file-tree split", () => {
  assert.match(terminalSource, /class="terminal-workspace"/);
  assert.match(terminalSource, /class="terminal-pane"/);
  assert.match(terminalSource, /class="terminal-splitter"/);
  assert.match(terminalSource, /class="terminal-files-pane"/);
  assert.match(terminalSource, /data-terminal-action="layout-workspace"/);
  assert.match(terminalSource, /data-terminal-action="layout-terminal"/);
  assert.match(terminalSource, /function handleSplitterPointerDown\(event\)/);
  assert.match(terminalSource, /function handleSplitterKeydown\(event\)/);
  assert.match(terminalSource, /function setLayoutMode\(mode, options = \{\}\)/);
  assert.match(terminalSource, /options\.mode/);
  assert.match(terminalSource, /options\.mode === "files"/);
  assert.match(terminalCss, /grid-template-rows: minmax\(190px, var\(--terminal-split\)\) 7px minmax\(150px, 1fr\)/);
  assert.match(terminalCss, /\.terminal-drawer\[data-layout="terminal"\] \.terminal-splitter/);
  assert.match(terminalCss, /cursor: row-resize/);
  assert.match(terminalCss, /\.terminal-xterm-host/);
  assert.match(terminalCss, /\.terminal-screen:focus-within/);
  assert.doesNotMatch(terminalCss, /\.terminal-screen:focus::after/);
});

test("terminal workspace exposes multi-session tabs, launcher and shortcuts", () => {
  assert.match(terminalSource, /class="terminal-session-bar"/);
  assert.match(terminalSource, /class="terminal-session-tabs"/);
  assert.match(terminalSource, /class="terminal-session-picker"/);
  assert.match(terminalSource, /class="terminal-session-menu"/);
  assert.match(terminalSource, /data-terminal-action="toggle-session-menu"/);
  assert.match(terminalSource, /data-terminal-action="switch-session"/);
  assert.match(terminalSource, /data-terminal-action="close-session-tab"/);
  assert.match(terminalSource, /data-terminal-action="new-session"/);
  assert.match(terminalSource, /function renderSessionTabs/);
  assert.match(terminalSource, /function renderSessionMenu/);
  assert.match(terminalSource, /function startNewSession/);
  assert.match(terminalSource, /function switchSession\(/);
  assert.match(terminalSource, /function handleSessionShortcut/);
  assert.match(terminalSource, /options\.newSession/);
  assert.match(terminalSource, /newSession: true/);
  assert.match(terminalSource, /options\.listMachines/);
  assert.match(terminalSource, /state\.listMachines = options\.listMachines/);
  assert.match(terminalSource, /Digit\|Numpad/);
  assert.match(terminalSource, /event\.ctrlKey && !event\.metaKey && !event\.altKey && key === "Tab"/);
  assert.match(terminalSource, /session\.machine\?\.name|sessionDisplayName/);
  assert.match(terminalSource, /terminal-session-tab-dot/);
  assert.match(terminalCss, /\.terminal-session-bar/);
  assert.match(terminalCss, /\.terminal-session-tabs[\s\S]*overflow-x: auto/);
  assert.match(terminalCss, /\.terminal-session-tab\.is-active/);
  assert.match(terminalCss, /\.terminal-session-tab-close/);
  assert.match(terminalCss, /\.terminal-session-menu\[hidden\]/);
  assert.match(terminalCss, /\.terminal-new-session-btn/);
  assert.match(terminalCss, /@media \(max-width: 1280px\)[\s\S]*\.terminal-session-tab/);
  assert.match(terminalCss, /@media \(max-width: 1080px\)[\s\S]*\.terminal-session-tab-copy small/);
});

test("terminal file tree covers lazy navigation and real SFTP operations", () => {
  assert.match(filesSource, /renderTreeBranch/);
  assert.match(filesSource, /data-tf-action="tree-toggle"/);
  assert.match(filesSource, /data-tf-action="tree-open"/);
  assert.match(filesSource, /data-tf-action="crumb"/);
  assert.match(filesSource, /data-tf-action="upload"/);
  assert.match(filesSource, /data-tf-action="mkdir"/);
  assert.match(filesSource, /data-tf-action="rename-entry"/);
  assert.match(filesSource, /data-tf-action="delete-entry"/);
  assert.match(filesSource, /data-tf-action="sort"/);
  assert.match(filesSource, /data-tf-action="toggle-favorite"/);
  assert.match(filesSource, /data-tf-action="\$\{kind\}-open"/);
  assert.match(filesSource, /"recent-clear"/);
  assert.match(filesSource, /function removeFavoritePath/);
  assert.match(filesSource, /data-tf-action="copy-selected"/);
  assert.match(filesSource, /data-tf-action="cut-selected"/);
  assert.match(filesSource, /data-tf-action="paste-clipboard"/);
  assert.match(filesSource, /data-tf-action="clear-clipboard"/);
  assert.match(filesSource, /data-tf-action="preview-close"/);
  assert.match(filesSource, /data-tf-action="preview-download"/);
  assert.match(filesSource, /data-tf-action="preview-copy"/);
  assert.match(filesSource, /\/node\/files\/list/);
  assert.match(filesSource, /\/node\/files\/read/);
  assert.match(filesSource, /\/node\/files\/upload/);
  assert.match(filesSource, /\/node\/files\/download/);
  assert.match(filesSource, /\/node\/files\/mkdir/);
  assert.match(filesSource, /\/node\/files\/rename/);
  assert.match(filesSource, /\/node\/files\/copy/);
  assert.match(filesSource, /\/node\/files\/move/);
  assert.match(filesSource, /\/node\/files\/delete/);
  assert.match(filesSource, /NAVIGATION_PREFIX/);
  assert.match(filesSource, /orbitdesk:tfiles:nav:v1:/);
  assert.match(filesSource, /function setSort/);
  assert.match(filesSource, /function pasteClipboard/);
  assert.match(filesSource, /function recordRecentPath/);
  assert.match(filesSource, /function setMachineClipboard/);
  assert.match(filesSource, /event\.metaKey \|\| event\.ctrlKey/);
  assert.match(filesSource, /key === "c"/);
  assert.match(filesSource, /key === "v"/);
  assert.match(filesSource, /selectedFileEntries/);
  assert.match(filesSource, /function invalidatePrefix\(prefix\)/);
  assert.match(filesSource, /function performUpload/);
  assert.match(filesSource, /type: "overwrite"/);
  assert.match(filesSource, /确认覆盖远端文件/);
  assert.match(filesSource, /MAX_PREVIEW_BYTES\s*=\s*2 \* 1024 \* 1024/);
  assert.match(filesSource, /tooLarge: true/);
  assert.match(filesSource, /requestId !== state\.listRequest/);
  assert.match(filesSource, /operationToken !== state\.operationToken/);
  assert.match(filesSource, /generation !== state\.generation/);
  assert.match(filesSource, /state\.listRequest \+= 1/);
  assert.match(filesSource, /state\.operationToken \+= 1/);
  assert.match(filesSource, /data-tf-action="preview-download"/);
  assert.match(filesSource, /data-tf-input="filter"/);
  assert.match(filesSource, /data-tf-form="path"/);
  assert.match(filesSource, /data-tf-form="dialog"/);
  assert.match(filesCss, /\.tfiles\.has-preview/);
  assert.match(filesCss, /\.tfiles-tree-scroll/);
  assert.match(filesCss, /\.tfiles-table/);
  assert.match(filesCss, /\.tfiles-preview-text/);
  assert.match(filesCss, /\.tfiles-dialog-layer/);
  assert.match(filesCss, /\.tfiles-quick-groups/);
  assert.match(filesCss, /\.tfiles-sort-btn/);
  assert.match(filesCss, /\.tfiles-clipboard-bar/);
  assert.match(filesCss, /\.tfiles-row\.is-cut/);
});

test("terminal file path helpers normalize traversal and nested joins", () => {
  const files = loadFilesModule();
  assert.equal(files.normalizeRemotePath(""), "/");
  assert.equal(files.normalizeRemotePath("/srv/app/../logs/./today"), "/srv/logs/today");
  assert.equal(files.joinRemotePath("/srv/app", "release.tar.gz"), "/srv/app/release.tar.gz");
  assert.equal(files.parentRemotePath("/srv/app/logs"), "/srv/app");
  assert.equal(files.parentRemotePath("/"), "/");
  assert.equal(files.baseNameRemotePath("/srv/app"), "app");
  assert.equal(files.baseNameRemotePath("/"), "/");
});
