# OrbitDesk 原生工作台界面规范

本文档描述 GPUI 原生版本的设计语言、布局结构与交互约定。界面采用「中性深色工作台」方向：扁平层级、克制的色彩、近白主操作按钮、紧凑的数据密度，以及整合进应用顶栏的沉浸式窗口标题栏。

![OrbitDesk 主机工作台](screenshots/native-fleet.png)

## 1. 设计原则

1. **工作台而非展示页**：界面优先呈现可操作的数据（主机、会话、文件、监控），避免大标题、大色块与装饰性统计卡抢占空间。
2. **中性层级**：窗口壳、主工作区、面板、悬停/选中态用四级中性灰区分；色彩留给状态、分组与监控指标。
3. **近白主操作**：主要按钮与活动项使用近白前景（`primary` / `primary_ink`），青、绿、琥珀、紫色只用于品牌标、分组、状态与指标。
4. **分组即颜色**：主机按分组着色——每行带分组色浅底、左侧色条和同色系圆形图标；分组筛选标签复用同一套颜色。
5. **单屏主任务**：1440×900 默认窗口下，主机列表、会话面板与监控面板无需滚动即可完整展示；更多内容才进入滚动区。
6. **原生渲染**：全部界面由 GPUI 原生绘制，无 WebView、HTML、CSS 或 JS 运行时。

## 2. 色彩令牌

令牌定义在 `crates/orbit-ui/src/theme.rs`，并同步写入 GPUI Kit 的全局 `Theme`，保证内置 `Button`、`Input`、滚动条与自绘界面一致。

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
- **密度**：默认窗口 1440×900；标题栏 40px；侧栏 208px；工作区面板圆角 10px；主机行 64px；分组头 30px；文件面板 344px；监控面板 340px。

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
- 右侧仅保留命令面板入口（`open-command-palette`）；端口转发/备份/刷新不再在顶栏重复；空白区域可拖拽窗口，双击按系统习惯缩放/最大化。
- 锁定页与启动错误页同样渲染一条 40px 的空标题栏，保证三色灯与拖拽可用。

### 侧栏（208px）

- 顶部品牌区：`brand_tile(28)` + `OrbitDesk` 20px semibold 字标。
- 分组标题：`工作台` 与 `工具`（10.5px medium、`text_faint`），为导航提供清晰层级。
- 导航（36px 行、圆角 8、18px 图标、13.5px medium）：主机（右侧显示节点数）、终端、文件、监控、AI 助手；`工具` 分组下为端口转发（`sidebar-forwards`）与备份恢复（`sidebar-backup`）。
- 工作区状态卡（底部）：`surface` 底色 + 柔和描边圆角 10px，显示状态点、工作区名称（预览/本地/已锁定/异常）、节点总数与在线数。
- 底部动作行：设置（`open-settings`）与刷新（`sidebar-refresh`）两个 32px 图标按钮，柔和描边。
- 选中态为 `surface_hover` 圆角底 + 近白文字与图标；未选中为 `text_muted`；悬停 `surface_raised`。
- 侧栏不重复节点列表：节点切换与分组筛选集中在主机页。
- **折叠**：侧栏标题行右侧 `collapse-sidebar`、顶栏 `toggle-sidebar`、快捷键 `⌘B`（macOS）/ `Ctrl+Shift+B`（其他平台）或命令面板「切换侧栏折叠」将侧栏折叠为 60px 图标栏（品牌标、`expand-sidebar` 展开按钮、导航图标、工具图标、工作区状态点、设置与刷新）；折叠状态保存到工作区设置 `ui.sidebarCollapsed`，重启后保持。

### 工作区面板

- 侧栏右侧是圆角 10px 的工作区面板：`canvas` 底色 + 柔和描边（`panel_stroke`），右侧与底部各留 8px 窗口壳边距。
- 会话类页面右上角固定 44px 图标栏，提供与侧栏互补的快捷入口：快捷指令（`rail-snippets`）、会话日志（`rail-logs`）、已知主机（`rail-known-hosts`）、设置（`rail-settings`）与底部返回主机（`back-to-fleet`）。

### 主机页（机群总览）

