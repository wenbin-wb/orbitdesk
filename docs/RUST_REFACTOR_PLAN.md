# OrbitDesk 原生 Rust 重构规划

- 状态：规划草案
- 基线版本：`v1.0.1`（`1d81071`）
- 规划日期：2026-12-31
- 核心约束：原生 Rust 桌面应用；不引入 Electron、Tauri、WebView、Node.js 或 Python 运行时
- 目标：以 Rust 重建界面、桌面壳、业务核心与安全边界，保留现有数据，最终完全移除旧技术栈

## 1. 核心结论

推荐目标技术栈为 **GPUI Kit 1.x（GPUI + gpui-base + gpui-component）+ Rust Core**。

截至 2026-12-31 对生态的核对结果：

- `gpui-kit = 1.2.0`、`gpui-component = 1.2.0`、`gpui = 0.3.0`，许可证为 Apache-2.0。
- GPUI Kit 提供 75+ 原生组件、虚拟列表、虚拟数据表、Dock、Tree-sitter 代码编辑器、Markdown/HTML、图表、AccessKit 无障碍和 GPUI UI 集成测试。
- 它由 Longbridge Pro 的真实桌面产品持续驱动，已覆盖 macOS、Windows、Linux。
- 与 OrbitDesk 的需求高度匹配，特别是多面板桌面、虚拟表格、原生代码编辑器和大量 GPU 绘制内容。
- 若 Phase 0 spike 发现 GPUI 无法跨越的硬阻塞，再评估 Iced 0.14；Iced 作为备选，不把 React/WebView 重新引入方案。

“原生 Rust”的边界定义为：

| 层 | 目标实现 |
| --- | --- |
| 桌面窗口、托盘、菜单、通知、更新 | Rust + GPUI 平台层 |
| 所有界面、控件、编辑器、终端绘制 | Rust + GPUI / GPUI Kit |
| SSH、SFTP、PTY、隧道、远程系统操作 | Rust + Tokio |
| 数据、金库、备份、同步、AI、组件后端 | Rust |
| 本机浏览器/本机应用/文件系统集成 | Rust 平台模块 |
| 打包与发布 | Rust/Cargo 工具链 + 平台签名与公证 |

“原生 Rust”允许通过窄 FFI 边界调用操作系统能力或必要的系统库，但不允许嵌入 WebView、浏览器引擎、Electron、Node.js、Python 或 JS 业务逻辑。应用自身代码与绝大多数依赖保持 Rust。

重构采用**契约先行的绞杀者迁移**，不一次性停机重写。旧 Electron 版本在迁移期继续可构建、可发布、可作为行为对照；每个纵向切片达到验收门禁后再切流，最后删除旧栈。

## 2. 当前基线

### 2.1 规模与复杂度

- 受控文件 465 个。
- 后端与主进程约 45,633 行 CommonJS，另有 269 行 Python 辅助脚本。
- 渲染层约 66,737 行 JavaScript、26,627 行 CSS。
- 最大风险文件：
  - `src/renderer/desktop.js`：20,930 行。
  - `src/local-service.cjs`：12,540 行。
  - `src/renderer/terminal-files.js`：10,322 行。
  - `src/renderer/app.js`：10,296 行。
  - `src/renderer/desktop-system.js`：10,150 行。
  - `src/remote-system.cjs`：5,336 行。
  - `src/ssh-backend.cjs`：4,883 行。
- `local-service.cjs` 含 206 个不同路由分支；主进程注册 72 个 IPC 通道，preload 暴露约 70 个桥接能力。
- 当前没有生产 npm 依赖，Electron 和 `@electron/packager` 是核心开发/分发依赖。

### 2.2 已有质量资产

- 本轮实际复跑 `node --test test/*.test.cjs`：127 个测试文件，693 个测试全部通过。
- `scripts/smoke-test.cjs` 有 3,161 行，包含 59 个检查项、约 354 处等待和 38 个截图点。
- 已具备路径穿越、ZIP 校验、主机密钥、金库加密、AI 工具审批、传输断点、回收站、组件签名等大量边界用例。
- 当前自动化测试多为 Node 白盒单元测试、VM 渲染测试和源码接线断言；它们能作为行为资料，但不足以证明跨语言重写后的兼容性。
- Electron 打包后的真实 smoke 本轮未执行，因为当前检出没有 `node_modules` 与已构建应用。正式开工前必须在三平台各建立一条可复现 baseline。

### 2.3 主要结构性问题

1. `local-service.cjs` 同时承担路由、状态、金库、任务、上传、回收站、定时 Compose、AI 工具与云同步。
2. 单文件 `orbit-data.json` 在每次状态变更时整体序列化，难以提供事务、索引、并发隔离与增量恢复。
3. 同一请求处理器同时监听三个回环端口；未知路由还存在宽松兜底，接口契约不够显式。
4. PTY 与 SFTP 依赖 Python 辅助进程，远程连接又依赖系统 OpenSSH。
5. Electron 同时承担系统壳、本地 HTTP 服务、原生能力和服务器浏览器，边界过重。
6. 渲染层采用全局可变单例、字符串模板和全局事件委托，领域间耦合严重。
7. 当前 CI 以 Linux 单元测试为主，缺少 macOS/Windows 运行测试、安装包 smoke 和性能基线。

## 3. 目标架构

### 3.1 总体数据流

