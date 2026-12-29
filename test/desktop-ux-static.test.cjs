const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const root = path.join(__dirname, "..");
const read = (relativePath) => fs.readFileSync(path.join(root, relativePath), "utf8");

test("desktop launcher and shortcut editor provide clear keyboard and live-preview affordances", () => {
  const desktop = read("src/renderer/desktop.js");
  const css = read("src/renderer/desktop.css");
  const styles = read("src/renderer/styles.css");

  assert.match(desktop, /od-launcher-footer/);
  assert.match(desktop, /<kbd>↑<\/kbd><kbd>↓<\/kbd>/);
  assert.match(desktop, /<kbd>Enter<\/kbd>/);
  assert.match(desktop, /<kbd>Esc<\/kbd>/);
  assert.match(css, /\.od-launcher-search:focus-within/);
  assert.match(css, /\.od-launcher-footer[\s\S]*font-size: 9\.5px/);
  assert.match(css, /\.od-launcher-app\.is-locked/);
  assert.match(desktop, /od-launcher-offline-tag/);
  assert.match(desktop, /state\.prefs\.shortcuts[\s\S]*locked/);
  assert.match(desktop, /state\.launcher\.hoverArmed = false/);
  assert.match(desktop, /!state\.launcher\.open \|\| !state\.launcher\.hoverArmed/);
  assert.match(desktop, /if \(state\.launcher\.open\) state\.launcher\.hoverArmed = true/);
  assert.match(desktop, /const returnFocus = closeLauncher\(false\)/);
  assert.match(desktop, /state\.focusReturnHint = returnFocus/);

  assert.match(desktop, /data-od-shortcut-preview-icon/);
  assert.match(desktop, /data-od-shortcut-preview-name/);
  assert.match(desktop, /data-od-shortcut-preview-type/);
  assert.match(desktop, /function updateShortcutPreview/);
  assert.match(desktop, /shortcutIconLabel/);
  assert.match(desktop, /shortcutColorLabel/);
  assert.match(desktop, /aria-pressed="\$\{active\}"/);
  assert.match(desktop, /node\.tabIndex = active \? 0 : -1/);
  assert.match(css, /\.od-sc-preview-card/);
  assert.match(css, /\.od-sc-preview-icon/);
  assert.match(css, /\.od-sc-preview-copy/);
  assert.match(css, /\.od-shortcut-icon-grid button:focus-visible/);
});