- **工具条**：搜索框（`node-search`，实时过滤名称/地址/用户/分组/系统/区域）、`连接` 按钮（`quick-connect`，为选中在线节点打开终端标签）；右侧 `导入`（`import-backup`，恢复加密备份）与 `新建主机` 主按钮（`new-node`）。
- **筛选条**：`全部 N` 胶囊 + 分组标签（`filter-group-0…`，各自计数），右侧显示 `在线 · 需关注 · 平均延迟` 紧凑统计。
- **视图切换**：筛选条右侧提供列表（`host-view-list`）与网格（`host-view-grid`）切换；网格模式按分组以 272px 卡片流式排列，卡片固定 118px 高（底行未选中显示标签、选中显示操作，同行等高对齐）。
- **主机列表**：按分组聚合；分组头 30px；主机行 64px（勾选框、40px 分组色圆形图标、名称+用户名、地址、系统/区域标签、状态点+文字）。点击行选中；首行默认选中。
- **行内操作**：选中行在标签位置展示紧凑图标操作——打开终端（`open-terminal`，近白主按钮）、服务器内网（`open-intranet`）、主机密钥（`probe-host-key`）、标记离线/检测连接（`toggle-status`）、编辑（`edit-node`）与删除（`delete-node`）；未选中行仍显示系统/区域标签。
- **主机密钥提示**：探测到主机指纹后，在页面底部居中浮出确认卡（`trust-host-key` / `cancel-host-key` 与指纹）；失败时以同样的浮动条显示错误。

### 原生终端（多标签工作区）

- 会话标签位于窗口标题栏；当同时存在多个节点会话时，终端内容顶部显示 34px 紧凑标签条（`terminal-tab-{node_id}` 可切换、内嵌关闭 `terminal-tab-close-{node_id}`、`+` 新建 `new-terminal-tab`）。
- 同一节点只保留一个标签：再次连接会聚焦已有会话；已结束/失败的标签在原位重连。
- 终端面板铺满圆角工作区：34px 头部（状态点、节点名、等宽 endpoint、SSH 徽标；右侧 `terminal-search-open` 查找、`close-terminal-session` 关闭与行列数）+ 终端表面（`terminal-surface`）+ 26px 状态条（endpoint、状态点、状态文本、回看提示）。
- 字号缩放：头部右侧 `terminal-font-dec` / `terminal-font-inc` 以 1px 步进在 9–20px 间调整终端字号（默认 12.5px），渲染、光标、选区、搜索高亮与滚动步长随之更新，并重新同步 emulator / PTY 行列数；字号保存到工作区设置 `ui.terminalFontSize`。
- 渲染：`terminal_lines` 按列绝对定位，支持 ANSI 背景与 INVERSE/BOLD/ITALIC/UNDERLINE/DIM/HIDDEN/STRIKEOUT；F1–F12 发送标准 xterm 序列；底栏显示 `UTF-8 · xterm-256color` 等用户视角文案并提供 `terminal-open-snippets` / `terminal-open-logs` 快捷入口。
- 状态覆盖层：`Connecting`（琥珀）、`Closed`（灰）、`Failed`（红）在终端内居中显示图标、标题、详情与 `重新连接`（`reconnect-terminal`）；`Connected` 时仅显示终端内容与光标。
- 渲染：ANSI 颜色 + 按列重建等宽网格（`mono_cell_width`），可打印字符、Enter/Backspace/Tab/Shift-Tab/Esc/Delete/Insert、方向键（application cursor）、Home/End/PgUp/PgDn、Ctrl 组合键、Alt 元键、`Cmd+V` / `Ctrl+Shift+V` 粘贴与 bracketed paste。
- 滚动回看：鼠标滚轮或 Shift+PageUp / Shift+PageDown / Shift+Home / Shift+End 在 10k 回滚缓冲中浏览（备用屏幕内不滚动历史）；回看时底部显示「回看 · 距最新 N 行」与 `terminal-scroll-bottom`「回到最新」，输入或粘贴自动回到底部。
- 鼠标选区：在终端网格拖拽选择连续字符，支持跨行半透明高亮；`⌘C`（macOS）或 `Ctrl+Shift+C` 复制选区到剪贴板，状态栏提示字符数。新输出、回滚、缩放或粘贴会自动清理旧选区。
- 终端搜索：标题栏 `terminal-search-open` 展开搜索条，`terminal-search-input` 在全部回滚历史中做大小写不敏感匹配；显示当前/总数与「无匹配」，`terminal-search-prev` / `terminal-search-next` 循环跳转并高亮当前和全部可见命中，`terminal-search-close` 返回终端焦点。
- 尺寸同步：窗口大小变化时按终端区域重新计算行列，并同步调整本地 emulator 与远端 PTY 尺寸。
- 无数据目录的预览模式显示静态演示终端（带光标与演示标签）。

