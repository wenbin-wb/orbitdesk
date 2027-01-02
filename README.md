<div align="center">

# 🛰️ OrbitDesk · 星轨工作台

**离线优先的跨平台服务器运维工作台**

> 在一个原生桌面应用里管理 SSH 节点、交互终端、SFTP 文件、系统服务、Docker/Compose、网络、AI 助手与桌面环境。

**Electron 44 · Node.js 22 · 原生 JavaScript/CSS · OpenSSH · SFTP · xterm.js · PDF.js**

[![CI](https://github.com/wenbin-wb/orbitdesk/actions/workflows/ci.yml/badge.svg)](https://github.com/wenbin-wb/orbitdesk/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Node](https://img.shields.io/badge/Node.js-22%2B-brightgreen.svg)](https://nodejs.org/)
[![Electron](https://img.shields.io/badge/Electron-44-47848f.svg)](https://www.electronjs.org/)
[![Platform](https://img.shields.io/badge/Platform-macOS%20%7C%20Windows%20%7C%20Linux-111827.svg)](#环境要求)

[电子 1.x 功能说明](docs/FEATURES.md) · [电子 1.x 架构设计](docs/ARCHITECTURE.md) · [原生迁移矩阵](docs/REFACTOR_FEATURE_MATRIX.md) · [界面规范](docs/UI_DESIGN_SYSTEM.md) · [贡献指南](CONTRIBUTING.md) · [安全策略](SECURITY.md)

</div>

> 分支说明：`main` 继续维护 Electron 1.x；`refactor/native-rust` 承载原生 Rust/GPUI 重构，功能状态与剩余项以 [原生迁移矩阵](docs/REFACTOR_FEATURE_MATRIX.md) 为准。

---

## 界面预览

<div align="center">

| 机群总览 | 终端与文件树 |
|---|---|
| ![机群总览](docs/screenshots/orbitdesk-fleet.png) | ![终端与文件树](docs/screenshots/orbitdesk-terminal.png) |

| 桌面环境 | 文件工作台 |
|---|---|
| ![桌面环境](docs/screenshots/orbitdesk-desktop.png) | ![文件工作台](docs/screenshots/orbitdesk-file-workbench.png) |

| 文本编辑器 | 桌面 AI 助手 |
|---|---|
| ![文本编辑器](docs/screenshots/orbitdesk-editor.png) | ![桌面 AI 助手](docs/screenshots/orbitdesk-desktop-ai.png) |

| Docker 管理 | 启动器 |
|---|---|
| ![Docker 管理](docs/screenshots/orbitdesk-docker.png) | ![启动器](docs/screenshots/orbitdesk-launcher.png) |

</div>

更多界面截图见 [`docs/screenshots/`](docs/screenshots/)。

## 项目简介

OrbitDesk 面向需要同时管理多台 Linux/macOS 服务器的开发者与运维人员。它不依赖云端控制台，节点连接、命令执行、文件传输、凭据保存与模型配置都在本机完成。

核心设计原则：

- **离线优先**：默认不连接第三方云服务；仅访问你显式配置的 SSH 节点、模型服务，以及可选的 GitHub / WebDAV / S3 同步存储。
- **真实运维**：使用系统 OpenSSH 执行命令、PTY 终端与 SFTP 传输。
- **本地安全**：控制面仅监听 `127.0.0.1`，凭据与业务数据在本机加密保存。
- **可审计**：高危操作显式确认，AI 工具调用支持审批、拒绝与审计。
- **桌面体验**：独立 Web 桌面环境、多窗口管理、Dock、启动器与系统中心。

## 核心能力

- **机群与节点**：自动探测、在线门控、密码/私钥/跳板机、主机密钥校验、本地加密保险库。
- **终端**：xterm.js、独立 PTY、多标签、左右分屏、标签固定、Shell 集成（OSC 7/133）、命令历史、快捷命令、路径链接与命令输出抽屉。
- **文件工作台**：SFTP、多文件传输、断点续传、限速、优先级调度、URL 下载、安全压缩解压、递归搜索筛选与导出、批量重命名、文件属性与回收站。
- **预览**：文本、图片、PDF 页面级渲染与批注、Office 版式级预览、压缩包成员预览、音视频与二进制十六进制。
- **文本编辑器**：语法高亮、查找替换、多编码、LF/CRLF、大纲、差异面板、三方合并、代码折叠、多光标、列选择与跨行矩形粘贴预览。
- **桌面环境**：多节点桌面标签、窗口吸附/缩放/总览、启动器、Dock、壁纸、快捷方式分组与定时巡检、系统通知中心。
- **系统中心**：CPU/内存/磁盘/GPU、存储与交换、LVM/LUKS、网络与诊断、VLAN/静态路由、时间与时区、日志、服务与端口、Docker/Compose、任务管理器。
- **AI 工作台**：OpenAI-compatible 模型、流式对话、知识库、会话管理、工具审批、自定义工具与审计导出。
- **服务器浏览器与端口转发**：内置代理浏览器、本机 Chrome 模式、SSH SOCKS 与本地端口转发。
- **应用中心**：内置桌面应用管理、离线组件校验、Ed25519 签名信任与自定义快捷方式。
- **外部应用回写**：WPS/Office/文本编辑/浏览器打开远程文件，支持本机修改检测、分块上传、断点续传与原子提交。
- **云同步**：通过私有 GitHub 仓库、WebDAV 或 S3 兼容存储端到端加密同步工作区，支持双向同步、只跟随服务器、周期任务与按类别选择同步内容。

完整能力说明见 [docs/FEATURES.md](docs/FEATURES.md)。

## 技术栈

- **桌面容器**：Electron `44.11.5`（macOS / Windows / Linux）
- **运行时**：Node.js `22+`
- **界面**：原生 JavaScript、CSS、SVG 图标，无前端框架
- **远程协议**：系统 OpenSSH、SFTP、PTY
- **终端渲染**：xterm.js + xterm-addon-fit
- **PDF 渲染**：pdfjs-dist `3.11.174`
- **本地服务**：Node.js HTTP 控制面，仅绑定回环地址
- **测试**：`node:test`

架构细节见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 环境要求

- macOS、Windows 10/11 或 Linux x64
- Node.js 22+
- OpenSSH 客户端（`ssh`、`sftp`、`ssh-keyscan`）：macOS/Linux 使用系统 OpenSSH；Windows 使用系统自带 OpenSSH 或 Git for Windows
- Python 3：macOS/Linux 用于 PTY/SFTP 辅助进程；Windows 可省略，终端会自动回退到直接 SSH 模式

首次安装 `electron@44.11.5` 需要从 GitHub 下载运行时。若网络不可达，macOS 可通过 `ORBITDESK_ELECTRON_APP` 指向已有的 Electron `.app`，其他平台可通过 `ORBITDESK_ELECTRON_BIN` 指定运行时可执行文件。

## 快速开始

```bash
git clone https://github.com/wenbin-wb/orbitdesk.git
cd orbitdesk
npm ci
npm start
```

## 开发与验证

```bash
npm test
npm run build:app
npm run smoke
```

- `npm test`：运行全部 Node 单元与静态接线测试。
- `npm run build:app`：按当前平台构建。macOS 生成 `build/OrbitDesk.app` 与 DMG；Windows/Linux 生成对应目录与压缩包。
- `npm run build:mac` / `build:win` / `build:linux`：分别打包对应平台。
- `npm run build:all`：依次打包 macOS、Windows 与 Linux 目录及压缩包。
- `npm run smoke`：以独立 profile 启动当前平台构建产物，经回环 CDP 验证版本、页面与交互；可用 `ORBITDESK_APP` 指定应用目录或可执行文件。
- `npm run start:isolated`：使用独立 HOME、独立 `userData` 并阻断公网运行构建产物。

离线或受限网络打包时，可通过 `ORBITDESK_ELECTRON_ZIP_DIR` 指向已缓存的 Electron ZIP 目录。

macOS 直接启动构建产物：

```bash
open "build/OrbitDesk.app"
```

本地构建使用 ad-hoc 签名；正式发布需要 Developer ID 签名与公证。

## 数据目录

应用配置与本地数据保存在 Electron `userData`（macOS 为 `~/Library/Application Support/OrbitDesk`，Windows 为 `%APPDATA%/OrbitDesk`，Linux 为 `~/.config/OrbitDesk`）：

- `config.json`：语言、端口、主题与窗口偏好。
- `orbit-service/<hash>/orbit-data.json`：节点、命令、任务、AI 配置等业务数据。
- `orbit-service/<hash>/orbit-secret.key`：未设置仓库密码时的本机数据密钥；设置密码后删除。
- `orbit-service/<hash>/known-hosts`：应用隔离的 SSH 主机密钥。
- `backups/`：恢复前自动创建的加密安全快照。
- `backup-policy.json`：安全快照保留策略。
- `orbit-service/<hash>/orbit-requests.log`：仅在 `ORBITDESK_DEBUG=1` 时写入的脱敏调试日志。
- `external-browser-profiles/<hash>`：本机 Chrome 模式按节点隔离的 Profile。
- `external-file-cache/<节点>/<会话>`：本机应用打开远程文件时的受控编辑缓存。

## 安全

- 本地控制面只监听 `127.0.0.1`，严格校验 Host、Origin 与会话令牌。
- 仓库密码通过 `scrypt` 派生密钥，并以 AES-256-GCM 包装本地数据密钥。
- 生产渲染器使用 `orbitdesk://renderer` 协议与严格 CSP，禁止内联脚本与 `unsafe-eval`。
- SSH 主机密钥保存在隔离的 `known-hosts` 中。
- 远程路径、归档条目、外部回写、组件清单与 AI 工具参数均执行边界校验。
- 高危操作默认需要显式确认。

安全漏洞请通过 [Security Advisory](https://github.com/wenbin-wb/orbitdesk/security/advisories/new) 私密报告，详见 [SECURITY.md](SECURITY.md)。

## 文档

- [电子 1.x 功能说明](docs/FEATURES.md)
- [电子 1.x 架构设计](docs/ARCHITECTURE.md)
- [原生 Rust 功能迁移矩阵](docs/REFACTOR_FEATURE_MATRIX.md)
- [原生工作台界面规范](docs/UI_DESIGN_SYSTEM.md)
- [原生依赖与工具链策略](docs/REFACTOR_DEPENDENCY_POLICY.md)
- [双线分支约定](docs/REFACTOR_BRANCH_POLICY.md)
- [版本与发布](docs/RELEASING.md)
- [更新日志](CHANGELOG.md)
- [贡献指南](CONTRIBUTING.md)
- [安全策略](SECURITY.md)
- [行为准则](CODE_OF_CONDUCT.md)
- [第三方组件声明](NOTICE.md)

## 贡献

欢迎提交 Issue 与 Pull Request。提交前请阅读 [CONTRIBUTING.md](CONTRIBUTING.md)，并确保 `npm test` 通过。

## 版本与发布

当前正式版本为 `1.0.1`。开发构建由 `Development Build` 工作流手动或每日定时生成，并作为 Actions Artifact 保留 14 天；正式版本通过 `v1.0.1` 形式的标签触发 `Release` 工作流，自动构建 macOS / Windows / Linux 产物并创建 GitHub Release。

完整步骤见 [docs/RELEASING.md](docs/RELEASING.md)。

## 许可证

本项目采用 [MIT License](LICENSE) 开源。

第三方组件及其许可证见 [NOTICE.md](NOTICE.md)。
