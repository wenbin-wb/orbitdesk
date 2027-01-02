# OrbitDesk 原生工作台界面规范

本文档描述 GPUI 原生版本的设计语言、布局结构与交互约定。界面默认采用「中性深色工作台」方向：扁平层级、克制的色彩、近白主操作按钮、紧凑的数据密度，以及整合进应用顶栏的沉浸式窗口标题栏；同时提供可持久化的浅色、跟随系统、高对比、减少动效与舒适密度偏好。

![OrbitDesk 主机工作台](screenshots/native-fleet.png)

## 1. 设计原则

1. **工作台而非展示页**：界面优先呈现可操作的数据（主机、会话、文件、监控），避免大标题、大色块与装饰性统计卡抢占空间。
2. **中性层级**：窗口壳、主工作区、面板、悬停/选中态用四级中性灰区分；色彩留给状态、分组与监控指标。
3. **近白主操作**：主要按钮与活动项使用近白前景（`primary` / `primary_ink`），青、绿、琥珀、紫色只用于品牌标、分组、状态与指标。
4. **分组即颜色**：主机按分组着色——每行带分组色浅底、左侧色条和同色系圆形图标；分组筛选标签复用同一套颜色。
5. **单屏主任务**：1440×900 默认窗口下，主机列表、会话面板与监控面板无需滚动即可完整展示；更多内容才进入滚动区。
6. **原生渲染**：全部界面由 GPUI 原生绘制，无 WebView、HTML、CSS 或 JS 运行时。
7. **可访问性优先**：深色是默认外观，但浅色/跟随系统、高对比、减少动效与紧凑/舒适密度均真实作用于全局令牌或布局，而不是只保存无效果的开关。

## 2. 色彩令牌

令牌定义在 `crates/orbit-ui/src/theme.rs`，并同步写入 GPUI Kit 的全局 `Theme`，保证内置 `Button`、`Input`、滚动条与自绘界面一致。下表为默认深色基准值；浅色、高对比模式会切换同一组语义令牌，终端六套内置 ANSI 配色与用户自定义配色保持独立。

| 语义 | 值 | 用途 |
| --- | --- | --- |
| `shell` / `sidebar` / `topbar` | `#181C23` | 窗口壳：侧栏与 40px 沉浸式标题栏 |
| `canvas` | `#11151B` | 圆角工作区面板底色 |
| `surface` / `surface_raised` | `#1F242D` / `#252B35` | 面板、输入框、悬停行、筛选标签 |
| `surface_hover` / `surface_inset` | `#3C4657` / `#0B0E13` | 活动导航项、选中态底色、终端底 |
| `window_stroke` / `hairline` / `hairline_soft` | `#434E5F` / `#333C4A` / `#262E3A` | 面板描边、分隔线、柔和分隔线 |
| `text_strong` / `text_body` | `#E2E7EE` / `#D5DCE6` | 标题、正文 |
| `text_muted` / `text_faint` | `#9EA8B6` / `#717C8C` | 次级信息、说明文字 |
| `primary` / `primary_hover` / `primary_active` / `primary_ink` | `#E2E7EE` / `#FFFFFF` / `#CFD6E1` / `#11151B` | 主按钮与重点操作 |
| `accent` / `accent_bright` / `accent_ink` | `#E2E7EE` / `#FFFFFF` / `#11151B` | 中性强调色、焦点与终端光标 |
| `success` / `warning` / `danger` | `#62CE88` / `#E8C048` / `#F07878` | 在线、需关注、离线与错误 |
| `blue` / `violet` | `#6EA0F0` / `#B08CF0` | 监控指标与次要强调 |
| `tab_hover` / `tab_active` / `tab_close_hot` | `#282F3A` / `#3B4657` / `#475365` | 标题栏会话标签 |
| `group_color(n)` | `#5AA7E8` `#A896FF` `#62CE88` `#E8C048` `#E886C0` `#5CD8E8` | 主机分组色带（循环取色） |
| `terminal_bg` | `#0B0E13` | 终端内容区与面板底 |

界面不使用渐变装饰；工作区面板、卡片与对话框一律使用纯色 + 细描边。

## 3. 字体与排版

- **界面字体**：GPUI Kit 系统 UI 字体（macOS 为 SF Pro + PingFang SC 回退）。
- **等宽字体**：`Theme::mono_font_family`（macOS 为 Menlo），用于地址、延迟、指纹、终端与路径。
- **字号**：页面/面板标题 14–18px semibold；主机名 15px semibold；导航 13px；正文 12–13px；字段标签/说明 10.5–11.5px；终端 12.5px。
- **密度**：默认窗口 1440×900；标题栏 40px；紧凑密度下侧栏 208px、导航行 36px、Dock 58px，舒适密度下侧栏 224px、导航行 42px、Dock 66px；工作区面板圆角 10px；主机行 64px；分组头 30px；文件面板 344px；监控面板 340px。

## 4. 形状与层级

- 圆角：对话框/浮层 12px；工作区面板 10px；卡片与主机行 10px；按钮与输入框 8–10px；标签 6px。
- 主机行：分组色 11% 底色，选中 36% 底色，整高 3px 左侧色条；悬停提升到 18% / 40%。
- 分组头：折叠箭头 + 分组名 + 括号数量，30px 行高的静默层级。
- 面板：`surface` 底 + `hairline_soft` 1px 描边 + 10px 圆角，不投影。
- 焦点：输入控件与终端表面使用 `accent` 焦点环；不可用控件降低对比度且不绑定点击回调。

## 5. 品牌与图标

- **品牌标**：`theme::brand_tile(size)` 完全由 GPUI 原生图元绘制——渐变圆角底、轨道环、琥珀核心与青色卫星点。GPUI 的 SVG 渲染会以文字颜色整体着色，多色品牌标不能走 SVG 路径。
- **应用图标**：`assets/icon.svg`、`assets/icon.icns`、`assets/icon.ico`。
- **功能图标**：使用 GPUI Kit 完整 Lucide 目录（`gpui_kit::assets::AllAssets` + `IconName`）；默认 `Assets` 只包含 108 个组件图标，完整目录必须注册 `AllAssets`。

## 6. 窗口壳与页面结构

### 沉浸式标题栏（40px）

- 使用 GPUI Kit `TitleBar`：窗口使用 `TitleBar::window_options()`（`appears_transparent: true` + `app_owns_titlebar_drag: true`），系统标题栏隐藏，红绿黄三色灯并入应用顶栏（`traffic_light_position = (16, 15)`）。
- 左侧为侧栏折叠按钮（`toggle-sidebar`）。会话页显示当前节点会话标签（图标、节点名、状态点、关闭 `close-session-tab`），主页在折叠按钮后显示 `+`（`topbar-new-node`）。
- 右侧保留应用启动台（`open-app-launcher`）、通知中心（`open-notifications`，未读显示 `BellDot`，免打扰显示 `BellOff`）与命令面板入口（`open-command-palette`）；端口转发/代理/备份/刷新不在顶栏重复；空白区域可拖拽窗口，双击按系统习惯缩放/最大化。
- 锁定页与启动错误页同样渲染一条 40px 的空标题栏，保证三色灯与拖拽可用。

### 侧栏（默认 208px）

- 顶部品牌区：`brand_tile(28)` + `OrbitDesk` 20px semibold 字标。
- 分组标题：`工作台` 与 `工具`（10.5px medium、`text_faint`），为导航提供清晰层级。
- 导航（默认 36px 行、圆角 8、18px 图标、13.5px medium）来自内置应用注册表的可见顺序：主机（右侧显示节点数）、终端、文件、笔记、监控、AI 助手、快捷指令、回收站、云同步备份、远程桌面与应用中心；用户可在「应用与 Dock」中排序、隐藏/恢复应用。`工具` 分组下为端口转发（`sidebar-forwards`）、网络代理（`sidebar-proxies`）与备份恢复（`sidebar-backup`）。
- 工作区状态卡（底部）：`surface` 底色 + 柔和描边圆角 10px，显示状态点、工作区名称（预览/本地/已锁定/异常）、节点总数与在线数。
- 底部动作行：设置（`open-settings`）与刷新（`sidebar-refresh`）两个 32px 图标按钮，柔和描边。
- 选中态为 `surface_hover` 圆角底 + 近白文字与图标；未选中为 `text_muted`；悬停 `surface_raised`。
- 侧栏不重复节点列表：节点切换与分组筛选集中在主机页。
- **折叠**：侧栏标题行右侧 `collapse-sidebar`、顶栏 `toggle-sidebar`、快捷键 `⌘B`（macOS）/ `Ctrl+Shift+B`（其他平台）或命令面板「切换侧栏折叠」将侧栏折叠为 60px 图标栏（品牌标、`expand-sidebar` 展开按钮、导航图标、工具图标、工作区状态点、设置与刷新）；折叠状态保存到工作区设置 `ui.sidebarCollapsed`，重启后保持。

### 底部 Dock 与内置应用注册表

- 窗口底部常驻 `desktop-dock`，左侧为应用启动台 `desktop-launcher`，中间按注册表顺序展示已固定且未隐藏的应用 `dock-app-{id}`，右侧为应用管理 `desktop-app-manager` 与通知中心 `desktop-notifications`；Dock 高度随紧凑/舒适密度为 58px/66px。
- 默认固定 8 个高频应用（主机、终端、文件、笔记、监控、AI、同步与备份、应用中心）；其余内置应用仍可通过侧栏、启动台与命令面板访问。
- `desktop-apps-overlay` / `desktop-apps-dialog` 提供应用管理：每行 `desktop-app-row-{id}` 展示顺序、说明、当前/Dock/隐藏状态，操作包括 `desktop-app-up-{id}`、`desktop-app-down-{id}`、`desktop-app-pin-{id}`、`desktop-app-hide-{id}` 与 `desktop-app-open-{id}`；`desktop-apps-reset` 恢复默认，`desktop-apps-done`/`desktop-apps-close` 关闭，Esc 也可关闭，并恢复打开前焦点。
- 隐藏应用会从侧栏、Dock、启动台和命令面板移除，并至少保留一个可见应用；隐藏当前页会切换到首个可见应用。排序同时作用于侧栏与 Dock。
- 应用顺序、固定/隐藏状态、最近应用与外观/通知偏好统一写入本机工作区设置 `ui.desktop`（schema v1，JSON）；未知字段、重复 ID、损坏类型和全隐藏状态均安全归一化或回退，不会覆盖其他设置。预览/演示模式只保存在内存。

### 外观、可访问性与通知中心

- 设置页默认折叠桌面细节，点击「桌面、外观与通知」行的 `settings-desktop-expand` 展开；「外观与可访问性」包含 `settings-appearance-{dark|light|system}`、`settings-high-contrast`、`settings-reduced-motion`、`settings-density-{compact|comfortable}`。切换立即重算主题令牌/GPUI Kit 全局主题，并写入 `ui.desktop.appearance`；跟随系统模式监听窗口外观变化。
- 高对比强化主文字、弱文字、背景层级与描边；减少动效关闭通知角标脉冲及新增过渡，保留状态色与角标；舒适密度放宽侧栏、导航行、Dock、设置行与启动台行高。
- 通知中心 `notification-center` 由 `desktop-notifications` 或 `open-notifications` 打开；支持过滤器 `notification-filter-{all|system|sync|terminal|desktop}`、`notification-mark-all-read`、`notification-clear`、条目 `notification-row-{id}` 与跳转 `notification-go-{id}`。
- 通知来源接入真实系统盘点完成/失败、云同步结果/错误与终端触发器命中；终端只记录规则名与会话标签，不把标题、正文或输出写入通知中心。摘要统一经过换行归一、长度截断与 `Authorization`/Bearer/密码/Token/Secret/API Key/URL 用户信息等脱敏。
- 免打扰 `notification-dnd-toggle` 与设置页 `settings-dnd` 会降低角标/脉冲并为新事件打上静默标记；分类订阅 `settings-notify-{system|sync|terminal|desktop}` 关闭后不再写入对应通知。会话内最多保留 120 条安全摘要，通知正文不持久化；免打扰与分类策略持久化到 `ui.desktop.notifications`。

### 应用启动台与快捷键

- 启动台 `app-launcher` 可由 `desktop-launcher`、`open-app-launcher`、命令面板或窗口内快捷键 macOS `⌘⇧Space` / 其他平台 `Ctrl+Shift+Space` 打开；输入框 `app-launcher-input` 按名称、说明、ID 与短标签过滤可见应用，行 `launcher-app-{id}` 标记 Dock 固定与最近使用，支持 ↑↓/Ctrl+P/Ctrl+N、Enter、Esc 与打开前焦点恢复。
- 启动台底部提供 `app-launcher-manage`（交集到应用管理）与 `app-launcher-shortcuts`；最近应用去重并最多保存 8 个到 `ui.desktop.recent`。
- 快捷键帮助 `shortcut-help` 可由 `⌘⇧H` / `Ctrl+Shift+H`、终端外 `F1`、启动台或命令面板打开；列出实际窗口内快捷键并明确说明 F1 不占用终端远端功能键、当前不注册操作系统级全局热键、也不修改系统全局代理。
- 命令面板保持 macOS `⌘K` / 其他平台 `Ctrl+K` 与终端内 `Ctrl+Shift+P`，并新增打开启动台、通知中心、应用管理与快捷键帮助的命令；隐藏应用不会出现在“前往”导航候选中。

### 工作区面板

- 侧栏右侧是圆角 10px 的工作区面板：`canvas` 底色 + 柔和描边（`panel_stroke`），右侧与底部各留 8px 窗口壳边距。
- 会话类页面右上角固定 44px 图标栏，提供与侧栏互补的快捷入口：快捷指令（`rail-snippets`）、会话日志（`rail-logs`）、已知主机（`rail-known-hosts`）、设置（`rail-settings`）与底部返回主机（`back-to-fleet`）。

### 主机页（机群总览）

- **工具条**：搜索框（`node-search`，实时过滤名称/地址/用户/分组/系统/区域/协议名 `ssh/sftp/ftp/ftps/telnet`）、`连接` 按钮（`quick-connect`，仅为支持终端的在线 SSH/Telnet 节点启用）；右侧 `导入`（`import-backup`，恢复加密备份）与 `新建主机` 主按钮（`new-node`）。
- **筛选条**：`全部 N` 胶囊 + 分组标签（`filter-group-0…`，各自计数），右侧显示 `在线 · 需关注 · 平均延迟` 紧凑统计。
- **视图切换**：筛选条右侧提供列表（`host-view-list`）与网格（`host-view-grid`）切换；网格模式按分组以 272px 卡片流式排列，卡片固定 118px 高（底行未选中显示标签、选中显示操作，同行等高对齐）。
- **主机列表**：按分组聚合；分组头 30px；主机行 64px（勾选框、40px 分组色圆形图标、名称+协议徽标 `node-protocol-badge-{id}` + 用户名、地址、系统/区域标签、状态点+文字）。点击行选中；首行默认选中。
- **行内操作**：选中行展示紧凑图标操作——终端（`open-terminal`，仅在线 SSH/Telnet）、文件（`open-files`，仅在线 SSH/FTP/FTPS）、服务器内网（`open-intranet`）、主机密钥（`probe-host-key`）、在线检测（`toggle-status`）、编辑（`edit-node`）与删除（`delete-node`）；浏览器与主机密钥仅在线 SSH 可用。非 SSH 选中节点在列表上方显示 `protocol-gate-hint`，明确说明仅文件或 Telnet 终端入口可用，浏览器、远程桌面与系统中心保持禁用；离线节点所有远程入口仍禁用。
- **主机密钥提示**：探测到主机指纹后，在页面底部居中浮出确认卡（`trust-host-key` / `cancel-host-key` 与指纹）；失败时以同样的浮动条显示错误。

### 原生终端（多标签工作区）