### 文件工作台（SFTP）

- 两栏工作区：左侧 344px 文件面板（`file-list` 文件列表），右侧为编辑/预览区（顶部 40px 头部：编辑器标题 + 节点名 + 模式说明，与文件面板头部对齐）；最右为 44px 图标栏。编辑文本文件时文件面板保持可见，右侧切换为编辑器或十六进制查看器。
- 文件面板头部：`文件` 标题 + 图标按钮 `files-upload`（上传本地文件）、`files-upload-folder`（递归上传文件夹）、`files-new-folder`（新建文件夹）与 `files-sort`（目录优先，名称/大小/时间循环排序，当前排序名显示在末尾）；其下为 36px 导航行：`file-up`（上级目录）、当前路径、`files-bookmark-toggle`（收藏当前目录）。
- 按钮为带 tooltip 的 `Button`（上传本地文件 / 上传文件夹（递归）/ 新建文件夹 / 刷新目录 / 切换排序）；预览面板显示禁用态图标占位；打开编辑器时仅 loading 禁用，不再整栏禁用。
- 真实工作区：进入文件页时对选中在线节点打开 SFTP 会话读取当前目录；`start-files-browser` 就绪页、加载态、失败态（`files-retry`）与空目录提示齐全。
- 文件列表：32px 行高，按目录优先、名称不区分大小写排序；目录（琥珀）、配置（蓝）、脚本/代码（绿）、归档（琥珀）、图片（紫）、文本（灰）使用对应颜色的 Lucide 图标，右侧显示大小与 UTC 修改时间（`MM-DD HH:MM`）。行尾操作在悬停时于右侧浮出，平时保持列表干净。
- 交互：点击目录进入并支持返回上级；目录行提供 `file-download-dir-{name}`，选择本机目录后递归下载到新子目录，拒绝符号链接与危险名称、不覆盖已有本地目录、失败自动清理；文本/配置/源码文件进入内置编辑器；其他文件点击进入只读十六进制查看（`hex-viewer`、前 4 KiB、`hex-dump` 的偏移/HEX/ASCII 三列、截断提示、`hex-retry` 与 `hex-close`），可在查看器顶栏点击 `hex-download` 下载到 `<data_dir>/downloads/<node_id>/<安全文件名>`（文件名清洗防路径穿越）后通过系统默认应用打开（macOS `open` / Windows `start` / Linux `xdg-open`），底部状态条展示下载进度文案与结果/错误。
- 上传队列：`files-upload` 通过系统文件选择器选择一个或多个本地文件，加入当前目录的上传队列并串行执行；同名条目自动改名为 `name (1).ext`（同时避让目录中已有条目与队列内已占用的名字）。`files-upload-folder` 递归扫描本地文件夹，保留相对目录结构、拒绝符号链接并限制 10,000 项/64 层，远端父目录自动创建，顶层同名文件夹自动避让。队列面板（`upload-queue`）顶部显示活动任务进度条与摘要（上传中/排队/完成/失败/已取消），每行（`upload-task-{id}`）显示状态图标、本地相对路径/状态文案与远端路径，并提供 `upload-cancel-{id}`（上传中取消并清理远端 partial；排队中移除）、`upload-retry-{id}`（失败/已取消重试）与 `upload-dismiss-{id}`（移除非活动任务）；队列清空后刷新目录并提示结果。
- 文件操作：`files-new-folder` 展开内联新建条（`file-new-folder-input`、`file-new-folder-confirm`、`file-new-folder-cancel`）；每个文件行尾提供 `file-rename-{name}` 与 `file-delete-{name}`，分别展开内联重命名条（`file-rename-input`、`file-rename-confirm`、`file-rename-cancel`）与删除确认条（`file-delete-confirm`、`file-delete-cancel`），错误统一显示在 `file-action-error`。名称校验拒绝空值、`/` 与 `..`；新建/重命名目标已存在时返回冲突且不覆盖；删除仅支持空文件夹，成功后刷新目录并在状态条提示。
- 剪贴板与权限：每个文件行提供 `file-copy-{name}`、`file-cut-{name}`、`file-permissions-{name}`；复制/剪切后顶部出现剪贴板条（`file-paste`、`file-clipboard-clear`），可进入目标目录粘贴，同目录复制自动避让且剪切不覆盖冲突目标。权限列显示八进制模式，`file-permissions-input` 接受 `0000-7777`，显式确认后才写回。
- 目录导航：文件列表上方为 `files-bookmark-toggle` 收藏当前目录；`file-bookmark-{index}` 与 `file-recent-{index}` 分别展示最多 4 个收藏与 3 个最近目录并支持一键跳转。状态按节点写入工作区设置，收藏 32 个、最近 16 个上限，自动去重并忽略非法或 `..` 路径。
- 文本编辑：点击常见文本/配置/源码文件（txt/md/json/yaml/toml/conf/sh/rs/py/js/ts/go 等及 Dockerfile/.env 等文件名）在文件工作台内打开 gpui-component 代码编辑器（行号、选择、撤销、`⌘F`/`Ctrl+F` 查找与 `⌘⇧F`/`Ctrl+H` 替换、`Ctrl+Shift+↑/↓` 移动行、`⌘⇧D`/`Ctrl+Shift+D` 向下复制行、`⌘⇧K`/`Ctrl+Shift+K` 删除行，并保留原生多光标能力）；顶栏显示文件名、未保存徽标（`editor-dirty`）、`editor-find-replace`、`editor-save-as`、`editor-save` 与 `editor-close`，底部状态条显示加载/保存/修改状态与当前编码/换行。查找面板支持匹配高亮、全词、正则与捕获组、逐项/全部替换。保存写回前比较远端 size+mtime，远端已变化时拒绝覆盖并显示冲突横幅（`editor-error`）与 `editor-reload` 重新加载；关闭有未保存修改时弹出确认条（`editor-close-confirm`、`editor-keep-editing`、`editor-discard`）。编码与换行自动识别并原样写回（UTF-8 / UTF-8 BOM / UTF-16 LE / UTF-16 BE / GBK / Shift_JIS / EUC-JP / Big5，LF / CRLF 在编辑器内归一为 LF、保存时恢复）；`editor-save-as` 展开内联另存为条（`editor-save-as-input` 预填当前路径、`editor-save-as-confirm` / `editor-save-as-cancel`，目标已存在时不覆盖并报错 `editor-save-as-error`）。最大 1 MiB，二进制、不支持的编码或超限文件显示错误与 `editor-retry`；其他文件继续下载后用系统默认应用打开。
- 预览模式（无数据目录）：显示带「预览数据」说明的示例文件列表，不发起网络请求。
- 选中节点离线或无选中节点时显示锁定/空状态。