```text
GPUI Views / Native Widgets（主线程）
        │
        │ 类型化 Action / ViewModel
        ▼
Orbit Application Services（纯 Rust）
        │
        ├── orbit-storage       SQLite、金库、备份、迁移
        ├── orbit-transport     SSH / SFTP / PTY / 隧道
        ├── orbit-files         文件操作、传输、搜索、归档
        ├── orbit-remote        系统中心、Docker/Compose、网络与存储
        ├── orbit-ai            模型、知识库、工具审批与审计
        ├── orbit-sync          GitHub / WebDAV / S3 加密同步
        └── orbit-components    组件签名、校验、事务安装
```

核心原则：

- **UI 与核心解耦**：`orbit-core` 不依赖 GPUI；`orbit-ui` 依赖 `orbit-core` 的类型化用例和事件，避免业务逻辑进入视图。
- **无跨语言 IPC**：同一进程内直接调用 Rust 用例；流式任务使用有背压的 Rust channel，不再维护 JSON HTTP、Base64 文件传输或 preload 桥。
- **UI 主线程不阻塞**：SSH、网络、文件、压缩、解析、AI 和查询在 Tokio worker 或阻塞线程池执行，只把轻量事件与快照送回 GPUI entity。
- **单一事实源**：SQLite 是本地业务状态事实源；GPUI entity 保存视图状态、选择、焦点和从 core 投影出的 ViewModel。
- **统一取消**：每个长任务拥有 `CancellationToken`、超时和资源清理守卫；应用退出、节点切换、窗口关闭都触发确定性清理。
- **严禁持锁跨 `.await`**：共享状态采用短临界区、消息传递或 actor；后台任务不能直接修改 UI entity。
- **旧 HTTP 路由只作迁移适配**：目标版本不再默认监听回环 HTTP；如旧 UI 过渡期确需使用，只保留临时兼容层并在最终阶段删除。

### 3.2 建议 Workspace

```text
apps/
  orbit-desktop/             GPUI 原生桌面应用入口
  orbit-cli/                 诊断、导入导出、无头自动化
crates/
  orbit-domain/              纯领域模型、ID、错误码、策略，无 I/O
  orbit-core/                用例、端口接口、任务与事件协调
  orbit-storage/             SQLite、迁移、金库、备份
  orbit-transport/           SSH/SFTP/PTY/隧道及其传输抽象
  orbit-files/               文件工作台与传输编排
  orbit-remote/              远程系统探测与受控运维
  orbit-ai/                  模型、知识库、工具审批与审计
  orbit-sync/                云同步、加密信封、三方合并
  orbit-components/          离线组件与签名信任
  orbit-platform/            浏览器、外部应用、通知、托盘、文件对话框
  orbit-ui/                  GPUI Kit 封装、设计系统、编辑器与终端视图
  orbit-testkit/             临时工作区、SSH 目标、故障注入、黄金样本
```

依赖方向固定为：

```text
orbit-desktop → orbit-ui → orbit-core → orbit-domain
                    │           │
                    └── platform/transport/storage/...（由 app 组装）
```

不要为了“架构好看”在第一周创建全部 crate。先建立 `domain`、`core`、`storage`、`transport`、`ui`、`desktop` 六条稳定边界；出现真实依赖需求后再拆其余 crate。

### 3.3 关键技术选型

| 能力 | 首选 | 说明 |
| --- | --- | --- |
| 原生 GUI | GPUI Kit 1.x + 上游 GPUI 默认后端 | Apache-2.0；GPU 原生绘制、AccessKit、虚拟表格/Dock/编辑器 |
| GUI 备选 | Iced 0.14 | 只在 GPUI 三平台 spike 出现不可解决阻塞时启用 |
| 编辑器 | GPUI Kit `EditorState` + Ropey + Tree-sitter + syntect | 原生代码编辑器基础；补齐多光标、列选择、GBK、差异/合并 |
| 终端仿真 | `alacritty_terminal` + 自研 GPUI Canvas widget | 成熟 VTE/网格状态；`gpui-terminal` 0.1 暂缺选择/滚动且绑定旧 GPUI，不直接采用 |
| Markdown/AI 输出 | GPUI Kit 原生 Markdown 渲染 | 不引入 WebView 或 HTML 浏览器 |
| 异步运行时 | Tokio | 任务、取消、超时、通道、信号量与阻塞任务隔离 |
| 存储 | SQLite（`rusqlite` 或 `sqlx`） | WAL、显式迁移、事务、索引、在线备份 |
| 加密 | RustCrypto `aes-gcm`、`scrypt`、`sha2`、`zeroize` | 先兼容旧信封，再评估 Argon2id 升级 |
| 组件签名 | `ed25519-dalek` | 兼容现有 Ed25519 信任、吊销与有效期模型 |
| SSH/SFTP | `russh` + SFTP 库 + `ssh-key` | 先用兼容性 spike 决定覆盖范围，必要时短期保留 OpenSSH 适配器 |
| HTTP/同步 | `reqwest` + rustls | GitHub、WebDAV、S3、模型服务统一客户端策略 |
| 归档 | `zip`、`tar`、`flate2` | 必须叠加自有路径、链接、数量和体积上限校验 |
| 图像/矢量 | `image`、`resvg` | 图标与基础图像资源 |
| 打包 | `cargo-packager` | 支持 macOS DMG/app、Windows NSIS/MSI、Linux deb/AppImage |
| 更新 | 签名清单 + Rust updater | 继续基于 GitHub Releases，替换签名校验与原子替换 |

统一依赖规则：