- 终端内容顶部固定 34px 紧凑标签条：`terminal-tab-{node_id}`（Telnet 使用 `terminal-tab-telnet-{tab_id}` 并在标题标注 `· Telnet`）可切换、内嵌关闭对应标签、`+` 新建 `new-terminal-tab`（SSH/Telnet）、`new-local-terminal` 新建本地终端；本地标签使用 `terminal-tab-local-{tab_id}`，可与 SSH/Telnet 标签共存并支持多个本地 Shell 标签。`terminal-tab-move-left` / `terminal-tab-move-right` 或 `Alt+Shift+←/→` 调整标签顺序；水平与垂直标签栏均支持原生拖拽重排及 `terminal-tab-drop-end` 拖到末尾。跨窗口移动仍为待补项。
- **分屏工作区**：`terminal-split-horizontal`（左右布局）与 `terminal-split-vertical`（上下布局）创建分屏，最多 4 个窗格；已有分屏时再次选择当前方向会追加一个窗格（优先使用尚未分屏的现有标签，否则新建本地终端），选择另一方向切换整体布局。每个窗格使用 `terminal-pane-{tab_id}`；`terminal-detach-pane-{tab_id}` 将窗格移出分屏但保留标签与会话运行，`terminal-split-close` 退出全部分屏。分屏中点击未显示的标签会把该标签放入当前活动窗格。窗格内按钮、搜索、命令抽屉与认证浮层使用带 `-{tab_id}` 后缀的 ID，单窗格继续保留原有无后缀 ID，避免重复元素身份。
- **广播输入**：`terminal-broadcast-toggle` 在分屏时把键盘输入、粘贴与快捷指令发送到全部有效窗格；连接中的窗格先排队，已关闭/失败的窗格跳过。开关状态保存到 `ui.terminalBroadcast`。
- **垂直标签栏与收起态**：`terminal-tabbar-vertical` 在顶部标签栏与 204px 左侧垂直标签栏（`terminal-vertical-tabbar`、`terminal-tab-list`）之间切换；垂直模式可经 `terminal-tabbar-collapse` 收成 34px 窄条（`terminal-tabbar-collapsed`），窄条保留 `terminal-tabbar-expand` 与各会话状态点 `terminal-tab-dot-{dom_key}`。布局偏好保存到 `ui.terminalTabbarVertical` / `ui.terminalTabbarCollapsed`。
- **终端配色**：设置页 `settings-terminal-theme-{orbit|solarized-dark|dracula|nord|gruvbox-dark|solarized-light}` 即时应用六套内置调色板，覆盖背景、前景、光标、选区与 ANSI 16 色，并保存到 `ui.terminalTheme`；所有分屏窗格、终端就绪页、协议门控与 asciicast 回放共享当前调色板。
- **自定义终端配色**：设置页 `settings-terminal-custom-open` 打开 `settings-terminal-custom-overlay`，提供背景、前景、光标、选区与 ANSI 0–15 共 20 个颜色字段。每项必须严格为 `#RRGGBB`，非法/越界/控制字符输入只显示字段错误，不会改变当前主题或写入工作区。`settings-terminal-custom-preview` 仅在内存中即时预览，关闭编辑器会恢复已保存配色；`settings-terminal-custom-apply` 校验后写入 `ui.terminalCustomTheme` 并把 `ui.terminalTheme` 设为 `custom`；`settings-terminal-custom-reset` 恢复 Orbit 默认并删除自定义配置。切换回任一内置主题时保留已保存自定义配色，供稍后再次应用；损坏的持久化 JSON 或缺失自定义配置会安全回退 Orbit。
- **关键词高亮**：设置页 `settings-terminal-keywords-open` 打开 `settings-terminal-keywords-overlay`，可编辑高亮颜色（警告/错误/成功/信息/调试/强调六类）与逐行关键词，默认 `error`、`warning`、`failed`、`exception`、`denied`。最多 32 个关键词、每个 64 字符、总计 2048 字节，拒绝控制字符，ASCII 大小写不敏感并自动去重；`settings-terminal-keyword-apply` 写入 `ui.terminalKeywords`，`settings-terminal-keyword-reset` 恢复默认。匹配在可见终端网格的背景层真实绘制（`terminal-keyword-highlight-{index}`，分屏带 `-{tab_id}`，回放为 `terminal-keyword-highlight-replay-{index}`），每次渲染最多 256 个非重叠范围，实时输出与 asciicast 回放共用同一算法；不替代现有触发器 `terminal-trigger-highlight-banner` 与事件历史。
- **输入法（IME）**：终端焦点表面注册原生 `EntityInputHandler`，组合中的预编辑文本只在终端光标位置以 `terminal-ime-preedit` 本地显示，不写入 PTY/会话日志；确认提交时整体发送到当前活动会话（广播开启时按广播规则分发），取消或切换标签时丢弃组合态。`unmark_text` 与 `replace_text_in_range` 两条提交路径均已覆盖，候选窗经 `bounds_for_range` 定位到当前光标单元格；普通 ASCII 按键仍走原始终端键映射并阻止二次文本输入。`paste` 协议遵循 bracketed paste，不绕过终端换行标准化。
- **内联图片**：终端解析 Kitty APC 图形协议（分片传输、PNG、RGB/RGBA、显示/仅传输/放置与删除）、iTerm2 `OSC 1337;File=inline=1` 内联图片以及 Sixel DCS，按光标位置与滚动偏移渲染在 `terminal-image-{id}`，分屏时使用 `-{tab_id}` 隔离。单图解码上限 8 MiB、尺寸上限 4096×4096、Sixel 上限 2048×2048，仅接受 PNG/JPEG/GIF/WebP 光栅格式，拒绝 SVG、未知格式与超限载荷；图片按标签缓存并在关闭/重连/恢复工作区时释放。
- **Telnet 会话**：Telnet 节点通过专用 `TelnetSession` 连接，复用同一渲染/选区/搜索/日志状态机，键盘输入、粘贴与 NAWS 尺寸同步直接写入/发送到会话；头部与实时安全条标注明文边界，输入本身不写入应用日志。Telnet 不假装具备 Shell/OSC 集成：隐藏命令历史入口、禁用命令块重跑与输出触发器，`terminal-cwd-chip` 不跳转文件工作台。连接失败显示 `TELNET_*` 错误，关闭/退出后可经 `reconnect-terminal` 重连，关闭标签、工作区恢复锁定与 `Drop` 均释放会话。FTP/FTPS 节点进入终端页显示 `terminal-protocol-gate`（含 `terminal-open-files` 引导），不会尝试 SSH。
- **Telnet 预览**：`ORBITDESK_PREVIEW_SECTION=terminal` 的演示节点转为 Telnet，标签内显示演示输出来源与 `telnet-preview-notice` 明确说明未连接真实主机；离线节点显示 `terminal-offline-gate`。
- 同一节点只保留一个标签：再次连接会聚焦已有会话；已结束/失败的标签在原位重连。
- 本地终端通过 `orbit-local-terminal` 的本地 PTY 启动，不依赖 SSH 节点；工具栏与命令面板「打开本地终端」（`action-open-local-terminal`）、就绪页 `start-local-terminal` 和预览参数 `ORBITDESK_PREVIEW_TERMINAL=local` 均可打开。关闭/退出/重连、尺寸同步、键盘输入、粘贴、会话日志与搜索均与 SSH 标签沿用同一套状态机。
- 终端面板铺满圆角工作区：34px 头部（状态点、节点名、等宽 endpoint、SSH/本地 徽标；OSC 7 当前目录 `terminal-cwd-chip`；右侧 `terminal-command-drawer-toggle` 历史、`terminal-search-open` 查找、`close-terminal-session` 关闭与行列数）+ 终端表面（`terminal-surface`）+ 26px 状态条（endpoint、`terminal-cwd-footer` 当前目录、状态点、状态文本、历史暂停提示、回看提示）。
- 目录跳转：OSC 7 实时更新 `cwd` 与最近目录；SSH 标签点击 `terminal-cwd-chip` 会切换到文件工作台并直接读取该远端目录；本地标签点击只复制路径，另有 `terminal-cwd-open` 调用系统默认应用打开本机目录。
- Shell 集成：解析 OSC 133/633 命令边界、退出码与命令提示，`terminal-command-drawer-toggle` 打开 `terminal-command-drawer` 命令历史抽屉；`terminal-command-block-{id}` 展示命令、状态、退出码、cwd、UTC 时间与「命令已截断 / 输出已截断」提示，支持 `terminal-command-copy-command-{id}` / `terminal-command-copy-output-{id}` 复制与 `terminal-command-rerun-latest` 重跑最近命令块。密码/口令/验证码等敏感提示会被自动识别并暂停历史（`terminal-history-pause` 也可手动暂停/继续），期间不记录命令块与输出。
- **命令模糊建议**：抽屉顶部 `terminal-command-suggestion-input` 对未截断的非空命令块做去重模糊搜索，支持子串、词边界、首字母（如 `gst`/`dcu`）与子序列匹配，按得分、最近使用时间与命令文本稳定排序，最多返回 8 条且查询上限 128 字符；结果 `terminal-command-suggestion-{block_id}` 展示匹配类型与状态，`terminal-command-suggestion-fill-{block_id}` 或 `Ctrl/Cmd+Enter` 仅把命令填入历史搜索框，明确不修改远端 Shell 输入缓冲；Enter、`terminal-command-suggestion-run-{block_id}` 或 ↑↓ 选中后 Enter 复用统一安全重跑路径（连接检查、截断拒绝、连接中排队）。`terminal-history-paused`/敏感提示期间完全不渲染搜索输入与建议并停止计算，避免暴露敏感上下文；手动暂停切换会清空查询，自动敏感提示恢复后保留旧查询并重新计算建议。
- 本地终端配置：设置对话框 `settings-local-terminal` 或命令面板「配置本地终端」（`action-local-terminal-settings`）打开 `local-shell-settings-dialog`，配置 `local-shell-program`（留空自动探测）、`local-shell-cwd`、`local-shell-args`（每行一个参数）与 `local-shell-env`（每行 `KEY=value`）；保存到工作区设置 `ui.localTerminal`。环境变量值不会写入会话日志、命令历史或状态提示。
- 输出触发器：标签条右侧 `terminal-triggers-open` 打开 `terminal-triggers-dialog`；支持规则新增/编辑/增删/启停、正则与大小写、Host/分组通配作用域、once/delay/cooldown，以及 Notify/Bell/Highlight/SetTitle/SendText/RunLocalCommand 六类动作。规则经严格校验后以工作区密钥加密保存到 `ui.terminalTriggersEnc`（旧 `ui.terminalTriggers`/缺失配置视为空），最多 32 条；JSON 导入上限 512 KB，支持数组、`triggers` 包装与 iTerm2 子集，含 SendText 或 RunLocalCommand 的导入规则强制禁用，导出不包含凭据。每次会话输出只在清理后的文本上喂给引擎一次，敏感密码/认证提示与手动历史暂停期间暂停触发；事件历史上限 160 条且每会话 32 条，通知按规则/会话 500 ms 限流。Notify 使用终端顶部 `terminal-trigger-notice` 和最近通知列表（不宣称系统通知）；Bell 复用状态栏响铃提示与历史；Highlight 以 `terminal-trigger-highlight-banner` 展示颜色、标签和匹配行摘录，并记录事件；SetTitle 只写入临时显示标题并在标签/头部标注，重连或 `terminal-trigger-title-reset` 恢复；SendText 仅向仍存活且已连接的匹配会话发送经控制字符过滤/换行标准化的文本，不进入广播或命令记录；RunLocalCommand 永不静默执行，必须通过 `terminal-trigger-command-dialog` 确认，显示脱敏命令，环境变量采用安全白名单，Unix `sh -c` / Windows `cmd /C`，每窗口最多并发 4 条、30 秒超时、16 KB 输出上限且不记录输出。预览模式可编辑草稿与演练，但保存不写库、确认也不执行本地命令。
- 字号缩放：头部右侧 `terminal-font-dec` / `terminal-font-inc` 以 1px 步进在 9–20px 间调整终端字号（默认 12.5px），渲染、光标、选区、搜索高亮与滚动步长随之更新，并重新同步 emulator / PTY 行列数；字号保存到工作区设置 `ui.terminalFontSize`。
- **输出录制与回放**：`terminal-recording-toggle` 同时写出可检索的清理文本 `.log` 与标准 asciicast v2 `.cast`，均位于 `<data_dir>/terminal-recordings/{安全名称}-{毫秒时间戳}.*`，使用 `create_new` 不覆盖已有文件；`.cast` 记录带时间戳的原始终端输出事件，不包含键盘输入或认证响应。预览模式不写盘，关闭标签、恢复工作区、写入失败或正常停止时关闭两个文件句柄。`terminal-recording-replay` 打开 `terminal-replay-dialog`：输入或沿用最近录制路径，`terminal-replay-load` 校验 16 MiB/20 万事件上限后加载，支持播放/暂停、0.5×/1×/2×/4× 速度、从头、终端尺寸事件和跳转重置；播放器只喂入输出与 resize 事件，输入事件永不发送到真实会话。回放页使用 `terminal-replay-screen`、`terminal-replay-time` 与 `terminal-replay-error` 给出完整状态。
- 渲染：`terminal_lines` 按列绝对定位，支持 ANSI 背景与 INVERSE/BOLD/ITALIC/UNDERLINE/DIM/HIDDEN/STRIKEOUT；F1–F12 发送标准 xterm 序列；底栏显示 `UTF-8 · xterm-256color` 等用户视角文案并提供 `terminal-open-snippets` / `terminal-open-logs` 快捷入口。
- 状态覆盖层：`Connecting`（琥珀）、`Closed`（灰）、`Failed`（红）在终端内居中显示图标、标题、详情与 `重新连接`（`reconnect-terminal`）；`Connected` 时仅显示终端内容与光标。
- 渲染：ANSI 颜色 + 按列重建等宽网格（`mono_cell_width`），可打印字符、Enter/Backspace/Tab/Shift-Tab/Esc/Delete/Insert、方向键（application cursor）、Home/End/PgUp/PgDn、Ctrl 组合键、Alt 元键、`Cmd+V` / `Ctrl+Shift+V` 粘贴与 bracketed paste。
- 滚动回看：鼠标滚轮或 Shift+PageUp / Shift+PageDown / Shift+Home / Shift+End 在 10k 回滚缓冲中浏览（备用屏幕内不滚动历史）；回看时底部显示「回看 · 距最新 N 行」与 `terminal-scroll-bottom`「回到最新」，输入或粘贴自动回到底部。
- 鼠标选区：在终端网格拖拽选择连续字符，支持跨行半透明高亮；`⌘C`（macOS）或 `Ctrl+Shift+C` 复制选区到剪贴板，状态栏提示字符数。新输出、回滚、缩放或粘贴会自动清理旧选区。右键终端网格打开原生上下文菜单 `terminal-context-menu`：`terminal-context-copy-selection`、`terminal-context-copy-screen`、`terminal-context-paste`、`terminal-context-select-all`、`terminal-context-search`、`terminal-context-scroll-bottom`；菜单定位限制在终端网格内，分屏控件 ID 附带 `tab_id`，SSH 认证提示期间禁用粘贴，Esc、左键点击或继续输入会关闭菜单。
- 终端搜索：标题栏 `terminal-search-open` 展开搜索条，`terminal-search-input` 在全部回滚历史中做大小写不敏感匹配；显示当前/总数与「无匹配」，`terminal-search-prev` / `terminal-search-next` 循环跳转并高亮当前和全部可见命中，`terminal-search-close` 返回终端焦点。
- 尺寸同步：窗口大小变化时按终端区域重新计算行列，并同步调整本地 emulator 与远端 PTY 尺寸。
- 无数据目录的预览模式显示静态演示终端（带光标与演示标签）。