### 系统中心（只读盘点）

- 页头与两栏工作区：48px 页头横跨整个工作区，包含「系统中心」、主机名、只读盘点徽标与 OS/内核/架构/运行时间标签，最右为自动刷新开关（`system-auto-refresh`，真实工作区显示「自动 · 5s / 自动刷新」，对应工作区设置 `autoRefresh`）与刷新按钮（`system-refresh`）。自动刷新开启时每 5 秒在系统页且已有盘点结果时重新采集。其下左侧为「主机详情」（网络/DNS/路由、Swap 与时间、systemd 与 Docker、进程与日志），右侧 340px 为「监控」停靠面板（`system-monitor`）。两栏标题 22px 行高、顶部对齐、各自独立滚动；离线或无选中节点时显示锁定/空状态。
- 真实工作区：进入系统页时通过 SSH exec 执行只读盘点脚本，读取主机名、OS、内核、架构、CPU 核数、1/5/15 分钟负载、内存、根分区、Swap、运行时间、DNS、路由、时区与 NTP 同步状态；`start-system-inventory` 就绪页、加载态、失败态（`system-retry`）与刷新时保留旧数据的错误横幅齐全。
- 仪表盘（`system-dashboard`）：左侧为详情区；右侧监控面板顶部为 2×2 彩色指标卡——CPU（蓝）、内存（绿）、系统盘（琥珀）、网络（紫，地址数与监听端口数），显示主数值、说明与用量条；其下为 28px 行高的键值卡（主机名、系统、内核、架构、运行时间、负载、时区）与「自动刷新 · 只读盘点 · 刚刚同步」说明。
- 只读细节面板：两列卡片展示 IP 地址与监听端口（chips，端口最多 12 个）、DNS 服务器与路由表（目标/网关/接口）、Swap 用量、时区/NTP/UTC 时间、失败的 systemd 单元（红色告警文本）与运行中的 Docker 容器（名称/镜像/状态）；下方整行卡片列出按 CPU 排序的 Top 8 进程（PID、命令、CPU%、MEM%）与最近 10 行系统日志。日志自动脱敏密码、令牌、Authorization、URL 凭据和私钥标记。缺失或未安装对应工具时显示空态文案，不影响其余指标。
- 受控操作：失败 systemd 单元行提供 `system-restart-{unit}`；Docker 行按状态提供 `system-container-restart-{name}` / `system-container-start-{name}`，运行中容器另有 `system-container-stop-{name}`。点击后统一进入 `system-action-dialog` 二次确认，`system-action-confirm` 执行、`system-action-cancel` 取消；失败显示 `system-action-error`，成功后自动刷新盘点。
- 预览模式（无数据目录）：显示「预览数据」说明与示例仪表盘（`system-preview`），不发起网络请求。