test("shortcut dialog has field-level validation, pinned errors and persisted modal focus", () => {
  const desktop = read("src/renderer/desktop.js");
  const css = read("src/renderer/desktop.css");

  assert.match(desktop, /role="dialog" aria-modal="true" aria-labelledby="od-shortcut-dialog-title"/);
  assert.match(desktop, /novalidate/);
  assert.match(desktop, /function trapModalFocus/);
  assert.match(desktop, /function captureCurrentFocus/);
  assert.match(desktop, /function restoreFocusNode/);
  assert.match(desktop, /event\.isComposing \|\| event\.keyCode === 229/);
  assert.match(desktop, /showShortcutError\(form, "name"/);
  assert.match(desktop, /showShortcutError\(form, "target"/);
  assert.match(desktop, /field\.setAttribute\("aria-invalid", "true"\)/);
  assert.match(desktop, /role="alert" aria-live="assertive"/);
  assert.match(css, /\.od-field-row\.is-invalid \.od-input/);
  assert.match(desktop, /Discard unsaved shortcut changes/);
  assert.match(
    desktop,
    /<\/div>\s*<div class="od-sc-dialog-error" id="od-shortcut-form-error"/
  );
  assert.match(desktop, /folder paths cannot exceed 4096/i);
  assert.match(desktop, /web addresses cannot exceed 2048/i);
});

test("desktop interactions cover keyboard activation, menus, selection and async feedback", () => {
  const desktop = read("src/renderer/desktop.js");
  const css = read("src/renderer/desktop.css");
  const styles = read("src/renderer/styles.css");

  assert.match(desktop, /event\.detail === 0/);
  assert.match(desktop, /function moveDesktopIconFocus/);
  assert.match(desktop, /function openDesktopIconMenu/);
  assert.match(desktop, /key === "f2"/);
  assert.match(desktop, /key === "delete"/);
  assert.match(desktop, /\["ArrowDown", "ArrowUp", "Home", "End"\]/);
  assert.match(desktop, /hideMenu\(true\)/);
  assert.match(desktop, /menuReturnFocus/);
  assert.match(desktop, /event\.key === "ArrowUp"\) nextIndex = currentIndex < 0/);
  assert.match(desktop, /selectDesktopIcon\(appId\)/);
  assert.match(desktop, /target\.closest\?\.\("\.od-desktop-area"\)/);
  assert.match(desktop, /!target\.closest\?\.\("\.od-window"\)/);

  assert.match(desktop, /shortcutOutputSeq \+= 1/);
  assert.match(desktop, /const requestSeq = \+\+state\.shortcutOutputSeq/);
  assert.match(desktop, /requestSeq !== state\.shortcutOutputSeq/);
  assert.match(desktop, /if \(requestSeq === state\.shortcutOutputSeq\) renderShortcutOutput\(\)/);
  assert.match(desktop, /completedAt: Date\.now\(\)/);
  assert.match(desktop, /const hasOutput = Boolean\(stdout \|\| stderr\)/);
  assert.match(desktop, /String\(result\?\.error \|\| ""\)/);
  assert.match(desktop, /result\.stderr \|\| result\.error \|\| state\.shortcutOutput\.error/);
  assert.match(desktop, /Command failed without returning error output/);
  assert.match(desktop, /role="status" aria-live="polite"/);
  assert.match(desktop, /aria-busy="\$\{current\.loading\}"/);

  assert.match(desktop, /win\.data\.busy/);
  assert.match(desktop, /A file operation is still in progress/);
  assert.match(desktop, /textarea\.readOnly = Boolean\(busy\) \|\| Boolean\(win\.data\.foldView\)/);
  assert.match(desktop, /const contentSnapshot = payload\.content/);
  assert.match(desktop, /Content changed during save; save again/);
  assert.match(desktop, /action === "open"[\s\S]*Opening/);
  assert.match(desktop, /action === "save"[\s\S]*Saving/);
  assert.match(desktop, /pendingAction/);
  assert.match(desktop, /pendingPid/);
  assert.match(desktop, /function updateTaskRefreshButton/);
  assert.match(css, /\.od-btn\.is-busy > svg/);
  assert.match(css, /\.od-process-search:focus-within/);
  assert.match(css, /@media \(prefers-reduced-motion: reduce\)/);
  assert.match(styles, /\.toast-root\s*\{[\s\S]*z-index: 10000/);
});

test("system settings, network tools, process details and reboot resume are wired", () => {
  const desktop = read("src/renderer/desktop.js");
  const css = read("src/renderer/desktop.css");
  const html = read("src/renderer/index.html");
  const systemCss = read("src/renderer/desktop-system.css");
  assert.match(html, /desktop-system\.css/);
  assert.match(html, /desktop-system\.js/);
  assert.match(desktop, /data-od-settings-tab=/);
  assert.match(desktop, /OrbitDesktopSystem\?\.mountPanel/);
  assert.match(desktop, /tab: "network"/);
  assert.match(desktop, /tab: "logs"/);
  assert.match(desktop, /\/node\/process\/info/);
  assert.match(desktop, /data-od-process-info/);
  assert.match(desktop, /data-od-process-detail-layer/);
  assert.match(desktop, /reboot-requested/);
  assert.match(desktop, /connectToken/);
  assert.match(desktop, /terminalApi\.closeTerminal\?\.\(returnedId\)/);
  assert.match(css, /\.od-process-detail-card/);
  assert.match(systemCss, /\.od-settings-nav/);
});
