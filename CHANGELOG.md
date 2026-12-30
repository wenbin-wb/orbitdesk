# Changelog

本项目遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 的结构，当前版本为 `1.0.0` 正式版。

## [1.0.0] - 2026-12-30

### Added

- 应用内检查更新：设置页“关于”可查询 GitHub 最新正式版本，展示版本状态并打开项目发布说明页面。
- Linux AppStream 元数据与 `.deb` / AppImage 打包产物。
- 跨平台运行与打包：统一解析 macOS / Linux / Windows 的 OpenSSH、SFTP、ssh-keyscan 与 Python 路径，新增 Windows/Linux 打包脚本与跨平台窗口控制。
- 多节点工作区：节点自动探测、离线门控、主机密钥校验、跳板机、凭据隔离与本地加密保险库。
- 终端工作台：xterm.js、独立 PTY、多标签、左右分屏、标签固定、Shell 集成（OSC 7/133）、命令历史、快捷命令、路径链接与命令输出抽屉。
- 文件工作台：SFTP 浏览、多文件传输、断点续传、限速、优先级调度、失败分片清理、URL 下载、压缩解压、递归搜索筛选与导出、批量重命名、文件属性与回收站。
- 预览能力：文本、图片、PDF 页面级渲染与批注、Office 版式级预览、压缩包成员预览、音视频与二进制十六进制预览。
- 文本编辑器：语法高亮、查找替换、编码检测与转换、换行转换、大纲、差异面板、三方合并、代码折叠、多光标、列选择与跨行矩形粘贴预览。
- 桌面环境：多节点桌面标签、窗口管理、启动器、Dock、壁纸、桌面图标、快捷方式分组、定时巡检、窗口总览与系统通知中心。
- 系统中心：CPU/内存/磁盘/GPU 概览、存储与交换、网络诊断与配置、VLAN/静态路由、时间与时区、日志、服务与端口、Docker/Compose、LVM/LUKS 受控管理。
- AI 工作台：OpenAI-compatible 模型配置、流式对话、知识库、会话管理、工具审批、自定义工具、审计导出与上下文预算。
- 服务器浏览器与端口转发：内置代理浏览器、本机 Chrome 模式、SSH SOCKS 与本地端口转发。
- 应用中心：内置桌面应用管理、离线组件校验、签名信任与自定义快捷方式。
- 外部应用打开与回写：WPS/Office/文本编辑/浏览器打开、本机修改检测、分块上传、断点续传与原子提交。
- Docker 独立桌面应用：容器启动/停止/重启、Compose 项目生命周期、日志与详情、快照回滚和计划任务。
- 终端公共核心：工作台终端与桌面终端统一 xterm 配置、主题、文本提取、剪贴板与 Shell 集成会话控制。
- 前端公共工具层 `OrbitUtils` 与后端 `src/shared/` 公共层：统一转义、字节/时间格式、远程路径、磁盘规范化、原子写入、`O_NOFOLLOW` 读取、路径边界与脱敏规则。
- 发布截图回归：`npm run smoke` 支持 `ORBITDESK_SMOKE_SCREENSHOTS` 输出关键页面截图，并更新 README 预览图。

### Changed

- 发布流水线升级：macOS 同时产出 `arm64` 与 `x64` DMG（自动准备对应 Electron 运行时并写入 ASAR 完整性校验），Linux 产出 tar.gz / `.deb` / AppImage，支持 Developer ID 签名与 notarization Secrets 钩子；CI 对全部源码执行语法检查。
- 交互与界面打磨：机群离线卡片去重并统一操作栏，批量任务新增状态/类型筛选与固定列对齐，文件工作台路径支持行内编辑并收敛行内操作，命令库代码预览增加渐隐遮罩；桌面图标与 Dock 语义统一。
- 无障碍与一致性：确认弹窗改为应用内异步对话框，AI 审计搜索保持焦点与输入法组合，节点工具页补齐 ARIA Tabs 键盘导航，终端字号持久化。
- 版本号调整为 `1.0.0-dev.0`，新增开发构建 Artifact 工作流与 `v*` 标签触发的正式发布工作流。
- 统一开源仓库结构，补充 README、功能文档、架构文档、路线图、贡献指南、安全策略、行为准则、第三方声明与 GitHub 工作流。
- 应用中心卡片改为两行网格布局，操作按钮统一对齐并适配窄窗口。
- 统一应用界面、文档与仓库元数据中的 OrbitDesk / Orbit AI 命名。
- 发布产物命名明确区分平台：`windows-x64.zip`、`macos-arm64/x64.dmg|zip`、`linux-x64.tar.gz/.deb/.AppImage`。
- Windows 新增 NSIS 安装程序 `windows-x64-setup.exe`，支持当前用户安装、开始菜单/桌面快捷方式与卸载，同时保留免安装 zip。
- 工作台与桌面终端统一 Shell 集成注入流程：先关闭回显并通过私有 OSC 标记确认，再隐藏注入脚本并自动恢复 `stty echo`。
- GitHub Release 正文改为从 `CHANGELOG.md` 对应版本文本生成，不再只输出提交对比链接。

