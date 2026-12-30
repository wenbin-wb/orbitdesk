const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { createAppError } = require("./shared/errors.cjs");

const MAC_APPS = Object.freeze([
  { id: "wps", name: "WPS Office", bundle: "wpsoffice.app", executable: "wpsoffice" },
  { id: "libreoffice", name: "LibreOffice", bundle: "LibreOffice.app", executable: "soffice" },
  { id: "word", name: "Microsoft Word", bundle: "Microsoft Word.app", executable: "Microsoft Word" },
  { id: "excel", name: "Microsoft Excel", bundle: "Microsoft Excel.app", executable: "Microsoft Excel" },
  { id: "powerpoint", name: "Microsoft PowerPoint", bundle: "Microsoft PowerPoint.app", executable: "Microsoft PowerPoint" },
  { id: "pages", name: "Pages", bundle: "Pages.app", executable: "Pages" },
  { id: "numbers", name: "Numbers", bundle: "Numbers.app", executable: "Numbers" },
  { id: "keynote", name: "Keynote", bundle: "Keynote.app", executable: "Keynote" },
  { id: "textedit", name: "TextEdit", bundle: "TextEdit.app", executable: "TextEdit" },
  { id: "chrome", name: "Google Chrome", bundle: "Google Chrome.app", executable: "Google Chrome" },
  { id: "edge", name: "Microsoft Edge", bundle: "Microsoft Edge.app", executable: "Microsoft Edge" },
  { id: "firefox", name: "Firefox", bundle: "Firefox.app", executable: "firefox" },
  { id: "safari", name: "Safari", bundle: "Safari.app", executable: "Safari" },
  { id: "brave", name: "Brave Browser", bundle: "Brave Browser.app", executable: "Brave Browser" },
  { id: "preview", name: "Preview", bundle: "Preview.app", executable: "Preview" }
]);

const WINDOWS_APPS = Object.freeze([
  {
    id: "wps",
    name: "WPS Office",
    parts: [
      ["Kingsoft", "WPS Office", "ksolaunch.exe"],
      ["Kingsoft", "WPS Office", "office6", "wps.exe"]
    ]
  },
  {
    id: "libreoffice",
    name: "LibreOffice",
    parts: [["LibreOffice", "program", "soffice.exe"]]
  },
  {
    id: "word",
    name: "Microsoft Word",
    parts: [["Microsoft Office", "root", "Office16", "WINWORD.EXE"]]
  },
  {
    id: "excel",
    name: "Microsoft Excel",
    parts: [["Microsoft Office", "root", "Office16", "EXCEL.EXE"]]
  },
  {
    id: "powerpoint",
    name: "Microsoft PowerPoint",
    parts: [["Microsoft Office", "root", "Office16", "POWERPNT.EXE"]]
  },
  {
    id: "chrome",
    name: "Google Chrome",
    parts: [["Google", "Chrome", "Application", "chrome.exe"]]
  },
  {
    id: "edge",
    name: "Microsoft Edge",
    parts: [["Microsoft", "Edge", "Application", "msedge.exe"]]
  },
  {
    id: "firefox",
    name: "Firefox",
    parts: [["Mozilla Firefox", "firefox.exe"]]
  }
]);

function externalAppError(code, message) {
  return createAppError(code, message);
}

function uniqueExistingFiles(candidates, fsImpl, seen) {
  const result = [];
  for (const candidate of candidates) {
    const executable = path.resolve(String(candidate.executable || ""));
    if (!executable || seen.has(executable)) continue;
    let stats;
    try {
      stats = fsImpl.statSync(executable);
    } catch {
      continue;
    }
    if (!stats.isFile()) continue;
    seen.add(executable);
    result.push({ ...candidate, executable });
  }
  return result;
}