### 命令面板

- 打开方式：顶栏「命令」按钮，或快捷键 macOS `⌘K`、Windows/Linux `Ctrl+K`（终端输入焦点下改用 `Ctrl+Shift+P`，避免与 readline `Ctrl+K` 冲突）；面板打开时再次按快捷键切换关闭。
- 浮层（`command-palette`）：560px 居中的搜索输入（`palette-input`）与结果列表（`palette-command-{id}`），空结果显示「没有匹配的命令」；输入变化实时过滤并重置选中项。
- 命令范围：页面导航（机群/终端/文件/系统/AI）、按名称或地址切换节点、新建/编辑/删除当前节点、为在线节点打开终端、打开服务器内网、探测主机密钥、刷新工作区/文件目录/系统信息，以及已解锁工作区的「导出加密备份」「恢复加密备份」「管理本地端口转发」。

### 加密备份对话框

- 命令面板的「导出加密备份」/「恢复加密备份」打开 `backup-dialog`；导出选择保存位置，恢复选择已有备份文件。路径可通过 `backup-path` 手输或 `backup-pick-path` 调用系统路径选择器。
- `backup-password` 为 8–128 字符的独立备份口令；导出还需 `backup-confirm` 二次确认。提交显示 `backup-status`，失败显示 `backup-error` 且保留输入以修正。
- 恢复成功后关闭终端与工作台缓存并重新读取工作区；恢复前快照路径显示在备份对话框中。若备份中的工作区受密码保护，则切回锁屏并要求原工作区密码。

### 端口转发对话框

- 终端工具条 `open-port-forwards` 或命令面板打开 `forward-dialog`。对话框按当前选中节点展示活动转发，`forward-list` 每项显示 `127.0.0.1:本地端口 → 远端主机:远端端口` 与所属节点，并通过 `forward-stop-{id}` 显式停止。
- 新建表单包含 `forward-local-port`、`forward-remote-host`、`forward-remote-port` 与 `forward-submit`；仅当前节点在线时可启动，本地端口允许 0（自动分配空闲端口），远端端口限定 1–65535。`forward-status` 展示启动/停止结果，`forward-error` 展示校验或 SSH 错误；转发列表读取失败不再静默忽略。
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

### 已知主机（Known Hosts）

- 侧栏 `已知主机`（`nav-known-hosts`）与命令面板「前往 · 已知主机」进入；48px 页头显示标题、`已固定/总数` 统计与当前节点，右侧为 44px 图标栏。
- 每台主机一行卡片（`known-hosts-scroll`）：信任盾牌图标（已固定为绿色 `ShieldCheck`，未固定为琥珀 `ShieldAlert`）、名称 + 状态点/文案 + 「已固定 / 未固定」徽标、`user@host:port`、算法与确认时间（`MM-DD HH:MM` UTC）；已固定时右侧显示截断的等宽指纹。
- 行尾操作：`known-host-probe-{id}` 选中该节点并发起主机密钥探测（结果通过页内浮出的 `trust-host-key` / `cancel-host-key` 确认卡完成固定）；`known-host-reset-{id}` 展开警告条，`known-host-reset-confirm-{id}` 调用 `reset_host_key_blocking` 清除指纹并刷新模型，`known-host-reset-cancel-{id}` 取消；预览模式确认重置时提示无法写入。
- 数据来自主机模型的 `host_key`：`fingerprint`、`algorithm`、`verified_at`。

