const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const appSource = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "app.js"),
  "utf8"
);
const terminalSource = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "terminal.js"),
  "utf8"
);
const stylesSource = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "styles.css"),
  "utf8"
);
const indexSource = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "index.html"),
  "utf8"
);

test("settings general controls are wired to refresh, terminal fullscreen and sound", () => {
  assert.match(appSource, /id="general-settings"/);
  assert.match(appSource, /data-action="toggle-auto-refresh"/);
  assert.match(appSource, /data-action="toggle-terminal-fullscreen"/);
  assert.match(appSource, /data-action="toggle-sound"/);
  assert.match(appSource, /setInterval\(runAutoRefreshTick, 30_000\)/);
  assert.match(appSource, /document\.visibilityState === "hidden"/);
  assert.match(appSource, /state\.autoRefresh\.running/);
  assert.match(appSource, /terminalFullscreen: false/);
  assert.match(appSource, /soundEnabled: true/);
  assert.match(appSource, /AudioContext/);
  assert.match(appSource, /function shouldDeferBackgroundRender\(\)/);
  assert.match(appSource, /state\.modal\) return true/);
  assert.match(appSource, /document\.getElementById\("terminal-root"\)/);
  assert.match(appSource, /function renderFleetIfSafe\(\) \{[\s\S]{0,180}shouldDeferBackgroundRender\(\)/);
  assert.match(appSource, /应用后台服务已停止，自动刷新已暂停/);
  assert.match(appSource, /state\.service\.running \? "" : "disabled"/);
  assert.match(terminalSource, /function setFullscreen\(enabled\)/);
  assert.match(terminalSource, /setFullscreen,/);
});

