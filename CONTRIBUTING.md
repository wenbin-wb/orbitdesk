# 贡献指南

感谢你有兴趣为 OrbitDesk 贡献代码、文档或问题反馈。

## 提交 Issue

- Bug 报告请使用仓库的 Bug 模板，说明操作系统版本、OrbitDesk 版本、复现步骤、期望行为与实际行为。
- 功能建议请使用 Feature 模板，说明使用场景与期望的交互。
- 提交前先搜索是否已有相同 Issue。
- 请勿在公开 Issue 中粘贴密码、私钥、访问令牌、真实主机地址或未脱敏日志。

## 开发环境

- macOS、Windows 10/11 或 Linux x64
- Node.js 22+
- OpenSSH 客户端（`ssh`、`sftp`、`ssh-keyscan`）
- Python 3（macOS/Linux 用于 PTY/SFTP 辅助进程；Windows 可省略，终端会自动回退到直接 SSH 模式）

```bash
npm ci
npm test
```

构建与冒烟测试：

```bash
npm run build:app
npm run smoke
```

如果网络无法下载 Electron，macOS 可通过 `ORBITDESK_ELECTRON_APP` 指向已有的 Electron `.app`，其他平台可通过 `ORBITDESK_ELECTRON_BIN` 指定运行时可执行文件。

## 开发约定

- 保持现有 CommonJS + 原生 JavaScript/CSS 结构，不引入未经讨论的运行时依赖。
- 所有用户输入、远程输出与文件内容在渲染前必须转义，禁止 `eval`、`new Function` 与内联脚本。
- 不破坏生产环境的 CSP、`orbitdesk://renderer` 协议与本地控制面校验。
- 新增或修改行为必须补充测试；涉及界面交互时同时补充静态接线或运行时测试。
- 修改功能后同步更新 `README.md`、`docs/FEATURES.md`、`docs/ARCHITECTURE.md` 或 `CHANGELOG.md` 中受影响的部分。
- 不提交本机数据、`.runtime/`、`build/`、密钥、日志或真实服务器信息。

## 提交规范

提交信息使用 Conventional Commits：

- `feat:` 新功能
- `fix:` 缺陷修复
- `refactor:` 重构
- `docs:` 文档
- `test:` 测试
- `ci:` 构建与工作流
- `chore:` 维护性变更

每个逻辑变更尽量保持独立提交。不要添加无关的 `Co-Authored-By` 尾注。

## Pull Request

1. 从最新 `main` 创建分支。
2. 完成修改并运行 `npm test`。
3. 涉及桌面构建或交互时运行 `npm run build:app` 与冒烟测试；跨平台打包可使用 `build:mac`、`build:win`、`build:linux` 或 `build:all`。
4. 按 PR 模板填写变更内容、原因与验证方式。
5. 确认 CI 通过后再请求合并。

## 安全问题

请勿在公开 Issue 中披露未修复的安全漏洞，流程见 [SECURITY.md](SECURITY.md)。