### 文件工作台（SFTP / FTP / FTPS）

- 两栏工作区：左侧 344px 文件面板（开启双栏时为 360px 并显示左右两个文件窗格），右侧为右侧文件窗格或编辑/预览区（顶部 40px 头部：编辑器标题 + 节点名 + 模式说明，与文件面板头部对齐）；最右为 44px 图标栏。`files-toggle-split` 开启同节点双栏后，左右窗格可独立导航/刷新/排序，点击任意行或操作按钮会先切换活动窗格；编辑文本文件时左侧文件栏保持可见，右侧切换为编辑器或十六进制查看器。窗口宽度低于 1120px 时自动折叠并禁用第二栏，避免窄窗口重叠。
- 文件面板头部：`文件` 标题 + `files-toggle-split`（双栏开关；右栏追加 `-right`）、图标按钮 `files-tools`（文件工具弹层）、`files-upload`（上传本地文件）、`files-upload-folder`（递归上传文件夹）、`files-new-folder`（新建文件夹）、`files-download-cleanup`（按保留策略清理本机下载缓存，活动下载期间禁用）与 `files-sort`（目录优先，名称/大小/时间循环排序，当前排序名显示在末尾）；其下为 36px 导航行：`file-up`（上级目录）、当前路径、`files-bookmark-toggle`（收藏当前目录）。下载先写同目录 `.orbitpart`，完成并同步后提交；覆盖普通文件失败会恢复原文件，符号链接/目录目标不会被覆盖。右栏全部交互锚点统一追加 `-right`，与左栏 DOM/测试 ID 隔离；上传队列和单条操作条同样按窗格区分。
- 按钮为带 tooltip 的 `Button`（上传本地文件 / 上传文件夹（递归）/ 新建文件夹 / 刷新目录 / 切换排序）；预览面板显示禁用态图标占位；打开编辑器时仅 loading 禁用，不再整栏禁用。
- 真实工作区：进入文件页时对选中在线节点按协议加载当前目录——SSH 使用 SFTP，FTP/FTPS 使用对应 runtime 文件通道；`start-files-browser` 就绪页、加载态、失败态（`files-retry`）与空目录提示齐全。FTP/FTPS 不触发 SSH 主机密钥探测，头部显示 `files-protocol-badge`（`FTP · 明文` 或 `FTPS · AUTH TLS`），就绪页分别给出明文/TLS 安全边界提示 `ftp-plaintext-notice` / `ftps-security-notice`。Telnet 节点显示 `files-protocol-gate`。
- **FTP/FTPS 能力边界**：保留上级/刷新/收藏/最近目录、目录优先排序、多选文件上传（队列可取消；FTP 后端无进度回调时显示“进行中”）、点击文件经原子临时文件下载到 `<data_dir>/downloads/<node_id>/` 并用系统默认应用打开、新建目录、重命名、删除文件/空目录，以及目录行 `file-delete-recursive-toggle` 显式开启递归删除确认。隐藏并拒绝复制/剪切/粘贴、POSIX 权限、递归目录下载/文件夹上传、文件工具（搜索/批量重命名/URL/归档）与内置文本编辑器；这些限制在状态条与禁用按钮中明确说明。
- 文件列表：32px 行高，按目录优先、名称不区分大小写排序；目录（琥珀）、配置（蓝）、脚本/代码（绿）、归档（琥珀）、图片（紫）、文本（灰）使用对应颜色的 Lucide 图标，右侧显示大小与 UTC 修改时间（`MM-DD HH:MM`）。行尾操作在悬停时于右侧浮出，平时保持列表干净。
- 多选、批量操作与键盘：每行带选择框，Cmd/Ctrl 点击切换选择、Shift 连选，普通点击保持进入目录/打开文件行为；`file-selection-bar` 提供 `file-select-all`、`file-selection-clear`、`file-batch-download`、`file-batch-copy`、`file-batch-cut`、`file-batch-delete`，双栏时提供 `file-batch-copy-other` / `file-batch-move-other`。`file-batch-clipboard-bar` 提供 `file-batch-paste` / `file-batch-clipboard-clear`；`file-batch-delete-confirm-bar` 使用 `file-batch-delete-confirm` / `file-batch-delete-cancel` 二次确认，仅删除文件与空目录，非空目录保留并汇总失败。批量任务串行执行并显示 `file-batch-progress`（当前项/总数/失败数），完成后刷新目标/源窗格；复制使用既有递归上限、符号链接拒绝与同名避让，移动/跨栏操作拒绝覆盖和复制到自身子目录，FTP/FTPS 仅支持批量下载/删除，复制/移动明确禁用。焦点列表支持 ↑/↓、Home/End、PageUp/PageDown、Enter、空格、Esc、Cmd/Ctrl+A，刷新同一路径时按路径保留选择并清理失效项，切换目录后重置选择/焦点。
- 大目录窗口化：`file-list` 每次仅渲染 64 行滚动窗口，通过滚轮累积行偏移；窗口前方/后方分别显示 `file-list-window-before` / `file-list-window-after` 与隐藏数量，底部显示 `起始–结束 / 总数 项`，键盘移动与 Home/End 会自动把焦点行滚入窗口，千级目录不创建全部行元素。
- 交互：点击目录进入并支持返回上级；目录行提供 `file-download-dir-{name}`，选择本机目录后递归下载到新子目录，拒绝符号链接与危险名称、不覆盖已有本地目录、失败自动清理；文本/配置/源码文件进入内置编辑器；其他文件点击进入只读十六进制查看（`hex-viewer`、前 4 KiB、`hex-dump` 的偏移/HEX/ASCII 三列、截断提示、`hex-retry` 与 `hex-close`），可在查看器顶栏点击 `hex-download` 下载到 `<data_dir>/downloads/<node_id>/<安全文件名>`（文件名清洗防路径穿越）后通过系统默认应用打开（macOS `open` / Windows `start` / Linux `xdg-open`），底部状态条展示下载进度文案与结果/错误。
- 上传队列：`files-upload` 通过系统文件选择器选择一个或多个本地文件，加入当前目录的上传队列并串行执行；同名条目自动改名为 `name (1).ext`（同时避让目录中已有条目与队列内已占用的名字）。`files-upload-folder` 递归扫描本地文件夹，保留相对目录结构、拒绝符号链接并限制 10,000 项/64 层，远端父目录自动创建，顶层同名文件夹自动避让。队列面板（`upload-queue`）顶部显示活动任务进度条与摘要（上传中/排队/完成/失败/已取消），每行（`upload-task-{id}`）显示状态图标、本地相对路径/状态文案与远端路径，并提供 `upload-cancel-{id}`（上传中取消并清理远端 partial；排队中移除）、`upload-retry-{id}`（失败/已取消重试）与 `upload-dismiss-{id}`（移除非活动任务）；队列清空后刷新目录并提示结果。
- 文件操作：`files-new-folder` 展开内联新建条（`file-new-folder-input`、`file-new-folder-confirm`、`file-new-folder-cancel`）；每个文件行尾提供 `file-rename-{name}` 与 `file-delete-{name}`，分别展开内联重命名条（`file-rename-input`、`file-rename-confirm`、`file-rename-cancel`）与删除确认条（`file-delete-confirm`、`file-delete-cancel`），错误统一显示在 `file-action-error`。名称校验拒绝空值、`/` 与 `..`；新建/重命名目标已存在时返回冲突且不覆盖；删除仅支持空文件夹，成功后刷新目录并在状态条提示。
- 剪贴板与权限：每个文件行提供 `file-copy-{name}`、`file-cut-{name}`、`file-permissions-{name}`；复制/剪切后顶部出现剪贴板条（`file-paste`、`file-clipboard-clear`），可进入目标目录粘贴，同目录复制自动避让且剪切不覆盖冲突目标。权限列显示八进制模式，`file-permissions-input` 接受 `0000-7777`，显式确认后才写回。
- 目录导航：文件列表上方为 `files-bookmark-toggle` 收藏当前目录；`file-bookmark-{index}` 与 `file-recent-{index}` 分别展示最多 4 个收藏与 3 个最近目录并支持一键跳转。状态按节点写入工作区设置，收藏 32 个、最近 16 个上限，自动去重并忽略非法或 `..` 路径。
- 文本编辑：点击常见文本/配置/源码文件（txt/md/json/yaml/toml/conf/sh/rs/py/js/ts/go 等及 Dockerfile/.env 等文件名）在文件工作台内打开 gpui-component 代码编辑器（按路径映射语言并启用语法高亮、缩进检测、代码折叠、软换行；行号、选择、撤销、`⌘F`/`Ctrl+F` 查找与 `⌘⇧F`/`Ctrl+H` 替换、`Ctrl+Shift+↑/↓` 移动行、`⌘⇧D`/`Ctrl+Shift+D` 向下复制行、`⌘⇧K`/`Ctrl+Shift+K` 删除行，并保留原生多光标能力）；顶栏显示文件名、未保存徽标（`editor-dirty`）、`editor-reload`、`editor-save-as`、`editor-find-replace`、`editor-diff-toggle`、`editor-go-to-line`、`editor-save` 与 `editor-close`，底部状态条显示加载/保存/修改状态、光标行列与当前编码/换行。查找面板支持匹配高亮、全词、正则与捕获组、逐项/全部替换。`editor-diff-toggle` 打开可滚动的行级差异面板（`editor-diff-panel`），对打开时基线与当前内容计算纯 Rust LCS 行差异并显示 `+N -M`、修改数以及新增/删除/修改的行号与文本（`editor-diff-line-{index}`）；无差异显示 `editor-diff-empty`，超过 4,000 行精确 LCS 上限或 180ms 时间预算时自动降级为分块差异并显示 `editor-diff-notice`，超过 2 MiB/20,000 行则暂停分析并提示，不阻塞编辑器。`editor-go-to-line` 展开内联跳转条（`editor-goto-line-input`、`editor-goto-line-confirm`、`editor-goto-line-cancel`），校验 1..总行数后通过 EditorState 光标 API 跳转并滚动到目标行，非法输入显示 `editor-goto-line-error`。保存写回前比较远端 size+mtime；远端已变化时拒绝覆盖且保留本地修改，自动拉取远端新内容进入只读三方合并面板（`editor-merge-panel`），分别展示本地/远端相对冲突前的差异与合并结果预览（纯 Rust 行级 diff/三方合并，重叠修改生成本地/远端冲突标记，不丢失任一方）。支持 `editor-merge-local`（采用本地并按已确认的远端 revision 重新设定基线，随后保存仍校验 revision）、`editor-merge-remote`（采用远端并解除冲突）、`editor-merge-load`（重新拉取远端并保留本地）与 `editor-merge-apply`（把合并结果写回编辑器、更新基准到远端 revision 并保持 dirty，之后正常保存；若远端再次变化会重新进入冲突）。远端删除/不可读时保留本地编辑、恢复可编辑并显示明确错误与 `editor-merge-load` 重试；保存成功清除冲突与合并状态。`editor-reload` 在存在本地修改时同样进入远端/本地合并而不是丢弃修改，仅在无本地修改时直接重载。关闭有未保存修改时弹出确认条（`editor-close-confirm`、`editor-keep-editing`、`editor-discard`）。编码与换行自动识别并原样写回（UTF-8 / UTF-8 BOM / UTF-16 LE / UTF-16 BE / GBK / Shift_JIS / EUC-JP / Big5，LF / CRLF 在编辑器内归一为 LF、保存时恢复）；`editor-save-as` 展开内联另存为条（`editor-save-as-input` 预填当前路径、`editor-save-as-confirm` / `editor-save-as-cancel`，目标已存在时不覆盖并报错 `editor-save-as-error`）。最大 1 MiB，二进制、不支持的编码或超限文件显示错误与 `editor-retry`；其他文件继续下载后用系统默认应用打开。
- 文件工具：`files-tools` 打开 `file-tools-dialog`，提供四页签：递归搜索（`file-tools-search-keyword`、大小/深度筛选、类型切换、结果日志与 JSON/CSV 本地导出）、批量重命名（`file-tools-rename-find`/`replace`/`prefix`/`suffix`、正则与全部替换开关、选中条目、预览、冲突列表和二次确认）、URL 下载（`file-tools-download-url` / `file-tools-download-filename`）与安全归档（ZIP/TAR/TAR.GZ、条目选择、创建/检查/解压）。所有写操作在远端拒绝覆盖目标，解压前校验路径穿越与链接/特殊成员；完成后刷新当前目录。预览工作区同样可打开该弹层，但所有远端动作明确禁用并显示提示。
- 预览模式（无数据目录）：显示带「预览数据」说明的示例文件列表，不发起网络请求。
- 选中节点离线或无选中节点时显示锁定/空状态。

### 系统中心