test("task log panel exposes guarded copy and download actions", () => {
  assert.match(appSource, /data-action="copy-task-log"/);
  assert.match(appSource, /data-action="download-task-log"/);
  assert.match(appSource, /const logReady = Boolean\(/);
  assert.match(appSource, /!log\.error/);
  assert.match(appSource, /logReady \? "" : "disabled"/);
  assert.match(appSource, /state\.taskLog\?\.loading \|\| state\.taskLog\?\.error/);
  assert.match(appSource, /function copyTaskLog\(\)/);
  assert.match(appSource, /function downloadTaskLog\(\)/);
  assert.match(appSource, /Blob\(\[content\], \{ type: "text\/plain;charset=utf-8" \}\)/);
});

test("import feedback uses accurate added/updated/skipped/error summary", () => {
  assert.match(appSource, /function importSummary\(result\)/);
  assert.match(appSource, /result\?\.added/);
  assert.match(appSource, /result\?\.updated/);
  assert.match(appSource, /result\?\.skipped/);
  assert.match(appSource, /result\?\.errors/);
  assert.doesNotMatch(appSource, /result\?\.imported\?\.length/);
});

test("script language controls follow command type and version defaults stay aligned", () => {
  const languageSelects = appSource.match(
    /name="language" \$\{type === "script" \? "" : "disabled"\}/g
  ) || [];
  assert.equal(languageSelects.length, 2);
  assert.equal(
    (appSource.match(/renderScriptLanguageOptions\(/g) || []).length >= 3,
    true
  );
  assert.match(appSource, /\["bash", "Bash"\]/);
  assert.match(appSource, /\["zsh", "Zsh"\]/);
  assert.match(appSource, /\["javascript-module", "JavaScript \(ESM\)"\]/);
  assert.match(appSource, /mjs: "javascript-module"/);
  assert.match(appSource, /bash: "bash"/);
  assert.match(appSource, /zsh: "zsh"/);
  assert.match(appSource, /const isScript = target\.value === "script"/);
  assert.doesNotMatch(appSource, /1\.1\.0/);
  assert.doesNotMatch(appSource, /version: "1\.7\.0"/);
  assert.match(appSource, /version: "1\.0\.0"/);
  assert.match(stylesSource, /\.log-actions/);
  assert.match(stylesSource, /\.settings-status-hint/);
});

test("workspace lock state follows server locked/open fields and host trust can be reset", () => {
  assert.match(appSource, /function parsePasswordStatus\(status\)/);
  assert.match(appSource, /const locked = typeof status\?\.locked === "boolean"/);
  assert.match(appSource, /state\.locking = state\.passwordStatus\.locked/);
  assert.doesNotMatch(appSource, /state\.locking = encrypted/);
  assert.match(appSource, /data-action="reset-host-key"/);
  assert.match(appSource, /\/node\/resetHostKey/);
  assert.match(appSource, /数据密钥/);
  assert.match(stylesSource, /\.host-key-copy/);
});

test("fleet disk metrics expose hover and click details for multiple mounts", () => {
  assert.match(appSource, /data-action="show-disk-details"/);
  assert.match(appSource, /data-disk-trigger=/);
  assert.match(appSource, /function renderDiskDetailsModal\(\)/);
  assert.match(appSource, /function showDiskTooltip\(trigger\)/);
  assert.match(appSource, /function machineDisks\(machine\)/);
  assert.match(appSource, /metricsVersion/);
  assert.match(indexSource, /id="disk-tooltip"/);
  assert.match(stylesSource, /\.disk-tooltip\s*\{/);
  assert.match(stylesSource, /\.disk-detail-row\s*\{/);
  assert.match(stylesSource, /\.metric-button\s*\{/);
});

test("fleet cards keep a clear action hierarchy without empty note rows", () => {
  assert.match(appSource, /class="server-card-actions"/);
  assert.match(appSource, /class="server-utility-row"/);
  assert.match(appSource, /data-machine-id="\$\{attr\(machine\.id\)\}"/);
  assert.match(appSource, /function patchFleetBody\(/);
  assert.match(appSource, /function serverStatCards\(/);
  assert.match(appSource, /class="server-address-host"/);
  assert.match(appSource, /class="server-address-user"/);
  assert.match(appSource, /class="server-address-sep"/);
  assert.doesNotMatch(appSource, /尚未添加备注/);
  assert.match(stylesSource, /\.server-launch-row\s*\{[^}]*grid-template-columns:\s*repeat\(4/);
  assert.match(stylesSource, /\.server-utility-row\s*\{[^}]*grid-template-columns:\s*repeat\(3/);
  assert.match(stylesSource, /\.server-card-actions\s*\{[^}]*margin-top:\s*auto/);
  const fleetRefreshBlock = appSource.match(
    /function renderFleetIfSafe\(\) \{[\s\S]*?\n  \}/
  )?.[0] || "";
  assert.ok(fleetRefreshBlock.includes("patchFleetBody()"));
  assert.equal(fleetRefreshBlock.includes("renderApp()"), false);
  const autoRefreshBlock = appSource.match(
    /async function runAutoRefreshTick\(\) \{[\s\S]*?\n  \}/
  )?.[0] || "";
  assert.ok(autoRefreshBlock.length > 0);
  assert.equal(autoRefreshBlock.includes("renderApp()"), false);
});

test("GitHub cloud sync settings expose modes, interval, scopes and actions", () => {
  assert.match(appSource, /function renderGithubSyncSettings\(/);
  assert.match(appSource, /data-form="github-sync-settings"/);
  assert.match(appSource, /data-action="github-sync-test"/);
  assert.match(appSource, /data-action="github-sync-now"/);
  assert.match(appSource, /data-action="github-sync-reset"/);
  assert.match(appSource, /name="intervalMinutes"/);
  assert.match(appSource, /value="pull"/);
  assert.match(appSource, /name="provider"/);
  assert.match(appSource, /name="webdavUrl"/);
  assert.match(appSource, /name="webdavPassword"/);
  assert.match(appSource, /name="s3Endpoint"/);
  assert.match(appSource, /name="s3Bucket"/);
  assert.match(appSource, /name="s3SecretAccessKey"/);
  assert.match(appSource, /data-sync-provider-panel/);
  assert.match(appSource, /name="scope_\$\{scope\.key\}"/);
  assert.match(appSource, /key: "aiProviders"/);
  assert.match(appSource, /key: "aiKnowledge"/);
  assert.match(appSource, /key: "credentials"/);
  assert.match(appSource, /\/api\/github_sync\/save/);
  assert.match(appSource, /\/api\/github_sync\/run/);
  assert.match(stylesSource, /\.github-sync-grid\s*\{/);
  assert.match(stylesSource, /\.github-sync-scope-grid\s*\{/);
  assert.match(stylesSource, /\.github-sync-provider-panel\[hidden\]\s*\{/);
  assert.match(appSource, /renderModal\(\{ preserveInputs: true \}\);/);
  assert.match(appSource, /function captureModalInputState\(/);
  assert.match(appSource, /function restoreModalInputState\(/);
});