### 设置对话框

- 入口：侧栏底部 `open-settings`、折叠图标栏的设置图标、命令面板「打开设置」；窗口 `settings-dialog` 为 560px 居中弹层，底部「完成」（`settings-done`）或右上角关闭（`settings-close`）。
- 界面：`settings-host-view-list` / `settings-host-view-grid` 切换主机列表/网格视图（侧栏折叠在侧栏/顶栏直接操作，不放在设置里）。
- 终端与监控：`settings-font-dec` / `settings-font-inc` 调整终端字号（9–20px）；`settings-auto-refresh` 切换系统监控自动刷新；全部即时生效并复用已有持久化键（`ui.sidebarCollapsed`、`ui.terminalFontSize`、`autoRefresh`）。
- 工作区信息卡：工作区名称、数据目录（或预览说明）与主机/在线数量；页脚说明偏好只保存在本地工作区。

### 模块页（AI）

- 统一的模块预览页：eyebrow、标题、摘要、当前节点上下文、返回按钮；离线时显示锁定横幅并淡出内容。
- 主卡片展示模块定位与三张能力卡片；底部说明条交代当前边界。

### 节点编辑器 / 删除确认

- `new-node` 与选中操作条编辑图标（`edit-node`）打开 640px 原生表单弹层：名称、分组、主机地址、端口、用户名、认证方式（密码登录 / 私钥认证）、密码或 PEM 私钥内容+路径、ProxyJump、备注。
- 提交前校验；编辑时留空凭据字段保留原金库凭据，切换认证方式必须提供新凭据；保存通过 `create_node_blocking` / `update_node_blocking` 写入 SQLite；目标变更提示重新确认主机密钥。编辑真实节点时显示 `node-reset-host-key`，点击后展开警告条与 `node-reset-host-key-confirm` / `node-reset-host-key-cancel`，确认后才清除 known_hosts 与节点信任状态。
- 删除通过选中操作条垃圾桶图标（`delete-node`）进入二次确认弹层；确认后调用 `delete_node_blocking`。
- 预览工作区可打开表单并校验，但不写 SQLite，并显示琥珀色提示条。

### 锁定页 / 启动错误页

- 全屏品牌场景（含 40px 可拖拽标题栏）：品牌标、居中卡片、数据目录等宽路径；错误使用红色语义色与独立错误框，不覆盖旧数据。

## 7. 交互与测试锚点