- 页头与两栏工作区：48px 页头横跨整个工作区，包含「系统中心」、主机名、盘点 / 受控操作徽标、多主机活动告警汇总（`system-alert-summary`）与 OS/内核/架构/运行时间标签，最右为自动刷新开关（`system-auto-refresh`，真实工作区显示「自动 · 5s / 自动刷新」，对应工作区设置 `autoRefresh`）与刷新按钮（`system-refresh`）。自动刷新开启时每 5 秒在系统页且已有盘点结果时重新采集并写入本地有界历史。其下左侧为「主机详情」（网络/DNS/路由/连接、有效网络配置、时序监控与告警、Swap 与时间、存储挂载点、systemd 与 Docker、进程与日志），右侧 340px 为「监控」停靠面板（`system-monitor`）。两栏标题 22px 行高、顶部对齐、各自独立滚动；离线或无选中节点时显示锁定/空状态。
- 真实工作区：进入系统页时通过 SSH exec 执行只读盘点脚本，读取主机名、OS、内核、架构、CPU 核数、1/5/15 分钟负载、内存、根分区、CPU/网络原始计数、多挂载点（容量、可用空间、使用率、只读状态与 inode）、Swap 设备、运行时间、DNS、路由、监听端口、TCP/UDP 连接、有效接口配置（地址、网关、DNS、DHCP、后端/连接名、MAC、MTU、VLAN）、网络配置后端、时区/NTP 同步状态、systemd 服务列表、Docker 容器/Compose 项目、LVM/LUKS、线程明细与日志；`start-system-inventory` 就绪页、加载态、失败态（`system-retry`）与刷新时保留旧数据的错误横幅齐全。监控历史写入失败只显示非阻断错误，不丢弃本次盘点。
- 仪表盘（`system-dashboard`）：左侧为详情区；右侧监控面板顶部为 2×2 彩色指标卡——CPU（蓝）、内存（绿）、系统盘（琥珀）、网络（紫，地址数与监听端口数），显示主数值、说明与用量条；其下为 28px 行高的键值卡（主机名、系统、内核、架构、运行时间、负载、时区）与「自动刷新 · 只读盘点 · 刚刚同步」说明。
- 细节面板：展示 IP 地址与监听端口（chips，端口最多 12 个）、DNS 服务器与路由表（目标/网关/接口）、有效网络配置（`system-network-config`，后端 chips、接口状态/后端/连接名、地址、网关、DNS、VLAN、DHCP、MAC/MTU 与配置来源，`system-network-interface-{index}`）、网络连接（`system-connection-list`，协议/状态/本地→对端/进程，最多 24 条）、Swap 设备（`system-swap-list`，设备/类型/用量）、LVM/LUKS（`system-lvm`、`system-luks`）、存储与挂载点（`system-mount-list`，挂载点/来源/文件系统/容量条/百分比/inode/只读徽标；`system-mount-open` 打开受控挂载表单）、时区/NTP/UTC 时间（`system-timezone-open` 打开时区表单）、Docker Compose（`system-compose-list`：项目启停/重启与快照面板）、失败的 systemd 单元、systemd 服务列表（`system-service-list`，状态/描述与启停操作）与 Docker 容器；下方展示 Top 64 进程/线程明细与最近 80 行系统日志，支持关键词筛选、复制与导出。日志自动脱敏密码、令牌、Authorization、URL 凭据和私钥标记。缺失或未安装对应工具时显示空态文案，不影响其余指标。
- 时序监控与告警（`system-monitor-history`）：每次真实盘点按节点写入 `<data_dir>/system-monitor/history.json`（目录 0700、文件 0600、节点 64、每节点 360 点上限、原子替换），按 CPU tick 与网卡累计字节差值计算 CPU% 与收发速率，缺失时回退负载换算。面板展示 CPU/内存/系统盘/网络趋势条（`system-trend-cpu`、`system-trend-memory`、`system-trend-disk`、`system-trend-network`）、默认 80%/85%/85% 三级阈值告警（`system-alert-list` / `system-alert-empty`）、多主机最新快照与活动告警汇总（`system-monitor-overview`、`system-monitor-host-{index}`）以及当前节点历史清理（`system-monitor-clear-history`）。告警按阈值与 +10% 严重阈值分级；历史文件损坏、超限或符号链接会被拒绝，文件读取采用有界校验。
- 受控操作：失败 systemd 单元行保留 `system-restart-{unit}`；服务列表按状态提供 `system-service-start-{unit}` / `system-service-restart-{unit}`，运行中另有 `system-service-stop-{unit}`；Docker 行按状态提供 `system-container-restart-{name}` / `system-container-start-{name}`，运行中容器另有 `system-container-stop-{name}`；非关键挂载点提供 `system-mount-unmount-{index}`，Swap 设备提供 `system-swap-off-{index}`，LVM 逻辑卷提供 `system-lvm-toggle-{index}`，已映射 LUKS 提供 `system-luks-close-{index}`，Compose 项目提供 `system-compose-start/restart/stop-{index}`，时间面板提供 `system-ntp-toggle`。点击后统一进入 `system-action-dialog` 二次确认，`system-action-confirm` 执行、`system-action-cancel` 取消；失败显示 `system-action-error`，成功后自动刷新盘点。根挂载点与 `/boot`、`/dev`、`/etc`、`/home`、`/proc`、`/root`、`/run`、`/sys`、`/usr`、`/var` 等系统关键挂载点在前端禁用并在运行时再次拒绝；所有远程路径、LVM/LUKS/Compose/时区/挂载源参数经过严格类型化校验并安全单引号转义。
- 受控挂载与时区表单：`system-mount-open` 打开 `mount-editor-dialog`（`mount-editor-source/target/filesystem`），校验设备/UUID/PARTUUID/LABEL、绝对非关键挂载点、受支持文件系统类型，并拒绝已挂载目标；`system-timezone-open` 打开 `timezone-editor-dialog`（`timezone-editor-input`），预填当前时区并校验 IANA 名称。`mount-editor-review`/`timezone-editor-review` 先做本地类型化校验，`mount-editor-error`/`timezone-editor-error` 显示失败；通过后进入 `system-action-dialog` 二次确认。取消确认返回保留草稿的表单，操作成功才关闭表单并刷新盘点；失败保留表单与原错误供重试。
- Docker Compose 快照、差异与回滚：每个项目行提供 `system-compose-snapshot-{index}` 保存快照；`system-compose-snapshots-{index}` 展示按时间倒序的 `system-compose-snapshot-row-{project_index}-{snapshot_index}`，包含手动/回滚前标记、文件数、服务数、运行状态与预览模拟当前点。`system-compose-diff-{project_index}-{snapshot_index}` 读取当前远端配置/容器状态并渲染 `system-compose-diff-panel`：配置文件增删改与行数变化（`system-compose-diff-file-{n}`）、服务新增/移除、配置镜像/容器镜像/运行状态差异（`system-compose-diff-service-{n}`），无差异显示 `system-compose-diff-empty`。`system-compose-restore-{project_index}-{snapshot_index}` 进入 `system-action-dialog` 的 `system-action-compose-warning` 二次确认；真实恢复先自动保存“回滚前”快照，再通过 SFTP 原子写回配置文件、执行 Compose 重建/停止/移除并校验结果，任何步骤失败会恢复原配置与容器状态并提示备份快照 ID。快照仅存于 `<data_dir>/system-compose/`（目录 0700、文件 0600、每项目最多 12 个、单文件 256 KiB/总量 1 MiB，快照 JSON 6 MiB 上限并校验 SHA-256）；UI 不回显配置正文或密钥。预览模式使用纯内存示例快照、差异与模拟回滚，不访问网络也不写盘。忙碌期间禁用采集/差异/回滚按钮，错误写入 `system-compose-snapshot-error-{index}`。
- 受控网络配置事务与表单：受支持接口行提供 `system-network-edit-{index}`，打开 `network-config-editor`，可选择 DHCP/自动（`network-editor-mode-dhcp`）或静态地址（`network-editor-mode-static`），填写 CIDR 地址、可选网关、可选 DNS；NetworkManager 额外要求已有连接名（`network-editor-profile`）。`network-editor-review` 先执行同一套 runtime 校验（`network-editor-error` 显示失败），通过后进入 `system-action-dialog` 的 `system-action-network-warning` 断链风险二次确认：明确提示若接口承载当前 SSH 会话将立即断链、失败即时回滚与 90 秒失联看门狗。取消确认返回保留草稿的编辑器；操作成功关闭编辑器并自动刷新盘点。后端只允许 NetworkManager 已有连接、netplan 与 systemd-networkd；非 OrbitDesk 管理的既有 netplan/systemd-networkd 配置文件对应按钮显示为只读，避免覆盖其他接口。应用要求 root、CIDR/网关/DNS 合法且协议族一致、禁止危险地址、拒绝覆盖由其他配置管理的接口，先创建 0700 快照与回滚脚本，写配置后以接口状态、地址与默认路由验证，成功后解除看门狗并清理快照。
- 预览模式（无数据目录）：显示「预览数据」说明与示例仪表盘（`system-preview`）、三套网络接口/VLAN 配置、36 点趋势、两套其他主机快照与告警示例，不发起网络请求且绝不写监控历史。

### 应用中心（离线组件）

- 侧栏 `应用中心`（`nav-apps`）与命令面板「前往 · 应用中心」进入；页面根节点 `apps-view`。页头显示标题、四个紧凑统计（已安装/可回滚/信任 key/审计）、`components-recover` 与 `apps-refresh`。预览模式在页头下方显示 `apps-preview-banner`，提示所有操作只在内存模拟、不写盘且不访问网络；真实模式使用本地工作区组件数据。全局成功/错误分别显示在 `apps-notice` / `apps-error`，锁定或工作区不可用时显示 `apps-gate`。
- 已安装组件（`components-list`）：每行 `component-row-{id}` 展示名称、组件 ID、当前版本、上一版本、安装时间与状态；可回滚时启用 `component-rollback-{id}`。`component-remove-{id}` 展开行内确认条，只有 `component-remove-confirm-{id}` 才调用事务删除，`component-remove-cancel-{id}` 取消；无组件时显示 `components-empty`。
- 包验证与安装：`component-package-path` 输入绝对路径；`component-validate` 只读校验（不创建目录、锁或审计），`component-install` 先验证后安装。`component-allow-untrusted` 明确提示仅对缺少 `signature.json` 的开发包生效，已有签名仍严格校验签名、有效期与吊销；`component-force` 明确提示只放宽同版本/降级版本策略，绝不绕过签名与哈希。结果面板 `component-report` 展示 manifest（名称/ID/版本/最低应用版本/入口/描述）、文件列表与哈希摘要、文件数、包大小/解压大小、签名要求/结果/密钥与时间窗；包级错误显示 `component-report-error`（同时写入 `apps-error`）。忙碌时按钮禁用且回调拒绝重复操作。
- 离线更新检查：`components-index-path` 指向本机索引（默认工作区 `components/index.json`，也支持其他绝对路径的数组或 `{schema_version, components|manifests}` 文件）；`components-check-updates` 只读比较，不访问网络、不安装。`components-update-list` / `components-update-row-{index}` 展示 `update_available`、`up_to_date`、`unknown_component`、`downgrade_rejected` 及已安装/候选版本；空态 `components-update-empty`，错误 `components-update-error`。
- 信任注册表：`component-trust-list` / `component-trust-row-{key_id}` 展示 key ID、公钥编码、备注、有效/已吊销状态、吊销时间与原因，并说明密钥本身无独立过期、签名时间窗由 `issued_at` / `expires_at` 约束；公钥仅掩码展示。`component-trust-id`、`component-trust-public-key`、`component-trust-encoding`、`component-trust-remark` 配合 `component-trust-add` 添加公钥，只接受 Ed25519 公钥并拒绝 PRIVATE KEY 文本；`component-trust-revoke-reason` 与 `component-trust-revoke-{key_id}` 吊销，`component-trust-remove-{key_id}` 移除条目及吊销墓碑。`components-trust-json` 配合 `component-trust-import` / `component-trust-export` 完成导入导出；导出仅含公钥与吊销元数据并复制到剪贴板。信任反馈显示在 `component-trust-error` / `component-trust-notice`。
- 审计：`component-audit-list` / `component-audit-row-{index}` 按列显示 UTC 时间、操作、组件或 `key:{id}` 目标、版本、结果与错误码，不显示参数、公钥、路径或原始错误全文；空态 `component-audit-empty`。`component-audit-clear` 需 `component-audit-clear-confirm` 二次确认，`component-audit-clear-cancel` 取消。`component-audit-export-path` + `component-audit-export` 仅导出白名单脱敏 JSON：绝对路径、拒绝控制字符与 `.`/`..`、父目录必须存在、目标已存在时拒绝覆盖，新建文件权限为 `0600`（Unix）；`component-audit-copy` 直接把同一脱敏 JSON 写入剪贴板。错误显示在 `component-audit-error`。预览模式即使输入有效路径也只模拟并保留 `apps-preview-banner`，绝不创建或覆盖文件。
- 预览示例包含 3 个组件（其中 2 个可回滚）、2 个信任 key（1 个已吊销）、更新检查的四种状态与脱敏审计；验证、安装、回滚、确认移除、恢复清理、信任增删改、导入导出和审计清空均在内存完成。`ORBITDESK_PREVIEW_SECTION=apps` 可直接打开该页。

### 命令面板

- 打开方式：顶栏「命令」按钮，或快捷键 macOS `⌘K`、Windows/Linux `Ctrl+K`（终端输入焦点下改用 `Ctrl+Shift+P`，避免与 readline `Ctrl+K` 冲突）；面板打开时再次按快捷键切换关闭。
- 浮层（`command-palette`）：560px 居中的搜索输入（`palette-input`）与结果列表（`palette-command-{id}`），空结果显示「没有匹配的命令」；输入变化实时过滤并重置选中项。
- 命令范围：可见应用导航（按注册表顺序，机群/终端/文件/笔记/系统/AI/快捷指令/回收站/云同步与备份/远程桌面/应用中心）、按名称或地址切换节点、新建/编辑/删除当前节点、为在线节点打开终端、打开本地终端、配置本地终端、打开服务器内网、探测主机密钥、刷新工作区/文件目录/系统信息、打开应用启动台/通知中心/应用与 Dock/快捷键帮助，以及已解锁工作区的「导出加密备份」「恢复加密备份」「管理本地端口转发」「管理 SOCKS / HTTP 代理」。

### 加密备份对话框

- 命令面板的「导出加密备份」/「恢复加密备份」打开 `backup-dialog`；导出选择保存位置，恢复选择已有备份文件。路径可通过 `backup-path` 手输或 `backup-pick-path` 调用系统路径选择器。
- `backup-password` 为 8–128 字符的独立备份口令；导出还需 `backup-confirm` 二次确认。提交显示 `backup-status`，失败显示 `backup-error` 且保留输入以修正。
- 恢复成功后关闭终端与工作台缓存并重新读取工作区；恢复前快照路径显示在备份对话框中。若备份中的工作区受密码保护，则切回锁屏并要求原工作区密码。
- 云同步页的托管备份复用相同交互，使用 `managed-backup-dialog`、`managed-backup-password`、`managed-backup-confirm`、`managed-backup-submit` 与 `managed-backup-status`；恢复前显示 `managed-backup-selected-name`，预览模式显示 `managed-backup-preview`。恢复成功后保留当前页面并刷新目标与备份目录。

### 端口转发对话框

- 终端工具条 `open-port-forwards` 或命令面板打开 `forward-dialog`。对话框按当前选中节点展示活动转发，`forward-list` 同时列出本地转发（`127.0.0.1:本地端口 → 远端主机:远端端口`）与远程转发（`远端 127.0.0.1:监听端口 → 本机回环目标`）及所属节点，并通过统一的 `forward-stop-{id}` 显式停止并释放监听与 SSH 连接。
- 新建表单通过 `forward-mode-local` / `forward-mode-remote` 切换模式，包含 `forward-local-port`、`forward-remote-host`、`forward-remote-port` 与 `forward-submit`：本地模式下端口为本机监听端口（0 自动分配）、目标为远端主机/端口；远程模式下端口为远端回环监听端口（0 自动分配）、目标必须为本机回环地址（`127.0.0.1`/`localhost`/`::1`）与端口。仅当前节点在线时可启动，远端端口限定 1–65535；远程转发的远端监听地址固定为 `127.0.0.1`，运行时再次校验回环目标并对每跳认证/主机密钥/keepalive 使用既有 SSH 解析。`forward-status` 展示启动/停止结果，`forward-error` 展示校验或 SSH 错误；保存规则记录模式并兼容旧版本的无模式记录，读取失败不再静默忽略。
- 传输层只绑定回环地址，最大 64 个并发连接、20 秒连接超时；停止转发、锁定或恢复工作区会关闭监听与对应 SSH 连接。
- 键盘：↑↓（或 Ctrl+P/Ctrl+N）循环选择、Enter 执行、Esc 关闭并把焦点恢复到打开前的控件；点击结果同样执行并关闭。
- 预览：`ORBITDESK_PREVIEW_PALETTE=1` 在启动时直接展开命令面板。

### 快捷指令（Snippets）

- 侧栏 `快捷指令`（`nav-snippets`）与命令面板「前往 · 快捷指令」进入；48px 页头显示标题、条目数与当前节点，右侧为 44px 图标栏。
- 页头 `snippet-search-input` 按名称或命令过滤，计数显示为 `匹配/总数 条`，无匹配时显示空态。
- 表单卡：名称（`snippet-name-input`，可选）、命令（`snippet-command-input`）与主按钮 `snippet-save`（编辑时显示 `snippet-cancel`）；空命令会被拒绝并在表单内显示红色错误。
- 列表卡：图标、名称与等宽命令预览，右侧为 `snippet-run-{id}`「发送到终端」近白主按钮、`snippet-copy-{id}` 复制、`snippet-edit-{id}` 编辑与 `snippet-delete-{id}` 删除。
- 安全：`snippet-fill-{id}`「仅填充」只写入不回车；高风险命令（rm -rf / reboot / dd / mkfs 等）标记「高风险」，点击 `snippet-run-{id}` 后展开行内确认条（`snippet-run-confirm-{id}` / `snippet-run-cancel-{id}`）；删除需 `snippet-delete-confirm-{id}` 确认；连接前发送按顺序进入 `pending_commands` 队列。
- 「发送到终端」：当前节点已有 SSH 会话时直接写入命令并回车；会话未就绪时排入 `pending_command`，连接成功后自动发送；否则为选中在线节点新建终端会话并排队。预览模式或节点离线时复制命令到剪贴板并提示。
- 快捷指令保存到工作区设置 `ui.snippets`（JSON 数组：`id` / `name` / `command`）；无数据目录的预览模式内置 3 条示例指令。