### Fixed

- 修复桌面终端自动安装 Shell 集成时整段脚本被回显到终端、出现大量“莫名其妙命令”的问题。
- 修复 Windows 顶栏右侧空间不足导致“返回工作台”竖排裁切，以及「此电脑」/任务管理器超长 Docker 挂载路径穿透遮挡问题；容器虚拟挂载点默认折叠并可手动展开。
- 修复 `desktop-system.js` 三处 `confirmAction` 在缺少确认回调时默认放行的问题，改为 fail-closed，并在异步确认后复检 busy 状态。
- 修复文件工作台 `contextmenu` 监听泄漏、浮层菜单操作后未关闭、`resetMachine` 残留菜单的问题。
- 修复桌面 Alt+Tab 反向切换重置会话、窗口缩放取消未恢复初始几何、平台判断来源不一致的问题。
- 修复端口转发静默轮询重建列表导致焦点/删除确认态丢失，以及 busy 时错误拦截复制地址的问题。
- 修复终端销毁后 toolbar 更新定时器未清理、`gmStream` 的 `timeoutMs: 0` 未真正禁用超时、编辑器 `$nn` 捕获组语义和分支重叠 ReDoS 检测遗漏。
- 修复组件安装验包失败时误删旧有效缓存包的问题；缓存改为临时文件校验后原子替换。
- 修复 `known_hosts` 非原子重写、逗号多主机/CRLF/多密钥类型匹配不完整，以及 Windows 下 `O_NOFOLLOW` 缺失时的符号链接预检。
- 修复 Windows Store `WindowsApps\python.exe` 占位程序被误检出，以及 `terminal-host` 非 Windows 相对 Python 路径静默回退、direct SSH ready 定时器无法取消、resize 假成功等问题。
- 修复更新检查相对重定向、不可信域名重定向、`htmlUrl` 仓库前缀校验和总超时；外部链接打开限制严格的仓库路径边界。
- 修复组件清单读取 TOCTOU、`..foo` 路径边界误判、ISO 日期硬编码中文 locale 及 `formatBytes`/`normalizeDisks`/远程路径在多模块间行为不一致的问题。
- 修复发布工作流 `inputs.tag` 的 shell 注入风险、硬编码 keychain 密码且无清理、AppImage 工具无校验、artifact action 主版本不一致。

### Security

- 后端加固：修复网络测试命令宿主注入、组件清单/归档 TOCTOU 与符号链接/特殊文件校验、AI 知识源 DNS 固定与重定向私网拦截、tool_calls 索引与 temperature 参数校验。
- 传输与凭据加固：终端临时凭据目录异常清理、SFTP 断点续传原子备份回滚、下载前大小预检与取消信号透传、stderr 脱敏、主机密钥固定与严格校验。
- 本地控制面收紧：仅允许 `orbitdesk://renderer` 来源、畸形 URL 返回 400、非法 JSON 请求体拒绝、macOS 使用短 Socket 路径并限制目录权限、高危可执行文件默认禁止直接打开。
- 前端与备份加固：文件弹窗路径转义、终端状态消息过滤 ANSI/控制字符、API 请求超时与流式空闲超时、备份文件 `O_NOFOLLOW` 读取与回滚错误上报。
- 本地控制面仅监听回环地址，校验 Host/Origin/Token；渲染器启用严格 CSP 与受控协议。
- 仓库密码使用 `scrypt` + AES-256-GCM；主机密钥、远程路径、归档条目、外部回写与组件清单均执行边界校验。
- 高危操作默认需要显式确认，AI 工具调用支持审批、拒绝与审计。
- 修复 `pinnedHttpGet` 无字节上限缓冲导致的内存风险：增加响应大小限制、Content-Length 预检、IPv6 地址规范化和地址族严格匹配；AI 模型重定向目标域名解析到私网/保留地址时拦截。
- 流式工具调用遗漏 `index` 时同样执行最大数量上限；模型重定向与知识源下载继续禁止私网、回环及非安全协议。
- 后端统一 `shellSingleQuote` 默认拒绝 NUL/CR/LF，多行远程脚本显式声明 `allowControlChars`；统一敏感信息占位符为 `[REDACTED]`。
- 移除误入库的 `src/__pycache__/*.pyc`，`.gitignore`、打包 ignore 与 CI Python 语法检查同步补齐。
- AppImage 启动项改用相对 `Exec=OrbitDesk %U`，发布工具 AppImage 下载增加 SHA-256 校验。