- 自定义交互元素通过 `TestSupportExt::test_support()` 注册到 GPUI 测试观察器；内置 `Button`、`Input`、`Label` 自带注册。
- 核心测试 ID：`node-{id}`、`nav-{section}`、`open-intranet`、`toggle-status`、`back-to-fleet`、`probe-host-key`、`workspace-password`、`unlock-workspace`、`unlock-error`、`refresh-workspace` / `reset-demo`。
- 侧栏：`toggle-sidebar`、`collapse-sidebar`、`expand-sidebar`、`sidebar-forwards`、`sidebar-backup`、`open-settings`、`sidebar-refresh`、`rail-snippets`、`rail-logs`、`rail-known-hosts`、`rail-settings`。
- 主机页：`node-search`、`quick-connect`、`new-node`、`filter-all`、`filter-group-{n}`、`edit-node`、`delete-node`。
- 主机视图与快捷指令：`host-view-list`、`host-view-grid`、`snippets-scroll`、`snippet-search-input`、`snippet-name-input`、`snippet-command-input`、`snippet-save`、`snippet-cancel`、`snippet-run-{id}`、`snippet-fill-{id}`、`snippet-run-confirm-{id}`、`snippet-run-cancel-{id}`、`snippet-copy-{id}`、`snippet-edit-{id}`、`snippet-delete-{id}`、`snippet-delete-confirm-{id}`、`snippet-delete-cancel-{id}`。
- 会话日志：`nav-logs`、`session-log-tabs`、`session-log-tab-{id}`、`session-log-scroll`、`session-log-filter`、`session-log-copy`、`session-log-export`、`session-log-clear`、`session-log-clear-confirm`、`session-log-clear-cancel`、`logs-open-terminal`。
- 已知主机：`nav-known-hosts`、`known-hosts-scroll`、`known-host-probe-{id}`、`known-host-reset-{id}`、`known-host-reset-confirm-{id}`、`known-host-reset-cancel-{id}`。
- 设置：`open-settings`、`settings-dialog`、`settings-close`、`settings-done`、`settings-host-view-list`、`settings-host-view-grid`、`settings-font-dec`、`settings-font-inc`、`settings-auto-refresh`。
- 终端：`terminal-tab-{node_id}`、`terminal-tab-close-{node_id}`、`new-terminal-tab`、`terminal-surface`、`start-terminal-session`、`close-terminal-session`、`reconnect-terminal`、`terminal-scroll-bottom`、`terminal-search-open`、`terminal-search-input`、`terminal-search-prev`、`terminal-search-next`、`terminal-search-close`。
- 终端字号与屏幕复制：`terminal-font-dec`、`terminal-font-inc`、`terminal-copy-screen`、`terminal-open-snippets`、`terminal-open-logs`。
- 文件工作台：`file-up`、`files-refresh`、`files-sort`、`files-upload`、`files-upload-folder`、`upload-queue`、`upload-task-{id}`、`upload-cancel-{id}`、`upload-retry-{id}`、`upload-dismiss-{id}`、`files-new-folder`、`file-new-folder-input`、`file-new-folder-confirm`、`file-new-folder-cancel`、`files-bookmark-toggle`、`file-bookmark-{index}`、`file-recent-{index}`、`file-download-dir-{name}`、`file-rename-{name}`、`file-rename-input`、`file-rename-confirm`、`file-rename-cancel`、`file-permissions-{name}`、`file-permissions-input`、`file-permissions-confirm`、`file-permissions-cancel`、`file-delete-{name}`、`file-delete-confirm`、`file-delete-cancel`、`file-action-error`、`file-list`、`file-entry-{name}`、`start-files-browser`、`files-retry`、`hex-viewer`、`hex-dump`、`hex-download`、`hex-retry`、`hex-close`。
- 文本编辑器：`file-editor`、`editor-dirty`、`editor-find-replace`、`editor-save`、`editor-save-as`、`editor-save-as-input`、`editor-save-as-confirm`、`editor-save-as-cancel`、`editor-save-as-error`、`editor-close`、`editor-reload`、`editor-retry`、`editor-error`、`editor-close-confirm`、`editor-keep-editing`、`editor-discard`。
- 系统中心：`system-refresh`、`system-auto-refresh`、`start-system-inventory`、`system-dashboard`、`system-retry`、`system-preview`。
- 系统操作确认：`system-restart-{unit}`、`system-container-start/restart/stop-{name}`、`system-action-dialog`、`system-action-confirm`、`system-action-cancel`、`system-action-error`。
- 命令面板：`open-command-palette`、`command-palette`、`palette-input`、`palette-command-{id}`。
- 节点编辑器：`node-form-name/host/port/user/password/group/remark/proxy/key-path`、`auth-password` / `auth-key`、`node-form-submit`、`node-modal-cancel/close`、`node-form-error`、`node-reset-host-key`、`node-reset-host-key-confirm/cancel`、`delete-confirm/cancel`、`delete-error`。
- 加密备份：`backup-dialog`、`backup-path`、`backup-pick-path`、`backup-password`、`backup-confirm`、`backup-submit`、`backup-cancel`、`backup-close`、`backup-status`、`backup-error`。
- 端口转发：`open-port-forwards`、`forward-dialog`、`forward-list`、`forward-local-port`、`forward-remote-host`、`forward-remote-port`、`forward-submit`、`forward-stop-{id}`、`forward-status`、`forward-error`、`forward-close`、`forward-cancel`。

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
open -n --env ORBITDESK_PREVIEW_SIDEBAR=collapsed "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_HOST_VIEW=grid "build/OrbitDesk Native Preview.app"
open -n --env ORBITDESK_PREVIEW_SETTINGS=1 "build/OrbitDesk Native Preview.app"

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
```

`ORBITDESK_PREVIEW_SECTION`、`ORBITDESK_PREVIEW_NODE`、`ORBITDESK_PREVIEW_DIALOG`、`ORBITDESK_PREVIEW_TERMINAL`、`ORBITDESK_PREVIEW_SIDEBAR`、`ORBITDESK_PREVIEW_HOST_VIEW` 与 `ORBITDESK_PREVIEW_SETTINGS` 仅用于预览截图，不影响真实工作区。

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