- 固定 GPUI 家族精确版本，所有 GPUI 组件必须共享同一个 GPUI 版本图。
- 不启用 `gpui-webview`、`gpui-shell` 或任何脚本宿主能力。
- 初期使用 GPUI Kit 默认上游后端；只有 profiling 证明需要时再评估 `gpui-fast`，避免过早分叉。
- 所有第三方库通过许可证、维护活跃度、平台覆盖和安全记录评审；`Cargo.lock` 必须提交。

### 3.4 原生 UI 状态与边界

- `orbit-core` 输出不可变 DTO/ViewModel 与类型化事件；`orbit-ui` 不直接访问 SSH、SQLite 或文件系统。
- 每个领域页面拥有自己的 `View`/`ViewModel` 和 GPUI `Entity`，禁止再次形成一个超大的全局状态对象。
- 终端输出、传输进度、日志和 AI 流使用批量/合并事件，防止每个字节触发一次重绘。
- 长列表使用虚拟化 Table/List；大文本使用 Rope；编辑器/终端只在可见区域布局和绘制。
- 所有可交互控件提供键盘路径、焦点恢复和 AccessKit role/name/state；弹窗使用焦点陷阱。
- UI 层封装 GPUI Kit 组件并输出 OrbitDesk 自己的设计令牌，降低上游预 1.0 API 变化对业务页面的影响。

### 3.5 数据、密钥与事务

目标存储使用 SQLite，但业务语义与原 JSON 保持显式映射：

- `machines`、`groups`、`commands`、`tasks`、`tunnels`
- `trash_entries`、`recycle_policies`
- `ai_providers`、`ai_sessions`、`knowledge_items`、`custom_tools`
- `compose_schedules`、`compose_snapshots`、`route_snapshots`
- `transfer_records`、`settings`、`audit_log`

安全与迁移规则：

1. 旧 `orbit-data.json`、`orbit-secret.key`、仓库密码金库、备份、云同步信封、`known-hosts` 全部保留为兼容输入。
2. 首次启动采用“复制旧目录到临时工作区 → 校验 → 迁移 → 原子切换”的流程；原目录默认保留到用户确认。
3. 旧加密信封先按原 `scrypt + AES-256-GCM` 解密；新库敏感列使用独立 nonce、记录 ID/字段名作为 AAD 加密。版本号允许后续重包装密钥。
4. 主密钥优先放系统凭据库；需要可移植或仓库密码时，使用仓库密码包装的数据密钥。进程内密钥使用 `secrecy`/`zeroize`，不进入日志、崩溃信息或命令参数。
5. 业务变更在单个 SQLite 事务完成；耗时网络操作先完成外部状态机，再用短事务落库。
6. 备份由整目录复制升级为 SQLite snapshot + 必要资产清单，仍可导出旧版兼容备份。
7. 云同步的线格式单独版本化，不直接同步数据库页。旧同步数据必须可读、可合并，迁移后保留导出旧格式的能力，直到弃用窗口结束。
8. Compose 定时任务、自动刷新、同步周期、传输恢复和清理任务使用持久化任务记录与启动恢复，不再只依赖进程内 timer。

### 3.6 传输层策略

短期与长期策略分开，避免一次性删除成熟能力：

1. **抽象先行**：定义 `SshTransport`、`SftpSession`、`TerminalSession`、`SocksListener` 和 `LocalForward` 能力接口。
2. **原生实现 spike**：用 `russh` 验证密码、密钥、加密私钥、keyboard-interactive、agent、ProxyJump、多跳、主机密钥算法、连接保活、窗口调整、PTY、SFTP 和 direct-tcpip。
3. **兼容回退**：在 spike 未覆盖的边界上保留薄 `OpenSshTransport` 适配器，覆盖旧算法、FIDO/SK 密钥、复杂跳板与紧急回退；目标终态不以 Python 脚本为基础。
4. **SFTP 流式化**：取消每操作启动一个 `sftp` 子进程和 Base64 分块，改为持久会话、流式读写、并发上限、取消与恢复元数据。
5. **隧道进程内化**：本地转发和 SOCKS5 使用 SSH direct-tcpip channel 与 Tokio listener，连接关闭、节点离线、重启时全部回收。
6. **远程运维**：远程 Linux 能力仍以 POSIX shell 探测和执行最现实，但命令必须由类型化构造器生成、参数经过针对目标 shell 的转义、脚本经 stdin 发送，并限制长度、输出、并发与超时。

## 4. 服务器浏览器与本机浏览器方案

### 4.1 已确认目标

“服务器浏览器”的核心目的就是访问**仅能从服务器网络到达的内网地址**，例如服务器本机控制台、VPC 内网面板、内网 DNS 主机和容器服务。

因此：

- 删除 Electron 内置浏览器，不再维护 `BrowserWindow + webview`，原生 Rust UI 也不内嵌任何 WebView。
- 不能把内网 URL 直接交给系统默认浏览器后结束；普通 `open`/`xdg-open`/`ShellExecute` 无法注入每节点 SSH SOCKS，目标域名会由本机网络解析并连接失败。
- “调用本机浏览器”在实现上定义为：**启动本机已安装的 Chromium 系浏览器独立进程，为它配置节点级 SOCKS 代理与隔离 Profile**。这不是内嵌浏览器，也不修改系统全局代理。

### 4.2 目标链路

```text
本机 Chrome / Chromium / Edge / Brave（节点独立 Profile）
        │  SOCKS5 127.0.0.1:<ephemeral>
        ▼
Rust SSH direct-tcpip 隧道
        ▼
目标节点网络 → 内网 DNS / 内网 IP / 节点 loopback
```

