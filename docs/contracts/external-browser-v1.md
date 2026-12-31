# 本机代理浏览器契约 v1

- 对应旧实现：`src/server-browser.cjs` 的 URL 规范化 + `src/external-browser.cjs` 的外部浏览器管理
- 原生目标：`orbit-transport` 提供节点 SOCKS5，`orbit-platform` 管理本机浏览器进程与 Profile
- 目的：以本机 Chromium 系浏览器访问仅服务器可达的内网地址，不内嵌 WebView

## 输入

```rust
pub struct OpenBrowserRequest {
    pub machine_id: String,
    pub initial_url: String,
}
```

- 节点必须存在且在线；工作区锁定时必须拒绝。
- `initial_url` 为空时打开带节点代理的独立浏览器窗口，由浏览器地址栏继续导航。
- 同一节点已有活跃浏览器时默认复用，不重复创建第二个进程。
- 默认最多同时保留 4 个节点浏览器；超出时按最早启动顺序回收。

## URL 规范化

输入先去除首尾空白；空字符串和 `about:blank`（大小写不敏感）规范化为空。

以下情况按原 `normalizeBrowserUrl` 行为保持兼容：

| 输入 | 结果 |
| --- | --- |
| `http://127.0.0.1:8080/admin` | 原样 URL |
| `10.0.0.8:9090/status` | `http://10.0.0.8:9090/status` |
| `grafana:3000` | `http://grafana:3000/` |
| `prometheus` | `http://prometheus/` |
| `service_name:8080/api` | `http://service_name:8080/api` |
| `hello world` | 搜索 URL，关键词进行 form-url 编码 |
| `file:///etc/passwd` | 拒绝 |
| `javascript:alert(1)` | 拒绝 |
| `data:text/html,hello` | 拒绝 |
| `ftp://internal.example/file` | 拒绝 |

安全规则：

- 只允许最终 scheme 为 `http` 或 `https`。
- 完整 URL 最长 8192 字符；搜索关键词最长 2048 字符。
- 拒绝未知 scheme，唯一例外是符合 `host:port[/path]` 形态的无 scheme 内网地址。
- 解析结果必须由结构化 `url::Url` 生成，不通过字符串拼接后交给 shell。
- “搜索词回退”属于旧行为；原生 UI 若改为显式报错，必须作为经批准的行为变更记录，不能在适配层隐式改变。

## 浏览器候选

支持 `chrome`、`chromium`、`edge`、`brave`，并允许 `ORBITDESK_CHROME_PATH` 覆盖。探测顺序：

1. `ORBITDESK_CHROME_PATH`（支持 `~` 展开）。
2. 平台标准安装目录与 PATH 候选。
3. 必须是普通文件且可执行；不存在或目录不能视为候选。

Firefox 使用独立适配器后再加入；Safari 不支持不修改系统全局代理的每进程代理。

错误码保持稳定：

- `CHROME_NOT_FOUND`
- `CHROME_PROFILE_UNSAFE`
- `CHROME_SPAWN_FAILED`
- `CHROME_ABORTED`
- `TUNNEL_FAILED`
- `MACHINE_NOT_FOUND`
- `MACHINE_OFFLINE`
- `WORKSPACE_LOCKED`
- `INVALID_ARGUMENT`

## 进程参数

启动 Chromium 系浏览器时至少包含：

```text
--user-data-dir=<profile>
--proxy-server=socks5://127.0.0.1:<port>
--proxy-bypass-list=<-loopback>
--force-webrtc-ip-handling-policy=disable_non_proxied_udp
--disable-quic
--no-first-run
--no-default-browser-check
--disable-sync
--disable-background-networking
--disable-background-mode
```

- 使用 `std::process::Command`/Tokio `Command` 的参数数组启动，禁止 shell。
- 浏览器环境变量最小化；不能把节点密码、私钥、token 或 sudo 密码传给子进程。
- 浏览器启动后不阻塞 UI；后台任务监控退出、隧道状态和取消。
- 浏览器退出、启动失败、节点离线、目标地址改变、节点删除、应用退出都必须关闭 SOCKS listener 并回收子进程。
- 启动失败时不得回退为直连打开。

## Profile

- 根目录：`<user-data-dir>/external-browser-profiles`。
- 节点子目录：`sha256(machine_id)` 十六进制前 16 位。
- 根目录与子目录权限为 `0700`。
- 子目录若为符号链接、非目录或其他不安全路径，返回 `CHROME_PROFILE_UNSAFE`。
- 节点连接目标改变或节点删除时必须删除对应 Profile；应用正常退出不删除持久 Profile。

## 生命周期结果

打开成功返回 `mode = external`、`machine_id`、`browser_id`、`browser_name`、`proxy_port`、`reused`。原生 UI 只依赖该结果和自己的 Rust 事件，不复刻 Electron 的 `BrowserWindow`、`webview` 或 partition API。

## 必测矩阵

- 三平台候选探测、环境覆盖与 `~` 展开。
- URL 兼容表和安全拒绝。
- 参数数组无 shell 注入；Profile 哈希、权限和符号链接拒绝。
- 同节点复用、4 节点上限淘汰、并发打开去重。
- 浏览器退出、启动超时、立即异常退出、节点离线、应用关闭时的隧道与进程清理。
- 通过真实 SSH 目标访问内网域名和节点 `127.0.0.1` 页面。
