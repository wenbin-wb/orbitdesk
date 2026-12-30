# 版本与发布流程

OrbitDesk 使用 [Semantic Versioning](https://semver.org/lang/zh-CN/)：

- 开发版：`1.0.0-dev.0`、`1.0.0-dev.1`……
- 测试版：`1.0.0-beta.1`、`1.0.0-rc.1`……
- 正式版：`1.0.0`、`1.0.1`、`1.1.0`……

当前正式版本为 `1.0.1`，下一开发周期使用 `1.0.2-dev.<run_number>`。

## 开发构建

`.github/workflows/dev-build.yml` 支持两种触发方式：

- 手动触发：Actions → Development Build → Run workflow，可填写自定义版本号。
- 每日定时：UTC 18:00（北京时间次日 02:00）自动构建一次。

开发构建会：

1. 在 macOS、Windows、Linux 上分别安装依赖。
2. 使用 `ORBITDESK_VERSION` 注入开发版本号（默认 `1.0.2-dev.<run_number>`）。
3. macOS 同时构建 `arm64` 与 `x64` DMG（缺失架构的 Electron 运行时由 `@electron/get` 自动下载）；Linux 构建 tar.gz、`.deb` 与 AppImage；Windows 构建 zip。
4. 上传为 GitHub Actions Artifact，保留 14 天。

开发构建不会创建 GitHub Release。

## 正式发布

1. 将 `package.json` 与 `package-lock.json` 的版本改为正式版本，例如 `1.0.0`。
2. 更新 `CHANGELOG.md` 与需要发布的文档。
3. 本地验证：

```bash
npm ci
npm test
npm run build:app
npm run smoke
```

4. 提交并推送：

```bash
git add package.json package-lock.json CHANGELOG.md
git commit -m "chore(release): v1.0.0"
git push origin main
```

5. 创建并推送标签：

```bash
git tag v1.0.0
git push origin v1.0.0
```

`.github/workflows/release.yml` 会：

- 校验标签 `v1.0.0` 与 `package.json` 版本一致。
- 运行完整测试。
- 构建 macOS `arm64` / `x64` 双架构 DMG 与 zip、Windows x64 ZIP / NSIS `setup.exe` / WiX `.msi`、Linux x64 tar.gz / `.deb` / AppImage。
- 生成 `SHA256SUMS.txt`。
- 自动创建 GitHub Release 并上传全部产物。

发布产物使用明确的平台命名，下载时不会混淆：

- macOS：`OrbitDesk-<version>-macos-arm64.dmg`、`OrbitDesk-<version>-macos-x64.dmg` 及对应 zip。
- Windows：`OrbitDesk-<version>-windows-x64-setup.exe`（NSIS 安装程序）、`OrbitDesk-<version>-windows-x64.msi`（WiX MSI，适合企业批量部署）以及免安装 `OrbitDesk-<version>-windows-x64.zip`（解压后的 `OrbitDesk-win32-x64/OrbitDesk.exe` 为启动程序）。
- Linux：`OrbitDesk-<version>-linux-x64.tar.gz`、`.deb`、`.AppImage`。

也可以在 Actions 中手动触发 Release 工作流，填写已存在的标签名（如 `v1.0.0`）。

## 代码签名与公证

未配置密钥时，macOS 仍使用 ad-hoc 签名，产物可用于内部测试。配置以下 GitHub Actions Secrets 后，Release 工作流会自动启用正式签名与公证：

- `MACOS_CERT_P12`：Developer ID Application 证书的 base64 编码 `.p12`。
- `MACOS_CERT_PASSWORD`：上述 `.p12` 的密码。
- `APPLE_ID`：用于 notarization 的 Apple ID。
- `APPLE_TEAM_ID`：Apple Developer Team ID。
- `APPLE_APP_SPECIFIC_PASSWORD`：Apple ID 的 App-Specific Password。

`build-app.cjs` 还会写入 `ElectronAsarIntegrity`，并在签名时启用 Hardened Runtime 与时间戳；DMG 会经过 `notarytool` 提交并由 `stapler` 装订公证票据。

## 尚待补充

- Windows Authenticode 签名：需在 Windows runner 上导入 `.pfx` 并对 `OrbitDesk.exe` 执行 `signtool`（当前 Windows 产物未签名）。
- Linux `.rpm` 与 arm64 原生包（当前提供 `.deb` 与 x64 AppImage）。
- 自动更新：计划接入 `electron-updater` 或基于 GitHub Releases 的签名更新清单。