实现规则：

1. 校验节点在线、工作区已解锁，并创建临时 SOCKS5 监听器。
2. 启动本机浏览器二进制时传入：
   - `--user-data-dir=<每节点隔离 Profile>`；
   - `--proxy-server=socks5://127.0.0.1:<port>`；
   - `--proxy-bypass-list=<-loopback>`，确保访问节点 `127.0.0.1` 的页面也经过服务器；
   - 禁用 QUIC、非代理 WebRTC UDP、浏览器同步与后台联网；
   - 有 `initialUrl` 时使用规范化后的 `http/https` 地址。
3. 无入口 URL 时直接打开带代理和隔离 Profile 的浏览器窗口，由浏览器自己的地址栏完成内网导航；有 URL 的桌面快捷方式则同时打开目标页。
4. OrbitDesk 持有浏览器子进程、SOCKS 监听器和隧道生命周期：浏览器退出、节点离线、目标地址变更、节点删除或应用退出时，均回收进程、隧道和对应临时状态。
5. Profile 按节点 ID 哈希隔离，权限为仅当前用户可读写，并拒绝符号链接或目录替换；节点删除或目标主机变化时安全清理。
6. 浏览器启动失败、找不到受支持浏览器或隧道失败时显示明确错误；**禁止静默降级为直连打开**，否则内网访问失败且可能把目标地址泄露给本机网络。

### 4.3 浏览器支持范围

- 主路径支持 Chrome、Chromium、Edge、Brave；它们都能由独立 Profile 和进程参数可靠作用域化代理。
- Firefox 是否支持作为独立适配器通过 spike 决定：需要专用 Profile 偏好与独立进程机制，不共享用户默认 Profile。
- Safari 不作为支持目标：macOS 无法为单个 Safari 窗口提供可靠的每进程 SOCKS 参数；修改系统代理会影响整机流量，不符合隔离原则。
- OrbitDesk 不自动下载浏览器；找不到可用浏览器时应给出安装或配置 `ORBITDESK_CHROME_PATH` 的指引。

### 4.4 Rust 实现边界

- `orbit-transport`：本机 SOCKS5 服务端、SSH direct-tcpip 多路复用、取消与连接回收。
- `orbit-platform`：跨平台候选浏览器探测、安全参数构造、无 shell 启动、进程组/Job Object 回收和 Profile 目录校验。
- 浏览器能力与协议层解耦，便于用伪进程和真实浏览器分别测试；不把浏览器逻辑放入 UI 绘制层。
- 原有“服务器浏览器”和“本机 Chrome”两套入口合并为一个；旧的内嵌浏览器文件全部删除。

## 5. 原生 UI 迁移策略

目标不翻译当前 9.3 万行 JavaScript/CSS，而是按领域重建原生 GPUI 界面：

- `desktop`: 桌面壳、窗口管理器、Dock、启动器、快捷方式、通知。
- `fleet`: 节点、分组、标签、状态、命令库、批量任务。
- `terminal`: 原生终端、标签/分屏、Shell 集成、历史与快捷命令。
- `files`: SFTP、传输队列、搜索、归档、回收站、下载与外部打开。
- `editor`: 原生代码编辑器、编码/换行、查找替换、差异与合并。
- `system`: 概览、存储、网络、日志、服务、Docker/Compose、进程。
- `ai`: 会话、流式消息、知识库、工具审批与审计。
- `workspace`: 设置、应用中心、备份、云同步、密码库。

### 5.1 界面重建原则

- 保留现有视觉资产与交互密度，先把颜色、间距、圆角、阴影、字体和动效转成 `orbit-ui` 设计令牌。
- 使用 GPUI Kit 的 Button、Input、Dialog、Dock、Table、Tree、Tabs、Toast、Tooltip 等原生基础，不照搬 DOM/CSS 结构。
- 桌面窗口管理器保留在应用主窗口内，用 GPUI 元素和 Canvas 实现拖拽、缩放、吸附、层级、最小化和缩略图；必要时只对独立弹出窗口使用原生 OS window。
- 所有键盘操作、焦点恢复、AccessKit、拖拽、CJK 列宽、输入法组合事件和窗口吸附都进入原生 UI 测试。
- 旧 Electron `localStorage` 与原生应用存储不互通。切换前必须由最后一个 Electron 版本提供一次性“迁移导出”，导出 `orbitdesk:*` 偏好、窗口布局、终端历史和 UI 历史为版本化 JSON。

### 5.2 代码编辑器

- 以 GPUI Kit 的 `EditorState`、Ropey、Tree-sitter 和 syntect 为基础，不继续移植自研 textarea 编辑器。
- 逐项补齐 OrbitDesk 独有能力：UTF-8 BOM、UTF-16、Windows-1252、GB18030/GBK、Shift_JIS、EUC-JP、Big5；LF/CRLF/混合换行；多光标；矩形选择与跨行粘贴；代码折叠；只读 LCS 差异；保存冲突三方合并。
- 大文件以 Rope + 视口布局 + 增量 Tree-sitter 解析处理，设置行数、文件体积、撤销栈和正则搜索上限。
- 每个编辑器能力对照旧版本建立输入夹具与行为差分，避免“看起来像编辑器但细节不一致”。

### 5.3 原生终端