function externalAppCandidates(options = {}) {
  const platform = options.platform || process.platform;
  const env = options.env || process.env;
  const homeDirectory = options.homeDirectory || os.homedir();
  const override = String(env.ORBITDESK_EXTERNAL_APPS || "").trim();
  if (override) {
    return override
      .split("|")
      .map((entry) => entry.trim())
      .filter((entry) => entry && path.isAbsolute(entry))
      .map((executable) => ({
        id: path.basename(executable).toLowerCase().replace(/[^a-z0-9]+/g, "-"),
        name: path.basename(executable).replace(/\.[^.]+$/, ""),
        executable
      }));
  }
  if (platform === "darwin") {
    const roots = options.darwinRoots ||
      ["/Applications", path.join(homeDirectory, "Applications")];
    return MAC_APPS.flatMap((definition) =>
      roots.map((root) => {
        const bundlePath = path.join(root, definition.bundle);
        return {
          id: definition.id,
          name: definition.name,
          bundlePath,
          executable: path.join(bundlePath, "Contents", "MacOS", definition.executable)
        };
      })
    );
  }
  if (platform === "win32") {
    const roots = options.windowsRoots || [
      env.LOCALAPPDATA,
      env.PROGRAMFILES,
      env["PROGRAMFILES(X86)"]
    ].filter(Boolean);
    return WINDOWS_APPS.flatMap((definition) =>
      roots.flatMap((root) =>
        definition.parts.map((parts) => ({
          id: definition.id,
          name: definition.name,
          executable: path.join(root, ...parts)
        }))
      )
    );
  }
  const definitions = [
    ["wps", "WPS Office", ["/usr/bin/wps", "/opt/kingsoft/wps-office/office6/wps"]],
    ["libreoffice", "LibreOffice", ["/usr/bin/libreoffice", "/usr/bin/soffice"]],
    ["chrome", "Google Chrome", ["/usr/bin/google-chrome", "/usr/bin/google-chrome-stable"]],
    ["chromium", "Chromium", ["/usr/bin/chromium", "/usr/bin/chromium-browser", "/snap/bin/chromium"]],
    ["firefox", "Firefox", ["/usr/bin/firefox"]]
  ];
  return definitions.flatMap(([id, name, executables]) =>
    executables.map((executable) => ({ id, name, executable }))
  );
}

function installedExternalApps(options = {}) {
  const fsImpl = options.fsImpl || fs;
  const candidates = Array.isArray(options.candidates)
    ? options.candidates
    : externalAppCandidates(options);
  const seenExecutables = new Set();
  const seenIds = new Set();
  const result = [];
  for (const app of uniqueExistingFiles(candidates, fsImpl, seenExecutables)) {
    const id = String(app.id || path.basename(app.executable)).toLowerCase();
    if (seenIds.has(id)) continue;
    seenIds.add(id);
    result.push({
      id,
      name: String(app.name || path.basename(app.executable)),
      executable: app.executable,
      ...(app.bundlePath ? { bundlePath: app.bundlePath } : {})
    });
  }
  return result;
}

function buildExternalAppLaunchSpec(app, filePath, platform = process.platform) {
  const target = String(filePath || "");
  if (!target || !path.isAbsolute(target)) {
    throw externalAppError("EXTERNAL_APP_FILE_INVALID", "待打开文件路径无效");
  }
  if (platform === "darwin" && app?.bundlePath) {
    return {
      command: "/usr/bin/open",
      args: ["-a", path.resolve(app.bundlePath), target]
    };
  }
  const executable = String(app?.executable || "");
  if (!executable || !path.isAbsolute(executable)) {
    throw externalAppError("EXTERNAL_APP_INVALID", "本机应用路径无效");
  }
  return {
    command: path.resolve(executable),
    args: [target]
  };
}

function launchExternalApp(app, filePath, options = {}) {
  const spawnImpl = options.spawnImpl || spawn;
  const platform = options.platform || process.platform;
  let spec;
  try {
    spec = buildExternalAppLaunchSpec(app, filePath, platform);
  } catch (error) {
    return Promise.reject(error);
  }
  return new Promise((resolve, reject) => {
    let settled = false;
    const child = spawnImpl(spec.command, spec.args, {
      stdio: "ignore",
      detached: true,
      shell: false
    });
    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      child.unref?.();
      resolve();
    }, 1500);
    timer.unref?.();
    child.once("error", (error) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      reject(error);
    });
    child.once("spawn", () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      child.unref?.();
      resolve();
    });
  });
}

function trustedExternalApp(executableInput, options = {}) {
  const target = String(executableInput || "");
  if (!target) return null;
  return installedExternalApps(options).find((app) => app.executable === target) ||
    null;
}

module.exports = {
  externalAppCandidates,
  installedExternalApps,
  buildExternalAppLaunchSpec,
  launchExternalApp,
  trustedExternalApp
};