### 会话日志（Session Logs）

- 侧栏 `会话日志`（`nav-logs`）与命令面板「前往 · 会话日志」进入；48px 页头显示标题、会话数与当前节点，右侧为 44px 图标栏。
- 两栏布局：左侧 248px 会话列表（状态点、节点名、endpoint、字符数，`session-log-tab-{id}` 切换，选中态 `surface_hover`）；右侧为日志查看区（40px 头部显示节点与 endpoint，`session-log-copy` 复制日志、`session-log-export` 通过系统保存对话框导出为本地 `.log` 文件（默认名 `orbitdesk-{node}-session.log`），`session-log-clear` 清空当前日志；复制/导出结果显示在头部状态文本）。
- 细节：头部 `session-log-filter` 按关键词过滤日志行；清空需 `session-log-clear-confirm` 二次确认；空日志禁用复制；字符数使用缓存的 `output_log_chars`；预览时计数显示「演示会话」。
- 输出捕获：每个终端标签在收到 SSH 输出时追加清理后的纯文本（`output_log`），去除 CSI/OSC 转义、应用回车覆盖与退格，仅保留最近 200 KB（`MAX_SESSION_LOG_BYTES`，超出时在日志前提示已略去较早输出）。
- 无活动会话时显示空态与 `logs-open-terminal` 按钮；预览模式使用演示终端的快照文本展示日志布局，并标注「预览」。
- 日志按会话保存在内存中，关闭标签后释放；不写入磁盘。

### 笔记（Notes）

- 侧栏 `笔记`（`nav-notes`）与命令面板「前往 · 笔记」进入；页面根节点 `notes-view`，左侧为 268px 笔记库侧栏，右侧为 Markdown 编辑/预览区。
- 侧栏包含搜索框 `note-search`、`note-folder-all`、`note-folder-unfiled` 与按父子缩进的文件夹行 `note-folder-{id}`；无文件夹时显示 `note-folder-empty`，可新建文件夹（`note-folder-input` / `note-folder-add`），并切换仅收藏与最近/更新/标题/收藏/创建排序。
- 文件夹行提供 `note-folder-rename-{id}` 与 `note-folder-delete-{id}`；重命名面板使用 `note-folder-rename-input` / `note-folder-rename-save` / `note-folder-rename-cancel`，冲突与空名称在页内报错。删除先进入 `note-folder-delete-panel`，确认按钮为 `note-folder-delete-confirm` / `note-folder-delete-cancel`；确认后在单个事务内递归删除子文件夹，并把其中笔记移至未归档，不删除笔记正文。
- 标签与绑定筛选：`note-tag-filters` 下为 `note-tag-filter-all` 与 `note-tag-filter-{token}`，`note-host-filters` 下为 `note-host-filter-all`、`note-host-filter-unbound` 与 `note-host-filter-{token}`；`note-filter-clear` 清除筛选。选中笔记时 `note-binding-summary` 提供 `note-binding-folder`、`note-binding-host`、`note-binding-tag-{token}` 与 `note-binding-path` 快速筛选/查看绑定。
- 笔记行 `note-row-{id}` 展示标题、摘要、`note-favorite-{id}` 星标与 `note-pin-{id}` 置顶操作；点击行加载草稿并记录最近浏览。侧栏 `note-draft-list` 列出跨切换保留的新建未保存草稿，行锚点为 `note-draft-{token}`。
- 编辑区提供 `note-title-input`、`note-body-input`（Markdown 多行编辑）、`note-tags-input`、`note-host-input` 和 `note-path-input`；`note-new` 新建、`note-save` 保存、`note-preview-toggle` 在编辑与 `note-md-preview` 原生排版预览之间切换，`note-draft-status` 显示已同步、有未保存更改、草稿已加密保存或已恢复草稿。
- 草稿自动保存采用 900ms 防抖，切换笔记、新建或离开/重新进入笔记页前立即落盘；草稿仅在解锁会话中使用工作区数据密钥加密后写入数据目录 `note-drafts/`（目录 0700、文件 0600），不保存明文。切换回笔记或重开应用时恢复草稿，保存笔记或删除笔记后清除对应草稿。
- 导入/导出面板由 `note-transfer-toggle` 展开为 `note-transfer-panel`：`note-transfer-path` 输入完整本机路径，`note-export-scope-current` / `note-export-scope-all` 选择当前或全部，`note-export-markdown`、`note-export-json`、`note-import-markdown` 执行对应操作。导出包含标题、正文、标签、文件夹与主机/本地路径绑定，明确不包含密码、密钥、令牌或其他凭据；支持单篇或全部 Markdown 与 JSON，导出上限 32 MiB。导入仅接受 3 MiB 内的 UTF-8 Markdown，支持 OrbitDesk 导出元数据或普通 Markdown（标题由首个标题/首行推导，也可使用当前文件夹作为回退）。
- 本机导入/导出路径必须为绝对路径且拒绝 `..`、符号链接、非普通文件、OrbitDesk 数据目录写入及任意覆盖；目标已存在时明确报错。所有文件读写、UTF-8 校验、大小限制与权限收紧均由 runtime 执行。
- 原生排版预览支持 1–6 级标题、无序/有序/任务/嵌套列表、引用、分隔线、带语言标签的围栏代码块、行内代码、粗体、斜体、删除线与链接。链接仅允许 `http://` / `https://`，校验失败的内容显示「已拦截不安全链接」且不可点击，不执行脚本、不内嵌 WebView。
- `note-delete` 将笔记移入回收站元数据，笔记正文仍加密保存在原笔记行，回收站还原后重新出现在笔记库。

### 回收站（Trash）

- 侧栏 `回收站`（`nav-trash`）与命令面板「前往 · 回收站」进入；页面根节点 `trash-view`，页头显示条目数、总容量与到期数量。
- 筛选：`trash-search`、类型按钮 `trash-kind-{all|file|directory|note}`、来源 `trash-source-{all|local|remote}`、删除时间 `trash-date-{all|24h|7d|30d|older}`；冲突策略按钮 `trash-conflict-toggle` 在保守失败与自动重命名之间切换。
- 列表行 `trash-entry-{id}` 带选择框 `trash-select-{id}`，展示类型、原路径、来源节点、标签、大小与删除时间；`trash-select-all` 全选当前可见条目，`trash-restore` 批量还原，`trash-delete` 进入 `trash-delete-confirm` / `trash-delete-cancel` 二次确认后永久删除。
- 本机文件/目录条目会同步移动与清理数据目录下 `trash/objects/{id}` payload；还原时校验根目录、符号链接与 `..` 穿越，冲突时按策略失败或生成 `name (restored).ext`。远端与笔记条目执行元数据流程；笔记永久删除时同步移除笔记行。
- 本机路径入口：`trash-local-path` 与 `trash-local-add` 调用 runtime 安全移动逻辑；预览模式仅创建模拟元数据，不触碰真实文件。
- 保留策略：`trash-retention-input`（1–3650 天）、`trash-max-gb-input`（留空不限）、`trash-max-entries-input`（留空不限）、`trash-auto-toggle` 与 `trash-policy-save`；`trash-cleanup` 清理到期条目，`trash-enforce` 同时按到期时间、容量和条数上限执行淘汰。预览模式提供可交互的本机文件、远端元数据与可恢复笔记示例。

### 云同步与备份（Sync & Managed Backups）

- 侧栏 `云同步与备份`（`nav-sync`）、命令面板「前往 · 云同步与备份」或 `ORBITDESK_PREVIEW_SECTION=sync` 进入；页面根节点 `sync-view`，采用左右双栏：左侧 `sync-target-list` 管理云同步目标，右侧 `managed-backup-list` 管理托管加密备份，两个列表独立滚动。
- 页头显示目标总数/启用数、托管备份数量与总占用；`sync-refresh` 重新读取运行时配置与目录。预览模式显示 `sync-preview-banner`，示例目标覆盖 WebDAV、GitHub Gist、S3 兼容、Gitea、GitLab、Gitee 与 CNB，所有测试、同步、备份、恢复与删除仅操作内存示例；真实模式显示本地加密存储徽章，读取、权限与远端错误统一经 `sync-error` 展示错误码与原因。
- 同步目标卡片 `sync-target-{id}` 展示服务类型（WebDAV / GitHub Gist / Gitea / GitLab / Gitee / CNB / S3 兼容）、模式、启用状态、远端摘要、同步范围、连接状态 `sync-target-status-{id}`、上次同步时间/结果、自动同步计划 `sync-target-schedule-{id}` 与冲突数；有冲突时 `sync-conflicts-{id}` 可展开脱敏摘要列表 `sync-conflict-list-{id}`，每行 `sync-conflict-row-{id}-{index}` 仅展示 collection、记录 ID、胜出方向与保留/丢弃/记录时间，不包含同步载荷或凭据。操作包含 `sync-target-test-{id}` 测试连接、`sync-target-run-{id}` 立即同步、`sync-target-toggle-{id}` 暂停/启用、`sync-target-edit-{id}` 编辑与 `sync-target-delete-{id}` 二次确认删除。
- 新建/编辑弹层 `sync-target-dialog`：`sync-target-name`、`sync-target-enabled`、`sync-interval-minutes`、服务切换 `sync-provider-webdav` / `sync-provider-github-gist` / `sync-provider-gitea` / `sync-provider-gitlab` / `sync-provider-gitee` / `sync-provider-cnb` / `sync-provider-s3`、模式切换 `sync-mode-bidirectional` / `sync-mode-pull-only` / `sync-mode-push-only`、`sync-passphrase` 与 `sync-passphrase-confirm`。自动同步周期留空或填 `0` 表示仅手动触发，否则仅接受 `5–10080` 分钟；WebDAV 字段为 `sync-provider-endpoint` / `username` / `password` / `timeout` / `insecure`；Gist 字段为 `sync-gist-token` / `gist-id` / `gist-filename` / `gist-api-base`；Gitea 字段为 `sync-gitea-endpoint` / `sync-gitea-token` / `sync-gitea-owner` / `sync-gitea-repo` / `sync-gitea-file` / `sync-gitea-branch`；GitLab 字段为 `sync-gitlab-endpoint` / `sync-gitlab-token` / `sync-gitlab-project` / `sync-gitlab-file` / `sync-gitlab-branch`；Gitee 字段为 `sync-gitee-endpoint` / `sync-gitee-token` / `sync-gitee-owner` / `sync-gitee-repo` / `sync-gitee-file` / `sync-gitee-branch`；CNB 字段为 `sync-cnb-endpoint` / `sync-cnb-token` / `sync-cnb-project` / `sync-cnb-file` / `sync-cnb-branch`；这些 Provider 共用 `sync-provider-timeout` 与 `sync-provider-insecure`；S3 字段为 `sync-s3-endpoint` / `region` / `bucket` / `key` / `access-key` / `secret-key` / `path-style`。
- 自建 Git Provider 分支默认 `main`，保存前校验 Git 引用名与仓库内相对路径；Endpoint 默认仅允许 HTTPS，明文 HTTP 需显式开启 `sync-provider-insecure`。Gitea 使用 API v1，GitLab 使用 API v4 并支持 `group/subgroup/project` 或项目 ID，Gitee 使用 API v5 contents 端点；文件路径、项目路径与分支在请求中分别编码。CNB 通过 OpenAPI 读取文件并校验分支，写入按官方 Git 地址使用 HTTPS Smart HTTP；`CNB Endpoint` 可填 `https://cnb.cool` 或 `https://api.cnb.cool`，云域名会自动派生 API 与 Git 地址，写入依赖系统 `git` 且不把令牌放入 URL、命令行参数或持久化仓库配置。CNB 写入禁用交互提示、Git 钩子、自动换行转换与 HTTP 重定向，并按快进/条件校验映射冲突。编辑时 Token 留空保留已保存值，Token 仅发送到配置的协议、主机与端口，跨主机 GET 重定向会移除鉴权头，写入与连接测试拒绝跨主机重定向，且禁止 HTTPS 降级；错误文本对 Token 脱敏。
- 范围复选框 `sync-scope-{machines|settings|snippets|notes|proxies|forwards|known-hosts|ai|workspace|credentials}` 默认勾选安全集合，`sync-scope-credentials` 默认关闭并在开启时显示高风险警告；`sync-scopes-safe-default` 恢复默认。编辑目标时口令与远端密钥留空即保留已保存值；表单错误固定经 `sync-target-error` 展示。
- 真实模式通过 runtime 保存 `sync.targetsEnc` 加密配置并执行远端同步；同步结果回写 `last_synced_at` / `last_result` / `last_conflicts` 与脱敏的 `last_conflict_details`。进入同步页后由后台调度器按目标周期计算下次运行时间，同一目标互斥执行；失败采用指数退避并限制连续重试次数，达到上限后回到正常周期，成功后清零失败计数。锁定、离开真实工作区或页面工作台销毁时取消调度与定时任务；状态、Debug 与错误文本均不包含口令或载荷。后台连接测试与手动/周期同步互斥并显示进度，失败时保留卡片状态与明确错误。
- 托管备份区显示真实备份目录（预览为内存示例）与 `managed-backup-policy`：`managed-backup-policy-count`（1–10000）、`managed-backup-policy-gib`（0.001–1024 GiB）、`managed-backup-policy-days`（1–3650）、`managed-backup-policy-save` 与 `managed-backup-prune`；策略始终保护最新一份备份。
- 每行 `managed-backup-row-{index}` 展示文件名、大小、UTC 时间与加密算法，并通过 `managed-backup-validation-{index}` 显示无口令校验状态：新备份校验外层 SHA-256 完整性哈希、加密 envelope/JSON、字段长度与大小上限，旧版无外层哈希的备份仍可识别并标注「结构有效」；失败原因经 `managed-backup-validation-reason-{index}` 展示且不导致列表崩溃。`managed-backup-verify-{index}` 可重新校验，`managed-backup-restore-{index}` 打开口令恢复弹层，`managed-backup-delete-{index}` 展开 `managed-backup-delete-confirm` / `managed-backup-delete-cancel` 确认条；`managed-backup-create` 打开口令确认弹层。创建、恢复、清理与删除均调用 runtime 托管备份 API，恢复前自动生成 `backup-recovery` 快照；缺失或损坏文件仍可安全删除并继续遵循保留策略。

### 远程桌面（Remote Desktop）