- 终端状态机和 VTE/ANSI 解析采用 `alacritty_terminal`，不自行重写 VT 协议。
- 在 GPUI 中实现终端 Canvas：等宽字体 shaping、CJK/emoji 双宽、颜色/下划线/粗斜体、光标、选择、复制、滚轮回看、超链接/OSC 7/OSC 133、搜索与命令块。
- 终端 I/O 使用有界 channel 和 ACK 背压；每帧合并解析结果，最多重绘可见格子。
- `gpui-terminal` 当前仍为 0.1，缺鼠标文本选择和滚动回看，并绑定较旧 GPUI，只作为代码参考，不作为正式依赖。

### 5.4 文件预览降级策略

首版明确收缩文件预览范围，避免文档渲染阻塞主迁移：

- **保留**：目录浏览、文本读取/编辑、十六进制/二进制基础查看、文件属性、传输、归档创建/解压、搜索、复制、重命名、权限、删除与回收站。
- **首版替代**：PDF、Office 版式、图片、音频、视频、归档成员等富预览入口统一改为“下载”，下载后由系统默认应用打开。
- **延后**：PDF/Office 原生版式渲染、内嵌音视频播放、缩略图与批注、外部编辑回写和三方冲突 UI 不进入核心迁移关键路径。
- **相关边界**：AI 知识库首版优先支持纯文本/Markdown/HTML；PDF/Office 文本抽取可与后续文档解析一起恢复，不阻塞核心桌面替换。
- 后续若恢复 PDF 预览，优先评估 `hayro` 或 `gpui-pdf`；但 `gpui-pdf 0.8.3` 当前依赖的 GPUI 快照版本与 GPUI Kit 不同，必须先统一版本或实现自有 Canvas 适配层，不能直接加入依赖图。
- UI 对延后功能显示明确的“下载后用本机应用打开”，不保留半成品预览入口。

## 6. 分阶段路线

### Phase 0：基线冻结、框架验证与契约

目标：让“行为一致”成为可执行标准，并验证 GPUI 能承载高风险原生交互。

- 为 `v1.0.1` 建立三平台构建基线与打包后 smoke。
- 记录冷启动、空闲内存、常驻进程、GPU/CPU、终端延迟、传输速度和安装包体积基线。
- 输出 JSON/storage、vault、backup、sync、known_hosts、组件清单和 AI 工具协议规格。
- 建立黄金语料：旧备份、加锁/未加锁工作区、迁移中断工作区、归档/编码/大日志文件、远程命令输出。
- 将所有功能从 `docs/FEATURES.md` 转成带平台、优先级、错误态和验收用例的功能矩阵，明确把富预览移出首版关键路径。
- 确定本机浏览器支持矩阵与 Firefox 适配器范围。

退出条件：旧版本可重复构建和 smoke；GPUI 技术 spike 通过；每条 P0 功能都有可执行验收用例；数据格式与错误码完成评审。

### Phase 1：原生 Rust 骨架与桌面壳

目标：先跑通可安装、可更新、可测试的原生应用。

- 建立 Cargo workspace、GPUI Kit 精确版本锁定、`orbit-ui` 设计系统与平台模块。
- 落地日志、trace、结构化错误、设置、单实例、原生窗口、菜单、托盘、通知、文件对话框和外部 opener。
- 跑通桌面窗口管理、Dock、焦点、键盘、IME、AccessKit 与高 DPI 缩放原型。
- 建立 macOS、Windows、Linux CI；使用 `cargo-packager` 生成 DMG/app、NSIS/MSI、deb/AppImage。

退出条件：三平台能安装、启动、升级和卸载；GPUI UI 集成测试、视觉快照和无障碍基线通过；没有 WebView/JS 运行时依赖。

### Phase 2：存储、金库与迁移

目标：让 Rust 版本能够无损接管用户数据并安全回退。

- 完成 SQLite schema、迁移器、事务仓储和持久任务。
- 实现旧 JSON、金库、密钥、备份、同步信封和 `known-hosts` 的兼容导入/导出。
- 建立一次性 Electron 偏好导出桥和 Rust 导入流程。
- 实现复制式迁移、校验、原子切换、备份快照和失败回滚。

退出条件：所有黄金数据双向往返一致；旧程序生成的加密数据可读；断电/中断/损坏注入测试通过；旧版本可恢复迁移前数据。

### Phase 3：SSH、SFTP、PTY、隧道

目标：替换风险最高的运行时基础设施。

- 实现传输抽象、主机信任、凭据解析、连接池、keepalive 与审计。
- 完成 `russh` 兼容 spike 和 OpenSSH 回退边界。
- 实现流式 SFTP、断点恢复、取消、限速、并发控制和资源清理。
- 实现交互终端、窗口调整、ACK 背压、Shell 集成事件与断线恢复。
- 实现 SOCKS5、本地转发与失败回收。

退出条件：真实 OpenSSH 测试矩阵覆盖密码/密钥/跳板/主机密钥/算法/断网；终端与传输压力测试无泄漏；所有取消路径可在时限内退出。

### Phase 4：按纵向切片迁移业务域

每个切片必须同时交付 Rust 服务、GPUI 页面、迁移逻辑、错误态、可访问性、单元/集成/UI 测试，禁止“先写完全部后端再补界面”。

