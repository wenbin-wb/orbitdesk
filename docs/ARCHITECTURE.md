# 架构说明

## 设计目标

- 离线优先：除用户显式配置的 SSH 节点与模型服务外，不依赖第三方云服务。
- 本地安全：控制面仅监听回环地址，凭据与业务数据在本机加密保存。
- 真实运维：使用系统 OpenSSH 执行命令、交互终端与 SFTP 传输。
- 可审计：高危操作显式确认，AI 工具调用支持审批、拒绝与审计。
- 可维护：原生 JavaScript/CSS、模块边界清晰、测试覆盖关键路径。

## 目录结构

```text
.
├── assets/                应用图标与静态资源
├── docs/                  功能、架构、路线图与界面截图
├── scripts/               构建、隔离运行与冒烟测试
├── src/
│   ├── main.cjs           Electron 主进程与服务生命周期
│   ├── preload.cjs        contextBridge 安全桥
│   ├── local-service.cjs  本地 HTTP 控制面与业务路由
│   ├── ssh-backend.cjs    SSH/SFTP/命令执行后端
│   ├── terminal-host.cjs  交互式 PTY 会话管理
│   ├── remote-system.cjs  远程系统、存储、网络与服务能力
│   ├── ai-backend.cjs     模型、知识库、会话与工具调用
│   ├── component-manager.cjs 离线组件与签名信任
│   ├── backup-manager.cjs 加密备份与安全快照
│   ├── github-sync.cjs    云同步合并、加密与 GitHub/WebDAV/S3 客户端
│   ├── tunnel-manager.cjs SSH SOCKS 与本地转发
│   ├── server-browser.cjs 服务器浏览器窗口与代理
│   ├── external-*.cjs     本机应用打开、缓存与分块回写
│   ├── office-preview.cjs Office 版式级预览
│   ├── pdf-text-extractor.cjs PDF 文本提取
│   ├── platform.cjs       跨平台 SSH/SFTP/Python 路径解析
│   ├── pty-host.py        PTY 辅助进程
│   ├── sftp-host.py       SFTP 辅助进程
│   └── renderer/          主界面、桌面环境、终端与编辑器
├── test/                  Node 单元与静态接线测试
├── package.json
├── LICENSE
├── NOTICE.md
└── CHANGELOG.md
```

## 进程与模块

### Electron 主进程

- 管理窗口、系统托盘、服务启停、端口与本地目录。
- 通过 `preload.cjs` 暴露固定白名单 API，不暴露任意 Node.js 能力。
- 负责安全源 `orbitdesk://renderer`、CSP 与本地存储迁移。

### 本地控制面

- 仅绑定 `127.0.0.1`，校验 Host、Origin 与会话令牌。
- 提供节点、文件、终端、系统、AI、组件、备份与设置路由。
- 业务数据保存到独立 `userData` 目录，敏感字段使用本地密钥加密。

### SSH / SFTP / 终端

- 使用系统 OpenSSH 与隔离 `known-hosts`。
- `terminal-host.cjs` 管理 PTY 会话、ACK 背压、窗口尺寸与清理。
- `ssh-backend.cjs` 负责命令执行、SFTP 批处理、断点续传、归档与搜索。
- Python 辅助脚本用于 PTY/SFTP 的稳定交互，输入通过标准输入传递。

### 渲染器

- `src/renderer/app.js`：主工作区（机群、命令、批量任务、AI、设置）。
- `src/renderer/desktop.js`：独立 Web 桌面环境、窗口、Dock、启动器与内置应用。
- `src/renderer/terminal*.js`：终端、文件树、Shell 集成与命令输出。
- `src/renderer/editor-advanced.js`：差异、三方合并、代码折叠、多光标与矩形粘贴。
- `src/renderer/terminal-editor-tools.js`：编码、高亮、查找替换、缩进与大纲。
- `src/renderer/desktop-system.js`：系统中心各面板。
- `src/renderer/vendor/`：xterm.js 与 pdfjs-dist 本地资产。

## 数据流

1. 渲染器通过 `window.orbit` / `window.OrbitApi` 调用主进程或本地控制面。
2. 本地控制面校验参数与权限后，调用 SSH 后端或本地模块。
3. SSH 后端通过系统 OpenSSH 执行受限命令或 SFTP 批处理。
4. 结果经统一协议返回，渲染器严格转义后再渲染。
5. 高危操作需要确认；AI 工具调用进入审批与审计流程。

## 本地存储

- `config.json`：语言、端口、主题与窗口偏好。
- `orbit-service/<hash>/orbit-data.json`：节点、命令、任务、AI 配置等业务数据。
- `orbit-service/<hash>/orbit-secret.key`：未设置仓库密码时的本机数据密钥。
- `orbit-service/<hash>/known-hosts`：隔离的 SSH 主机密钥。
- `backups/`：恢复前加密安全快照。
- `external-browser-profiles/`：本机 Chrome 模式按节点隔离的 Profile。
- `external-file-cache/`：本机应用打开远程文件时的受控缓存。

## 安全模型

- 本地控制面只监听 `127.0.0.1`，严格校验 Host、Origin 与 Token。
- 仓库密码使用 `scrypt` 派生 KEK，以 AES-256-GCM 包装随机 DEK。
- 生产渲染器使用受控协议与严格 CSP，禁止内联脚本和 `unsafe-eval`。
- 远程路径、归档条目、组件 ZIP、外部回写与 AI 工具参数执行边界校验。
- 组件清单支持 SHA-256 完整性校验与 Ed25519 签名信任、有效期和吊销管理。
- 所有写操作、删除、重启、组件导入与外部回写均要求显式确认。

## 构建与验证

```bash
npm ci
npm test
npm run build:app
npm run smoke
```

`npm run build:app` 会按当前平台构建。macOS 使用现有 DMG 流程，生成：

- `build/app.asar`
- `build/OrbitDesk.app`
- `build/OrbitDesk-<version>-macos-<arch>.dmg`

Windows/Linux 使用 `scripts/package-app.cjs` 与 `@electron/packager` 生成对应平台目录及 `windows-<arch>.zip`、`macos-<arch>.zip`、`linux-<arch>.tar.gz`；Windows 额外通过 NSIS 生成 `windows-<arch>-setup.exe`、通过 WiX 生成 `windows-<arch>.msi` 安装包。跨平台命令：

```bash
npm run build:mac
npm run build:win
npm run build:linux
npm run build:all
```

离线或受限网络打包时，可通过 `ORBITDESK_ELECTRON_ZIP_DIR` 指向已缓存的 Electron ZIP 目录。

本地 macOS 构建使用 ad-hoc 签名；正式发布需要 Developer ID 签名与公证。

开发构建与正式发布工作流见 [RELEASING.md](RELEASING.md)。

## 第三方组件

详见 [NOTICE.md](../NOTICE.md)。核心第三方组件：

- Electron（MIT）
- xterm.js / xterm-addon-fit（MIT）
- pdfjs-dist（Apache-2.0）
