# 版本与发布流程

OrbitDesk 使用 [Semantic Versioning](https://semver.org/lang/zh-CN/)：

- 开发版：`1.0.0-dev.0`、`1.0.0-dev.1`……
- 测试版：`1.0.0-beta.1`、`1.0.0-rc.1`……
- 正式版：`1.0.0`、`1.0.1`、`1.1.0`……

当前仓库版本为 `1.0.0-dev.0`，尚未发布正式版。

## 开发构建

`.github/workflows/dev-build.yml` 支持两种触发方式：

- 手动触发：Actions → Development Build → Run workflow，可填写自定义版本号。
- 每日定时：UTC 18:00（北京时间次日 02:00）自动构建一次。

开发构建会：

1. 在 macOS、Windows、Linux 上分别安装依赖。
2. 使用 `ORBITDESK_VERSION` 注入开发版本号（默认 `1.0.0-dev.<run_number>`）。
3. 生成对应平台安装包/压缩包。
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
- 构建 macOS DMG、Windows ZIP、Linux tar.gz。
- 生成 `SHA256SUMS.txt`。
- 自动创建 GitHub Release 并上传全部产物。

也可以在 Actions 中手动触发 Release 工作流，填写已存在的标签名（如 `v1.0.0`）。

## 后续正式分发能力

当前产物为本地/开发构建，macOS 使用 ad-hoc 签名。正式面向用户分发前建议补齐：

- macOS：Developer ID Application 签名 + notarization。
- Windows：Authenticode 代码签名。
- Linux：AppImage / deb / rpm 等发行格式。
- 自动更新：`electron-updater` 或自建更新清单与签名校验。

在这些能力完成前，不建议将 `1.0.0` 标记为稳定正式版。