| 波次 | 范围 | 主要验收 |
| --- | --- | --- |
| 4A | 节点与分组、凭据、设置、命令库、批量任务基础 | JSON 差分、离线门控、工作区锁定、导入导出 |
| 4B | 原生终端、SFTP/文件工作台、传输、搜索、归档、文本编辑器、下载后外部打开 | 真实 SSH/SFTP、断点/取消、编码/换行、CJK、大文件与损坏归档 |
| 4C | 系统中心只读盘点 → 受控写操作、Docker/Compose、回收站、端口转发、本机代理浏览器 | 发行版矩阵、危险操作确认、回滚、目标离线恢复、内网 URL 与节点 loopback 实测 |
| 4D | AI 模型、流式会话、知识库、自定义工具与审批审计 | SSE 中断/重连、引用、敏感信息脱敏、工具参数注入与拒绝 |
| 4E | 备份恢复、云同步、离线组件、应用中心、更新与通知 | 三方合并、加密兼容、签名/吊销、事务安装与崩溃恢复 |

退出条件：每一波在旧版本与 Rust 版本上跑同一契约用例，输出差异为零或有明确、已批准的行为变更；三平台原生 UI 验收通过。

### Phase 5：原生发布与灰度

目标：从“内部可运行”变成“可替换正式版”。

- 完成 macOS arm64/x64 DMG、Windows zip/NSIS/MSI、Linux tar.gz/deb/AppImage。
- 完成 macOS Developer ID 公证、Windows Authenticode、Linux 包签名与更新清单签名。
- 以独立通道并行发布，使用临时路径导入旧数据；保留明确的“回到 v1”说明。
- 对真实节点、终端、传输、系统中心、AI、同步和组件执行人工验收与打包应用 smoke。
- 收集启动、崩溃、迁移失败、SSH 错误、内存与任务失败指标；默认仍不引入遥测，日志由用户主动导出。

退出条件：连续多个预发布周期无 P0/P1 数据丢失或不可恢复故障；迁移失败可一键回退；发布产物覆盖现有平台矩阵。

### Phase 6：切换与清理

- 正式切换数据目录和更新通道，把 Electron 版本保留一个回滚窗口。
- 删除 Electron、Node 运行时服务、Python helper、旧路由兼容层、重复浏览器实现和所有 Web 资产。
- 完成安全审计、依赖许可证清单、威胁模型、性能回归和灾备演练。
- 更新 README、架构、功能、发布和贡献文档。

退出条件：生产路径不依赖 Electron、Node、WebView、Python 或系统 OpenSSH（若保留 OpenSSH 可选回退，必须是显式且不破坏主流程的边界）；旧技术与兼容临时代码已删除。

### 延后能力

以下能力在原生主版本稳定后单独规划，不计入核心迁移验收：

- PDF、Office、图片、音频、视频与归档成员富预览。
- 本机 Office/WPS 编辑后的自动检测、分块回写和外部编辑队列。
- PDF/Office 知识库文本抽取增强。
- 编辑器 LSP/插件系统、协作编辑。

## 7. 测试与质量门禁

### 7.1 分层

1. **Rust 单元与属性测试**：解析器、命令转义、路径安全、加密、diff/merge、状态机、上限与错误映射。
2. **契约与差分测试**：同一组输入分别跑 Node 基线和 Rust 实现，规范化 JSON、错误码与副作用后比较。
3. **存储迁移测试**：旧数据导入、写入新库、导出旧格式、再次导入；覆盖中断、备份损坏和回滚。
4. **GPUI UI 集成测试**：在测试窗口驱动真实点击、键盘、焦点、拖拽、滚动、虚拟列表和对话框；断言 ViewModel、布局与 AccessKit 树。
5. **视觉回归**：三平台固定 DPI/字体夹具截图对比；重点覆盖桌面布局、弹出层、CJK、表单和终端。
6. **真实基础设施集成**：容器化 OpenSSH/SFTP、跳板、故障断开；本地 GitHub/WebDAV/S3 兼容服务；模型 SSE stub。
7. **打包应用 smoke**：安装后的真实二进制，通过平台 UI Automation/Accessibility 或专用测试模式执行。
8. **安全与性能**：ZIP/网络/JSON fuzz，依赖审计，启动/内存/传输/终端/FPS 基准。

### 7.2 每切片 Definition of Done

- 有稳定领域契约，业务逻辑不依赖 GPUI 类型。
- 正常、空态、加载、取消、超时、离线、拒绝和恢复路径均测试。
- 日志与错误不泄露密码、密钥、token、完整敏感命令或文件内容。
- 数据变更具备事务、迁移和回滚证据。
- 键盘、焦点、输入法、高 DPI 与 AccessKit 行为通过验证。
- 三平台构建通过；目标支持矩阵上的真实集成测试通过。
- 文档、功能矩阵和错误码目录同步更新。

## 8. 主要风险与对策