- 侧栏 `远程桌面`（`nav-remote-desktop`）、命令面板「前往 · 远程桌面」或 `ORBITDESK_PREVIEW_SECTION=remote-desktop` 进入；页面根节点 `remote-desktop-view`，左侧 `remote-desktop-target-list` 管理 VNC 目标，右侧为连接空闲态 `remote-desktop-idle`、空态 `remote-desktop-empty` 或活动会话 `remote-desktop-session`。`ORBITDESK_PREVIEW_REMOTE_DESKTOP=connect` 可在启动预览时直接打开首个示例目标。
- 目标卡片 `remote-desktop-target-{id}` 展示主机、端口、SSH 隧道/直连、只读与缩放徽标，以及活动阶段；操作包含 `remote-desktop-connect-{id}`、`remote-desktop-test-{id}`、`remote-desktop-edit-{id}`、`remote-desktop-delete-{id}` 与 `remote-desktop-delete-confirm-{id}` / `remote-desktop-delete-cancel-{id}`。预览模式与真实模式共用该结构，真实模式支持后台连接测试与错误状态回填。
- 新建/编辑弹层 `remote-desktop-dialog`：`remote-desktop-name`、`remote-desktop-host`、`remote-desktop-port`、`remote-desktop-password`、`remote-desktop-ssh-node`、节点快捷按钮 `remote-desktop-node-direct` / `remote-desktop-node-{id}`、`remote-desktop-scale-input`、`remote-desktop-fit-preference`、`remote-desktop-readonly-preference`、编辑口令时的 `remote-desktop-clear-password`。编辑留空口令保留旧值；口令与完整目标配置由工作区 `SecretCodec` 加密保存到 `remoteDesktop.targetsEnc`，目标列表、Debug 与错误文本均不显示口令。
- SSH 隧道为可选字段：选择已有 SSH 节点后，runtime 复用节点在线门控、ProxyJump 链解析、固定主机密钥与认证配置，再经 `direct-tcpip` 打开 VNC；离线、缺失、未固定或认证失败会返回明确错误。留空则直接连接 VNC 主机。
- 会话工具栏：`remote-desktop-fit`（适应窗口/实际缩放）、`remote-desktop-zoom-out` / `remote-desktop-zoom-in`（25%–400%，步进 10%）、`remote-desktop-readonly`（只读/可输入）、`remote-desktop-fullscreen`（原生窗口全屏）、`remote-desktop-refresh`（请求完整帧）、`remote-desktop-send-clipboard`、`remote-desktop-copy-remote`、`remote-desktop-disconnect`、`remote-desktop-reconnect` 与 `remote-desktop-close`。只读偏好实时持久化，runtime 也会拒绝只读会话的指针、键盘与剪贴板发送。
- 帧显示：runtime 通过 `VncDesktopSnapshot` 事件与 `remote_desktop_snapshot_blocking` 暴露 RGBA 帧缓冲；UI 将帧编码为 PNG（超过 1280 边时等比降采样），以 `Image::from_bytes(Png)` / GPUI `img` 按比例显示。`remote-desktop-surface` 包装画布并保存实际边界，`remote-desktop-frame` 展示帧，未连接或失败时显示 `remote-desktop-overlay`。状态栏展示更新次数、完整/增量请求数、矩形数、重连次数、分辨率、指针/键盘/滚轮计数与只读拦截次数。
- 输入映射：点击 `remote-desktop-surface` 获取焦点；鼠标左/中/右键映射 RFB button mask，移动持续发送指针位置，滚轮映射上/下按键；键盘同时发送按键与修饰键转换（Shift/Ctrl/Alt/Meta），并使用 `keysym_for_key` / `keysym_for_char` 处理导航键、功能键、ASCII 与 Unicode keysym。
- 剪贴板：远端 RFB `ServerCutText` 按 ISO-8859-1 解码后自动写入本机剪贴板并显示接收次数，`remote-desktop-copy-remote` 可再次复制；`remote-desktop-send-clipboard` 通过 RFB `ClientCutText` 整体发送本机 ISO-8859-1 文本（最多 4096 字符/字节），超出上限或含不可映射 Unicode 字符时明确拒绝而不截断，只读会话阻止发送；当前不协商 UTF-8 或 Extended Clipboard，不把剪贴板内容写入日志、错误或提示。
- 生命周期：切换其他页面、关闭会话、锁定工作区、恢复备份或应用退出时会释放对应 VncDesktopManager 会话与 SSH 隧道；`remote-desktop-disconnect` 保留会话供 `remote-desktop-reconnect` 使用，`remote-desktop-close` 才从 runtime 注册表移除并取消后台任务。

### 已知主机（Known Hosts）

- 侧栏 `已知主机`（`nav-known-hosts`）与命令面板「前往 · 已知主机」进入；48px 页头显示标题、`已固定/总数` 统计与当前节点，右侧为 44px 图标栏。
- 每台主机一行卡片（`known-hosts-scroll`）：信任盾牌图标（已固定为绿色 `ShieldCheck`，未固定为琥珀 `ShieldAlert`）、名称 + 状态点/文案 + 「已固定 / 未固定」徽标、`user@host:port`、算法与确认时间（`MM-DD HH:MM` UTC）；已固定时右侧显示截断的等宽指纹。
- 行尾操作：`known-host-probe-{id}` 选中该节点并发起主机密钥探测（结果通过页内浮出的 `trust-host-key` / `cancel-host-key` 确认卡完成固定）；`known-host-reset-{id}` 展开警告条，`known-host-reset-confirm-{id}` 调用 `reset_host_key_blocking` 清除指纹并刷新模型，`known-host-reset-cancel-{id}` 取消；预览模式确认重置时提示无法写入。
- 数据来自主机模型的 `host_key`：`fingerprint`、`algorithm`、`verified_at`。

### 设置对话框

- 入口：侧栏底部 `open-settings`、折叠图标栏的设置图标、命令面板「打开设置」；窗口 `settings-dialog` 为 640px 居中弹层，底部「完成」（`settings-done`）或右上角关闭（`settings-close`）。
- 界面：`settings-host-view-list` / `settings-host-view-grid` 切换主机列表/网格视图（侧栏折叠在侧栏/顶栏直接操作，不放在设置里）。
- 终端与监控：`settings-font-dec` / `settings-font-inc` 调整终端字号（9–20px）；`settings-auto-refresh` 切换系统监控自动刷新；`settings-download-age`（天）、`settings-download-mib`（MiB）与 `settings-download-save` 保存下载缓存保留策略，校验失败显示 `settings-download-error`，成功或预览说明显示 `settings-download-notice`；全部即时生效并复用已有持久化键（`ui.sidebarCollapsed`、`ui.terminalFontSize`、`autoRefresh`、`downloads.retention.v1`）。
- MCP 服务：`mcp-enabled` 控制默认关闭的本地 MCP 服务；`mcp-access-observe` / `mcp-access-ask` / `mcp-access-all` 选择访问级别（Observe 只读、Ask 逐次确认、All 自动执行授权工具，后两者保存前出现 `mcp-save-confirm` / `mcp-save-cancel` 确认条）；`mcp-port-input` 配置 1–65535 的回环监听端口（0 自动分配），服务始终只绑定 `127.0.0.1`。`mcp-token-toggle` / `mcp-token-copy` / `mcp-token-rotate` 管理 Bearer Token，轮换前出现 `mcp-token-rotate-confirm` / `mcp-token-rotate-cancel`；`mcp-host-{id}` 勾选授权主机，凭据永不开放给 MCP。`mcp-save` 保存加密配置，`mcp-start` / `mcp-stop` 启停 HTTP 服务，`mcp-notice` / `mcp-error` 显示结果，`mcp-audit-list` 展示脱敏审计与活动任务/转发/代理计数。
- MCP stdio：`orbit-desktop --mcp-stdio [--data-dir <工作区目录>]` 以 NDJSON stdio 方式运行同一套工具与权限策略，不监听端口且不输出访问 Token；要求工作区配置已启用 MCP 且不与运行中的 HTTP 服务同时使用。`--help` 输出用法，非法参数以退出码 2 结束。
- 工作区信息卡：工作区名称、数据目录（或预览说明）与主机/在线数量；页脚说明偏好只保存在本地工作区。

### 模块页（AI）

- 顶部工作台工具条：Provider/模型选择（`ai-current-provider`、`ai-configure-providers`、`ai-test-provider`）、Ask/Agent 切换（`ai-mode-ask` / `ai-mode-agent`）、节点与终端上下文开关（`ai-context-toggle`）；下方 `ai-tab-strip` 在原页面内切换对话（`ai-tab-chat`）、知识库（`ai-tab-knowledge`）与工具/审计（`ai-tab-tools`）。
- 对话页：会话侧栏支持搜索、新建、重命名、删除与 JSON/Markdown 导出；消息区流式显示回答、工具审批卡与知识库引用 chips（`ai-source-{K}`）。Agent 模式会把已保存的自定义工具转为模型函数定义；自定义工具审批卡（`ai-tool-card-{call_id}`）展示冻结的命令预览（`ai-tool-command-preview-{call_id}`）与当前目标节点，要求每次单独批准，不提供本会话自动放行。批准后在后台连接已固定主机密钥的 SSH 节点执行（`ai-custom-tool-execution`、`ai-executing-tool-command`、`ai-tool-cancel-execution`），结果受超时、输出上限与取消约束，发送模型前脱敏并标注为不可信远端数据；无效参数或未保存模板在审批时直接失败，绝不执行。发送区 `ai-kb-use-toggle` 控制是否检索知识库；引用以 `[K1]` 等标记写入系统上下文并随助手消息持久化。预览模式只模拟审批与结果回传，不访问网络。
- 知识库页（`ai-kb-view`）：通过安全绝对路径（`ai-kb-import-path-input` / `ai-kb-import-path`）或粘贴文本（`ai-kb-paste-name`、`ai-kb-paste-text`、`ai-kb-import-paste`）导入 txt / Markdown / HTML，单文档上限 2 MiB、总量 16 MiB；HTML 在导入时移除 script/style/iframe 等危险标签。文档列表（`ai-kb-doc-row-{id}`）可删除，顶部可重建索引与清空；检索框（`ai-kb-search-input` / `ai-kb-search`）展示 `ai-kb-result-{index}` 的来源、标题、分数与 `[K1]` 引用预览，空态为 `ai-kb-empty` / `ai-kb-no-results`。
- 自定义工具页（`ai-custom-tools-view`）：列表展示风险等级、强制审批标记与 POSIX 命令模板；`ai-custom-tool-new` / `ai-custom-tool-edit-{id}` / `ai-custom-tool-delete-{id}` 管理模板。表单编辑 ID、名称、说明、基础 JSON Schema（`ai-custom-tool-schema`）、命令模板（`ai-custom-tool-template`）、超时、输出上限与风险，保存前由原生模型校验未知占位符、缺参数、危险字符、类型与边界；预览模式同样只在进程内操作。`ai-custom-tool-json` 配合导入/导出按钮完成版本化 JSON 往返，导出同时写入剪贴板。
- 审计区（`ai-audit-list`）：列出工具批准、拒绝、自动批准、执行成功/失败与反馈回合元数据（`ai-audit-row-{index}`），不保存参数值、命令或输出全文；`ai-audit-export-json` / `ai-audit-export-csv` / `ai-audit-export-markdown` 生成脱敏导出到 `ai-audit-export-output` 并复制到剪贴板。预览模式标注在顶栏与各管理页，不读写磁盘、网络或工作区加密设置；真实工作区通过版本化设置键加密持久化知识库、模板与审计。

### 节点编辑器 / 删除确认

- `new-node` 与选中操作条编辑图标（`edit-node`）打开 640px 原生表单弹层：名称、分组、主机地址、端口、用户名、主机协议（`node-protocol-ssh` / `node-protocol-ftp` / `node-protocol-ftps` / `node-protocol-telnet`）、认证方式、对应凭据字段、SSH 的 ProxyJump/保活、备注。协议切换仅在端口为空或仍为旧协议默认端口（SSH 22 / FTP 21 / FTPS 21 / Telnet 23）时更新端口，并清空非 SSH 的 ProxyJump；协议说明区 `node-form-protocol-hint` 标明能力与安全边界。
- SSH 提供密码登录 / 私钥认证 / SSH Agent / Keyboard-interactive / MFA；FTP/FTPS 仅提供密码认证（FTPS 为显式 AUTH TLS），Telnet 仅保留可选密码说明并允许留空凭据。密码与 MFA 回退密码复用 `node-form-password`；私钥支持粘贴 OpenSSH/PEM/PuTTY `.ppk` 内容或指定本机路径（RSA/ECDSA/Ed25519，含口令保护）。
- SSH Agent 不要求密码或私钥，提示使用本机 Agent 已加载身份（包括经 Agent 暴露的 FIDO/安全密钥），并保留 `node-form-identities-only` 开关；Keyboard-interactive 的密码字段表示可选的首选/回退密码，`node-form-totp-secret` 接收 Base32 TOTP 密钥（30 秒/6 位），只保存密钥而不保存生成后的动态码。后台连接仅在所有提示均为严格匹配的无回显密码/TOTP 提示时原子自动回答；终端密码或混合提示保持逐轮 `terminal-auth-prompt`，仅纯 TOTP 提示自动回答。未知、有回显或 HOTP 提示不会被 TOTP 代填；终端提示支持多字段、隐藏/明文响应、取消与超时，响应不会进入会话日志、凭据库或输出回看。
- 提交前校验；同一种认证方式下编辑并留空凭据字段保留原金库凭据，`node-form-clear-totp` 可显式标记清除已存 TOTP 密钥（填写新密钥可替换），切换认证方式不会沿用旧类型凭据（Agent 无需凭据，MFA 空白表示仅交互式提示）；保存通过 `create_node_blocking` / `update_node_blocking` 写入 SQLite；目标变更提示重新确认主机密钥。编辑真实节点时显示 `node-reset-host-key`，点击后展开警告条与 `node-reset-host-key-confirm` / `node-reset-host-key-cancel`，确认后才清除 known_hosts 与节点信任状态。
- 删除通过选中操作条垃圾桶图标（`delete-node`）进入二次确认弹层；确认后调用 `delete_node_blocking`。
- 预览工作区可打开表单并校验，但不写 SQLite，并显示琥珀色提示条。
- 非 SSH 主机不启用 `node-reset-host-key`；系统中心与远程桌面页分别显示 `system-protocol-gate`、`remote-desktop-protocol-gate`，不发送 SSH 请求。命令面板仅按协议列出可用终端、文件、内网与主机密钥命令。

### 锁定页 / 启动错误页

- 全屏品牌场景（含 40px 可拖拽标题栏）：品牌标、居中卡片、数据目录等宽路径；错误使用红色语义色与独立错误框，不覆盖旧数据。

## 7. 交互与测试锚点

