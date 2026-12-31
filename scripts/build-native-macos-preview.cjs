#!/usr/bin/env node
"use strict";

const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const buildRoot = path.join(root, "build");
const appRoot = path.join(buildRoot, "OrbitDesk Native Preview.app");
const contents = path.join(appRoot, "Contents");
const macos = path.join(contents, "MacOS");
const resources = path.join(contents, "Resources");
const executableSource = path.join(root, "target", "debug", "orbit-desktop");
const executableTarget = path.join(macos, "OrbitDesk");
const iconSource = path.join(root, "assets", "icon.icns");
const iconTarget = path.join(resources, "OrbitDesk.icns");

execFileSync("cargo", ["build", "-p", "orbit-desktop", "--locked"], {
  cwd: root,
  stdio: "inherit"
});

fs.rmSync(appRoot, { recursive: true, force: true });
fs.mkdirSync(macos, { recursive: true });
fs.mkdirSync(resources, { recursive: true });
fs.copyFileSync(executableSource, executableTarget);
fs.chmodSync(executableTarget, 0o755);
if (fs.existsSync(iconSource)) {
  fs.copyFileSync(iconSource, iconTarget);
}

const infoPlist = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>zh_CN</string>
  <key>CFBundleDisplayName</key>
  <string>OrbitDesk</string>
  <key>CFBundleExecutable</key>
  <string>OrbitDesk</string>
  <key>CFBundleIconFile</key>
  <string>OrbitDesk</string>
  <key>CFBundleIdentifier</key>
  <string>com.orbitdesk.desktop</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>OrbitDesk Native Preview</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>0.1.0</string>
  <key>CFBundleVersion</key>
  <string>1</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSPrincipalClass</key>
  <string>NSApplication</string>
</dict>
</plist>
`;
fs.writeFileSync(path.join(contents, "Info.plist"), infoPlist, "utf8");
fs.writeFileSync(path.join(contents, "PkgInfo"), "APPL????", "utf8");

execFileSync(
  "codesign",
  ["--force", "--deep", "--sign", "-", appRoot],
  { cwd: root, stdio: "inherit" }
);

console.log(appRoot);