| 风险 | 影响 | 对策 |
| --- | --- | --- |
| GPUI 仍处 0.x、API 变化快 | 升级成本、返工 | 固定精确版本；所有 GPUI 使用放进 `orbit-ui`；按里程碑升级；必要时维护最小补丁集 |
| 原生控件在 IME、拖拽、弹窗、焦点上退化 | 核心交互不可用 | Phase 0/1 先做高风险交互 spike；三平台真实输入测试；AccessKit 断言 |
| 原生编辑器/终端细节多 | 功能看似一致但行为退化 | 复用 GPUI Kit 编辑器与 `alacritty_terminal`；按能力清单差分测试；不重复造底层协议 |
| Linux X11/Wayland 与 GPU 驱动差异 | 黑屏、输入异常、打包失败 | 首阶段纳入 Ubuntu LTS X11 + Wayland + 软件/硬件渲染验证；错误可诊断 |
| 206 条旧路由和别名语义被遗漏 | 功能静默变化 | 路由/错误/事件契约冻结；按功能矩阵逐项销账；旧 HTTP 仅保留迁移期适配 |
| `russh` 对跳板、旧算法、agent/FIDO/证书不完整 | 无法连接真实主机 | 先 spike；完整 SSH 兼容矩阵；短期保留 OpenSSH 适配器 |
| 加密、备份、同步格式不兼容 | 用户数据不可恢复 | 双向黄金样本；复制式迁移；只读验证；回滚窗口 |
| 远程 shell 解析与拼接 | 注入或误操作 | 类型化构造器、目标 shell 转义、stdin 脚本、沙箱测试与 fuzz |
| 大文件和长任务占内存/无法取消 | 卡死、泄漏、断网残留 | 全程流式、背压、上限、取消令牌、并发隔离与资源守卫 |
| 文件富预览范围过大 | 拖慢主线、引入不稳定依赖 | 首版下载替代；富预览和外部回写列入延后能力 |
| AI 生成代码速度超过审查能力 | 形成更难维护的新单体 | 小纵向切片；硬性接口与测试门禁；禁止跨域大补丁 |
| 原生打包、签名、更新复杂 | 无法正式替换 Electron | Phase 1 就打通 `cargo-packager`、公证、Authenticode、更新签名与回滚 |
| 用户只安装 Safari/Firefox 或浏览器路径异常 | 无法访问内网页面 | 明确支持矩阵与可操作错误；Firefox 单独 spike；不静默直连 |

## 9. 建议的首批执行顺序

1. 确认采用 GPUI Kit 为原生 UI 主方案；Iced 只作为 spike 失败后的备选。
2. 在三平台运行旧版打包 smoke，补齐当前缺失的真实可复现基线。
3. 并行完成五项限时 spike：
   - GPUI Kit 三平台原型：桌面窗口管理、Dock、弹窗、托盘、IME/CJK、拖拽、AccessKit、视觉快照。
   - 原生代码编辑器与终端：10 万行文件、多光标/GBK、ANSI/双宽/选择/滚动回看/背压。
   - `russh` 对现有 SSH 功能矩阵的覆盖评估，以及 SOCKS/direct-tcpip 隧道。
   - 三平台启动本机 Chromium 系浏览器、隔离 Profile、代理生效与退出清理。
   - 旧 JSON/金库/备份/同步数据到 SQLite 的无损迁移原型。
4. 根据 spike 结果冻结 Phase 0 契约，建立 Rust workspace，并开始 Phase 1。
5. 第一个业务切片选择“节点 + 凭据 + 设置 + 工作区锁定”，打通 Rust、SQLite、GPUI、平台层和迁移全链路。

## 10. 需要在开工前锁定的决策

| 决策 | 默认建议 |
| --- | --- |
| 原生 UI 框架 | GPUI Kit 1.x 为唯一主方案；Iced 仅在硬阻塞时评估 |
| 是否保留 WebView/JS | 不保留；应用自身不引入 WebView、Tauri、Electron、Node 或 JS 运行时 |
| 文件富预览 | 首版降级为下载后用本机应用打开；PDF/Office/音视频/缩略图与外部回写延后 |
| 服务器浏览器 | 已确认必须访问服务器内网：本机 Chromium 系浏览器 + 每节点 SSH SOCKS + 隔离 Profile |
| 编辑器 | GPUI Kit 原生编辑器为基础，补齐 OrbitDesk 的编码、多光标、列选择与差异/合并 |
| SSH 终态 | 优先纯 Rust；以兼容矩阵决定是否长期保留显式 OpenSSH 回退 |
| 旧格式生命周期 | 先完全可读可回退，新格式另行版本化，不在首版强制升级 |

## 11. 分支与双线开发

- `main` 继续作为 Electron 1.x 可发布主线。
- `refactor/native-rust` 承载原生 Rust 实现，切换前保留旧 Electron 源码作为行为对照。
- 详细同步规则见 [REFACTOR_BRANCH_POLICY.md](REFACTOR_BRANCH_POLICY.md)。
- 逐项功能范围、优先级和验收状态见 [REFACTOR_FEATURE_MATRIX.md](REFACTOR_FEATURE_MATRIX.md)。

## 12. 当前执行进度

首轮基线（2026-12-31）：