- 自定义交互元素通过 `TestSupportExt::test_support()` 注册到 GPUI 测试观察器；内置 `Button`、`Input`、`Label` 自带注册。
- 核心测试 ID：`node-{id}`、`node-protocol-badge-{id}`、`protocol-gate-hint`、`nav-{section}`、`open-terminal`、`open-files`、`open-intranet`、`toggle-status`、`back-to-fleet`、`probe-host-key`、`workspace-password`、`unlock-workspace`、`unlock-error`、`refresh-workspace` / `reset-demo`。
- 侧栏：`toggle-sidebar`、`collapse-sidebar`、`expand-sidebar`、`sidebar-forwards`、`sidebar-backup`、`open-settings`、`sidebar-refresh`、`rail-snippets`、`rail-logs`、`rail-known-hosts`、`rail-settings`。
- 主机页：`node-search`、`quick-connect`、`new-node`、`filter-all`、`filter-group-{n}`、`edit-node`、`delete-node`。
- 主机视图与快捷指令：`host-view-list`、`host-view-grid`、`snippets-scroll`、`snippet-search-input`、`snippet-name-input`、`snippet-command-input`、`snippet-save`、`snippet-cancel`、`snippet-run-{id}`、`snippet-fill-{id}`、`snippet-run-confirm-{id}`、`snippet-run-cancel-{id}`、`snippet-copy-{id}`、`snippet-edit-{id}`、`snippet-delete-{id}`、`snippet-delete-confirm-{id}`、`snippet-delete-cancel-{id}`。
- 会话日志：`nav-logs`、`session-log-tabs`、`session-log-tab-{id}`、`session-log-scroll`、`session-log-filter`、`session-log-copy`、`session-log-export`、`session-log-clear`、`session-log-clear-confirm`、`session-log-clear-cancel`、`logs-open-terminal`。
- 笔记：`nav-notes`、`notes-view`、`notes-list`、`note-search`、`note-folder-all`、`note-folder-unfiled`、`note-folder-empty`、`note-folder-{id}`、`note-folder-input`、`note-folder-add`、`note-folder-rename-{id}`、`note-folder-rename-panel`、`note-folder-rename-input`、`note-folder-rename-save`、`note-folder-rename-cancel`、`note-folder-delete-{id}`、`note-folder-delete-panel`、`note-folder-delete-confirm`、`note-folder-delete-cancel`、`note-tag-filters`、`note-tag-filter-all`、`note-tag-filter-{token}`、`note-host-filters`、`note-host-filter-all`、`note-host-filter-unbound`、`note-host-filter-{token}`、`note-filter-clear`、`note-binding-summary`、`note-binding-folder`、`note-binding-host`、`note-binding-tag-{token}`、`note-binding-path`、`note-draft-list`、`note-draft-{token}`、`note-draft-status`、`note-new`、`note-row-{id}`、`note-row-draft-{id}`、`note-favorite-{id}`、`note-pin-{id}`、`note-title-input`、`note-body-input`、`note-tags-input`、`note-host-input`、`note-path-input`、`note-save`、`note-delete`、`note-preview-toggle`、`note-md-preview`、`note-md-link-{n}`、`note-md-link-blocked-{n}`、`note-transfer-toggle`、`note-transfer-panel`、`note-transfer-path`、`note-export-scope-current`、`note-export-scope-all`、`note-export-markdown`、`note-export-json`、`note-import-markdown`。
- 回收站：`nav-trash`、`trash-view`、`trash-search`、`trash-local-path`、`trash-local-add`、`trash-kind-{all|file|directory|note}`、`trash-source-{all|local|remote}`、`trash-date-{all|24h|7d|30d|older}`、`trash-entry-{id}`、`trash-select-{id}`、`trash-select-all`、`trash-restore`、`trash-delete`、`trash-delete-confirm`、`trash-delete-cancel`、`trash-conflict-toggle`、`trash-cleanup`、`trash-enforce`、`trash-retention-input`、`trash-max-gb-input`、`trash-max-entries-input`、`trash-auto-toggle`、`trash-policy-save`。
- 已知主机：`nav-known-hosts`、`known-hosts-scroll`、`known-host-probe-{id}`、`known-host-reset-{id}`、`known-host-reset-confirm-{id}`、`known-host-reset-cancel-{id}`。
- 设置：`open-settings`、`settings-dialog`、`settings-close`、`settings-done`、`settings-host-view-list`、`settings-host-view-grid`、`settings-font-dec`、`settings-font-inc`、`settings-auto-refresh`、`settings-local-terminal`。
- MCP 设置：`mcp-enabled`、`mcp-access-observe`、`mcp-access-ask`、`mcp-access-all`、`mcp-port-input`、`mcp-token-toggle`、`mcp-token-copy`、`mcp-token-rotate`、`mcp-token-rotate-confirm`、`mcp-token-rotate-cancel`、`mcp-host-{id}`、`mcp-save`、`mcp-save-confirm`、`mcp-save-cancel`、`mcp-start`、`mcp-stop`、`mcp-notice`、`mcp-error`、`mcp-audit-list`。
- AI 工作台：`ai-workbench`、`ai-preview-notice`、`ai-tab-chat`、`ai-tab-knowledge`、`ai-tab-tools`、`ai-current-provider`、`ai-configure-providers`、`ai-test-provider`、`ai-mode-ask`、`ai-mode-agent`、`ai-context-toggle`、`ai-kb-use-toggle`、`ai-prompt-input`、`ai-send-message`、`ai-stop-generation`、`ai-source-{K}`、`ai-tool-card-{call_id}`、`ai-tool-command-preview-{call_id}`、`ai-tool-error-{call_id}`、`ai-tool-approve-{call_id}`、`ai-tool-deny-{call_id}`、`ai-custom-tool-execution`、`ai-executing-tool-command`、`ai-tool-cancel-execution`。知识库：`ai-kb-view`、`ai-kb-import-path-input`、`ai-kb-import-path`、`ai-kb-paste-name`、`ai-kb-paste-text`、`ai-kb-import-paste`、`ai-kb-search-input`、`ai-kb-search`、`ai-kb-result-{index}`、`ai-kb-doc-row-{id}`、`ai-kb-delete-{id}`、`ai-kb-rebuild`、`ai-kb-clear`、`ai-kb-empty`、`ai-kb-no-results`、`ai-kb-notice`、`ai-kb-error`。自定义工具：`ai-custom-tools-view`、`ai-custom-tool-new`、`ai-custom-tool-id`、`ai-custom-tool-name`、`ai-custom-tool-description`、`ai-custom-tool-schema`、`ai-custom-tool-template`、`ai-custom-tool-output-limit`、`ai-custom-tool-timeout`、`ai-custom-tool-risk-medium`、`ai-custom-tool-risk-high`、`ai-custom-tool-force-approval`、`ai-custom-tool-save`、`ai-custom-tool-cancel`、`ai-custom-tool-form-error`、`ai-custom-tool-row-{id}`、`ai-custom-tool-edit-{id}`、`ai-custom-tool-delete-{id}`、`ai-custom-tool-json`、`ai-custom-tool-import`、`ai-custom-tool-export`、`ai-custom-tool-empty`、`ai-custom-tool-notice`、`ai-custom-tool-error`。审计：`ai-audit-list`、`ai-audit-row-{index}`、`ai-audit-empty`、`ai-audit-clear`、`ai-audit-export-json`、`ai-audit-export-csv`、`ai-audit-export-markdown`、`ai-audit-export-output`。
- 终端：`terminal-tab-{node_id}`、`terminal-tab-close-{node_id}`、`new-terminal-tab`、`new-local-terminal`、`start-terminal-session`、`start-local-terminal`、`terminal-surface`、`close-terminal-session`、`reconnect-terminal`、`terminal-scroll-bottom`、`terminal-search-open`、`terminal-search-input`、`terminal-search-prev`、`terminal-search-next`、`terminal-search-close`、`terminal-cwd-chip`、`terminal-cwd-open`、`terminal-cwd-footer`、`terminal-command-drawer-toggle`、`terminal-command-drawer`、`terminal-command-block-{id}`、`terminal-command-copy-command-{id}`、`terminal-command-copy-output-{id}`、`terminal-command-rerun-latest`、`terminal-history-pause`、`terminal-history-paused-banner`、`terminal-history-paused-indicator`。
- 终端分屏与布局：`terminal-split-horizontal`、`terminal-split-vertical`、`terminal-split-close`、`terminal-pane-{tab_id}`、`terminal-detach-pane-{tab_id}`、`terminal-broadcast-toggle`、`terminal-tabbar-vertical`、`terminal-vertical-tabbar`、`terminal-tab-list`、`terminal-tabbar-collapse`、`terminal-tabbar-collapsed`、`terminal-tabbar-expand`、`terminal-tab-dot-{dom_key}`、`terminal-tab-move-left`、`terminal-tab-move-right`、`terminal-recording-toggle`；设置页配色与布局入口为 `settings-terminal-theme-*`、`settings-terminal-tabs-horizontal`、`settings-terminal-tabs-vertical`。
- 终端自定义配色与高亮：`settings-terminal-custom-open`、`settings-terminal-custom-overlay`、`settings-terminal-custom-dialog`、`settings-terminal-custom-color-{0..19}`、`settings-terminal-custom-preview`、`settings-terminal-custom-apply`、`settings-terminal-custom-reset`、`settings-terminal-custom-close`；`settings-terminal-keywords-open`、`settings-terminal-keywords-overlay`、`settings-terminal-keywords-dialog`、`settings-terminal-keyword-input`、`settings-terminal-keyword-color-{yellow|red|green|blue|purple|orange}`、`settings-terminal-keyword-apply`、`settings-terminal-keyword-reset`、`settings-terminal-keyword-close`、`terminal-keyword-highlight-{index}`、`terminal-keyword-highlight-replay-{index}`。
- 命令模糊建议：`terminal-command-suggestion-input`、`terminal-command-suggestions`、`terminal-command-suggestion-{block_id}`、`terminal-command-suggestion-fill-{block_id}`、`terminal-command-suggestion-run-{block_id}`、`terminal-command-suggestions-empty`、`terminal-command-suggestion-notice`、`terminal-command-suggestions-hidden`（分屏统一追加 `-{tab_id}`）。
- 终端高级输入与媒体：`terminal-tab-drop-end`、`terminal-ime-preedit`、`terminal-image-{id}`（分屏为 `terminal-image-{id}-{tab_id}`）、`terminal-context-menu`、`terminal-context-copy-selection`、`terminal-context-copy-screen`、`terminal-context-paste`、`terminal-context-select-all`、`terminal-context-search`、`terminal-context-scroll-bottom`、`terminal-recording-replay`、`terminal-replay-overlay`、`terminal-replay-dialog`、`terminal-replay-path`、`terminal-replay-load`、`terminal-replay-play`、`terminal-replay-restart`、`terminal-replay-speed`、`terminal-replay-time`、`terminal-replay-screen`、`terminal-replay-empty`、`terminal-replay-error`、`terminal-replay-close`。
- 协议专用入口与门控：`terminal-tab-telnet-{tab_id}`、`terminal-protocol-gate`、`terminal-open-files`、`terminal-offline-gate`、`telnet-security-notice`、`telnet-preview-notice`、`files-protocol-gate`、`files-protocol-badge`、`ftp-plaintext-notice`、`ftps-security-notice`、`system-protocol-gate`、`remote-desktop-protocol-gate`。
- 终端触发器：入口 `terminal-triggers-open`；管理对话框 `terminal-triggers-dialog`、`terminal-triggers-close`、`terminal-trigger-save`、`terminal-trigger-cancel`、`terminal-trigger-new`、`terminal-trigger-new-inline`、`terminal-trigger-rule-list`、`terminal-trigger-rule-{index}`、`terminal-trigger-toggle-{index}`、`terminal-trigger-edit-{index}`、`terminal-trigger-delete-{index}`、`terminal-trigger-name`、`terminal-trigger-pattern`、`terminal-trigger-scope-hosts`、`terminal-trigger-scope-groups`、`terminal-trigger-delay-ms`、`terminal-trigger-cooldown-ms`、`terminal-trigger-case-insensitive`、`terminal-trigger-once`、`terminal-trigger-action-{notify|bell|highlight|set-title|send-text|run-local-command}`、`terminal-trigger-action-title/body/color/label/set-title/text/command`、`terminal-trigger-json`、`terminal-trigger-import`、`terminal-trigger-export`、`terminal-trigger-error`、`terminal-trigger-notice-message`、`terminal-trigger-preview-banner`、`terminal-trigger-reset-demo`、`terminal-trigger-clear-events`、`terminal-trigger-notification-list`、`terminal-trigger-notification-{id}`、`terminal-trigger-history`、`terminal-trigger-event-{id}`、`terminal-trigger-active-command-list`、`terminal-trigger-active-command-{id}`、`terminal-trigger-command-stop-{id}`；预览与执行后的顶部反馈使用 `terminal-trigger-notice`、`terminal-trigger-notice-dismiss`、`terminal-trigger-highlight-banner`、`terminal-trigger-highlight-dismiss`、`terminal-trigger-title-reset`。
- 触发器本地命令确认：`terminal-trigger-command-dialog`、`terminal-trigger-command-rule`、`terminal-trigger-command-session`、`terminal-trigger-command-time`、`terminal-trigger-command-preview`（脱敏命令）、`terminal-trigger-command-preview-warning`、`terminal-trigger-command-error`、`terminal-trigger-command-confirm`、`terminal-trigger-command-cancel`；默认等待确认，取消不会执行命令。
- SSH 交互认证：`terminal-auth-prompt`、`terminal-auth-prompt-field-{index}`、`terminal-auth-prompt-submit`、`terminal-auth-prompt-cancel`；支持键盘输入、Tab/方向键切换字段、Enter 提交、Esc 取消与剪贴板粘贴。
- 本地终端配置：`local-shell-settings-dialog`、`local-shell-program`、`local-shell-cwd`、`local-shell-args`、`local-shell-env`、`local-shell-settings-error`、`local-shell-settings-save`、`local-shell-settings-cancel`、`local-shell-settings-close`。
- 终端字号与屏幕复制：`terminal-font-dec`、`terminal-font-inc`、`terminal-copy-screen`、`terminal-open-snippets`、`terminal-open-logs`。
- 文件工作台：`files-tools`、`files-toggle-split`、`file-up`、`files-refresh`、`files-download-cleanup`、`files-sort`、`files-upload`、`files-upload-folder`、`upload-queue`、`upload-task-{id}`、`upload-cancel-{id}`、`upload-retry-{id}`、`upload-dismiss-{id}`、`files-new-folder`、`file-new-folder-input`、`file-new-folder-confirm`、`file-new-folder-cancel`、`files-bookmark-toggle`、`file-bookmark-{index}`、`file-recent-{index}`、`file-selection-bar`、`file-select-all`、`file-selection-clear`、`file-batch-download`、`file-batch-copy`、`file-batch-cut`、`file-batch-delete`、`file-batch-delete-confirm-bar`、`file-batch-delete-confirm`、`file-batch-delete-cancel`、`file-batch-clipboard-bar`、`file-batch-paste`、`file-batch-clipboard-clear`、`file-batch-progress`、`file-batch-copy-other`、`file-batch-move-other`、`file-download-{name}`、`file-download-dir-{name}`、`file-rename-{name}`、`file-rename-input`、`file-rename-confirm`、`file-rename-cancel`、`file-permissions-{name}`、`file-permissions-input`、`file-permissions-confirm`、`file-permissions-cancel`、`file-delete-{name}`、`file-delete-recursive-toggle`、`file-delete-confirm`、`file-delete-cancel`、`file-action-error`、`file-list`、`file-list-window-before`、`file-list-window-after`、`file-entry-{name}`、`start-files-browser`、`files-retry`、`hex-viewer`、`hex-dump`、`hex-download`、`hex-retry`、`hex-close`；右窗格对应锚点追加 `-right`。
- 文件工具：`file-tools-dialog`、`file-tools-close`、`file-tools-done`、`file-tools-tab-{search|rename|download|archive}`、`file-tools-search-keyword`、`file-tools-search-min-size`、`file-tools-search-max-size`、`file-tools-search-depth`、`file-tools-search-kind-{all|file|dir}`、`file-tools-search-run`、`file-tools-search-export-{json|csv}`、`file-tools-search-result-{index}`、`file-tools-rename-{find|replace|prefix|suffix|regex|replace-all|preview|execute|execute-confirm}`、`file-tools-rename-entry-{index}`、`file-tools-rename-preview-{index}`、`file-tools-rename-conflict-{index}`、`file-tools-download-{url|filename|run}`、`file-tools-archive-format-{zip|tar|targz}`、`file-tools-archive-entry-{index}`、`file-tools-archive-path`、`file-tools-archive-{compress|inspect|extract}`、`file-tools-archive-member-{index}`、`file-tools-extract-destination`。
- 文本编辑器：`file-editor`、`editor-dirty`、`editor-find-replace`、`editor-diff-toggle`、`editor-diff-panel`、`editor-diff-stats`、`editor-diff-notice`、`editor-diff-empty`、`editor-diff-scroll`、`editor-diff-line-{index}`、`editor-diff-line-truncated`、`editor-go-to-line`、`editor-goto-line`、`editor-goto-line-input`、`editor-goto-line-confirm`、`editor-goto-line-cancel`、`editor-goto-line-error`、`editor-save`、`editor-save-as`、`editor-save-as-input`、`editor-save-as-confirm`、`editor-save-as-cancel`、`editor-save-as-error`、`editor-close`、`editor-reload`、`editor-retry`、`editor-error`、`editor-close-confirm`、`editor-keep-editing`、`editor-discard`、`editor-merge-panel`、`editor-merge-loading`、`editor-merge-error`、`editor-merge-local`、`editor-merge-remote`、`editor-merge-load`、`editor-merge-apply`、`editor-merge-body`、`editor-merge-local-diff-{index|notice|truncated}`、`editor-merge-remote-diff-{index|notice|truncated}`、`editor-merge-result`、`editor-merge-preview-scroll`。
- 系统中心：`system-refresh`、`system-auto-refresh`、`system-alert-summary`、`start-system-inventory`、`system-dashboard`、`system-retry`、`system-preview`、`system-network-config`、`system-network-backends`、`system-network-interface-{index}`、`system-network-edit-{index}`、`network-config-editor`、`network-editor-mode-dhcp`、`network-editor-mode-static`、`network-editor-profile`、`network-editor-addresses`、`network-editor-gateway`、`network-editor-dns`、`network-editor-error`、`network-editor-cancel`、`network-editor-review`、`system-monitor-history`、`system-trend-cpu`、`system-trend-memory`、`system-trend-disk`、`system-trend-network`、`system-alert-list`、`system-alert-empty`、`system-monitor-overview`、`system-monitor-host-{index}`、`system-monitor-clear-history`、`system-lvm`、`system-luks`、`system-compose-list`、`system-compose-snapshot-{index}`、`system-compose-snapshots-{index}`、`system-compose-snapshot-row-{project_index}-{snapshot_index}`、`system-compose-diff-{project_index}-{snapshot_index}`、`system-compose-restore-{project_index}-{snapshot_index}`、`system-compose-diff-panel`、`system-compose-diff-file-{n}`、`system-compose-diff-service-{n}`、`system-compose-diff-empty`、`system-compose-snapshot-error-{index}`、`system-compose-snapshot-busy-{index}`、`system-compose-snapshot-notice-{index}`、`system-mount-open`、`mount-editor-dialog`、`mount-editor-source`、`mount-editor-target`、`mount-editor-filesystem`、`mount-editor-error`、`mount-editor-cancel`、`mount-editor-review`、`system-timezone-open`、`timezone-editor-dialog`、`timezone-editor-input`、`timezone-editor-error`、`timezone-editor-cancel`、`timezone-editor-review`、`system-thread-list`。
- 系统操作确认：`system-restart-{unit}`、`system-service-start/restart/stop-{unit}`、`system-container-start/restart/stop-{name}`、`system-mount-unmount-{index}`、`system-swap-off-{index}`、`system-lvm-toggle-{index}`、`system-luks-close-{index}`、`system-compose-start/restart/stop-{index}`、`system-ntp-toggle`、`system-action-dialog`、`system-action-network-warning`、`system-action-compose-warning`、`system-action-confirm`、`system-action-cancel`、`system-action-error`。
- 应用中心：`nav-apps`、`apps-view`、`apps-preview-banner`、`apps-refresh`、`apps-notice`、`apps-error`、`apps-gate`、`components-recover`、`components-list`、`components-empty`、`component-row-{id}`、`component-rollback-{id}`、`component-remove-{id}`、`component-remove-confirm-{id}`、`component-remove-cancel-{id}`、`component-package-path`、`component-validate`、`component-install`、`component-allow-untrusted`、`component-force`、`component-report`、`component-report-error`、`component-report-file-{index}`、`components-index-path`、`components-check-updates`、`components-update-list`、`components-update-row-{index}`、`components-update-empty`、`components-update-error`、`component-trust-list`、`component-trust-row-{key_id}`、`component-trust-id`、`component-trust-public-key`、`component-trust-encoding`、`component-trust-remark`、`component-trust-add`、`component-trust-revoke-{key_id}`、`component-trust-revoke-reason`、`component-trust-remove-{key_id}`、`components-trust-json`、`component-trust-import`、`component-trust-export`、`component-trust-error`、`component-trust-notice`、`component-audit-list`、`component-audit-row-{index}`、`component-audit-empty`、`component-audit-clear`、`component-audit-clear-confirm`、`component-audit-clear-cancel`、`component-audit-export-path`、`component-audit-export`、`component-audit-copy`、`component-audit-error`、`component-audit-notice`。
- 桌面壳与 Dock：`desktop-dock`、`desktop-launcher`、`desktop-app-manager`、`desktop-notifications`、`desktop-notification-badge`、`dock-app-{id}`、`desktop-apps-overlay`、`desktop-apps-dialog`、`desktop-apps-list`、`desktop-app-row-{id}`、`desktop-app-up-{id}`、`desktop-app-down-{id}`、`desktop-app-pin-{id}`、`desktop-app-hide-{id}`、`desktop-app-open-{id}`、`desktop-apps-reset`、`desktop-apps-done`、`desktop-apps-close`、`desktop-apps-error`。
- 桌面设置与启动器：`open-app-launcher`、`open-notifications`、`settings-desktop-expand`、`settings-appearance-{dark|light|system}`、`settings-high-contrast`、`settings-reduced-motion`、`settings-density-{compact|comfortable}`、`settings-dnd`、`settings-notify-{system|sync|terminal|desktop}`、`settings-app-registry`、`settings-shortcuts`、`app-launcher-overlay`、`app-launcher`、`app-launcher-input`、`launcher-app-{id}`、`app-launcher-empty`、`app-launcher-manage`、`app-launcher-shortcuts`、`shortcut-help-overlay`、`shortcut-help`、`shortcut-help-list`、`shortcut-help-{id}`、`shortcut-help-close`。
- 通知中心：`notification-center-overlay`、`notification-center`、`notification-center-close`、`notification-dnd-toggle`、`notification-filter-{all|system|sync|terminal|desktop}`、`notification-mark-all-read`、`notification-clear`、`notification-list`、`notification-empty`、`notification-row-{id}`、`notification-go-{id}`。
- 命令面板：`open-command-palette`、`command-palette`、`palette-input`、`palette-command-{id}`。
- 节点编辑器：`node-form-name/host/port/user/password/totp-secret/group/remark/proxy/key-path`、`node-form-protocol`、`node-form-protocol-hint`、`node-protocol-{ssh|ftp|ftps|telnet}`、`auth-password` / `auth-key` / `auth-agent` / `auth-keyboard-interactive`、`node-form-agent-hint`、`node-form-keyboard-interactive-hint`、`node-form-clear-totp`、`node-form-identities-only`、`node-form-submit`、`node-modal-cancel/close`、`node-form-error`、`node-reset-host-key`、`node-reset-host-key-confirm/cancel`、`delete-confirm/cancel`、`delete-error`。
- 加密备份：`backup-dialog`、`backup-path`、`backup-pick-path`、`backup-password`、`backup-confirm`、`backup-submit`、`backup-cancel`、`backup-close`、`backup-status`、`backup-error`。
- 云同步与备份：`nav-sync`、`sync-view`、`sync-preview-banner`、`sync-refresh`、`sync-error`、`sync-notice`、`sync-target-list`、`sync-target-new`、`sync-target-{id}`、`sync-target-status-{id}`、`sync-target-schedule-{id}`、`sync-conflicts-{id}`、`sync-conflict-list-{id}`、`sync-conflict-row-{id}-{index}`、`sync-target-test-{id}`、`sync-target-run-{id}`、`sync-target-toggle-{id}`、`sync-target-edit-{id}`、`sync-target-delete-{id}`、`sync-target-delete-confirm-{id}`、`sync-target-delete-cancel-{id}`、`sync-target-dialog`、`sync-target-name`、`sync-target-enabled`、`sync-interval-minutes`、`sync-provider-{webdav|github-gist|gitea|gitlab|gitee|cnb|s3}`、`sync-provider-endpoint`、`sync-provider-username`、`sync-provider-password`、`sync-provider-timeout`、`sync-provider-insecure`、`sync-gist-token`、`sync-gist-id`、`sync-gist-filename`、`sync-gist-api-base`、`sync-gitea-{endpoint|token|owner|repo|file|branch}`、`sync-gitlab-{endpoint|token|project|file|branch}`、`sync-gitee-{endpoint|token|owner|repo|file|branch}`、`sync-cnb-{endpoint|token|project|file|branch}`、`sync-s3-endpoint`、`sync-s3-region`、`sync-s3-bucket`、`sync-s3-key`、`sync-s3-access-key`、`sync-s3-secret-key`、`sync-provider-path-style`、`sync-mode-{bidirectional|pull-only|push-only}`、`sync-passphrase`、`sync-passphrase-confirm`、`sync-scope-{machines|settings|snippets|notes|proxies|forwards|known-hosts|ai|workspace|credentials}`、`sync-scopes-safe-default`、`sync-target-error`、`sync-target-submit`、`sync-target-cancel`、`sync-target-close`。
- 托管备份：`managed-backup-create`、`managed-backup-dialog`、`managed-backup-preview`、`managed-backup-selected-name`、`managed-backup-password`、`managed-backup-confirm`、`managed-backup-submit`、`managed-backup-cancel`、`managed-backup-close`、`managed-backup-status`、`managed-backup-error`、`managed-backup-list`、`managed-backup-empty`、`managed-backup-row-{index}`、`managed-backup-validation-{index}`、`managed-backup-validation-reason-{index}`、`managed-backup-verify-{index}`、`managed-backup-restore-{index}`、`managed-backup-delete-{index}`、`managed-backup-delete-confirm`、`managed-backup-delete-cancel`、`managed-backup-policy`、`managed-backup-policy-count`、`managed-backup-policy-gib`、`managed-backup-policy-days`、`managed-backup-policy-save`、`managed-backup-prune`。
- 远程桌面：`nav-remote-desktop`、`remote-desktop-view`、`remote-desktop-preview-banner`、`remote-desktop-error`、`remote-desktop-notice`、`remote-desktop-new`、`remote-desktop-refresh-targets`、`remote-desktop-target-list`、`remote-desktop-target-{id}`、`remote-desktop-connect-{id}`、`remote-desktop-test-{id}`、`remote-desktop-edit-{id}`、`remote-desktop-delete-{id}`、`remote-desktop-delete-confirm-{id}`、`remote-desktop-delete-cancel-{id}`、`remote-desktop-empty`、`remote-desktop-empty-new`、`remote-desktop-idle`、`remote-desktop-idle-connect`、`remote-desktop-idle-test`、`remote-desktop-dialog`、`remote-desktop-name`、`remote-desktop-host`、`remote-desktop-port`、`remote-desktop-password`、`remote-desktop-ssh-node`、`remote-desktop-node-direct`、`remote-desktop-node-{id}`、`remote-desktop-scale-input`、`remote-desktop-fit-preference`、`remote-desktop-readonly-preference`、`remote-desktop-clear-password`、`remote-desktop-form-error`、`remote-desktop-submit`、`remote-desktop-cancel`、`remote-desktop-close-dialog`、`remote-desktop-session`、`remote-desktop-surface`、`remote-desktop-frame`、`remote-desktop-overlay`、`remote-desktop-input-hint`、`remote-desktop-fit`、`remote-desktop-zoom-out`、`remote-desktop-zoom-in`、`remote-desktop-readonly`、`remote-desktop-fullscreen`、`remote-desktop-refresh`、`remote-desktop-send-clipboard`、`remote-desktop-copy-remote`、`remote-desktop-disconnect`、`remote-desktop-reconnect`、`remote-desktop-close`。
- 端口转发：`open-port-forwards`、`forward-dialog`、`forward-list`、`forward-mode-local`、`forward-mode-remote`、`forward-local-port`、`forward-remote-host`、`forward-remote-port`、`forward-submit`、`forward-stop-{id}`、`forward-saved-start-{id}`、`forward-saved-delete-{id}`、`forward-status`、`forward-error`、`forward-close`、`forward-cancel`。