- 已创建 `refactor/native-rust`，`main` 仍停留在 `1d81071`，Electron 线未改动。
- 已建立 Cargo workspace、Rust 1.101.0 工具链、三平台 Rust CI 和重构分支约定；直接依赖统一升级至 2026-12-31 最新稳定版，版本基线见 [REFACTOR_DEPENDENCY_POLICY.md](REFACTOR_DEPENDENCY_POLICY.md)。
- `orbit-domain` + `orbit-core` 完成节点、凭据、连接变更、设置与工作区锁定首个切片：17 项测试通过。
- `orbit-storage` 完成 SQLite schema v1、旧数据无损导入、事务回滚、一致性备份/恢复、兼容旧 Node 的 scrypt/AES-256-GCM 金库，以及 SQLite + 金库到 `NodeRepository` / `WorkspaceStore` 的适配层：27 项测试通过。
- `orbit-platform` 完成服务器内网浏览器 URL 规范化、候选探测、隔离 Profile、SOCKS 启动参数，以及可注入的异步进程管理器（复用、并发去重、容量淘汰、退出/隧道回收）：15 项测试通过。
- `orbit-runtime` 完成真实运行时装配、旧工作区无保护导入、`passwordHash + key file` 升级、vault 解锁、重启锁定、旧明文凭据拒绝、节点动态 SSH 配置、主机信任、连通性检测、交互式 SSH 终端会话（PTY 尺寸、输入/输出事件泵、退出状态、关闭与资源清理）、SFTP 目录列举/文件下载落盘/本机默认应用打开、SFTP 流式上传（进度回调、取消清理远端 partial）、文本文件读取、保存与另存（1 MiB 上限、UTF-8/BOM/UTF-16 LE/BE/GBK 自动识别与原样写回、LF/CRLF 识别与还原、size+mtime 冲突检测）、SFTP 新建目录/重命名/删除（路径安全与冲突校验）与 SSH exec 只读系统盘点（主机信息 + IP 地址/监听端口/Top 进程/失败 systemd 单元/Docker 容器，内嵌 SSH/SFTP 服务器端到端测试）：23 项测试通过。
- `orbit-transport` 完成严格主机密钥固定、握手探测、`known_hosts` 解析/更新、密码/私钥 SSH、PTY/Shell、SFTP 子系统客户端（目录、流式下载、流式上传、取消清理、stat/读写与期望版本校验）、direct-tcpip、回环 SOCKS5、`SshTunnelProvider` 与真实内嵌 `russh` 服务端端到端测试：20 项测试通过。
- `orbit-terminal` 完成 Alacritty 终端状态机、ANSI/颜色/CJK 双宽、滚动回看（PageUp/PageDown/Top/Bottom）、备用屏幕、Bracketed Paste 与终端事件快照：3 项测试通过。
- `orbit-sync` 完成旧版加密备份与 GitHub/WebDAV/S3 同步外层信封的 Node 逐字节兼容：4 项测试通过。
- `orbit-ui` + `orbit-desktop` 完成原创中性深色工作台设计系统（令牌、品牌标、图标、主机页/详情/终端/文件/系统/模块页/锁定页，见 [UI_DESIGN_SYSTEM.md](UI_DESIGN_SYSTEM.md)）、沉浸式标题栏（透明标题栏 + 集成三色灯 + 拖拽/双击缩放）、GPUI Kit 原生壳、真实 SQLite 节点、工作台式主机页（搜索/连接/分组色带/分组筛选/48px 行高/扁平详情）、终端多标签（切换/关闭/按节点复用/失败原位重连）、终端滚动回看（滚轮/Shift+PageUp/PageDown/Home/End、回到最新、10k 缓冲）、窗口 resize 同步终端行列与 PTY 尺寸、SFTP 文件工作台（目录浏览/上级/刷新/下载并用本机应用打开/多选上传队列（串行/进度/取消/重试/移除/同名避让）/新建文件夹/重命名/删除（二次确认）/预览示例/内置文本编辑器：UTF-8/BOM/UTF-16/GBK ≤1 MiB、LF/CRLF 识别与还原、另存为、未保存保护、冲突检测与重新加载）、系统中心只读工作台（主机身份、CPU/负载、内存/根分区用量、运行时间、网络地址/监听端口、Top 进程、失败 systemd 单元与 Docker 容器、刷新/重试/预览示例）、命令面板（⌘K / Ctrl+K / 终端内 Ctrl+Shift+P，页面/节点/常用操作搜索、↑↓/Enter/Esc 键盘导航与焦点恢复）、节点编辑器（新建/编辑/删除、密码/私钥认证、校验、二次确认、预览模式提示）、密码锁定/解锁、主机密钥确认、SSH 连通性检测、本机浏览器启动接线、Alacritty 按列渲染与交互式终端（PTY 会话、就绪/失败/重连态、按键与粘贴映射、光标）；23 项测试通过，真实原生窗口已用临时工作区启动验收并归档 `docs/screenshots/native-*.png`。后续长任务清单见 [REFACTOR_FEATURE_MATRIX.md](REFACTOR_FEATURE_MATRIX.md) 第 12 节。
- `orbit-ui` 壳层按功能模块化：`crates/orbit-ui/src/app/{mod,common,shell,fleet,dialogs,terminal,files,system,palette,tests}.rs`；跨页面复用的 `icon_tile`、`notice_banner`、`gate_panel` 等基础件集中在 `common.rs`，各功能模块各自持有状态方法与视图渲染。
- 新增 `scripts/build-native-macos-preview.cjs`，可生成并 ad-hoc 签名为可直接双击的 `build/OrbitDesk Native Preview.app`。
- `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked` 全部通过，共 132 项 Rust 测试；旧 Electron 线 693 项测试仍全部通过。
- 已固化 [external-browser-v1.md](contracts/external-browser-v1.md)、[envelopes-v1.md](contracts/envelopes-v1.md) 与 [host-trust-v1.md](contracts/host-trust-v1.md) 契约。

下一批任务：

1. 补齐跳板机 ProxyJump/多跳、SSH agent/FIDO、键盘交互认证与主机密钥重置流程。
2. 补齐三平台 GPUI 视觉快照、CJK/IME、拖拽、AccessKit 验证。
3. 为终端工作区继续补齐分屏、标签拖拽重排、鼠标选区复制、搜索高亮与窗口 IME 同步；文件工作台补齐双栏浏览、复制/剪切/粘贴、断点续传、限速与编辑器增强（语法高亮、查找替换、行操作、更多编码）。
4. 将备份文件管理层与 GitHub/WebDAV/S3 客户端、同步合并和调度接入新运行时。