## 8. 预览与验收

```bash
# 构建 .app 预览包
node scripts/build-native-macos-preview.cjs

# 默认预览（主机工作台）
open -n "build/OrbitDesk Native Preview.app"

# 指定页面
open -n --env ORBITDESK_PREVIEW_SECTION=terminal "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=files "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=system "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=logs "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=known-hosts "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=ai "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=snippets "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=notes "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=trash "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=sync "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=remote-desktop "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=apps "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=remote-desktop --env ORBITDESK_PREVIEW_REMOTE_DESKTOP=connect "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SIDEBAR=collapsed "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_HOST_VIEW=grid "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SETTINGS=1 "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_APPEARANCE=light "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_HIGH_CONTRAST=1 "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_REDUCED_MOTION=1 --env ORBITDESK_PREVIEW_DENSITY=comfortable "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_APPS=1 "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_NOTIFICATIONS=1 "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SHORTCUTS=1 "build/OrbitDesk Native Preview.app"

# 选中节点 / 打开弹层
open -n --env ORBITDESK_PREVIEW_NODE=2 "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_DIALOG=create "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_DIALOG=edit "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_DIALOG=delete "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_PALETTE=1 "build/OrbitDesk Native Preview.app"

# 真实 SQLite 工作区（锁定/空状态/终端就绪与失败态）
open -n --env ORBITDESK_NATIVE_DATA_DIR=/path/to/workspace "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_NATIVE_DATA_DIR=/path/to/workspace --env ORBITDESK_PREVIEW_SECTION=terminal "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_NATIVE_DATA_DIR=/path/to/workspace --env ORBITDESK_PREVIEW_SECTION=terminal --env ORBITDESK_PREVIEW_TERMINAL=start "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SECTION=terminal --env ORBITDESK_PREVIEW_TERMINAL=local "build/OrbitDesk Native Preview.app"
```

`ORBITDESK_PREVIEW_SECTION`（选 `terminal` 时演示节点转为 Telnet 预览）、`ORBITDESK_PREVIEW_NODE`、`ORBITDESK_PREVIEW_DIALOG`、`ORBITDESK_PREVIEW_TERMINAL`（`start`/`ssh` 打开 SSH，`local` 打开本地终端）、`ORBITDESK_PREVIEW_LOCAL_TERMINAL=1`、`ORBITDESK_PREVIEW_REMOTE_DESKTOP=connect`、`ORBITDESK_PREVIEW_SIDEBAR`、`ORBITDESK_PREVIEW_HOST_VIEW`、`ORBITDESK_PREVIEW_SETTINGS`、`ORBITDESK_PREVIEW_APPEARANCE`、`ORBITDESK_PREVIEW_HIGH_CONTRAST`、`ORBITDESK_PREVIEW_REDUCED_MOTION`、`ORBITDESK_PREVIEW_DENSITY`、`ORBITDESK_PREVIEW_DND`、`ORBITDESK_PREVIEW_APPS`、`ORBITDESK_PREVIEW_NOTIFICATIONS` 与 `ORBITDESK_PREVIEW_SHORTCUTS` 仅用于预览截图，不影响真实工作区。

## 9. 截图

- 主机工作台：`docs/screenshots/native-fleet.png`
- 主机网格视图：`docs/screenshots/native-hosts-grid.png`
- 侧栏折叠：`docs/screenshots/native-sidebar-collapsed.png`
- 快捷指令：`docs/screenshots/native-snippets.png`
- 会话日志：`docs/screenshots/native-session-logs.png`
- 已知主机：`docs/screenshots/native-known-hosts.png`
- 设置对话框：`docs/screenshots/native-settings.png`
- 离线节点与门控：`docs/screenshots/native-offline.png`
- 原生终端（预览）：`docs/screenshots/native-terminal.png`
- 终端就绪页：`docs/screenshots/native-terminal-ready.png`
- 终端会话失败与重连：`docs/screenshots/native-terminal-error.png`
- 文件工作台：`docs/screenshots/native-files.png`
- 系统中心：`docs/screenshots/native-system.png`
- 命令面板：`docs/screenshots/native-command-palette.png`
- AI 助手模块页：`docs/screenshots/native-ai.png`
- 锁定工作区：`docs/screenshots/native-locked.png`
- 新建/编辑/私钥/删除弹层：`docs/screenshots/native-node-editor*.png`、`docs/screenshots/native-delete-confirm.png`

## 10. 美术素材说明

当前版本不依赖外部插画或位图素材：品牌标由原生图元绘制，功能图标来自 Lucide 图标集，界面质感由中性层级、分组色带与排版完成。若后续需要进一步增强引导页或发布材料，可补充轨道主题 2.5D 插画、品牌标高级版本与演示动图；均属可选项，不影响功能与可用性。
